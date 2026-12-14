use std::borrow::Cow;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::config::{AppConfig, TextConfig, TextReplacement, TextRule};
use crate::offline_asr::OfflineFamily;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Terms {
    pub hotwords: Vec<String>,
    pub replacements: Vec<TextReplacement>,
    pub rules: Vec<TextRule>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScopedVocabulary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub terms: Terms,
}

impl ScopedVocabulary {
    fn specificity(&self) -> u8 {
        u8::from(self.mode.is_some()) + 2 * u8::from(self.project.is_some())
    }

    fn matches(&self, mode: Option<&str>, project: Option<&str>) -> bool {
        self.mode.as_deref().is_none_or(|scope| Some(scope) == mode)
            && self
                .project
                .as_deref()
                .is_none_or(|scope| Some(scope) == project)
    }
}

pub(crate) fn validate(scopes: &[ScopedVocabulary]) -> Result<(), String> {
    for (index, scope) in scopes.iter().enumerate() {
        if scope.specificity() == 0
            || [scope.mode.as_deref(), scope.project.as_deref()]
                .into_iter()
                .flatten()
                .any(|value| value.is_empty() || value != value.trim())
        {
            return Err(
                "each scoped vocabulary needs a mode or project without surrounding whitespace"
                    .to_owned(),
            );
        }
        if scopes[..index]
            .iter()
            .any(|other| other.mode == scope.mode && other.project == scope.project)
        {
            return Err("duplicate vocabulary for the same mode and project".to_owned());
        }
        scope.terms.validate()?;
    }
    Ok(())
}

pub(crate) fn effective<'a>(
    config: &'a TextConfig,
    mode: Option<&str>,
    project: Option<&str>,
) -> Cow<'a, TextConfig> {
    let mut effective = None;
    // Project entries override mode entries, and a combined scope can refine both.
    for specificity in 1..=3 {
        for scope in config
            .scopes
            .iter()
            .filter(|scope| scope.specificity() == specificity && scope.matches(mode, project))
        {
            let text = effective.get_or_insert_with(|| TextConfig {
                remove_fillers: config.remove_fillers,
                strip_trailing_period: config.strip_trailing_period,
                hotword_threshold: config.hotword_threshold,
                hotwords: config.hotwords.clone(),
                replacements: config.replacements.clone(),
                rules: config.rules.clone(),
                scopes: Vec::new(),
            });
            merge_hotwords(&mut text.hotwords, &scope.terms.hotwords);
            combine(
                &mut text.replacements,
                &scope.terms.replacements,
                |entry| &entry.from,
                None,
            );
            combine(
                &mut text.rules,
                &scope.terms.rules,
                |entry| &entry.pattern,
                None,
            );
        }
    }
    effective.map_or(Cow::Borrowed(config), Cow::Owned)
}

pub(crate) fn recognition_bias(config: &AppConfig) -> Option<bool> {
    match config.asr.streaming_backend.as_str() {
        "doubao-realtime" => Some(true),
        "local-offline" => match OfflineFamily::for_model(&config.local.model).ok()? {
            OfflineFamily::Qwen3Asr => Some(true),
            OfflineFamily::SenseVoice => Some(false),
            OfflineFamily::Gguf => {
                if !cfg!(feature = "transcribe") {
                    Some(false)
                } else if config.local.model.starts_with("qwen3-asr-") {
                    Some(true)
                } else {
                    None
                }
            }
        },
        _ => Some(false),
    }
}

#[derive(Default, Serialize)]
pub(crate) struct MergeReport {
    added: usize,
    duplicates: usize,
    conflicts: Vec<Conflict>,
}

#[derive(Serialize)]
struct Conflict {
    kind: &'static str,
    key: String,
}

impl Terms {
    fn validate(&self) -> Result<(), String> {
        if self.hotwords.iter().any(|word| word.trim().is_empty())
            || self.replacements.iter().any(|entry| entry.from.is_empty())
            || self.rules.iter().any(|entry| entry.pattern.is_empty())
        {
            return Err(
                "vocabulary terms, replacement keys and regex patterns cannot be empty".to_owned(),
            );
        }
        for entry in &self.rules {
            regex::Regex::new(&entry.pattern)
                .map_err(|error| format!("text.rules pattern {:?}: {error}", entry.pattern))?;
        }
        Ok(())
    }

    pub(crate) fn import(&mut self, mut incoming: Self) -> Result<MergeReport, String> {
        if incoming.hotwords.len() + incoming.replacements.len() + incoming.rules.len() > 1024 {
            return Err("import at most 1024 vocabulary entries at a time".to_owned());
        }
        for word in &mut incoming.hotwords {
            let trimmed = word.trim();
            if trimmed.len() != word.len() {
                *word = trimmed.to_owned();
            }
        }
        incoming.validate()?;
        let mut stats = MergeReport::default();
        combine(
            &mut self.hotwords,
            &incoming.hotwords,
            String::as_str,
            Some((&mut stats, "hotword")),
        );
        combine(
            &mut self.replacements,
            &incoming.replacements,
            |entry| &entry.from,
            Some((&mut stats, "replacement")),
        );
        combine(
            &mut self.rules,
            &incoming.rules,
            |entry| &entry.pattern,
            Some((&mut stats, "regex")),
        );
        Ok(stats)
    }
}

