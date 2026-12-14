use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tempfile::NamedTempFile;

use super::jobs::media_stamp;
use super::meetings::TrackKind;
use crate::api::TextExport;
use crate::api::client::{ApiError, ConsoleClient, encode_component as component};
use crate::platform::AudioPlayback;
use crate::theme::Palette;
use crate::ui::{Language, PageRange, TextChanged, TextInput, actions, button, column};

const REVIEW_LIST: &str = "/api/meetings/review";

fn review_path(id: &str) -> String {
    format!("/api/meetings/{}/review", component(id))
}

#[derive(Deserialize)]
struct ReviewItem {
    id: String,
    started_at: String,
}

#[derive(Deserialize)]
struct ReviewTrack {
    kind: TrackKind,
    label: String,
    path: Option<String>,
}

#[derive(Deserialize)]
struct ReviewJob {
    id: String,
    track: TrackKind,
    model: String,
}

#[derive(Deserialize)]
struct TranscriptSource {
    track: TrackKind,
    job: String,
    model: String,
    transport: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct Destination {
    provider: String,
    endpoint: String,
    model: String,
}

impl Destination {
    fn label(&self) -> String {
        format!("{} · {} · {}", self.provider, self.endpoint, self.model)
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum SpeakerSource {
    Unknown,
    LocalPitch,
    Manual,
}

impl SpeakerSource {
    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Unknown => language.text("说话人未确认", "Speaker unconfirmed"),
            Self::LocalPitch => language.text(
                "本地音高估计，待确认",
                "Local pitch estimate, awaiting confirmation",
            ),
            Self::Manual => language.text("人工标注", "Manually labelled"),
        }
    }
}

#[derive(Deserialize)]
struct Paragraph {
    id: String,
    track: TrackKind,
    start: u64,
    end: u64,
    original: String,
    text: String,
    speaker: Option<String>,
    speaker_source: SpeakerSource,
}

#[derive(Deserialize)]
struct Highlights {
    text: String,
    generated: String,
    excerpts: String,
    segments: Vec<String>,
    destination: Option<Destination>,
    source_revision: u64,
}

#[derive(Deserialize)]
struct Review {
    title: String,
    revision: u64,
    sources: Vec<TranscriptSource>,
    paragraphs: Vec<Paragraph>,
    highlights: Option<Highlights>,
}

#[derive(Deserialize)]
struct ReviewView {
    review: Review,
    jobs: Vec<ReviewJob>,
    tracks: Vec<ReviewTrack>,
    data_location: String,
    destination: Option<Destination>,
}

impl ReviewView {
    fn is_waiting_for_transcription(&self) -> bool {
        self.tracks
            .iter()
            .filter(|track| track.path.is_some())
            .any(|track| {
                !self
                    .review
                    .sources
                    .iter()
                    .any(|source| source.track == track.kind)
                    && !self.jobs.iter().any(|job| job.track == track.kind)
            })
    }

    fn playable(&self, kind: TrackKind) -> bool {
        self.tracks
            .iter()
            .any(|track| track.kind == kind && track.path.is_some())
    }
}

fn paragraph_edit(
    paragraph: &Paragraph,
    text: &str,
    speaker: &str,
    confirm_speaker: bool,
) -> Option<Value> {
    (text != paragraph.text || confirm_speaker).then(|| json!({
        "id": paragraph.id, "text": text, "speaker": speaker, "confirm_speaker": confirm_speaker,
    }))
}

enum ReviewCommand {
    Attach {
        job: String,
    },
    Separate,
    Edit {
        title: String,
        paragraphs: Vec<Value>,
        highlights: Option<String>,
    },
    Local {
        segments: Vec<String>,
    },
    Remote {
        segments: Vec<String>,
        destination: Destination,
    },
}

impl ReviewCommand {
    fn body(self, revision: u64) -> Value {
        match self {
            Self::Attach { job } => json!({"revision":revision, "action":"attach", "job":job}),
            Self::Separate => json!({"revision":revision, "action":"separate"}),
            Self::Edit {
                title,
                paragraphs,
                highlights,
            } => {
                json!({"revision":revision, "action":"edit", "title":title, "paragraphs":paragraphs, "highlights":highlights})
            }
            Self::Local { segments } => {
                json!({"revision":revision, "action":"local", "segments":segments})
            }
            Self::Remote {
                segments,
                destination,
            } => {
                json!({"revision":revision, "action":"remote", "segments":segments, "consent":true, "destination":destination})
            }
        }
    }
}

fn mutate_review(
    console: &ConsoleClient,
    id: &str,
    revision: u64,
    command: ReviewCommand,
) -> Result<Review, ApiError> {
    console.post_long(&review_path(id), Some(&command.body(revision)))
}

fn export_review(console: &ConsoleClient, id: &str) -> Result<TextExport, ApiError> {
    console.post(&format!("{}/export", review_path(id)), None)
}

struct ParagraphEditor {
    text: Entity<TextInput>,
    speaker: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

struct Editors {
    title: Entity<TextInput>,
    paragraphs: Vec<ParagraphEditor>,
    range: PageRange,
    corrections: HashMap<usize, SharedString>,
    speakers: HashMap<usize, SharedString>,
    originals: HashSet<usize>,
    labels: Vec<String>,
    highlights: Option<Entity<TextInput>>,
    _subscriptions: Vec<Subscription>,
}

impl Editors {
    fn speaker<'a>(&'a self, index: usize, paragraph: &'a Paragraph) -> &'a str {
        self.speakers.get(&index).map_or_else(
            || paragraph.speaker.as_deref().unwrap_or_default(),
            |name| name.as_ref(),
        )
    }

