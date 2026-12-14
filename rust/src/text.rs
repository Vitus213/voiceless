//! Final-text cleanup applied to every recognized utterance before mode
//! processing and injection (ideas from CapsWriter-Offline and voxtype):
//! filler removal, phonetic hotword correction, exact and regex
//! replacements, and optional trailing-period stripping.
//!
//! Configured by `[text]` (`config::TextConfig`). `config::AppConfig`
//! builds a `TextCleaner` during validation so a bad regex rule fails at
//! load time; `stream::build_pipeline` builds the one a session uses and
//! `coordinator::run_session` runs `clean` through `TextProcessor::cleanup`
//! on the authoritative transcript, in every mode, before the LLM step and
//! before history. The console's vocabulary page previews the same `clean`
//! on sample text, its re-transcribe action cleans the new decode, and the
//! history "fix" action turns a correction into a replacement or hotword
//! that reaches this module through `PUT /api/config`.
//!
//! Order inside `clean`: fillers plus punctuation repair (when enabled),
//! phonetic hotword correction, exact replacements in config order, regex
//! rules in config order, one trailing period, trim. Each step sees the
//! output of the previous one, so a replacement can target text a hotword
//! produced and a rule can target text a replacement produced.
//!
//! The phonetic step is the non-obvious part (see `correct_hotwords`,
//! `similarity`, `normalize`): Chinese characters become tone-less pinyin
//! syllables; a window of exactly a hotword's length is compared syllable
//! by syllable (identical 1.0, a known confusion 0.8, anything else 0.0)
//! and replaced by the hotword when the mean reaches `hotword_threshold`.
//! Only all-Chinese hotwords of two or more characters take part: a lone
//! syllable has too many homophones to rewrite safely and non-Chinese
//! characters have no pinyin. Other hotwords still bias the recognizers.

use std::sync::LazyLock;

use pinyin::ToPinyin;
use regex::Regex;

use crate::config::{TextConfig, TextReplacement};

pub(crate) mod vocabulary;
pub use vocabulary::{ScopedVocabulary, Terms};

/// Compiled `[text]` rules; built once per session. Immutable afterwards
/// and shareable across threads. Construction fails only for a `text.rules`
/// pattern that does not compile.
pub struct TextCleaner {
    remove_fillers: bool,
    strip_trailing_period: bool,
    /// `(from, to)` literal pairs in config order.
    replacements: Vec<TextReplacement>,
    /// Compiled `(pattern, replacement)` pairs in config order.
    rules: Vec<(Regex, String)>,
    /// Only the hotwords eligible for phonetic correction.
    hotwords: Vec<Hotword>,
    /// `[text].hotword_threshold`, validated to 0.5..=1.0.
    threshold: f32,
}

static FILLER: LazyLock<Regex> = LazyLock::new(|| Regex::new("呃+[，、,]?").expect("static regex"));
static LONE_FILLER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("(^|[。！？，、])嗯+[，。、,]").expect("static regex"));

/// A hotword eligible for phonetic correction: its characters and their
/// tone-less pinyin syllables, one per character.
struct Hotword {
    /// `text` as characters; its length is the window size.
    chars: Vec<char>,
    /// Plain pinyin per character, same length as `chars`.
    syllables: Vec<&'static str>,
}

impl TextCleaner {
    /// Compile the rules. The only error is a regex pattern that does not
    /// compile (the message names the pattern). Hotwords with any
    /// non-Chinese character or fewer than two characters are left out of
    /// the phonetic list silently; they still reach the recognizers through
    /// `AppConfig::local_engine` and `AppConfig::doubao_engine`.
    pub fn new(config: &TextConfig) -> Result<Self, String> {
        let rules = config
            .rules
            .iter()
            .map(|rule| {
                Regex::new(&rule.pattern)
                    .map(|regex| (regex, rule.replace.clone()))
                    .map_err(|error| format!("text.rules pattern {:?}: {error}", rule.pattern))
            })
            .collect::<Result<_, _>>()?;
        let hotwords = config
            .hotwords
            .iter()
            .filter_map(|word| {
                let chars: Vec<char> = word.chars().collect();
                // Syllable extraction, done once per hotword: one tone-less
                // pinyin syllable per character from the `pinyin` crate's
                // single-reading table (`plain()` drops the tone marks, so
                // 问/闻/文 all become "wen"; a character with several
                // readings contributes only its primary one). Collecting
                // into `Option<Vec<_>>` turns a single character without a
                // reading (Latin letter, digit, punctuation) into `None`.
                let syllables: Option<Vec<_>> = chars
                    .iter()
                    .map(|ch| ch.to_pinyin().map(|pinyin| pinyin.plain()))
                    .collect();
                // Phonetic matching needs an all-Chinese word of two or more
                // characters; other hotwords only bias the recognizer.
                syllables
                    .filter(|syllables| syllables.len() >= 2)
                    .map(|syllables| Hotword { chars, syllables })
            })
            .collect();
        Ok(Self {
            remove_fillers: config.remove_fillers,
            strip_trailing_period: config.strip_trailing_period,
            replacements: config.replacements.clone(),
            rules,
            hotwords,
            threshold: config.hotword_threshold,
        })
    }

    /// Apply every step to one final transcript and return the trimmed
    /// result (see the module doc for the order). Pure: no I/O, no state;
    /// an empty input yields an empty string. The coordinator calls it on
    /// the final transcript only.
    pub fn clean(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for &step in crate::output::CLEANUP {
            self.apply(step, &mut text);
        }
        text
    }