pub(crate) fn merge_hotwords(target: &mut Vec<String>, incoming: &[String]) {
    combine(target, incoming, String::as_str, None);
}

fn combine<T: Clone + PartialEq>(
    entries: &mut Vec<T>,
    incoming: &[T],
    key: impl Fn(&T) -> &str,
    mut report: Option<(&mut MergeReport, &'static str)>,
) {
    if incoming.is_empty() {
        return;
    }
    // Borrow only from incoming so entries can grow or change in place. Reverse
    // traversal leaves the first configured occurrence in charge of each key.
    let mut positions: HashMap<_, _> = incoming.iter().map(|item| (key(item), None)).collect();
    for (i, entry) in entries.iter().enumerate().rev() {
        if let Some(position) = positions.get_mut(key(entry)) {
            *position = Some(i);
        }
    }
    for item in incoming {
        let position = positions.get_mut(key(item)).expect("indexed incoming key");
        if let Some(i) = *position {
            let previous = &mut entries[i];
            if let Some((report, kind)) = &mut report {
                if previous == item {
                    report.duplicates += 1;
                } else {
                    report.conflicts.push(Conflict {
                        kind,
                        key: key(item).to_owned(),
                    });
                }
            } else if previous != item {
                previous.clone_from(item);
            }
        } else {
            *position = Some(entries.len());
            entries.push(item.clone());
            if let Some((report, _)) = &mut report {
                report.added += 1;
            }
        }
    }
}

/// Replacement pairs turning `original` into `corrected`: each changed span
/// of a character diff, widened with unchanged neighbours to at least three
/// characters so the rule does not fire on every occurrence of one
/// character (`峰` → `丰` would; `张三峰` → `张三丰` does not).
///
/// The first 2,000 characters are compared. Equal prefixes align exactly.
/// On a mismatch we only need one bit per cell to reconstruct the chosen
/// path. Ties skip the original character, preserving suggestion order.
pub(crate) fn suggest_replacements(original: &str, corrected: &str) -> Vec<TextReplacement> {
    let a: Vec<char> = original.chars().take(2_000).collect();
    let b: Vec<char> = corrected.chars().take(2_000).collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let width = b.len() - prefix;
    let mut row = vec![0u16; width + 1];
    let mut skip = vec![0u64; ((a.len() - prefix) * width).div_ceil(64)];
    for (i, x) in a[prefix..].iter().enumerate().rev() {
        let mut diagonal = 0;
        for (j, y) in b[prefix..].iter().enumerate().rev() {
            let below = row[j];
            if x == y {
                row[j] = diagonal + 1;
            } else if below >= row[j + 1] {
                let bit = i * width + j;
                skip[bit / 64] |= 1 << (bit % 64);
            } else {
                row[j] = row[j + 1];
            }
            diagonal = below;
        }
    }
    let is_word = |ch: char| ch.is_alphanumeric();
    let mut suggestions = Vec::new();
    let (mut previous_a, mut previous_b) = (prefix, prefix);
    let (mut i, mut j) = (prefix, prefix);
    loop {
        while i < a.len() && j < b.len() && a[i] != b[j] {
            let bit = (i - prefix) * width + (j - prefix);
            if skip[bit / 64] & (1 << (bit % 64)) != 0 {
                i += 1;
            } else {
                j += 1;
            }
        }
        let trailing = i == a.len() || j == b.len();
        let (match_a, match_b) = if trailing { (a.len(), b.len()) } else { (i, j) };
        if match_a > previous_a || match_b > previous_b {
            let (mut start_a, mut start_b) = (previous_a, previous_b);
            let (mut end_a, mut end_b) = (match_a, match_b);
            // Widen with shared context (equal on both sides) up to 3 chars.
            while (end_a - start_a) < 3
                && start_a > 0
                && start_b > 0
                && a[start_a - 1] == b[start_b - 1]
                && is_word(a[start_a - 1])
            {
                start_a -= 1;
                start_b -= 1;
            }
            while (end_a - start_a) < 3
                && end_a < a.len()
                && end_b < b.len()
                && a[end_a] == b[end_b]
                && is_word(a[end_a])
            {
                end_a += 1;
                end_b += 1;
            }
            let from: String = a[start_a..end_a].iter().collect();
            let to: String = b[start_b..end_b].iter().collect();
            if !from.trim().is_empty() && from != to {
                suggestions.push(TextReplacement { from, to });
            }
        }
        if trailing {
            break;
        }
        i += 1;
        j += 1;
        (previous_a, previous_b) = (i, j);
    }
    suggestions
}