    fn show(&mut self, review: &Review, l: Language, p: Palette, cx: &mut Context<ReviewPage>) {
        self.paragraphs.clear();
        for index in self.range.indices.clone() {
            let paragraph = &review.paragraphs[index];
            let text = self
                .corrections
                .get(&index)
                .cloned()
                .unwrap_or_else(|| paragraph.text.clone().into());
            let speaker = self
                .speakers
                .get(&index)
                .cloned()
                .unwrap_or_else(|| paragraph.speaker.clone().unwrap_or_default().into());
            let text = cx.new(|cx| {
                TextInput::new(text, l.text("段落文本", "Paragraph text"), p, cx).multiline(true)
            });
            let speaker = cx.new(|cx| TextInput::new(speaker, l.text("说话人", "Speaker"), p, cx));
            let on_text = cx.subscribe(&text, move |page, input, _: &TextChanged, cx| {
                let Some((editors, view)) = page.editors.as_mut().zip(page.view.as_ref()) else {
                    return;
                };
                let value = input.read(cx);
                if value.text() == view.review.paragraphs[index].text {
                    editors.corrections.remove(&index);
                } else {
                    editors.corrections.insert(index, value.shared_text());
                }
                page.remote_preview = None;
                cx.notify();
            });
            let on_speaker = cx.subscribe(&speaker, move |page, input, _: &TextChanged, cx| {
                if let Some(editors) = &mut page.editors {
                    editors.speakers.insert(index, input.read(cx).shared_text());
                    page.remote_preview = None;
                    cx.notify();
                }
            });
            self.paragraphs.push(ParagraphEditor {
                text,
                speaker,
                _subscriptions: [on_text, on_speaker],
            });
        }
    }

    fn fields(&self) -> impl Iterator<Item = &Entity<TextInput>> {
        std::iter::once(&self.title)
            .chain(self.highlights.iter())
            .chain(
                self.paragraphs
                    .iter()
                    .flat_map(|paragraph| [&paragraph.text, &paragraph.speaker]),
            )
    }
}

struct RemotePreview {
    segments: Vec<String>,
    excerpts: String,
    destination: Destination,
}

struct RenameSpeaker {
    previous: String,
    input: Entity<TextInput>,
}

struct Playback {
    audio: AudioPlayback,
    kind: TrackKind,
    end: Option<Duration>,
}

pub struct ReviewPage {
    console: ConsoleClient,
    palette: Palette,
    language: Language,
    items: Vec<ReviewItem>,
    selected: Option<String>,
    requested: Option<String>,
    view: Option<ReviewView>,
    editors: Option<Editors>,
    included: HashSet<String>,
    error: Option<String>,
    load_error: Option<String>,
    message: Option<String>,
    loading: bool,
    replacing_draft: bool,
    loaded: bool,
    generation: u64,
    busy: bool,
    confirm_switch: Option<String>,
    confirm_reload: bool,
    remote_preview: Option<RemotePreview>,
    rename: Option<RenameSpeaker>,
    show_highlight_source: bool,
    audio: Option<Playback>,
    audio_files: HashMap<TrackKind, Arc<NamedTempFile>>,
    audio_generation: u64,
    waiting_for_audio: bool,
}

impl ReviewPage {
    pub fn new(console: ConsoleClient, palette: Palette, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            console,
            palette,
            language: Language::Chinese,
            items: Vec::new(),
            selected: None,
            requested: None,
            view: None,
            editors: None,
            included: HashSet::new(),
            error: None,
            load_error: None,
            message: None,
            loading: false,
            replacing_draft: false,
            loaded: false,
            generation: 0,
            busy: false,
            confirm_switch: None,
            confirm_reload: false,
            remote_preview: None,
            rename: None,
            show_highlight_source: false,
            audio: None,
            audio_generation: 0,
            waiting_for_audio: false,
            audio_files: HashMap::new(),
        };
        page.load(false, cx);
        page
    }

    pub fn poll(&mut self, entering: bool, cx: &mut Context<Self>) {
        if entering
            || self
                .view
                .as_ref()
                .is_some_and(ReviewView::is_waiting_for_transcription)
        {
            self.load(false, cx);
        }
    }

    pub fn set_style(&mut self, palette: Palette, language: Language, cx: &mut Context<Self>) {
        self.palette = palette;
        if let Some(editors) = &self.editors {
            for input in editors.fields() {
                input.update(cx, |input, cx| input.set_palette(palette, cx));
            }
        }
        if let Some(rename) = &self.rename {
            rename
                .input
                .update(cx, |input, cx| input.set_palette(palette, cx));
        }
        self.language = language;
        if let Some(editors) = &self.editors {
            editors.title.update(cx, |input, cx| {
                input.set_hint(language.text("会议标题", "Meeting title"), cx)
            });
            for editor in &editors.paragraphs {
                editor.text.update(cx, |input, cx| {
                    input.set_hint(language.text("段落文本", "Paragraph text"), cx)
                });
                editor.speaker.update(cx, |input, cx| {
                    input.set_hint(language.text("说话人", "Speaker"), cx)
                });
            }
            if let Some(highlights) = &editors.highlights {
                highlights.update(cx, |input, cx| {
                    input.set_hint(language.text("校对要点", "Edit highlights"), cx)
                });
            }
        }
        cx.notify();
    }

    pub fn on_event(&mut self, event: &Value, cx: &mut Context<Self>) {
        if matches!(
            event["type"].as_str(),
            Some("snapshot" | "meeting" | "config-apply")
        ) {
            self.load(false, cx);
        }
    }

    pub fn open_meeting(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected.as_ref() == Some(&id) && self.requested.is_none() {
            return;
        }
        if self.is_dirty(cx) || self.busy {
            self.confirm_switch = Some(id);
            self.confirm_reload = false;
            cx.notify();
        } else {
            self.switch(id, cx);
        }
    }

    pub fn stop_audio(&mut self, cx: &mut Context<Self>) {
        self.audio_generation += 1;
        self.waiting_for_audio = false;
        self.audio = None;
        cx.notify();
    }

    fn switch(&mut self, id: String, cx: &mut Context<Self>) {
        self.confirm_switch = None;
        self.confirm_reload = false;
        self.remote_preview = None;
        self.requested = Some(id);
        self.error = None;
        self.message = None;
        self.stop_audio(cx);
        self.load(true, cx);
    }