    pub(crate) fn apply(&self, step: crate::output::Step, text: &mut String) {
        use crate::output::Step;
        match step {
            Step::Fillers if self.remove_fillers => {
                let cleaned = FILLER.replace_all(text, "");
                // Keep the punctuation preceding an isolated 嗯.
                let cleaned = LONE_FILLER.replace_all(&cleaned, "$1");
                *text = tidy_punctuation(&cleaned);
            }
            Step::Hotwords if !self.hotwords.is_empty() => *text = self.correct_hotwords(text),
            Step::Replace => {
                for TextReplacement { from, to } in &self.replacements {
                    if !from.is_empty() && text.contains(from.as_str()) {
                        *text = text.replace(from.as_str(), to);
                    }
                }
            }
            Step::Regex => {
                for (regex, replace) in &self.rules {
                    if let std::borrow::Cow::Owned(updated) =
                        regex.replace_all(text, replace.as_str())
                    {
                        *text = updated;
                    }
                }
            }
            Step::Ending if self.strip_trailing_period => {
                if let Some(period) = text.chars().next_back().filter(|&c| c == '。' || c == '.') {
                    text.truncate(text.len() - period.len_utf8());
                }
            }
            Step::Trim => {
                text.truncate(text.trim_end().len());
                let leading = text.len() - text.trim_start().len();
                text.drain(..leading);
            }
            Step::Fillers | Step::Hotwords | Step::Ending => {}
            Step::Model | Step::Script => {
                unreachable!("the output executor handles extension steps")
            }
        }
    }

    /// Replace spans that sound like a hotword (same pinyin syllable count,
    /// similarity ≥ threshold) with the hotword, left to right.
    ///
    /// Exact spelling outranks phonetic matches. Ties go to the last
    /// configured word. A replacement is consumed once and never rescanned.
    fn correct_hotwords(&self, text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let syllables: Vec<Option<&'static str>> = chars
            .iter()
            .map(|ch| ch.to_pinyin().map(|pinyin| pinyin.plain()))
            .collect();
        let mut out = String::with_capacity(text.len());
        let mut index = 0;
        while index < chars.len() {
            let best = self
                .hotwords
                .iter()
                .filter(|word| index + word.chars.len() <= chars.len())
                .filter_map(|word| {
                    let span = &chars[index..index + word.chars.len()];
                    if span == word.chars.as_slice() {
                        return Some((word, 2.0)); // already correct: keep it
                    }
                    let window = &syllables[index..index + word.chars.len()];
                    let score = similarity(window, &word.syllables)?;
                    (score >= self.threshold).then_some((word, score))
                })
                .max_by(|a, b| a.1.total_cmp(&b.1));
            match best {
                Some((word, _)) => {
                    out.extend(&word.chars);
                    index += word.chars.len();
                }
                None => {
                    out.push(chars[index]);
                    index += 1;
                }
            }
        }
        out
    }
}

/// Mean per-syllable similarity; `None` when the window has a non-Chinese
/// character. Exact syllables score 1, common confusions (zh/z, n/l,
/// -ng/-n, …) 0.8.
///
/// `window` and `target` have the same length by construction, and tones
/// were already discarded (both sides are `plain()` pinyin). The 0.8
/// weight and the mean make `hotword_threshold` a simple knob: with k
/// confused syllables out of n the score is 1 - 0.2·k/n, so the default
/// 0.9 accepts k ≤ n/2 (one confusion in a two- or three-syllable word) and
/// 1.0 demands identical syllables. A syllable that differs beyond a known
/// confusion scores 0, which at the default rules the window out (one
/// unrelated syllable in a two-syllable word averages 0.5).
fn similarity(window: &[Option<&'static str>], target: &[&'static str]) -> Option<f32> {
    let mut total = 0.0;
    for (heard, wanted) in window.iter().zip(target) {
        // Any non-Chinese character in the window disqualifies it.
        let heard = (*heard)?;
        total += if heard == *wanted {
            1.0
        } else if normalize(heard) == normalize(wanted) {
            // Same syllable once the confusable distinctions are collapsed.
            0.8
        } else {
            0.0
        };
    }
    Some(total / target.len() as f32)
}

/// Compare an initial and a borrowed final without allocating strings in
/// the hotword × transcript loop. The pinyin table supplies plain syllables.
fn normalize(syllable: &str) -> (char, &str) {
    let syllable = if ["ang", "eng", "ing"]
        .iter()
        .any(|ending| syllable.ends_with(ending))
    {
        &syllable[..syllable.len() - 1]
    } else {
        syllable
    };
    let mut chars = syllable.chars();
    let initial = chars.next().expect("nonempty pinyin syllable");
    let rest = chars.as_str();
    match initial {
        'z' | 'c' | 's' => (initial, rest.strip_prefix('h').unwrap_or(rest)),
        'l' => ('n', rest),
        'h' if !rest.is_empty() => ('f', rest),
        _ => (initial, rest),
    }
}

/// Fix punctuation left behind by removed fillers.
///
/// Single pass; the last character already emitted decides: punctuation at
/// the very start is dropped, a pause mark after a pause or a stop is
/// dropped, and a stop after a pause replaces the pause. Two stops in a
/// row ("。。") are left alone. Runs only when `remove_fillers` is on.
fn tidy_punctuation(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let pause = matches!(ch, '，' | '、' | ',');
        let stop = matches!(ch, '。' | '！' | '？');
        match out.chars().last() {
            // Nothing to separate at the very start.
            None if pause || stop => continue,
            // "，，" -> "，"; "。，" -> "。"
            Some(prev) if pause && matches!(prev, '，' | '、' | ',' | '。' | '！' | '？') => {
                continue
            }
            // "，。" -> "。"
            Some(prev) if stop && matches!(prev, '，' | '、' | ',') => {
                out.pop();
            }
            _ => {}
        }
        out.push(ch);
    }
    out
}