    fn request_reload(&mut self, cx: &mut Context<Self>) {
        if self.is_dirty(cx) {
            self.confirm_reload = true;
            self.confirm_switch = None;
            cx.notify();
        } else {
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.confirm_reload = false;
        self.error = None;
        self.message = None;
        self.load(true, cx);
    }

    fn load(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.busy
            || (!force && (self.loading || self.is_dirty(cx) || self.remote_preview.is_some()))
        {
            return;
        }
        self.loading = true;
        self.replacing_draft = force;
        self.generation += 1;
        let generation = self.generation;
        let requested = self.requested.clone();
        let target = requested.clone().or_else(|| self.selected.clone());
        let console = self.console.clone();
        cx.notify();
        crate::ui::request(
            cx,
            move || {
                let items = console.get::<Vec<ReviewItem>>(REVIEW_LIST)?;
                let selected = target.filter(|id| items.iter().any(|item| item.id == *id));
                if requested.is_some() && selected.is_none() {
                    return Err(ApiError {
                        status: Some(404),
                        message: "The selected meeting is unavailable for review.".into(),
                        body: Value::Null,
                    });
                }
                let selected = selected.or_else(|| items.first().map(|item| item.id.clone()));
                let view = selected
                    .map(|id| {
                        console
                            .get::<ReviewView>(&review_path(&id))
                            .map(|view| (id, view))
                    })
                    .transpose()?;
                Ok::<_, ApiError>((items, view))
            },
            move |page, result, cx| {
                if page.generation != generation {
                    return;
                }
                page.loading = false;
                page.replacing_draft = false;
                page.loaded = true;
                page.requested = None;
                match result {
                    Ok((items, view)) => {
                        page.load_error = None;
                        page.items = items;
                        // A timed refresh may return after typing started. Keep the
                        // draft and its base revision until the user saves or reloads.
                        if force || !page.is_dirty(cx) {
                            match view {
                                Some((id, view)) => {
                                    let same_meeting = page.selected.as_ref() == Some(&id);
                                    let current = same_meeting
                                        && page.view.as_ref().is_some_and(|current| {
                                            current.review.revision == view.review.revision
                                        });
                                    if !current || force {
                                        page.reset_editor(&view.review, same_meeting, cx);
                                        page.stop_audio(cx);
                                    }
                                    if !same_meeting {
                                        page.audio_files.clear();
                                    }
                                    page.selected = Some(id);
                                    page.view = Some(view);
                                }
                                None => {
                                    page.selected = None;
                                    page.view = None;
                                    page.editors = None;
                                    page.stop_audio(cx);
                                    page.audio_files.clear();
                                }
                            }
                        }
                    }
                    Err(error) => page.load_error = Some(error.to_string()),
                }
            },
        );
    }

    fn reset_editor(&mut self, review: &Review, keep_position: bool, cx: &mut Context<Self>) {
        let (l, p) = (self.language, self.palette);
        let mut subscriptions = Vec::new();
        let mut input = |value: String, hint, multiline| {
            let input = cx.new(|cx| TextInput::new(value, hint, p, cx).multiline(multiline));
            subscriptions.push(cx.subscribe(&input, |page, _, _: &TextChanged, cx| {
                page.remote_preview = None;
                cx.notify();
            }));
            input
        };
        let offset = self
            .editors
            .as_ref()
            .filter(|_| keep_position)
            .map_or(0, |e| e.range.indices.start);
        let mut labels = HashSet::new();
        let mut editors = Editors {
            title: input(
                review.title.clone(),
                l.text("会议标题", "Meeting title"),
                false,
            ),
            highlights: review
                .highlights
                .as_ref()
                .map(|h| input(h.text.clone(), l.text("校对要点", "Edit highlights"), true)),
            _subscriptions: subscriptions,
            paragraphs: Vec::new(),
            range: PageRange::new(review.paragraphs.len(), offset, 6),
            corrections: HashMap::new(),
            speakers: HashMap::new(),
            originals: HashSet::new(),
            labels: review
                .paragraphs
                .iter()
                .filter_map(|p| p.speaker.as_ref())
                .filter(|s| labels.insert(*s))
                .cloned()
                .collect(),
        };
        editors.show(review, l, p, cx);
        self.editors = Some(editors);
        self.included.clear();
        self.remote_preview = None;
        self.rename = None;
        self.show_highlight_source = false;
    }

    fn is_dirty(&self, cx: &App) -> bool {
        let (Some(editors), Some(view)) = (&self.editors, &self.view) else {
            return false;
        };
        let review = &view.review;
        editors.title.read(cx).text() != review.title
            || !editors.corrections.is_empty()
            || !editors.speakers.is_empty()
            || editors
                .highlights
                .as_ref()
                .zip(review.highlights.as_ref())
                .is_some_and(|(editor, highlights)| editor.read(cx).text() != highlights.text)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(editors), Some(view)) = (&self.editors, &self.view) else {
            return;
        };
        let title = editors.title.read(cx).text().to_owned();
        if title.trim().is_empty() || !self.is_dirty(cx) {
            return;
        }
        let paragraphs = view
            .review
            .paragraphs
            .iter()
            .enumerate()
            .filter_map(|(index, paragraph)| {
                paragraph_edit(
                    paragraph,
                    editors
                        .corrections
                        .get(&index)
                        .map_or(paragraph.text.as_str(), |s| s.as_ref()),
                    editors.speaker(index, paragraph),
                    editors.speakers.contains_key(&index),
                )
            })
            .collect();
        let highlights = editors
            .highlights
            .as_ref()
            .map(|editor| editor.read(cx).text().to_owned());
        self.mutate(
            ReviewCommand::Edit {
                title,
                paragraphs,
                highlights,
            },
            cx,
        );
    }

    fn mutate(&mut self, command: ReviewCommand, cx: &mut Context<Self>) {
        let (Some(id), Some(view)) = (self.selected.clone(), &self.view) else {
            return;
        };
        if self.busy || self.replacing_draft {
            return;
        }
        self.generation += 1;
        self.loading = false;
        self.busy = true;
        self.error = None;
        self.message = None;
        let revision = view.review.revision;
        let console = self.console.clone();
        cx.notify();
        crate::ui::request(
            cx,
            move || mutate_review(&console, &id, revision, command),
            move |page, result, cx| {
                let saved = result.is_ok();
                match result {
                    Ok(review) => {
                        page.reset_editor(&review, true, cx);
                        if let Some(view) = &mut page.view {
                            view.review = review;
                        }
                        page.message =
                            Some(page.language.text("校对已保存", "Review saved").into());
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
                page.finish_operation(cx);
                if saved {
                    page.load(false, cx);
                }
            },
        );
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        if self.busy || self.is_dirty(cx) {
            return;
        }
        self.busy = true;
        self.error = None;
        let console = self.console.clone();
        crate::ui::files::export(
            cx,
            move || {
                export_review(&console, &id)
                    .map(TextExport::into_reader)
                    .map_err(|e| e.to_string())
            },
            |page, result, cx| {
                match result {
                    Ok(Some(path)) => page.message = Some(path.display().to_string()),
                    Ok(None) => {}
                    Err(error) => page.error = Some(error),
                }
                page.finish_operation(cx);
            },
        );
    }

    fn finish_operation(&mut self, cx: &mut Context<Self>) {
        self.busy = false;
        if !self.is_dirty(cx)
            && let Some(id) = self.confirm_switch.take()
        {
            self.switch(id, cx);
        }
    }

    fn chosen_paragraphs(&self) -> impl Iterator<Item = &Paragraph> + '_ {
        self.view
            .iter()
            .flat_map(|view| &view.review.paragraphs)
            .filter(|p| self.included.contains(&p.id))
    }

    fn summarize_locally(&mut self, cx: &mut Context<Self>) {
        if self.is_dirty(cx) || self.included.is_empty() {
            return;
        }
        let segments = self.chosen_paragraphs().map(|p| p.id.clone()).collect();
        self.mutate(ReviewCommand::Local { segments }, cx);
    }

    fn preview_remote(&mut self, cx: &mut Context<Self>) {
        if self.is_dirty(cx) || self.included.is_empty() {
            return;
        }
        let Some(destination) = self.view.as_ref().and_then(|view| view.destination.clone()) else {
            return;
        };
        self.remote_preview = Some(RemotePreview {
            segments: self.chosen_paragraphs().map(|p| p.id.clone()).collect(),
            excerpts: self
                .chosen_paragraphs()
                .map(|p| p.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
            destination,
        });
        cx.notify();
    }

    fn confirm_remote(&mut self, cx: &mut Context<Self>) {
        if self.is_dirty(cx) || self.busy {
            return;
        }
        if let Some(RemotePreview {
            segments,
            destination,
            ..
        }) = self.remote_preview.take()
        {
            self.mutate(
                ReviewCommand::Remote {
                    segments,
                    destination,
                },
                cx,
            );
        }
    }

    fn rename_speaker(&mut self, previous: String, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.palette;
        let input = cx.new(|cx| TextInput::new(previous.clone(), "", p, cx));
        input.read(cx).focus(window);
        self.rename = Some(RenameSpeaker { previous, input });
        cx.notify();
    }

    fn apply_rename(&mut self, cx: &mut Context<Self>) {
        let (Some(rename), Some(editors), Some(view)) =
            (&self.rename, &mut self.editors, &self.view)
        else {
            return;
        };
        let name = rename.input.read(cx).text().trim().to_owned();
        if name.is_empty() || name == rename.previous {
            return;
        }
        let name = SharedString::from(name);
        for (index, paragraph) in view.review.paragraphs.iter().enumerate() {
            if editors.speaker(index, paragraph) == rename.previous {
                editors.speakers.insert(index, name.clone());
            }
        }
        for (index, editor) in editors.range.indices.clone().zip(&editors.paragraphs) {
            if let Some(label) = editors.speakers.get(&index) {
                editor
                    .speaker
                    .update(cx, |input, cx| input.set_text(label.clone(), cx));
            }
        }
        self.rename = None;
        self.remote_preview = None;
        cx.notify();
    }

    fn play(&mut self, kind: TrackKind, start: u64, end: Option<u64>, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        if !self.view.as_ref().is_some_and(|view| view.playable(kind)) {
            return;
        }
        self.stop_audio(cx);
        self.waiting_for_audio = true;
        let generation = self.audio_generation;
        let console = self.console.clone();
        let cached = self.audio_files.get(&kind).cloned();
        let time =
            |samples: u64| Duration::new(samples / 16_000, (samples % 16_000 * 62_500) as u32);
        let task = cx.background_spawn(async move {
            let file = if let Some(file) = cached {
                file
            } else {
                let path = format!("{}/audio/{}", review_path(&id), kind.name());
                Arc::new(console.get_file(&path).map_err(|error| error.to_string())?)
            };
            let playback = AudioPlayback::play_file_at(file.path(), time(start));
            Ok::<_, String>((file, playback))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let active = this
                .update(cx, |page, cx| {
                    if page.audio_generation != generation {
                        return false;
                    }
                    page.waiting_for_audio = false;
                    match result {
                        Ok((file, playback)) => {
                            page.audio_files.insert(kind, file);
                            match playback {
                                Ok(audio) => {
                                    page.audio = Some(Playback {
                                        audio,
                                        kind,
                                        end: end.map(time),
                                    })
                                }
                                Err(error) => page.error = Some(error.to_string()),
                            }
                        }
                        Err(error) => page.error = Some(error),
                    }
                    cx.notify();
                    page.audio.is_some()
                })
                .unwrap_or(false);
            if !active {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let active = this
                    .update(cx, |page, cx| {
                        if page.audio_generation != generation {
                            return false;
                        }
                        let Some(playback) = &page.audio else {
                            return false;
                        };
                        match playback.audio.status() {
                            Ok(status)
                                if status.finished
                                    || playback.end.is_some_and(|end| status.position >= end) =>
                            {
                                page.stop_audio(cx);
                                false
                            }
                            Ok(status) if status.paused => true,
                            Ok(_) => {
                                cx.notify();
                                true
                            }
                            Err(error) => {
                                page.error = Some(error.to_string());
                                page.stop_audio(cx);
                                false
                            }
                        }
                    })
                    .unwrap_or(false);
                if !active {
                    break;
                }
            }
        })
        .detach();
    }

    fn toggle_audio(&mut self, cx: &mut Context<Self>) {
        let Some(playback) = &self.audio else {
            return;
        };
        let result = playback.audio.status().and_then(|status| {
            if status.paused {
                playback.audio.resume()
            } else {
                playback.audio.pause();
                Ok(())
            }
        });
        if let Err(error) = result {
            self.error = Some(error.to_string());
            self.stop_audio(cx);
        }
        cx.notify();
    }

    fn render_track(&self, track: &ReviewTrack, cx: &mut Context<Self>) -> Div {
        let (l, p) = (self.language, self.palette);
        let kind = track.kind;
        let mut controls = crate::ui::actions();
        if let Some(playback) = self.audio.as_ref().filter(|item| item.kind == kind) {
            if let Ok(status) = playback.audio.status() {
                controls = controls.child(
                    button(
                        SharedString::from(format!("review-pause-{}", kind.name())),
                        if status.paused {
                            l.text("继续播放", "Resume audio")
                        } else {
                            l.text("暂停播放", "Pause audio")
                        },
                        p,
                    )
                    .on_click(cx.listener(|page, _, _, cx| page.toggle_audio(cx))),
                );
                controls = controls.child(
                    div()
                        .text_color(p.muted)
                        .child(format!("{:.1} s", status.position.as_secs_f64())),
                );
            }
        } else {
            controls = controls.child(
                button(
                    SharedString::from(format!("review-play-{}", kind.name())),
                    l.text("播放轨道", "Play track"),
                    p,
                )
                .on_click(cx.listener(move |page, _, _, cx| page.play(kind, 0, None, cx))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(format!("{} · {}", kind.label(l), track.label))
            .child(controls)
    }

    fn render_paragraph(
        &self,
        index: usize,
        paragraph: &Paragraph,
        editors: &Editors,
        cx: &mut Context<Self>,
    ) -> Div {
        let (l, p) = (self.language, self.palette);
        let editor = &editors.paragraphs[index - editors.range.indices.start];
        let id = &paragraph.id;
        let kind = paragraph.track;
        let (start, end) = (paragraph.start, paragraph.end);
        let timestamp = format!(
            "{} · {} – {}",
            kind.label(l),
            media_stamp(start),
            media_stamp(end)
        );
        let mut tools = crate::ui::actions();
        if self.view.as_ref().is_some_and(|view| view.playable(kind)) {
            tools = tools.child(
                button(
                    SharedString::from(format!("review-play-{id}")),
                    timestamp,
                    p,
                )
                .on_click(cx.listener(move |page, _, _, cx| page.play(kind, start, Some(end), cx))),
            );
        } else {
            tools = tools.child(timestamp);
        }
        tools = tools.child(
            button(
                SharedString::from(format!("review-original-{id}")),
                l.text("识别原文", "Original transcript"),
                p,
            )
            .on_click(cx.listener(move |page, _, _, cx| {
                if let Some(editors) = &mut page.editors {
                    if !editors.originals.remove(&index) {
                        editors.originals.insert(index);
                    }
                    cx.notify();
                }
            })),
        );
        if !self.busy {
            let id = id.clone();
            tools = tools.child(
                button(
                    SharedString::from(format!("review-include-{id}")),
                    format!(
                        "{} {}",
                        if self.included.contains(&id) {
                            "☑"
                        } else {
                            "☐"
                        },
                        l.text("选择此段用于整理", "Include this paragraph in highlights")
                    ),
                    p,
                )
                .debug_selector(move || format!("review-include-{index}"))
                .on_click(cx.listener(move |page, _, _, cx| {
                    if !page.included.remove(&id) {
                        page.included.insert(id.clone());
                    }
                    page.remote_preview = None;
                    cx.notify();
                })),
            );
        }
        let mut card = crate::ui::card(p).child(tools);
        if editors.originals.contains(&index) {
            card = card.child(div().text_color(p.muted).child(paragraph.original.clone()));
        }
        let label = format!(
            "{} · {}",
            l.text("说话人", "Speaker"),
            paragraph.speaker_source.label(l)
        );
        if self.busy {
            return card
                .child(editor.text.read(cx).shared_text())
                .child(label)
                .child(editor.speaker.read(cx).shared_text());
        }
        card.child(l.text("段落文本", "Paragraph text"))
            .child(
                div()
                    .debug_selector(move || format!("review-text-{index}"))
                    .child(editor.text.clone()),
            )
            .child(label)
            .child(
                div()
                    .debug_selector(move || format!("review-speaker-{index}"))
                    .child(editor.speaker.clone()),
            )
            .child(
                button(
                    SharedString::from(format!("review-confirm-{id}")),
                    format!(
                        "{} {}",
                        if editors.speakers.contains_key(&index) {
                            "☑"
                        } else {
                            "☐"
                        },
                        l.text("保存此段的人工标注", "Save the manual speaker label")
                    ),
                    p,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    let Some((editors, view)) = page.editors.as_mut().zip(page.view.as_ref())
                    else {
                        return;
                    };
                    let editor = &editors.paragraphs[index - editors.range.indices.start];
                    if editors.speakers.remove(&index).is_some() {
                        let speaker = view.review.paragraphs[index]
                            .speaker
                            .clone()
                            .unwrap_or_default();
                        editor
                            .speaker
                            .update(cx, |input, cx| input.set_text(speaker, cx));
                    } else {
                        editors
                            .speakers
                            .insert(index, editor.speaker.read(cx).shared_text());
                    }
                    page.remote_preview = None;
                    cx.notify();
                })),
            )
    }

    fn render_highlights(
        &self,
        view: &ReviewView,
        editors: &Editors,
        dirty: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (l, p) = (self.language, self.palette);
        let mut panel = crate::ui::card(p).child(l.text("会议要点", "Meeting highlights"));
        if !self.busy && !dirty && !self.included.is_empty() {
            let mut actions = crate::ui::actions().child(
                button(
                    "review-local-highlights",
                    l.text(
                        "从所选段落提取本地要点",
                        "Extract local highlights from selected paragraphs",
                    ),
                    p,
                )
                .on_click(cx.listener(|page, _, _, cx| page.summarize_locally(cx))),
            );
            if view.destination.is_some() {
                actions = actions.child(
                    button(
                        "review-remote-preview",
                        l.text("预览发送内容", "Preview excerpts to send"),
                        p,
                    )
                    .on_click(cx.listener(|page, _, _, cx| page.preview_remote(cx))),
                );
            }
            panel = panel.child(actions);
        }
        if let Some(destination) = &view.destination {
            panel = panel.child(div().text_color(p.muted).child(destination.label()));
        } else {
            panel = panel.child(div().text_color(p.muted).child(l.text(
                "尚未配置远程整理服务",
                "No remote summary provider configured",
            )));
        }
        if let Some(preview) = &self.remote_preview {
            panel = panel.child(
                column()
                    .gap(px(6.))
                    .p(px(8.))
                    .bg(p.card_2)
                    .child(l.text("仅将以下段落发送至", "Send only these excerpts to"))
                    .child(preview.destination.label())
                    .child(preview.excerpts.clone())
                    .child(
                        actions()
                            .gap(px(6.))
                            .child(
                                button(
                                    "review-send-highlights",
                                    l.text(
                                        "确认发送并生成要点",
                                        "Send excerpts and generate highlights",
                                    ),
                                    p,
                                )
                                .on_click(cx.listener(|page, _, _, cx| page.confirm_remote(cx))),
                            )
                            .child(
                                button("review-cancel-send", l.text("取消", "Cancel"), p).on_click(
                                    cx.listener(|page, _, _, cx| {
                                        page.remote_preview = None;
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
            );
        }
        if let Some(highlights) = &view.review.highlights {
            let provenance = highlights.destination.as_ref().map_or_else(
                || l.text("本地摘录", "Local excerpts").to_owned(),
                Destination::label,
            );
            panel = panel
                .child(div().text_color(p.muted).child(format!(
                    "{provenance} · v{} · {}",
                    highlights.source_revision,
                    highlights.segments.join(", ")
                )))
                .child(
                    button(
                        "review-highlight-source",
                        l.text(
                            "查看要点原文与引用段落",
                            "Show original highlights and excerpts",
                        ),
                        p,
                    )
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.show_highlight_source = !page.show_highlight_source;
                        cx.notify();
                    })),
                );
            if self.show_highlight_source {
                panel = panel
                    .child(div().text_color(p.muted).child(highlights.excerpts.clone()))
                    .child(highlights.generated.clone());
            }
            if !self.busy {
                panel = panel
                    .child(l.text("校对要点", "Edit highlights"))
                    .children(editors.highlights.iter().cloned());
            } else {
                panel = panel.child(highlights.text.clone());
            }
        }
        panel
    }

    fn render_view(&self, view: &ReviewView, editors: &Editors, cx: &mut Context<Self>) -> Div {
        let (l, p) = (self.language, self.palette);
        let dirty = self.is_dirty(cx);
        let mut review = column()
            .gap(px(10.))
            .child(l.text("会议标题", "Meeting title"))
            .child(div().text_color(p.muted).child(view.data_location.clone()));
        review = if self.busy {
            review.child(editors.title.read(cx).text().to_owned())
        } else {
            review.child(editors.title.clone())
        };
        review = review.children(
            view.tracks
                .iter()
                .filter(|track| track.path.is_some())
                .map(|track| self.render_track(track, cx)),
        );
        if self.waiting_for_audio {
            review = review.child(
                actions()
                    .gap(px(6.))
                    .child(l.text("正在读取录音…", "Loading recording…"))
                    .child(
                        button("review-cancel-audio", l.text("停止", "Stop"), p)
                            .on_click(cx.listener(|page, _, _, cx| page.stop_audio(cx))),
                    ),
            );
        } else if self.audio.is_some() {
            review = review.child(
                button("review-stop-audio", l.text("停止播放", "Stop audio"), p)
                    .on_click(cx.listener(|page, _, _, cx| page.stop_audio(cx))),
            );
        }
        review = review.children(view.review.sources.iter().map(|source| {
            div().text_color(p.muted).child(format!(
                "{} · {} · {} · {}",
                source.track.label(l),
                source.transport,
                source.model,
                source.job
            ))
        }));
        if !self.busy && !dirty {
            review = review.children(
                view.jobs
                    .iter()
                    .filter(|job| {
                        !view
                            .review
                            .sources
                            .iter()
                            .any(|source| source.track == job.track)
                    })
                    .map(|job| {
                        let id = job.id.clone();
                        button(
                            SharedString::from(format!("review-attach-{id}")),
                            format!(
                                "{} · {} · {} · {id}",
                                l.text("使用已完成的转写", "Use completed transcript"),
                                job.track.label(l),
                                job.model
                            ),
                            p,
                        )
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.mutate(ReviewCommand::Attach { job: id.clone() }, cx)
                        }))
                    }),
            );
        }
        if view.review.paragraphs.is_empty() {
            review = review.child(div().text_color(p.muted).child(l.text(
                "完成轨道转写后可在此选择结果。",
                "Choose a transcript here once a track finishes transcription.",
            )));
        } else if !self.busy && !dirty {
            review = review.child(
                button(
                    "review-estimate-speakers",
                    l.text("本地估计说话人", "Estimate speakers locally"),
                    p,
                )
                .on_click(cx.listener(|page, _, _, cx| page.mutate(ReviewCommand::Separate, cx))),
            );
        }
        if !self.busy {
            review = review.child(actions().children(editors.labels.iter().map(|speaker| {
                let speaker = speaker.clone();
                let id = SharedString::from(format!("review-rename-{speaker}"));
                button(
                    id.clone(),
                    format!("{} · {speaker}", l.text("重命名说话人", "Rename speaker")),
                    p,
                )
                .debug_selector(move || id.to_string())
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.rename_speaker(speaker.clone(), window, cx)
                }))
            })));
            if let Some(rename) = &self.rename {
                review = review.child(
                    column()
                        .gap(px(6.))
                        .child(l.text(
                            "修改所有同名说话人标注",
                            "Rename this speaker in all matching paragraphs",
                        ))
                        .child(rename.input.clone())
                        .child(
                            actions()
                                .gap(px(6.))
                                .child(
                                    button("review-apply-rename", l.text("应用", "Apply"), p)
                                        .debug_selector(|| "review-apply-rename".into())
                                        .on_click(
                                            cx.listener(|page, _, _, cx| page.apply_rename(cx)),
                                        ),
                                )
                                .child(
                                    button("review-cancel-rename", l.text("取消", "Cancel"), p)
                                        .on_click(cx.listener(|page, _, _, cx| {
                                            page.rename = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            }
        }
        review = review
            .children(
                editors
                    .range
                    .controls("review", l, p, cx, |page, offset, cx| {
                        if let Some((editors, view)) = page.editors.as_mut().zip(page.view.as_ref())
                        {
                            editors.range.seek(offset);
                            editors.show(&view.review, page.language, page.palette, cx);
                            cx.notify();
                        }
                    }),
            )
            .children(editors.range.indices.clone().map(|index| {
                self.render_paragraph(index, &view.review.paragraphs[index], editors, cx)
            }));
        if !view.review.paragraphs.is_empty() || view.review.highlights.is_some() {
            review = review.child(self.render_highlights(view, editors, dirty, cx));
        }
        if !self.busy {
            if dirty && !editors.title.read(cx).text().trim().is_empty() {
                review = review.child(
                    button("review-save", l.text("保存校对", "Save review"), p)
                        .debug_selector(|| "review-save".into())
                        .bg(p.accent_dim)
                        .on_click(cx.listener(|page, _, _, cx| page.save(cx))),
                );
            } else if !dirty {
                review = review.child(
                    button(
                        "review-export",
                        l.text("导出会议 JSON", "Export meeting JSON"),
                        p,
                    )
                    .on_click(cx.listener(|page, _, _, cx| page.export(cx))),
                );
            }
        }
        review
    }
}

impl Render for ReviewPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (l, p) = (self.language, self.palette);
        let mut page = crate::ui::column()
            .w_full()
            .gap(px(12.))
            .text_color(p.text)
            .child(crate::ui::page_heading(
                l.text("会议校对", "Meeting review"),
                p,
            ));
        if !self.busy {
            page = page.child(
                actions()
                    .gap(px(6.))
                    .children(self.items.iter().map(|item| {
                        let id = item.id.clone();
                        let mut control = button(
                            SharedString::from(format!("review-select-{id}")),
                            item.started_at.clone(),
                            p,
                        );
                        if self.selected.as_ref() == Some(&id) {
                            control = control.bg(p.accent_dim).text_color(p.accent);
                        }
                        control.on_click(
                            cx.listener(move |page, _, _, cx| page.open_meeting(id.clone(), cx)),
                        )
                    }))
                    .child(
                        button("review-refresh", l.text("刷新", "Refresh"), p)
                            .on_click(cx.listener(|page, _, _, cx| page.request_reload(cx))),
                    ),
            );
        }
        if !self.busy && (self.confirm_switch.is_some() || self.confirm_reload) {
            page = page.child(
                column()
                    .gap(px(6.))
                    .child(l.text("放弃未保存的校对？", "Discard unsaved review edits?"))
                    .child(
                        actions()
                            .gap(px(6.))
                            .child(
                                button(
                                    "review-confirm-discard",
                                    l.text("放弃更改", "Discard edits"),
                                    p,
                                )
                                .text_color(p.err)
                                .on_click(cx.listener(
                                    |page, _, _, cx| {
                                        if let Some(id) = page.confirm_switch.take() {
                                            page.switch(id, cx);
                                        } else {
                                            page.reload(cx);
                                        }
                                    },
                                )),
                            )
                            .child(
                                button("review-keep-edits", l.text("保留更改", "Keep edits"), p)
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.confirm_switch = None;
                                        page.confirm_reload = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        page = page
            .children(
                self.error
                    .iter()
                    .chain(self.load_error.iter())
                    .map(|error| div().text_color(p.err).child(error.clone())),
            )
            .children(
                self.message
                    .iter()
                    .map(|message| div().text_color(p.accent).child(message.clone())),
            );
        if let Some((view, editors)) = self.view.as_ref().zip(self.editors.as_ref()) {
            if self.replacing_draft {
                return page.child(l.text("正在读取会议…", "Loading meeting…"));
            }
            page = page.child(self.render_view(view, editors, cx));
        } else if self.loading {
            page = page.child(l.text("正在读取会议…", "Loading meeting…"));
        } else if self.loaded && self.load_error.is_none() {
            page = page.child(
                div()
                    .text_color(p.muted)
                    .child(l.text("暂无已结束的会议", "No finished meetings yet")),
            );
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::client::Endpoint;
    use crate::api::fake::{Answer, FakeConsole};
    use crate::theme::ThemeMode;
    use gpui::TestAppContext;
    use std::sync::Arc;

    #[test]
    fn review_edits_keep_the_base_revision_and_require_speaker_confirmation() {
        let paragraph = Paragraph {
            id: "paragraph".into(),
            track: TrackKind::Microphone,
            start: 0,
            end: 16000,
            original: "Original".into(),
            text: "Original".into(),
            speaker: Some("Speaker 1".into()),
            speaker_source: SpeakerSource::LocalPitch,
        };
        assert!(paragraph_edit(&paragraph, "Original", "Speaker 1", false).is_none());
        assert_eq!(
            paragraph_edit(&paragraph, "Cleaned", "Speaker 1", false).unwrap(),
            json!({"id":"paragraph","text":"Cleaned","speaker":"Speaker 1","confirm_speaker":false})
        );
        let edit = paragraph_edit(&paragraph, "Original", "", true).unwrap();
        let command = ReviewCommand::Edit {
            title: "New title".into(),
            paragraphs: vec![edit],
            highlights: None,
        };
        assert_eq!(
            command.body(7),
            json!({"revision":7,"action":"edit","title":"New title","paragraphs":[{"id":"paragraph","text":"Original","speaker":"","confirm_speaker":true}],"highlights":null})
        );
    }

    #[gpui::test]
    fn review_pages_keep_edits_selection_and_offscreen_speaker_changes(cx: &mut TestAppContext) {
        let paragraphs: Vec<_> = (0..13).map(|i| json!({
            "id":format!("p{i}"), "track":"microphone", "start":i * 16000, "end":(i+1)*16000,
            "original":"Raw", "text":format!("Line{i}"), "speaker":"Lee", "speaker_source":"manual"
        })).collect();
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "GET http://localhost/api/meetings/review",
                    Answer::Json(200, json!([{"id":"m1","started_at":"today"}])),
                ),
                (
                    "GET http://localhost/api/meetings/m1/review",
                    Answer::Json(
                        200,
                        json!({
                            "review":{"title":"Demo","revision":7,"sources":[],"paragraphs":paragraphs},
                            "jobs":[],"tracks":[],"data_location":"meetings/m1"
                        }),
                    ),
                ),
                (
                    "POST http://localhost/api/meetings/m1/review",
                    Answer::Json(409, json!({"error":"Conflict"})),
                ),
            ],
            [],
        ));
        let console = ConsoleClient::new(
            Endpoint {
                base: "http://localhost".into(),
                token: "test".into(),
            },
            fake.clone(),
        );
        cx.update(crate::ui::input::register_keybindings);
        let (page, cx) = cx.add_window_view(|_, cx| {
            ReviewPage::new(console, Palette::for_mode(ThemeMode::Dark), cx)
        });
        cx.simulate_resize(gpui::size(px(1000.), px(2900.)));
        cx.run_until_parked();
        let click = |cx: &mut gpui::VisualTestContext, id| {
            let bounds = cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            cx.simulate_click(bounds.center(), gpui::Modifiers::none());
            cx.run_until_parked();
        };
        click(cx, "review-last");
        click(cx, "review-include-12");
        click(cx, "review-text-12");
        cx.simulate_keystrokes("end x");
        click(cx, "review-first");
        click(cx, "review-include-0");
        click(cx, "review-speaker-0");
        cx.simulate_keystrokes("end y");
        click(cx, "review-rename-Lee");
        cx.simulate_keystrokes("end z");
        click(cx, "review-apply-rename");
        click(cx, "review-last");
        click(cx, "review-save");
        let saved = fake.seen().into_iter().find_map(|r| r.body).unwrap();
        let body: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(body["revision"], 7);
        for i in 0..13 {
            let edit = &body["paragraphs"][i];
            assert_eq!(edit["id"], format!("p{i}"));
            assert_eq!(edit["speaker"], if i == 0 { "Leey" } else { "Leez" });
            assert_eq!(edit["confirm_speaker"], true);
        }
        assert_eq!(body["paragraphs"][12]["text"], "Line12x");
        page.read_with(cx, |page, cx| {
            assert!(page.is_dirty(cx));
            assert_eq!(
                page.chosen_paragraphs()
                    .map(|p| p.id.as_str())
                    .collect::<Vec<_>>(),
                ["p0", "p12"]
            );
            let editors = &page.editors.as_ref().unwrap().paragraphs;
            assert_eq!(editors.len(), 1);
            assert_eq!(editors[0].text.read(cx).text(), "Line12x");
            assert_eq!(editors[0].speaker.read(cx).text(), "Leez");
        });
    }

    #[gpui::test]
    fn rejected_save_preserves_draft_and_base_revision(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "GET http://localhost/api/meetings/review",
                    Answer::Json(200, json!([{"id":"m1","started_at":"today"}])),
                ),
                (
                    "GET http://localhost/api/meetings/m1/review",
                    Answer::Json(
                        200,
                        json!({
                            "review":{"title":"Saved title","revision":7,"sources":[],"paragraphs":[],"highlights":null},
                            "jobs":[],"tracks":[],"data_location":"meetings/m1","destination":null
                        }),
                    ),
                ),
                (
                    "POST http://localhost/api/meetings/m1/review",
                    Answer::Json(409, json!({"error":"Reload before saving"})),
                ),
            ],
            [],
        ));
        let console = ConsoleClient::new(
            Endpoint {
                base: "http://localhost".into(),
                token: "test".into(),
            },
            fake,
        );
        let page = cx.new(|cx| ReviewPage::new(console, Palette::for_mode(ThemeMode::Dark), cx));
        cx.run_until_parked();
        page.update(cx, |page, cx| {
            let editors = page.editors.as_ref().unwrap();
            editors
                .title
                .update(cx, |input, cx| input.set_text("Unsaved title", cx));
            assert!(page.is_dirty(cx));
            page.save(cx);
        });
        cx.run_until_parked();
        page.update(cx, |page, cx| {
            assert!(
                page.error
                    .as_deref()
                    .unwrap()
                    .contains("Reload before saving")
            );
            assert_eq!(page.view.as_ref().unwrap().review.revision, 7);
            assert!(page.is_dirty(cx));
            assert_eq!(
                page.editors.as_ref().unwrap().title.read(cx).text(),
                "Unsaved title"
            );
        });
    }

    #[test]
    fn local_and_remote_summary_send_only_selected_paragraph_ids() {
        let segments = vec!["one".into(), "three".into()];
        let destination = Destination {
            provider: "ollama".into(),
            endpoint: "http://localhost:11434".into(),
            model: "summary".into(),
        };
        assert_eq!(
            ReviewCommand::Local {
                segments: segments.clone()
            }
            .body(3),
            json!({"revision":3,"action":"local","segments":["one","three"]})
        );
        assert_eq!(
            ReviewCommand::Remote {
                segments,
                destination
            }
            .body(3),
            json!({"revision":3,"action":"remote","segments":["one","three"],"consent":true,"destination":{"provider":"ollama","endpoint":"http://localhost:11434","model":"summary"}})
        );
    }

    #[test]
    fn review_uses_the_revisioned_mutation_and_export_routes() {
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "POST http://localhost/api/meetings/a%2Fb/review",
                    Answer::Json(409, json!({"error":"reload before saving"})),
                ),
                (
                    "POST http://localhost/api/meetings/a%2Fb/review/export",
                    Answer::Json(200, json!({"name":"meeting-a.json","text":"{}"})),
                ),
            ],
            [],
        ));
        let console = ConsoleClient::new(
            Endpoint {
                base: "http://localhost".into(),
                token: "test".into(),
            },
            fake.clone(),
        );
        let error = mutate_review(
            &console,
            "a/b",
            3,
            ReviewCommand::Attach { job: "j1".into() },
        )
        .err()
        .unwrap();
        assert_eq!(error.status, Some(409));
        let request = &fake.seen()[0];
        assert_eq!(
            serde_json::from_str::<Value>(request.body.as_ref().unwrap()).unwrap(),
            json!({"revision":3,"action":"attach","job":"j1"})
        );
        assert_eq!(
            export_review(&console, "a/b").unwrap().name,
            "meeting-a.json"
        );
    }
}
