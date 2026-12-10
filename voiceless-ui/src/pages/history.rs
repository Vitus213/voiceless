use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AppContext as _, Bounds, ClipboardItem, Context, Div, ElementId, Entity,
    InteractiveElement as _, IntoElement, ParentElement as _, PathBuilder, Pixels, Render,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, canvas, div,
    point, px,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tempfile::NamedTempFile;
use time::{Date, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use crate::api::client::{ApiError, ConsoleClient};
use crate::platform::{AudioPlayback, audio::PlaybackStatus, save_file};
use crate::theme::Palette;
use crate::ui::{Language, TextInput, button};

const PAGE_SIZE: usize = 50;
const EXPORT_FORMATS: [&str; 4] = ["txt", "md", "csv", "json"];
const POLICY_FIELDS: [&str; 4] = [
    "text_days",
    "audio_days",
    "failed_audio_days",
    "failed_audio_mb",
];

fn decode<T: DeserializeOwned>(body: Value) -> Result<T, ApiError> {
    serde_json::from_value(body).map_err(|error| ApiError {
        status: Some(200),
        message: format!("Invalid console response: {error}"),
        body: Value::Null,
    })
}

fn escape(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn record_path(id: &str) -> String {
    format!("/api/records/{}", escape(id))
}

fn local_time(instant: OffsetDateTime) -> OffsetDateTime {
    instant.to_offset(UtcOffset::local_offset_at(instant).unwrap_or(UtcOffset::UTC))
}

fn local_day_start(day: Date) -> Option<String> {
    let midnight = day.midnight().assume_utc();
    // Derive the offset at the requested date, since a filter can span a DST change.
    let mut low = midnight.unix_timestamp() - 86_400;
    let mut high = midnight.unix_timestamp() + 86_400;
    while low < high {
        let mid = low + (high - low) / 2;
        let candidate = OffsetDateTime::from_unix_timestamp(mid).ok()?;
        if local_time(candidate).date() < day {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    OffsetDateTime::from_unix_timestamp(low)
        .ok()?
        .format(&Rfc3339)
        .ok()
}

fn timestamp(value: &str) -> String {
    OffsetDateTime::parse(value, &Rfc3339).map_or_else(
        |_| value.to_owned(),
        |instant| {
            let date = local_time(instant);
            format!(
                "{} {:02}:{:02}:{:02}",
                date.date(),
                date.hour(),
                date.minute(),
                date.second()
            )
        },
    )
}

#[derive(Default)]
struct Filter {
    q: String,
    from: String,
    to: String,
    mode: String,
    app: String,
    model: String,
    audio: String,
}

impl Filter {
    fn pairs(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("q", self.q.as_str()),
            ("from", self.from.as_str()),
            ("to", self.to.as_str()),
            ("mode", self.mode.as_str()),
            ("app", self.app.as_str()),
            ("model", self.model.as_str()),
            ("audio", self.audio.as_str()),
        ]
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
    }

    fn json(&self) -> Value {
        Value::Object(
            self.pairs()
                .map(|(key, value)| (key.to_owned(), Value::from(value)))
                .collect(),
        )
    }
}

#[derive(Clone, Deserialize)]
struct Record {
    id: String,
    created_at: String,
    duration_seconds: f64,
    raw_text: String,
    processed_text: Option<String>,
    final_text: String,
    processing_mode: Option<String>,
    status: Option<String>,
    character_count: Option<u64>,
    asr_provider: Option<String>,
    asr_model: Option<String>,
    app_id: Option<String>,
    has_audio: Option<bool>,
    audio_path: Option<String>,
}

impl Record {
    fn audio(&self) -> bool {
        self.has_audio.unwrap_or_else(|| self.audio_path.is_some())
    }
}

#[derive(Deserialize)]
struct RecordsPage {
    records: Vec<Record>,
    next_cursor: Option<String>,
}

#[derive(Default)]
struct Search {
    filter: Filter,
    generation: u64,
    loading: bool,
    exhausted: bool,
    next_cursor: Option<String>,
    error: Option<ApiError>,
    records: Vec<Record>,
}

struct PageRequest {
    generation: u64,
    path: String,
}

impl PageRequest {
    fn fetch(&self, console: &ConsoleClient) -> Result<RecordsPage, ApiError> {
        decode(console.get(&self.path)?)
    }
}

impl Search {
    fn reset(&mut self, filter: Filter) {
        *self = Self {
            filter,
            generation: self.generation.wrapping_add(1),
            ..Self::default()
        };
    }

    fn begin(&mut self) -> Option<PageRequest> {
        if self.loading || self.exhausted {
            return None;
        }
        let mut path = format!("/api/records?limit={PAGE_SIZE}");
        for (key, value) in self
            .filter
            .pairs()
            .chain(self.next_cursor.as_deref().map(|cursor| ("cursor", cursor)))
        {
            let _ = write!(path, "&{key}={}", escape(value));
        }
        self.loading = true;
        self.error = None;
        Some(PageRequest {
            generation: self.generation,
            path,
        })
    }

    fn finish(&mut self, request: &PageRequest, result: Result<RecordsPage, ApiError>) {
        if request.generation != self.generation {
            return;
        }
        self.loading = false;
        match result {
            Ok(page) => {
                self.records.extend(page.records);
                self.next_cursor = page.next_cursor;
                self.exhausted = self.next_cursor.is_none();
            }
            Err(error) => self.error = Some(error),
        }
    }
}

#[derive(Default, Deserialize)]
struct Facets {
    modes: Vec<Facet>,
    apps: Vec<Facet>,
    models: Vec<Facet>,
}

#[derive(Deserialize)]
struct Facet {
    value: String,
    records: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterField {
    Mode,
    App,
    Model,
    Audio,
}

impl FilterField {
    fn key(self) -> &'static str {
        match self {
            Self::Mode => "mode",
            Self::App => "app",
            Self::Model => "model",
            Self::Audio => "audio",
        }
    }

    fn value(self, filter: &mut Filter) -> &mut String {
        match self {
            Self::Mode => &mut filter.mode,
            Self::App => &mut filter.app,
            Self::Model => &mut filter.model,
            Self::Audio => &mut filter.audio,
        }
    }

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Mode => language.text("模式", "Mode"),
            Self::App => language.text("应用程序", "Application"),
            Self::Model => language.text("模型", "Model"),
            Self::Audio => language.text("录音", "Recording"),
        }
    }
}

#[derive(Default)]
struct DeleteConfirmation(Option<String>);

struct ConfirmedDelete(String);

impl DeleteConfirmation {
    fn request(&mut self, id: &str) {
        self.0 = Some(id.to_owned());
    }

    fn pending(&self, id: &str) -> bool {
        self.0.as_deref() == Some(id)
    }

    fn cancel(&mut self) {
        self.0 = None;
    }

    fn confirm(&mut self, id: &str) -> Option<ConfirmedDelete> {
        self.pending(id)
            .then(|| ConfirmedDelete(self.0.take().unwrap()))
    }
}

impl ConfirmedDelete {
    fn send(self, console: &ConsoleClient) -> Result<(), ApiError> {
        console.delete(&record_path(&self.0)).map(|_| ())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum VersionKind {
    Original,
    Correction,
    Retranscription,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum VersionState {
    Pending,
    Current,
    Superseded,
}

#[derive(Deserialize)]
struct Version {
    id: String,
    kind: VersionKind,
    state: VersionState,
    #[serde(default)]
    raw_text: String,
    processed_text: Option<String>,
    final_text: String,
    asr_provider: Option<String>,
    asr_model: Option<String>,
    device: Option<String>,
}

#[derive(Deserialize)]
struct Versions {
    revisions: Vec<Version>,
}

#[derive(Deserialize)]
struct VersionWrite {
    record: Record,
    revision: Version,
}

impl VersionWrite {
    fn apply(self, record: &mut Record, versions: &mut Vec<Version>) {
        if self.revision.state == VersionState::Current {
            for version in versions.iter_mut() {
                if version.state == VersionState::Current {
                    version.state = VersionState::Superseded;
                }
            }
        }
        if let Some(existing) = versions
            .iter_mut()
            .find(|version| version.id == self.revision.id)
        {
            *existing = self.revision;
        } else {
            versions.push(self.revision);
        }
        *record = self.record;
    }
}

struct Adoption {
    record_id: String,
    version_id: String,
    expected: String,
}

impl Adoption {
    fn prepare(record: &Record, versions: &[Version], id: &str) -> Option<Self> {
        versions
            .iter()
            .any(|version| version.id == id && version.state != VersionState::Current)
            .then(|| Self {
                record_id: record.id.clone(),
                version_id: id.to_owned(),
                expected: record.final_text.clone(),
            })
    }

    fn send(self, console: &ConsoleClient) -> Result<VersionWrite, ApiError> {
        let path = format!(
            "{}/revisions/{}/adopt",
            record_path(&self.record_id),
            escape(&self.version_id)
        );
        decode(console.post(&path, Some(&json!({"expected": self.expected})))?)
    }
}

#[derive(Deserialize)]
struct Model {
    id: String,
    name: String,
    installed: bool,
    kind: String,
    in_use: bool,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
struct RetentionPolicy {
    text_days: u32,
    audio_days: u32,
    failed_audio_days: u32,
    failed_audio_mb: u32,
}

impl RetentionPolicy {
    fn values(self) -> [u32; 4] {
        [
            self.text_days,
            self.audio_days,
            self.failed_audio_days,
            self.failed_audio_mb,
        ]
    }
}

#[derive(Deserialize)]
struct RetentionSettings {
    revision: String,
    history: HistorySettings,
}

#[derive(Deserialize)]
struct HistorySettings {
    #[serde(flatten)]
    policy: RetentionPolicy,
    save_failed_audio: bool,
}

#[derive(Deserialize)]
struct RetentionPreview {
    snapshot: String,
    text: TextExpiry,
    audio: AudioExpiry,
    recovery: AudioExpiry,
}

#[derive(Deserialize)]
struct TextExpiry {
    records: u64,
    recordings: u64,
    bytes: u64,
    samples: Vec<ExpirySample>,
}

#[derive(Deserialize)]
struct ExpirySample {
    text: String,
}

#[derive(Deserialize)]
struct AudioExpiry {
    recordings: u64,
    bytes: u64,
}

#[derive(Deserialize)]
struct Removal {
    report: RetentionReport,
}

#[derive(Deserialize)]
struct RetentionReport {
    records: u64,
    recordings: u64,
    failed_recordings: u64,
    failed: u64,
}

#[derive(Deserialize)]
struct RecoveryList {
    recordings: Vec<FailedAudio>,
    can_reopen: bool,
}

#[derive(Deserialize)]
struct FailedAudio {
    id: String,
    saved_at: String,
    reason: String,
    bytes: u64,
}

#[derive(Deserialize)]
struct Reopened {
    id: String,
}

fn duration_label(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn size_label(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

fn summary(text: &str, limit: usize) -> String {
    let mut characters = text.chars();
    let mut result: String = characters.by_ref().take(limit).collect();
    if characters.next().is_some() {
        result.push('…');
    }
    result
}

fn waveform<R: Read + Seek>(reader: &mut R) -> io::Result<Vec<(f32, f32)>> {
    reader.rewind()?;
    let mut riff = [0; 12];
    reader.read_exact(&mut riff)?;
    if &riff[..4] != b"RIFF" || &riff[8..] != b"WAVE" {
        return Ok(Vec::new());
    }
    let mut pcm16 = false;
    loop {
        let mut header = [0; 8];
        reader.read_exact(&mut header)?;
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let padded = i64::from(size) + i64::from(size % 2);
        match &header[..4] {
            b"fmt " if size >= 16 => {
                let mut format = [0; 16];
                reader.read_exact(&mut format)?;
                pcm16 = format[..2] == [1, 0] && format[14..16] == [16, 0];
                reader.seek(SeekFrom::Current(padded - 16))?;
            }
            b"data" if pcm16 => {
                let samples = u64::from(size / 2);
                let buckets = samples.min(100);
                let mut peaks = Vec::with_capacity(buckets as usize);
                let mut buffer = [0; 8192];
                let mut consumed = 0;
                for bucket in 1..=buckets {
                    let end = bucket * samples / buckets * 2;
                    let (mut min, mut max) = (0, 0);
                    while consumed < end {
                        let count = (end - consumed).min(buffer.len() as u64) as usize;
                        reader.read_exact(&mut buffer[..count])?;
                        for sample in buffer[..count].chunks_exact(2) {
                            let sample = i16::from_le_bytes([sample[0], sample[1]]);
                            min = min.min(sample);
                            max = max.max(sample);
                        }
                        consumed += count as u64;
                    }
                    peaks.push((f32::from(min) / 32768., f32::from(max) / 32768.));
                }
                return Ok(peaks);
            }
            b"data" => return Ok(Vec::new()),
            _ => {
                reader.seek(SeekFrom::Current(padded))?;
            }
        }
    }
}

struct CorrectionDraft {
    input: Entity<TextInput>,
    expected: String,
}

struct RecognitionModels {
    models: Vec<Model>,
    selected: Option<String>,
}

#[derive(Default)]
struct Recording {
    loading: bool,
    peaks: Option<Arc<[(f32, f32)]>>,
    playback: Option<AudioPlayback>,
    file: Option<Arc<NamedTempFile>>,
    status: Option<PlaybackStatus>,
    error: Option<String>,
    generation: u64,
}

struct Detail {
    record: Record,
    versions: Vec<Version>,
    version_loading: bool,
    version_error: Option<String>,
    comparison: Option<String>,
    deletion: DeleteConfirmation,
    correction: Option<CorrectionDraft>,
    recognition: Option<RecognitionModels>,
    busy: Option<&'static str>,
    status: Option<String>,
    error: Option<String>,
    recording: Recording,
}

impl Detail {
    fn new(record: Record) -> Self {
        Self {
            record,
            versions: Vec::new(),
            version_loading: false,
            version_error: None,
            comparison: None,
            deletion: DeleteConfirmation::default(),
            correction: None,
            recognition: None,
            busy: None,
            status: None,
            error: None,
            recording: Recording::default(),
        }
    }
}

struct ExportOptions {
    format: &'static str,
    include_audio: bool,
    selected_only: bool,
    selected: BTreeSet<String>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: "txt",
            include_audio: false,
            selected_only: false,
            selected: BTreeSet::new(),
        }
    }
}

struct RetentionForm {
    saved: RetentionSettings,
    inputs: [Entity<TextInput>; 4],
    save_failed_audio: bool,
    preview: Option<RetentionConfirmation>,
}

struct RetentionConfirmation {
    preview: RetentionPreview,
    fields: Vec<(String, Value)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tools {
    Export,
    Retention,
    Recovery,
}

pub struct HistoryPage {
    console: ConsoleClient,
    palette: Palette,
    language: Language,
    query: Entity<TextInput>,
    from: Entity<TextInput>,
    to: Entity<TextInput>,
    filters: Filter,
    filter_menu: Option<FilterField>,
    facets: Facets,
    facet_error: Option<String>,
    search: Search,
    detail: Option<Detail>,
    detail_generation: u64,
    tools: Option<Tools>,
    tool_busy: bool,
    export: ExportOptions,
    retention: Option<RetentionForm>,
    recovery: Option<RecoveryList>,
    reopened: HashMap<String, String>,
    error: Option<String>,
    status: Option<String>,
}

impl HistoryPage {
    pub fn new(console: ConsoleClient, palette: Palette, cx: &mut Context<Self>) -> Self {
        let language = Language::Chinese;
        let mut page = Self {
            console,
            palette,
            language,
            query: cx.new(|cx| {
                TextInput::new(
                    "",
                    language.text("搜索原文和最终文字", "Search original and final text"),
                    palette,
                    cx,
                )
            }),
            from: cx.new(|cx| TextInput::new("", "YYYY-MM-DD", palette, cx)),
            to: cx.new(|cx| TextInput::new("", "YYYY-MM-DD", palette, cx)),
            filters: Filter::default(),
            filter_menu: None,
            facets: Facets::default(),
            facet_error: None,
            search: Search::default(),
            detail: None,
            detail_generation: 0,
            tools: None,
            tool_busy: false,
            export: ExportOptions::default(),
            retention: None,
            recovery: None,
            reopened: HashMap::new(),
            error: None,
            status: None,
        };
        page.load_page(cx);
        page.load_facets(cx);
        page
    }

    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        self.palette = palette;
        for input in [&self.query, &self.from, &self.to]
            .into_iter()
            .chain(self.retention.iter().flat_map(|form| form.inputs.iter()))
            .chain(
                self.detail
                    .iter()
                    .filter_map(|detail| detail.correction.as_ref())
                    .map(|draft| &draft.input),
            )
        {
            input.update(cx, |input, cx| input.set_palette(palette, cx));
        }
        cx.notify();
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        self.query.update(cx, |input, cx| {
            input.set_hint(
                language.text("搜索原文和最终文字", "Search original and final text"),
                cx,
            );
        });
        cx.notify();
    }

    pub fn stop_audio(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = &mut self.detail {
            let audio = &mut detail.recording;
            audio.generation = audio.generation.wrapping_add(1);
            audio.loading = false;
            audio.playback = None;
            audio.status = None;
            cx.notify();
        }
    }

    fn run<T: Send + 'static>(
        cx: &mut Context<Self>,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let task = cx.background_executor().spawn(async move { work() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |page, cx| {
                done(page, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn load_page(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.search.begin() else {
            return;
        };
        let console = self.console.clone();
        Self::run(
            cx,
            move || {
                let result = request.fetch(&console);
                (request, result)
            },
            |page, (request, result), _| page.search.finish(&request, result),
        );
        cx.notify();
    }

    fn load_facets(&mut self, cx: &mut Context<Self>) {
        let console = self.console.clone();
        Self::run(
            cx,
            move || decode(console.get("/api/records/facets")?),
            |page, result, _| match result {
                Ok(facets) => {
                    page.facets = facets;
                    page.facet_error = None;
                }
                Err(error) => page.facet_error = Some(error.to_string()),
            },
        );
    }

    fn reset_results(&mut self, cx: &mut Context<Self>) {
        let filter = std::mem::take(&mut self.search.filter);
        self.search.reset(filter);
        self.load_page(cx);
        self.load_facets(cx);
    }

    fn apply_search(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        match self.read_filter(cx) {
            Ok(filter) => {
                self.error = None;
                self.filter_menu = None;
                self.search.reset(filter);
                self.load_page(cx);
            }
            Err(error) => self.error = Some(error.to_owned()),
        }
        cx.notify();
    }

    fn read_filter(&self, cx: &mut Context<Self>) -> Result<Filter, &'static str> {
        let format = time::format_description::parse_borrowed::<2>("[year]-[month]-[day]")
            .expect("valid date format");
        let invalid = self.language.text(
            "日期必须使用 YYYY-MM-DD",
            "Enter dates in YYYY-MM-DD format",
        );
        let date = |input: &Entity<TextInput>| {
            let text = input.read(cx).text().trim();
            if text.is_empty() {
                Ok(None)
            } else {
                Date::parse(text, &format).map(Some).map_err(|_| invalid)
            }
        };
        let from = date(&self.from)?;
        let to = date(&self.to)?;
        if from.zip(to).is_some_and(|(from, to)| from > to) {
            return Err(self.language.text(
                "结束日期不能早于开始日期",
                "The end date must be on or after the start date",
            ));
        }
        Ok(Filter {
            q: self.query.read(cx).text().trim().to_owned(),
            from: from
                .map(|day| local_day_start(day).ok_or(invalid))
                .transpose()?
                .unwrap_or_default(),
            to: to
                .map(|day| day.next_day().and_then(local_day_start).ok_or(invalid))
                .transpose()?
                .unwrap_or_default(),
            mode: self.filters.mode.clone(),
            app: self.filters.app.clone(),
            model: self.filters.model.clone(),
            audio: self.filters.audio.clone(),
        })
    }

    fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.filters = Filter::default();
        for input in [&self.query, &self.from, &self.to] {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        self.apply_search(cx);
    }

    fn choose_filter(&mut self, field: FilterField, value: String, cx: &mut Context<Self>) {
        *field.value(&mut self.filters) = value;
        self.apply_search(cx);
    }

    fn open_detail(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(record) = self
            .search
            .records
            .iter()
            .find(|record| record.id == id)
            .cloned()
        else {
            return;
        };
        self.detail_generation = self.detail_generation.wrapping_add(1);
        let has_audio = record.audio();
        self.detail = Some(Detail::new(record));
        self.load_versions(cx);
        if has_audio {
            self.load_audio(cx);
        }
        cx.notify();
    }

    fn close_detail(&mut self, cx: &mut Context<Self>) {
        if self
            .detail
            .as_ref()
            .is_none_or(|detail| detail.busy.is_none())
        {
            self.detail_generation = self.detail_generation.wrapping_add(1);
            self.detail = None;
            cx.notify();
        }
    }

    fn load_versions(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self
            .detail
            .as_mut()
            .filter(|detail| !detail.version_loading)
        else {
            return;
        };
        let path = format!("{}/revisions", record_path(&detail.record.id));
        let generation = self.detail_generation;
        let console = self.console.clone();
        detail.version_loading = true;
        detail.version_error = None;
        Self::run(
            cx,
            move || decode::<Versions>(console.get(&path)?),
            move |page, result, _| {
                if page.detail_generation != generation {
                    return;
                }
                let detail = page.detail.as_mut().unwrap();
                detail.version_loading = false;
                match result {
                    Ok(Versions { revisions }) => {
                        if let Some(current) = revisions
                            .iter()
                            .find(|version| version.state == VersionState::Current)
                        {
                            detail.record.final_text.clone_from(&current.final_text);
                            detail.record.raw_text.clone_from(&current.raw_text);
                            detail
                                .record
                                .processed_text
                                .clone_from(&current.processed_text);
                            detail.record.asr_provider.clone_from(&current.asr_provider);
                            detail.record.asr_model.clone_from(&current.asr_model);
                            detail.record.character_count =
                                Some(current.final_text.chars().count() as u64);
                        }
                        detail.versions = revisions;
                    }
                    Err(error) => detail.version_error = Some(error.to_string()),
                }
            },
        );
        cx.notify();
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_mut().filter(|detail| detail.busy.is_none()) else {
            return;
        };
        let Some(deletion) = detail.deletion.confirm(&detail.record.id) else {
            return;
        };
        detail.busy = Some(self.language.text("正在删除…", "Deleting…"));
        detail.error = None;
        self.stop_audio(cx);
        let console = self.console.clone();
        Self::run(
            cx,
            move || deletion.send(&console),
            |page, result, cx| {
                let Some(detail) = &mut page.detail else {
                    return;
                };
                detail.busy = None;
                match result {
                    Ok(()) => {
                        page.close_detail(cx);
                        page.status =
                            Some(page.language.text("已删除记录", "Record deleted").into());
                        page.reset_results(cx);
                    }
                    Err(error) => detail.error = Some(error.to_string()),
                }
            },
        );
    }

    fn begin_correction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_mut().filter(|detail| detail.busy.is_none()) else {
            return;
        };
        detail.recognition = None;
        detail.deletion.cancel();
        detail.error = None;
        let expected = detail.record.final_text.clone();
        let input =
            cx.new(|cx| TextInput::new(expected.clone(), "", self.palette, cx).multiline(true));
        input.read(cx).focus(window);
        detail.correction = Some(CorrectionDraft { input, expected });
        cx.notify();
    }

    fn propose_correction(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let Some(draft) = &detail.correction else {
            return;
        };
        let text = draft.input.read(cx).text();
        if text.trim().is_empty() || text == draft.expected {
            detail.error = Some(
                self.language
                    .text("请输入修改后的文字", "Enter revised text")
                    .into(),
            );
            cx.notify();
            return;
        }
        let path = format!("{}/revisions", record_path(&detail.record.id));
        let body = json!({"text": text, "expected": draft.expected});
        self.write_revision(
            self.language.text("正在保存纠正…", "Saving correction…"),
            move |console| decode(console.post(&path, Some(&body))?),
            cx,
        );
    }

    fn load_recognition_models(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self
            .detail
            .as_mut()
            .filter(|detail| detail.busy.is_none() && detail.record.audio())
        else {
            return;
        };
        detail.correction = None;
        detail.deletion.cancel();
        detail.error = None;
        detail.status = None;
        detail.busy = Some(self.language.text("正在读取模型…", "Loading models…"));
        let console = self.console.clone();
        Self::run(
            cx,
            move || decode::<Vec<Model>>(console.get("/api/models")?),
            |page, result, _| {
                let Some(detail) = &mut page.detail else {
                    return;
                };
                detail.busy = None;
                match result {
                    Ok(models) => {
                        let models: Vec<_> = models
                            .into_iter()
                            .filter(|model| {
                                model.installed && matches!(model.kind.as_str(), "gguf" | "sherpa")
                            })
                            .collect();
                        let selected = models
                            .iter()
                            .find(|model| model.in_use)
                            .or(models.first())
                            .map(|model| model.id.clone());
                        detail.recognition = Some(RecognitionModels { models, selected });
                    }
                    Err(error) => detail.error = Some(error.to_string()),
                }
            },
        );
        cx.notify();
    }

    fn retranscribe(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else { return };
        let Some(model) = detail
            .recognition
            .as_ref()
            .and_then(|models| models.selected.as_ref())
        else {
            return;
        };
        let path = format!("{}/retranscribe", record_path(&detail.record.id));
        let body = json!({"model": model});
        self.write_revision(
            self.language
                .text("正在重新识别…", "Recognizing recording…"),
            move |console| decode(console.post_long(&path, Some(&body))?),
            cx,
        );
    }

    fn adopt(&mut self, id: &str, expected: &str, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.comparison.as_deref() != Some(id) || detail.record.final_text != expected {
            detail.error = Some(
                self.language
                    .text(
                        "请先检查更新后的比较结果",
                        "Review the updated comparison before adopting",
                    )
                    .into(),
            );
            cx.notify();
            return;
        }
        let Some(adoption) = Adoption::prepare(&detail.record, &detail.versions, id) else {
            return;
        };
        self.write_revision(
            self.language.text("正在采用版本…", "Adopting version…"),
            move |console| adoption.send(console),
            cx,
        );
    }

    fn write_revision(
        &mut self,
        label: &'static str,
        write: impl FnOnce(&ConsoleClient) -> Result<VersionWrite, ApiError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = self
            .detail
            .as_mut()
            .filter(|detail| detail.busy.is_none() && !detail.version_loading)
        else {
            return;
        };
        detail.busy = Some(label);
        detail.error = None;
        detail.status = None;
        let console = self.console.clone();
        Self::run(
            cx,
            move || write(&console),
            |page, result, cx| {
                let Some(detail) = &mut page.detail else {
                    return;
                };
                detail.busy = None;
                match result {
                    Ok(change) => {
                        let adopted = change.revision.state == VersionState::Current;
                        detail.comparison = (!adopted).then(|| change.revision.id.clone());
                        change.apply(&mut detail.record, &mut detail.versions);
                        detail.correction = None;
                        detail.recognition = None;
                        detail.status = Some(
                            if adopted {
                                page.language.text("已采用版本", "Version adopted")
                            } else {
                                page.language.text(
                                    "可比较建议版本与当前版本",
                                    "Proposed version ready to compare",
                                )
                            }
                            .into(),
                        );
                        if adopted {
                            page.reset_results(cx);
                        }
                        page.load_versions(cx);
                    }
                    Err(error) => {
                        detail.error = Some(error.to_string());
                        if error.status == Some(409) {
                            page.load_versions(cx);
                        }
                    }
                }
            },
        );
        cx.notify();
    }
}

impl HistoryPage {
    fn recording(
        &mut self,
        detail_generation: u64,
        audio_generation: u64,
    ) -> Option<&mut Recording> {
        if detail_generation != self.detail_generation {
            return None;
        }
        let audio = &mut self.detail.as_mut()?.recording;
        (audio.generation == audio_generation).then_some(audio)
    }

    fn load_audio(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        let audio = &mut detail.recording;
        if audio.loading || audio.file.is_some() {
            return;
        }
        let console = self.console.clone();
        let path = format!("/api/audio/{}.wav", escape(&detail.record.id));
        let detail_generation = self.detail_generation;
        let audio_generation = audio.generation;
        audio.loading = true;
        audio.error = None;
        Self::run(
            cx,
            move || {
                let mut file = console.get_file(&path)?;
                let peaks = waveform(file.as_file_mut()).unwrap_or_default();
                Ok::<_, ApiError>((file, peaks))
            },
            move |page, result, _| {
                let Some(audio) = page.recording(detail_generation, audio_generation) else {
                    return;
                };
                audio.loading = false;
                match result {
                    Ok((file, peaks)) => {
                        audio.file = Some(Arc::new(file));
                        audio.peaks = Some(peaks.into());
                    }
                    Err(error) => audio.error = Some(error.to_string()),
                }
            },
        );
        cx.notify();
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        let Some(audio) = self.detail.as_mut().map(|detail| &mut detail.recording) else {
            return;
        };
        if audio.loading {
            return;
        }
        if let Some(player) = &audio.playback {
            match player.status() {
                Ok(status) if status.finished => self.seek(Duration::ZERO, cx),
                Ok(status) if status.paused => match player.resume() {
                    Ok(()) => {
                        audio.status = Some(PlaybackStatus {
                            paused: false,
                            ..status
                        });
                        audio.generation = audio.generation.wrapping_add(1);
                        self.monitor_audio(cx);
                    }
                    Err(error) => audio.error = Some(error.to_string()),
                },
                Ok(status) => {
                    player.pause();
                    audio.status = Some(PlaybackStatus {
                        paused: true,
                        ..status
                    });
                    audio.generation = audio.generation.wrapping_add(1);
                }
                Err(error) => {
                    audio.playback = None;
                    audio.status = None;
                    audio.error = Some(error.to_string());
                }
            }
        } else if let Some(file) = audio.file.clone() {
            let detail_generation = self.detail_generation;
            let audio_generation = audio.generation;
            audio.loading = true;
            audio.error = None;
            Self::run(
                cx,
                move || AudioPlayback::play_file(file.path()),
                move |page, result, cx| {
                    let Some(audio) = page.recording(detail_generation, audio_generation) else {
                        return;
                    };
                    audio.loading = false;
                    match result {
                        Ok(player) => {
                            audio.playback = Some(player);
                            page.monitor_audio(cx);
                        }
                        Err(error) => audio.error = Some(error.to_string()),
                    }
                },
            );
        } else {
            self.load_audio(cx);
        }
        cx.notify();
    }

    fn seek(&mut self, position: Duration, cx: &mut Context<Self>) {
        let Some(audio) = self.detail.as_mut().map(|detail| &mut detail.recording) else {
            return;
        };
        let Some(file) = audio.file.clone() else {
            return;
        };
        let Some(mut player) = audio.playback.take() else {
            return;
        };
        audio.loading = true;
        audio.error = None;
        audio.generation = audio.generation.wrapping_add(1);
        let detail_generation = self.detail_generation;
        let audio_generation = audio.generation;
        Self::run(
            cx,
            move || {
                let result = player.seek(position);
                drop(file);
                (player, result)
            },
            move |page, (player, result), cx| {
                let Some(audio) = page.recording(detail_generation, audio_generation) else {
                    return;
                };
                audio.loading = false;
                audio.playback = Some(player);
                audio.error = result.err().map(|error| error.to_string());
                page.monitor_audio(cx);
            },
        );
        cx.notify();
    }

    fn sample_audio(&mut self, detail_generation: u64, audio_generation: u64) -> bool {
        let Some(audio) = self.recording(detail_generation, audio_generation) else {
            return false;
        };
        let Some(player) = &audio.playback else {
            return false;
        };
        match player.status() {
            Ok(status) => {
                audio.status = Some(status);
                !status.finished && !status.paused
            }
            Err(error) => {
                audio.error = Some(error.to_string());
                audio.playback = None;
                audio.status = None;
                false
            }
        }
    }

    fn monitor_audio(&mut self, cx: &mut Context<Self>) {
        let detail_generation = self.detail_generation;
        let Some(audio_generation) = self
            .detail
            .as_ref()
            .map(|detail| detail.recording.generation)
        else {
            return;
        };
        if !self.sample_audio(detail_generation, audio_generation) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let active = this.update(cx, |page, cx| {
                    let active = page.sample_audio(detail_generation, audio_generation);
                    cx.notify();
                    active
                });
                if !active.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }
}

impl HistoryPage {
    fn open_tools(&mut self, tools: Tools, cx: &mut Context<Self>) {
        if self.tool_busy {
            return;
        }
        self.tools = Some(tools);
        self.error = None;
        self.status = None;
        match tools {
            Tools::Export => self.export = ExportOptions::default(),
            Tools::Retention => self.load_retention(cx),
            Tools::Recovery => self.load_recovery(cx),
        }
        cx.notify();
    }

    fn close_tools(&mut self, cx: &mut Context<Self>) {
        if !self.tool_busy {
            self.tools = None;
            self.error = None;
            cx.notify();
        }
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        if self.tool_busy || self.export.selected_only && self.export.selected.is_empty() {
            return;
        }
        let format = self.export.format;
        let include_audio = self.export.include_audio;
        let ids = self.export.selected_only.then_some(&self.export.selected);
        let filter = self.search.filter.json();
        let body =
            json!({"format": format, "include_audio": include_audio, "ids": ids, "filter": filter});
        let filename = format!(
            "voiceless-history.{}",
            if include_audio { "zip" } else { format }
        );
        self.tool_busy = true;
        self.error = None;
        let console = self.console.clone();
        let download = cx
            .background_executor()
            .spawn(async move { console.post_download("/api/history/export", &body) });
        cx.spawn(async move |this, cx| {
            let result = match download.await {
                Ok(bytes) => {
                    let Ok(save) = this.update(cx, |_, cx| save_file(cx, &filename, bytes)) else {
                        return;
                    };
                    save.await.map_err(|error| error.to_string())
                }
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update(cx, |page, cx| {
                page.tool_busy = false;
                match result {
                    Ok(Some(path)) => {
                        page.tools = None;
                        page.status = Some(format!(
                            "{} {}",
                            page.language.text("已导出到", "Exported to"),
                            path.display()
                        ));
                    }
                    Ok(None) => {}
                    Err(error) => page.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_retention(&mut self, cx: &mut Context<Self>) {
        self.retention = None;
        self.tool_busy = true;
        self.error = None;
        let console = self.console.clone();
        Self::run(
            cx,
            move || decode::<RetentionSettings>(console.get("/api/config")?),
            |page, result, cx| {
                page.tool_busy = false;
                match result {
                    Ok(saved) => {
                        let inputs = saved.history.policy.values().map(|value| {
                            cx.new(|cx| TextInput::new(value.to_string(), "0", page.palette, cx))
                        });
                        page.retention = Some(RetentionForm {
                            inputs,
                            save_failed_audio: saved.history.save_failed_audio,
                            saved,
                            preview: None,
                        });
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
            },
        );
        cx.notify();
    }

    fn preview_retention(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self
            .retention
            .as_mut()
            .filter(|form| form.preview.is_none() && !self.tool_busy)
        else {
            return;
        };
        let values = form
            .inputs
            .each_ref()
            .map(|input| input.read(cx).text().trim().parse::<u32>());
        let [
            Ok(text_days @ 0..=36500),
            Ok(audio_days @ 0..=36500),
            Ok(failed_audio_days @ 0..=36500),
            Ok(failed_audio_mb @ 0..=1048576),
        ] = values
        else {
            self.error = Some(self.language.text("天数请输入 0 至 36500 的整数，容量请输入 0 至 1048576 的整数", "Enter whole numbers from 0 to 36500 for days and from 0 to 1048576 for capacity").into());
            cx.notify();
            return;
        };
        let policy = RetentionPolicy {
            text_days,
            audio_days,
            failed_audio_days,
            failed_audio_mb,
        };
        let mut fields: Vec<_> = POLICY_FIELDS
            .into_iter()
            .zip(policy.values())
            .zip(form.saved.history.policy.values())
            .filter(|((_, value), old)| value != old)
            .map(|((key, value), _)| (format!("history.{key}"), json!(value)))
            .collect();
        if form.save_failed_audio != form.saved.history.save_failed_audio {
            fields.push((
                "history.save_failed_audio".into(),
                json!(form.save_failed_audio),
            ));
        }
        self.error = None;
        self.tool_busy = true;
        let console = self.console.clone();
        Self::run(
            cx,
            move || {
                let preview =
                    decode(console.post("/api/history/retention/preview", Some(&json!(policy)))?)?;
                Ok::<_, ApiError>(RetentionConfirmation { preview, fields })
            },
            |page, result, _| {
                page.tool_busy = false;
                match result {
                    Ok(preview) => page.retention.as_mut().unwrap().preview = Some(preview),
                    Err(error) => page.error = Some(error.to_string()),
                }
            },
        );
        cx.notify();
    }

    fn confirm_retention(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.retention.as_mut().filter(|_| !self.tool_busy) else {
            return;
        };
        let Some(confirmation) = form.preview.take() else {
            return;
        };
        self.tool_busy = true;
        self.error = None;
        let revision = form.saved.revision.clone();
        let console = self.console.clone();
        let RetentionConfirmation { preview, fields } = confirmation;
        Self::run(
            cx,
            move || {
                let cleanup = console
                    .post(
                        "/api/history/retention/confirm",
                        Some(&json!({"snapshot": preview.snapshot})),
                    )
                    .and_then(decode::<Removal>);
                match cleanup {
                    Ok(Removal { report }) => {
                        let saved = if fields.is_empty() {
                            Ok(())
                        } else {
                            console.put_config_fields(&revision, fields).map(|_| ())
                        };
                        Ok((report, saved))
                    }
                    Err(mut error) => {
                        let renewed = if error.status == Some(409) {
                            decode(error.body["preview"].take())
                                .ok()
                                .map(|preview| RetentionConfirmation { preview, fields })
                        } else {
                            None
                        };
                        Err(Box::new((error, renewed)))
                    }
                }
            },
            |page, result, cx| {
                page.tool_busy = false;
                match result {
                    Ok((report, saved)) => {
                        page.reset_results(cx);
                        let l = page.language;
                        let mut status = format!(
                            "{} {} · {} {} · {} {}",
                            l.text("已清理文本", "Text records removed"),
                            report.records,
                            l.text("录音", "Recordings"),
                            report.recordings,
                            l.text("失败录音", "Failed recordings"),
                            report.failed_recordings
                        );
                        if report.failed != 0 {
                            let _ = write!(
                                status,
                                " · {} {}",
                                l.text("无法删除的文件", "Files that could not be removed"),
                                report.failed
                            );
                        }
                        if let Err(error) = saved {
                            page.error = Some(format!(
                                "{} {error}",
                                l.text("无法保存保留策略", "Could not save retention settings")
                            ));
                        } else {
                            page.tools = None;
                        }
                        page.status = Some(status);
                    }
                    Err(failure) => {
                        let (error, renewed) = *failure;
                        let changed = renewed.is_some();
                        page.retention.as_mut().unwrap().preview = renewed;
                        page.error = Some(if changed {
                            page.language
                                .text(
                                    "待删除的记录已变化，请重新确认",
                                    "The selection changed. Review it and confirm again.",
                                )
                                .into()
                        } else {
                            error.to_string()
                        });
                    }
                }
            },
        );
        cx.notify();
    }

    fn load_recovery(&mut self, cx: &mut Context<Self>) {
        self.tool_busy = true;
        self.error = None;
        let console = self.console.clone();
        Self::run(
            cx,
            move || decode(console.get("/api/history/recovery")?),
            |page, result, _| {
                page.tool_busy = false;
                match result {
                    Ok(recovery) => page.recovery = Some(recovery),
                    Err(error) => page.error = Some(error.to_string()),
                }
            },
        );
        cx.notify();
    }

    fn reopen(&mut self, id: String, cx: &mut Context<Self>) {
        if self.tool_busy
            || self.reopened.contains_key(&id)
            || !self
                .recovery
                .as_ref()
                .is_some_and(|recovery| recovery.can_reopen)
        {
            return;
        }
        self.tool_busy = true;
        self.error = None;
        let console = self.console.clone();
        Self::run(
            cx,
            move || {
                let result = console
                    .post(
                        &format!("/api/history/recovery/{}/reopen", escape(&id)),
                        None,
                    )
                    .and_then(decode::<Reopened>);
                (id, result)
            },
            |page, (id, result), _| {
                page.tool_busy = false;
                match result {
                    Ok(job) => {
                        page.reopened.insert(id, job.id);
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
            },
        );
        cx.notify();
    }
}

fn stack() -> Div {
    div().flex().flex_col().gap(px(10.)).min_w(px(0.))
}

fn controls() -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .min_w(px(0.))
}

impl HistoryPage {
    fn card(&self) -> Div {
        stack()
            .p(px(14.))
            .bg(self.palette.card)
            .border_1()
            .border_color(self.palette.edge)
            .rounded(px(12.))
    }

    fn title(&self, label: &'static str) -> Div {
        div()
            .text_size(px(23.))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(self.palette.text)
            .child(label)
    }

    fn note(&self, message: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(13.))
            .text_color(self.palette.muted)
            .child(message.into())
    }

    fn error_note(&self, message: impl Into<SharedString>) -> Div {
        self.note(message).text_color(self.palette.err)
    }

    fn labeled(&self, name: &'static str, body: impl IntoElement) -> Div {
        stack().gap(px(4.)).child(self.note(name)).child(body)
    }

    fn action(
        &self,
        id: impl Into<ElementId>,
        label: impl IntoElement,
        enabled: bool,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let control = button(id, label, self.palette).max_w(gpui::relative(1.));
        if enabled {
            let p = self.palette;
            control
                .tab_index(0)
                .focus(move |style| style.bg(p.accent_dim))
                .on_click(cx.listener(move |page, _, window, cx| click(page, window, cx)))
        } else {
            control.opacity(0.55).cursor_default()
        }
    }

    fn toggle(label: &str, active: bool) -> String {
        if active {
            format!("✓ {label}")
        } else {
            label.to_owned()
        }
    }

    fn audio_filter_name(&self, value: &str) -> &'static str {
        match value {
            "with" => self.language.text("有录音", "With recording"),
            "without" => self.language.text("无录音", "Without recording"),
            _ => self.language.text("全部", "Any"),
        }
    }

    fn filter_button(&self, field: FilterField, cx: &Context<Self>) -> Stateful<Div> {
        let value = match field {
            FilterField::Mode => &self.filters.mode,
            FilterField::App => &self.filters.app,
            FilterField::Model => &self.filters.model,
            FilterField::Audio => &self.filters.audio,
        };
        let label = field.label(self.language);
        let caption = if value.is_empty() {
            label.to_owned()
        } else {
            let value = if field == FilterField::Audio {
                self.audio_filter_name(value)
            } else {
                value.as_str()
            };
            format!("{label} · {value}")
        };
        self.action(
            field.key(),
            summary(&caption, 55),
            true,
            cx,
            move |page, _, cx| {
                page.filter_menu = if page.filter_menu == Some(field) {
                    None
                } else {
                    Some(field)
                };
                cx.notify();
            },
        )
    }

    fn filter_options(&self, field: FilterField, cx: &Context<Self>) -> Div {
        let l = self.language;
        let facets = match field {
            FilterField::Mode => &self.facets.modes,
            FilterField::App => &self.facets.apps,
            FilterField::Model => &self.facets.models,
            FilterField::Audio => {
                return controls().children(["", "with", "without"].into_iter().map(|value| {
                    self.action(
                        (ElementId::from("audio-filter"), value),
                        self.audio_filter_name(value),
                        true,
                        cx,
                        move |page, _, cx| {
                            page.choose_filter(field, value.to_owned(), cx);
                        },
                    )
                }));
            }
        };
        self.card()
            .child(self.note(field.label(l)))
            .children(
                self.facet_error
                    .as_ref()
                    .map(|error| self.error_note(error.clone())),
            )
            .children(self.facet_error.as_ref().map(|_| {
                self.action(
                    "retry-facets",
                    l.text("重试读取筛选项", "Retry loading filters"),
                    true,
                    cx,
                    |page, _, cx| page.load_facets(cx),
                )
            }))
            .child(
                controls()
                    .child(self.action(
                        "all-facets",
                        l.text("全部", "Any"),
                        true,
                        cx,
                        move |page, _, cx| page.choose_filter(field, String::new(), cx),
                    ))
                    .children(facets.iter().enumerate().map(|(index, facet)| {
                        let value = facet.value.clone();
                        let label = format!("{} · {}", facet.value, facet.records);
                        self.action(
                            ("history-facet", index),
                            summary(&label, 70),
                            true,
                            cx,
                            move |page, _, cx| page.choose_filter(field, value.clone(), cx),
                        )
                    })),
            )
    }

    fn render_browse(&self, cx: &Context<Self>) -> Div {
        let l = self.language;
        let search_field = |label, input: &Entity<TextInput>| {
            self.labeled(label, input.clone()).on_key_down(cx.listener(
                |page, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "enter" {
                        cx.stop_propagation();
                        page.apply_search(cx);
                    }
                },
            ))
        };
        let filters = self
            .card()
            .child(search_field(
                l.text("搜索记录", "Search records"),
                &self.query,
            ))
            .child(
                controls()
                    .child(
                        search_field(l.text("开始日期", "Start date"), &self.from)
                            .flex_1()
                            .min_w(px(130.)),
                    )
                    .child(
                        search_field(l.text("结束日期", "End date"), &self.to)
                            .flex_1()
                            .min_w(px(130.)),
                    ),
            )
            .child(
                controls().children(
                    [
                        FilterField::Mode,
                        FilterField::App,
                        FilterField::Model,
                        FilterField::Audio,
                    ]
                    .into_iter()
                    .map(|field| self.filter_button(field, cx)),
                ),
            )
            .children(self.filter_menu.map(|field| self.filter_options(field, cx)))
            .child(
                controls()
                    .child(
                        self.action(
                            "search",
                            l.text("搜索", "Search"),
                            true,
                            cx,
                            |page, _, cx| page.apply_search(cx),
                        )
                        .bg(self.palette.accent_dim),
                    )
                    .child(self.action(
                        "clear",
                        l.text("清除筛选", "Clear filters"),
                        true,
                        cx,
                        |page, _, cx| page.clear_filters(cx),
                    )),
            );
        let actions = controls()
            .child(self.action(
                "open-export",
                l.text("导出记录", "Export records"),
                !self.search.loading,
                cx,
                |page, _, cx| page.open_tools(Tools::Export, cx),
            ))
            .child(self.action(
                "open-retention",
                l.text("保留策略", "Retention policy"),
                true,
                cx,
                |page, _, cx| page.open_tools(Tools::Retention, cx),
            ))
            .child(self.action(
                "open-recovery",
                l.text("失败录音", "Failed recordings"),
                true,
                cx,
                |page, _, cx| page.open_tools(Tools::Recovery, cx),
            ))
            .child(self.action(
                "refresh-history",
                l.text("刷新", "Refresh"),
                !self.search.loading,
                cx,
                |page, _, cx| page.reset_results(cx),
            ));
        let records = self.search.records.iter().map(|record| {
            let id = record.id.clone();
            let metadata = self.note(format!(
                "{} · {} · {}",
                timestamp(&record.created_at),
                duration_label(
                    Duration::try_from_secs_f64(record.duration_seconds).unwrap_or_default()
                ),
                if record.audio() {
                    l.text("有录音", "Recording")
                } else {
                    l.text("仅文本", "Text only")
                }
            ));
            let label = stack()
                .gap(px(4.))
                .child(div().line_clamp(2).child(summary(&record.final_text, 240)))
                .child(metadata);
            self.action(
                (ElementId::from("history-record"), id.clone()),
                label,
                true,
                cx,
                move |page, _, cx| page.open_detail(&id, cx),
            )
            .w_full()
            .p(px(14.))
            .rounded(px(10.))
            .bg(self.palette.card)
            .border_1()
            .border_color(self.palette.edge)
        });
        let footer = if self.search.loading {
            self.note(l.text("正在读取记录…", "Loading records…"))
        } else if let Some(error) = &self.search.error {
            stack()
                .child(self.error_note(error.to_string()))
                .child(controls().child(self.action(
                    "retry-records",
                    l.text("重试", "Retry"),
                    true,
                    cx,
                    |page, _, cx| page.load_page(cx),
                )))
        } else if self.search.records.is_empty() {
            self.note(l.text("没有符合条件的记录", "No matching records"))
        } else if self.search.exhausted {
            self.note(l.text("已显示全部符合条件的记录", "All matching records shown"))
        } else {
            controls().child(self.action(
                "load-older",
                l.text("更早的记录", "Load older records"),
                true,
                cx,
                |page, _, cx| page.load_page(cx),
            ))
        };
        stack()
            .child(self.title(l.text("历史", "History")))
            .child(filters)
            .child(actions)
            .child(stack().gap(px(8.)).children(records))
            .child(footer)
    }

    fn render_detail(&self, detail: &Detail, cx: &Context<Self>) -> Div {
        let l = self.language;
        let record = &detail.record;
        let ready = detail.busy.is_none();
        let metadata = [
            Some(timestamp(&record.created_at)),
            record.app_id.clone(),
            record.processing_mode.clone(),
            (!record.audio()).then(|| {
                duration_label(
                    Duration::try_from_secs_f64(record.duration_seconds).unwrap_or_default(),
                )
            }),
            record.asr_provider.clone(),
            record.asr_model.clone(),
            record.status.clone(),
            record
                .character_count
                .map(|count| format!("{count} {}", l.text("字", "characters"))),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let copy = |page: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(detail) = &mut page.detail {
                cx.write_to_clipboard(ClipboardItem::new_string(detail.record.final_text.clone()));
                detail.status = Some(
                    page.language
                        .text("已复制最终文字", "Final text copied")
                        .into(),
                );
                cx.notify();
            }
        };
        let actions = controls()
            .child(self.action(
                "copy-history",
                l.text("复制最终文字", "Copy final text"),
                true,
                cx,
                copy,
            ))
            .children(detail.correction.is_none().then(|| {
                self.action(
                    "edit-history",
                    l.text("纠正", "Correct"),
                    ready && !detail.version_loading,
                    cx,
                    Self::begin_correction,
                )
            }))
            .children((record.audio() && detail.recognition.is_none()).then(|| {
                self.action(
                    "recognize-history",
                    l.text("重新识别", "Re-recognize"),
                    ready && !detail.version_loading,
                    cx,
                    |page, _, cx| page.load_recognition_models(cx),
                )
            }))
            .children((!detail.deletion.pending(&record.id)).then(|| {
                self.action(
                    "delete-history",
                    l.text("删除", "Delete"),
                    ready,
                    cx,
                    |page, _, cx| {
                        if let Some(detail) = &mut page.detail {
                            detail.correction = None;
                            detail.recognition = None;
                            detail.deletion.request(&detail.record.id);
                            cx.notify();
                        }
                    },
                )
                .text_color(self.palette.err)
            }));
        let text = self
            .card()
            .child(self.labeled(
                l.text("最终文字", "Final text"),
                div().text_size(px(16.)).child(record.final_text.clone()),
            ))
            .children((record.raw_text != record.final_text).then(|| {
                self.labeled(
                    l.text("识别原文", "Original recognition"),
                    div().child(record.raw_text.clone()),
                )
            }))
            .children(
                record
                    .processed_text
                    .as_ref()
                    .filter(|text| **text != record.final_text && **text != record.raw_text)
                    .map(|text| {
                        self.labeled(
                            l.text("处理后文字", "Processed text"),
                            div().child(text.clone()),
                        )
                    }),
            );
        stack()
            .child(controls().child(self.action(
                "back-history",
                l.text("返回历史", "Back to history"),
                ready,
                cx,
                |page, _, cx| page.close_detail(cx),
            )))
            .child(self.title(l.text("记录详情", "Record details")))
            .child(self.note(metadata))
            .children(record.audio().then(|| self.render_audio(detail, cx)))
            .child(text)
            .child(actions)
            .children(detail.busy.map(|busy| self.note(busy)))
            .children(
                detail
                    .status
                    .as_ref()
                    .map(|status| self.note(status.clone()).text_color(self.palette.accent)),
            )
            .children(
                detail
                    .error
                    .as_ref()
                    .map(|error| self.error_note(error.clone())),
            )
            .children(
                detail
                    .deletion
                    .pending(&record.id)
                    .then(|| self.render_delete(cx)),
            )
            .children(
                detail
                    .correction
                    .as_ref()
                    .map(|draft| self.render_correction(detail, draft, cx)),
            )
            .children(
                detail
                    .recognition
                    .as_ref()
                    .map(|models| self.render_recognition(models, ready, cx)),
            )
            .child(self.render_versions(detail, cx))
    }

    fn render_delete(&self, cx: &Context<Self>) -> Div {
        let l = self.language;
        self.card()
            .border_color(self.palette.err)
            .child(l.text(
                "永久删除这条记录和它的录音？",
                "Permanently delete this record and its recording?",
            ))
            .child(
                controls()
                    .child(self.action(
                        "cancel-delete",
                        l.text("取消", "Cancel"),
                        true,
                        cx,
                        |page, _, cx| {
                            if let Some(detail) = &mut page.detail {
                                detail.deletion.cancel();
                            }
                            cx.notify();
                        },
                    ))
                    .child(
                        self.action(
                            "confirm-delete",
                            l.text("确认删除", "Confirm deletion"),
                            true,
                            cx,
                            |page, _, cx| page.confirm_delete(cx),
                        )
                        .text_color(self.palette.err)
                        .bg(self.palette.rec_dim),
                    ),
            )
    }

    fn render_correction(
        &self,
        detail: &Detail,
        draft: &CorrectionDraft,
        cx: &Context<Self>,
    ) -> Div {
        let l = self.language;
        let ready = detail.busy.is_none() && !detail.version_loading;
        let stale = draft.expected != detail.record.final_text;
        self.card()
            .child(self.labeled(
                l.text("纠正后的文字", "Corrected text"),
                draft.input.clone(),
            ))
            .children(stale.then(|| {
                self.note(l.text(
                    "当前版本已变更，请检查上方的最终文字。",
                    "The current version changed. Review the final text above.",
                ))
            }))
            .child(
                controls()
                    .child(self.action(
                        "cancel-correction",
                        l.text("取消纠正", "Cancel correction"),
                        ready,
                        cx,
                        |page, _, cx| {
                            if let Some(detail) = &mut page.detail {
                                detail.correction = None;
                                detail.error = None;
                            }
                            cx.notify();
                        },
                    ))
                    .children(stale.then(|| {
                        self.action(
                            "rebase-correction",
                            l.text("以当前文字为比较基准", "Compare against current text"),
                            ready,
                            cx,
                            |page, _, cx| {
                                if let Some(detail) = &mut page.detail
                                    && let Some(draft) = &mut detail.correction
                                {
                                    draft.expected.clone_from(&detail.record.final_text);
                                    detail.error = None;
                                }
                                cx.notify();
                            },
                        )
                    }))
                    .child(self.action(
                        "propose-correction",
                        l.text("创建建议版本", "Propose correction"),
                        ready && !stale,
                        cx,
                        |page, _, cx| page.propose_correction(cx),
                    )),
            )
    }

    fn render_recognition(
        &self,
        models: &RecognitionModels,
        ready: bool,
        cx: &Context<Self>,
    ) -> Div {
        let l = self.language;
        let choices =
            controls().children(models.models.iter().enumerate().map(|(index, model)| {
                let id = model.id.clone();
                let name = if model.name.is_empty() {
                    &model.id
                } else {
                    &model.name
                };
                self.action(
                    ("recognition-model", index),
                    Self::toggle(name, models.selected.as_deref() == Some(&model.id)),
                    ready,
                    cx,
                    move |page, _, cx| {
                        if let Some(models) = page
                            .detail
                            .as_mut()
                            .and_then(|detail| detail.recognition.as_mut())
                        {
                            models.selected = Some(id.clone());
                            cx.notify();
                        }
                    },
                )
            }));
        self.card()
            .child(self.note(l.text("本地识别模型", "Local recognition model")))
            .children(models.models.is_empty().then(|| {
                self.note(l.text(
                    "没有已安装的本地识别模型",
                    "No installed local recognition models",
                ))
            }))
            .child(choices)
            .child(
                controls()
                    .child(self.action(
                        "cancel-recognition",
                        l.text("取消", "Cancel"),
                        ready,
                        cx,
                        |page, _, cx| {
                            if let Some(detail) = &mut page.detail {
                                detail.recognition = None;
                                detail.error = None;
                            }
                            cx.notify();
                        },
                    ))
                    .child(self.action(
                        "confirm-recognition",
                        l.text("开始重新识别", "Start re-recognition"),
                        ready && models.selected.is_some(),
                        cx,
                        |page, _, cx| page.retranscribe(cx),
                    )),
            )
    }

    fn render_versions(&self, detail: &Detail, cx: &Context<Self>) -> Div {
        let l = self.language;
        let ready = detail.busy.is_none() && !detail.version_loading;
        let versions = detail.versions.iter().rev().map(|version| {
            let kind = match version.kind {
                VersionKind::Original => l.text("原始版本", "Original"),
                VersionKind::Correction => l.text("纠正", "Correction"),
                VersionKind::Retranscription => l.text("重新识别", "Re-recognition"),
            };
            let state = match version.state {
                VersionState::Current => l.text("当前版本", "Current version"),
                VersionState::Pending => l.text("建议版本", "Proposed version"),
                VersionState::Superseded => l.text("旧版本", "Previous version"),
            };
            let source = [
                Some(kind),
                Some(state),
                version.asr_provider.as_deref(),
                version.asr_model.as_deref(),
                version.device.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
            let compared = detail.comparison.as_deref() == Some(version.id.as_str())
                && version.state != VersionState::Current;
            let compare_id = version.id.clone();
            stack()
                .border_t_1()
                .border_color(self.palette.edge)
                .pt(px(10.))
                .child(self.note(source))
                .children(
                    (!compared && version.state != VersionState::Current)
                        .then(|| div().line_clamp(2).child(summary(&version.final_text, 240))),
                )
                .children((version.state != VersionState::Current).then(|| {
                    controls().child(self.action(
                        (ElementId::from("compare-version"), version.id.clone()),
                        if compared {
                            l.text("收起比较", "Close comparison")
                        } else {
                            l.text("比较版本", "Compare version")
                        },
                        true,
                        cx,
                        move |page, _, cx| {
                            if let Some(detail) = &mut page.detail {
                                detail.comparison = (!compared).then(|| compare_id.clone());
                            }
                            cx.notify();
                        },
                    ))
                }))
                .children(compared.then(|| {
                    let expected = detail.record.final_text.clone();
                    let adopt_id = version.id.clone();
                    self.card()
                        .bg(self.palette.bg)
                        .child(
                            controls()
                                .child(
                                    self.labeled(
                                        l.text("当前文字", "Current text"),
                                        div().child(expected.clone()),
                                    )
                                    .flex_1()
                                    .min_w(px(195.)),
                                )
                                .child(
                                    self.labeled(
                                        l.text("所选版本", "Selected version"),
                                        div().child(version.final_text.clone()),
                                    )
                                    .flex_1()
                                    .min_w(px(195.)),
                                ),
                        )
                        .child(
                            controls().child(
                                self.action(
                                    (ElementId::from("adopt-version"), version.id.clone()),
                                    if version.state == VersionState::Pending {
                                        l.text("采用此版本", "Adopt version")
                                    } else {
                                        l.text("恢复此版本", "Restore version")
                                    },
                                    ready,
                                    cx,
                                    move |page, _, cx| page.adopt(&adopt_id, &expected, cx),
                                )
                                .bg(self.palette.accent_dim),
                            ),
                        )
                }))
        });
        self.card()
            .child(l.text("版本历史", "Version history"))
            .children(
                detail
                    .version_loading
                    .then(|| self.note(l.text("正在读取版本…", "Loading versions…"))),
            )
            .children(detail.version_error.as_ref().map(|error| {
                stack()
                    .child(self.error_note(error.clone()))
                    .child(controls().child(self.action(
                        "retry-versions",
                        l.text("重试", "Retry"),
                        ready,
                        cx,
                        |page, _, cx| page.load_versions(cx),
                    )))
            }))
            .children(
                (!detail.version_loading
                    && detail.version_error.is_none()
                    && detail.versions.is_empty())
                .then(|| self.note(l.text("尚无其他版本", "No other versions yet"))),
            )
            .children(versions)
    }
}

impl HistoryPage {
    fn render_audio(&self, detail: &Detail, cx: &Context<Self>) -> Div {
        let l = self.language;
        let audio = &detail.recording;
        let playback = audio.status;
        let position = playback.map_or(Duration::ZERO, |status| status.position);
        let duration = playback
            .and_then(|status| status.duration)
            .unwrap_or_else(|| {
                Duration::try_from_secs_f64(detail.record.duration_seconds).unwrap_or_default()
            });
        let progress = if duration.is_zero() {
            0.
        } else {
            (position.as_secs_f32() / duration.as_secs_f32()).clamp(0., 1.)
        };
        let play = if audio.loading {
            l.text("正在读取录音…", "Loading recording…")
        } else if audio.file.is_none() {
            l.text("加载录音", "Load recording")
        } else {
            match playback {
                Some(status) if status.finished => l.text("重新播放", "Replay"),
                Some(status) if status.paused => l.text("继续播放", "Resume playback"),
                Some(_) => l.text("暂停播放", "Pause playback"),
                None => l.text("播放录音", "Play recording"),
            }
        };
        let can_seek = !audio.loading && playback.is_some();
        self.card()
            .children(
                audio
                    .peaks
                    .as_ref()
                    .filter(|peaks| !peaks.is_empty())
                    .map(|peaks| {
                        let peaks = peaks.clone();
                        let p = self.palette;
                        canvas(
                            |_, _, _| (),
                            move |bounds: Bounds<Pixels>, (), window, _| {
                                let height = f32::from(bounds.size.height) * 0.5;
                                let pitch = f32::from(bounds.size.width) / peaks.len() as f32;
                                let mut played = PathBuilder::fill();
                                let mut rest = PathBuilder::fill();
                                for (index, (min, max)) in peaks.iter().enumerate() {
                                    let x = bounds.origin.x + px(index as f32 * pitch);
                                    let y = bounds.origin.y + px(height);
                                    let top = y - px((max * height).max(0.75));
                                    let bottom = y + px((-min * height).max(0.75));
                                    let right = x + px((pitch * 0.57).max(0.5));
                                    let bars =
                                        if (index + 1) as f32 / peaks.len() as f32 <= progress {
                                            &mut played
                                        } else {
                                            &mut rest
                                        };
                                    bars.move_to(point(x, top));
                                    bars.line_to(point(right, top));
                                    bars.line_to(point(right, bottom));
                                    bars.line_to(point(x, bottom));
                                    bars.close();
                                }
                                if let Ok(path) = rest.build() {
                                    window.paint_path(path, p.muted);
                                }
                                if let Ok(path) = played.build() {
                                    window.paint_path(path, p.accent);
                                }
                            },
                        )
                        .w_full()
                        .h(px(40.))
                    }),
            )
            .child(
                controls()
                    .child(self.action(
                        "play-recording",
                        play,
                        !audio.loading
                            && !detail.deletion.pending(&detail.record.id)
                            && detail.busy.is_none(),
                        cx,
                        |page, _, cx| page.play(cx),
                    ))
                    .child(self.action(
                        "back-five",
                        l.text("后退 5 秒", "Back 5 seconds"),
                        can_seek,
                        cx,
                        move |page, _, cx| {
                            page.seek(position.saturating_sub(Duration::from_secs(5)), cx);
                        },
                    ))
                    .child(self.action(
                        "forward-five",
                        l.text("前进 5 秒", "Forward 5 seconds"),
                        can_seek,
                        cx,
                        move |page, _, cx| {
                            page.seek(
                                position
                                    .saturating_add(Duration::from_secs(5))
                                    .min(duration),
                                cx,
                            );
                        },
                    ))
                    .child(self.note(format!(
                        "{} / {}",
                        duration_label(position),
                        duration_label(duration)
                    ))),
            )
            .children(
                audio
                    .error
                    .as_ref()
                    .map(|error| self.error_note(error.clone())),
            )
    }

    fn render_tools(&self, tools: Tools, cx: &Context<Self>) -> Div {
        let l = self.language;
        let (title, content) = match tools {
            Tools::Export => (l.text("导出记录", "Export records"), self.render_export(cx)),
            Tools::Retention => (
                l.text("保留策略", "Retention policy"),
                self.render_retention(cx),
            ),
            Tools::Recovery => (
                l.text("失败录音", "Failed recordings"),
                self.render_recovery(cx),
            ),
        };
        stack()
            .child(controls().child(self.action(
                "close-history-tool",
                l.text("返回历史", "Back to history"),
                !self.tool_busy,
                cx,
                |page, _, cx| page.close_tools(cx),
            )))
            .child(self.title(title))
            .children(
                self.tool_busy
                    .then(|| self.note(l.text("正在处理…", "Working…"))),
            )
            .child(content)
    }

    fn render_export(&self, cx: &Context<Self>) -> Div {
        let l = self.language;
        let ready = !self.tool_busy;
        let scopes = [
            (false, l.text("全部筛选结果", "All matching records")),
            (true, l.text("选中的记录", "Selected records")),
        ];
        let choices = controls().children(scopes.into_iter().map(|(selected_only, label)| {
            self.action(
                ("export-scope", usize::from(selected_only)),
                Self::toggle(label, self.export.selected_only == selected_only),
                ready,
                cx,
                move |page, _, cx| {
                    page.export.selected_only = selected_only;
                    cx.notify();
                },
            )
        }));
        let formats = controls().children(EXPORT_FORMATS.into_iter().enumerate().map(
            |(index, format)| {
                self.action(
                    ("export-format", index),
                    Self::toggle(&format.to_ascii_uppercase(), self.export.format == format),
                    ready,
                    cx,
                    move |page, _, cx| {
                        page.export.format = format;
                        cx.notify();
                    },
                )
            },
        ));
        self.card()
            .child(self.labeled(l.text("导出范围", "Export scope"), choices))
            .child(self.labeled(l.text("导出格式", "Export format"), formats))
            .child(controls().child(self.action(
                "export-with-audio",
                Self::toggle(
                    l.text("包含录音文件（ZIP）", "Include recordings (ZIP)"),
                    self.export.include_audio,
                ),
                ready,
                cx,
                |page, _, cx| {
                    page.export.include_audio = !page.export.include_audio;
                    cx.notify();
                },
            )))
            .children(self.export.selected_only.then(|| {
                stack()
                    .children(
                        self.search
                            .records
                            .is_empty()
                            .then(|| self.note(l.text("没有可选的记录", "No records to select"))),
                    )
                    .children(self.search.records.iter().map(|record| {
                        let id = record.id.clone();
                        let label = stack()
                            .gap(px(4.))
                            .child(Self::toggle(
                                &summary(&record.final_text, 110),
                                self.export.selected.contains(&record.id),
                            ))
                            .child(self.note(timestamp(&record.created_at)));
                        self.action(
                            (ElementId::from("export-record"), id.clone()),
                            label,
                            ready,
                            cx,
                            move |page, _, cx| {
                                if !page.export.selected.remove(&id) {
                                    page.export.selected.insert(id.clone());
                                }
                                cx.notify();
                            },
                        )
                        .rounded(px(8.))
                    }))
            }))
            .child(
                controls().child(
                    self.action(
                        "save-history-export",
                        l.text("导出到文件", "Export to file"),
                        ready && (!self.export.selected_only || !self.export.selected.is_empty()),
                        cx,
                        |page, _, cx| page.export(cx),
                    )
                    .bg(self.palette.accent_dim),
                ),
            )
    }

    fn render_retention(&self, cx: &Context<Self>) -> Div {
        let l = self.language;
        if self.tool_busy {
            return div();
        }
        let Some(form) = &self.retention else {
            return controls().child(self.action(
                "retry-retention",
                l.text("重新读取保留策略", "Reload retention policy"),
                true,
                cx,
                |page, _, cx| page.load_retention(cx),
            ));
        };
        if let Some(confirmation) = &form.preview {
            let preview = &confirmation.preview;
            let rows = preview.text.records;
            let recordings = preview.text.recordings + preview.audio.recordings;
            let failures = preview.recovery.recordings;
            let bytes = preview.text.bytes + preview.audio.bytes + preview.recovery.bytes;
            return self
                .card()
                .border_color(self.palette.amber)
                .child(l.text("确认永久清理以下内容", "Confirm permanent removal"))
                .child(
                    controls()
                        .child(self.note(format!("{} {rows}", l.text("文本记录", "Text records"))))
                        .child(self.note(format!("{} {recordings}", l.text("录音", "Recordings"))))
                        .child(self.note(format!(
                            "{} {failures}",
                            l.text("失败录音", "Failed recordings")
                        )))
                        .child(self.note(size_label(bytes))),
                )
                .children(
                    preview
                        .text
                        .samples
                        .iter()
                        .map(|sample| self.note(summary(&sample.text, 180))),
                )
                .child(
                    controls()
                        .child(self.action(
                            "cancel-cleanup",
                            l.text("返回编辑", "Back to policy"),
                            true,
                            cx,
                            |page, _, cx| {
                                if let Some(form) = &mut page.retention {
                                    form.preview = None;
                                }
                                page.error = None;
                                cx.notify();
                            },
                        ))
                        .child(
                            self.action(
                                "confirm-cleanup",
                                l.text("确认清理并保存策略", "Confirm cleanup and save policy"),
                                true,
                                cx,
                                |page, _, cx| page.confirm_retention(cx),
                            )
                            .text_color(self.palette.err)
                            .bg(self.palette.rec_dim),
                        ),
                );
        }
        let names = [
            l.text("文本保留天数", "Text retention (days)"),
            l.text("录音保留天数", "Recording retention (days)"),
            l.text("失败录音保留天数", "Failed recording retention (days)"),
            l.text("失败录音容量上限（MiB）", "Failed recording limit (MiB)"),
        ];
        self.card()
            .child(self.note(l.text(
                "0 表示不限期限或容量。",
                "0 keeps the category without a time or size limit.",
            )))
            .child(controls().children(
                names.into_iter().zip(&form.inputs).map(|(name, input)| {
                    self.labeled(name, input.clone()).flex_1().min_w(px(180.))
                }),
            ))
            .child(
                controls()
                    .child(self.action(
                        "keep-failed-recordings",
                        Self::toggle(
                            l.text("保留失败录音", "Keep failed recordings"),
                            form.save_failed_audio,
                        ),
                        true,
                        cx,
                        |page, _, cx| {
                            if let Some(form) = &mut page.retention {
                                form.save_failed_audio = !form.save_failed_audio;
                            }
                            cx.notify();
                        },
                    ))
                    .child(
                        self.action(
                            "preview-cleanup",
                            l.text("预览清理", "Preview cleanup"),
                            true,
                            cx,
                            |page, _, cx| page.preview_retention(cx),
                        )
                        .bg(self.palette.accent_dim),
                    ),
            )
    }

    fn render_recovery(&self, cx: &Context<Self>) -> Div {
        let l = self.language;
        let mut view = stack().child(controls().child(self.action(
            "refresh-recovery",
            l.text("刷新", "Refresh"),
            !self.tool_busy,
            cx,
            |page, _, cx| page.load_recovery(cx),
        )));
        if let Some(recovery) = &self.recovery {
            view = view
                .children(
                    recovery
                        .recordings
                        .is_empty()
                        .then(|| self.note(l.text("没有失败录音", "No failed recordings"))),
                )
                .children(
                    (!recovery.can_reopen && !recovery.recordings.is_empty()).then(|| {
                        self.note(l.text(
                            "启动守护进程后可重新转写",
                            "Start the daemon to reopen recordings",
                        ))
                    }),
                )
                .children(recovery.recordings.iter().map(|record| {
                    let id = record.id.clone();
                    let queued = self.reopened.get(&id);
                    self.card()
                        .child(record.reason.clone())
                        .child(self.note(format!(
                            "{} · {}",
                            timestamp(&record.saved_at),
                            size_label(record.bytes)
                        )))
                        .children(queued.map(|job| {
                            self.note(format!(
                                "{} {job}",
                                l.text("已加入转写队列", "Queued transcription job")
                            ))
                            .text_color(self.palette.accent)
                        }))
                        .children(queued.is_none().then(|| {
                            controls().child(self.action(
                                (ElementId::from("reopen-recording"), id.clone()),
                                l.text("加入本地转写队列", "Queue local transcription"),
                                recovery.can_reopen && !self.tool_busy,
                                cx,
                                move |page, _, cx| page.reopen(id.clone(), cx),
                            ))
                        }))
                }));
        }
        view
    }
}

impl Render for HistoryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if let Some(detail) = &self.detail {
            self.render_detail(detail, cx)
        } else if let Some(tools) = self.tools {
            self.render_tools(tools, cx)
        } else {
            self.render_browse(cx)
        };
        stack()
            .w_full()
            .text_color(self.palette.text)
            .children(
                self.status
                    .as_ref()
                    .filter(|_| self.detail.is_none())
                    .map(|status| self.note(status.clone()).text_color(self.palette.accent)),
            )
            .children(
                self.error
                    .as_ref()
                    .filter(|_| self.detail.is_none())
                    .map(|error| self.error_note(error.clone())),
            )
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::api::client::Endpoint;
    use crate::api::fake::{Answer, FakeConsole};

    use super::*;

    fn console(
        answers: impl IntoIterator<Item = (&'static str, Answer)>,
    ) -> (ConsoleClient, Arc<FakeConsole>) {
        let fake = Arc::new(FakeConsole::new(answers, []));
        let client = ConsoleClient::new(
            Endpoint {
                base: "http://127.0.0.1:8790".into(),
                token: "test-token".into(),
            },
            fake.clone(),
        );
        (client, fake)
    }

    fn record(id: &str, text: &str) -> Value {
        json!({ "id": id, "created_at": "2026-12-01T10:05:00Z", "duration_seconds": 4.2,
                "raw_text": "raw words", "final_text": text, "has_audio": true })
    }

    #[test]
    fn waveform_reads_pcm_after_an_odd_sized_metadata_chunk() {
        let mut wav = b"RIFF\0\0\0\0WAVEJUNK\x01\0\0\0x\0".to_vec();
        wav.extend_from_slice(b"fmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\x00\x7d\0\0\x02\0\x10\0");
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&400_u32.to_le_bytes());
        for _ in 0..100 {
            wav.extend_from_slice(&i16::MIN.to_le_bytes());
            wav.extend_from_slice(&16384_i16.to_le_bytes());
        }
        let riff_size = (wav.len() as u32 - 8).to_le_bytes();
        wav[4..8].copy_from_slice(&riff_size);
        let mut recording = io::Cursor::new(wav);
        recording.seek(SeekFrom::End(0)).unwrap();
        assert_eq!(waveform(&mut recording).unwrap(), vec![(-1.0, 0.5); 100]);
    }

    #[test]
    fn search_sends_escaped_query_filters_and_cursor_then_resets_for_a_new_query() {
        let (client, fake) = console([
            (
                "GET http://127.0.0.1:8790/api/records?limit=50&q=cat%20%26%20%E7%8B%97&app=so.stencil%2Ftern&audio=with",
                Answer::Json(
                    200,
                    json!({ "records": [record("newest", "cat & 狗")], "next_cursor": "10:05|newest" }),
                ),
            ),
            (
                "GET http://127.0.0.1:8790/api/records?limit=50&q=cat%20%26%20%E7%8B%97&app=so.stencil%2Ftern&audio=with&cursor=10%3A05%7Cnewest",
                Answer::Json(
                    200,
                    json!({ "records": [record("oldest", "older match")], "next_cursor": null }),
                ),
            ),
            (
                "GET http://127.0.0.1:8790/api/records?limit=50&q=bird",
                Answer::Json(200, json!({ "records": [], "next_cursor": null })),
            ),
        ]);
        let mut search = Search::default();
        search.reset(Filter {
            q: "cat & 狗".into(),
            app: "so.stencil/tern".into(),
            audio: "with".into(),
            ..Filter::default()
        });
        let first = search.begin().unwrap();
        search.finish(&first, first.fetch(&client));
        assert_eq!(search.records[0].final_text, "cat & 狗");
        let second = search.begin().unwrap();
        let old_reply = second.fetch(&client);
        search.reset(Filter {
            q: "bird".into(),
            ..Filter::default()
        });
        let third = search.begin().unwrap();
        search.finish(&second, old_reply);
        assert!(search.records.is_empty());
        assert!(search.loading);
        search.finish(&third, third.fetch(&client));
        assert!(search.records.is_empty());
        assert!(search.begin().is_none());
        let sent = fake.seen();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0].header("x-voiceless-token"), Some("test-token"));
    }

    #[test]
    fn deletion_requires_confirmation_for_the_same_record_and_consumes_it_once() {
        let (client, fake) = console([(
            "DELETE http://127.0.0.1:8790/api/records/record-1",
            Answer::Json(200, json!({"ok": true})),
        )]);
        let mut deletion = DeleteConfirmation::default();
        assert!(deletion.confirm("record-1").is_none());
        deletion.request("record-1");
        assert!(fake.seen().is_empty());
        deletion.cancel();
        assert!(deletion.confirm("record-1").is_none());
        deletion.request("record-1");
        assert!(deletion.confirm("record-2").is_none());
        assert!(fake.seen().is_empty());
        deletion.confirm("record-1").unwrap().send(&client).unwrap();
        assert!(deletion.confirm("record-1").is_none());
        assert_eq!(fake.seen().len(), 1);
    }

    #[test]
    fn adoption_sends_displayed_text_and_uses_the_returned_record() {
        let (client, fake) = console([(
            "POST http://127.0.0.1:8790/api/records/record-1/revisions/version%2F2/adopt",
            Answer::Json(
                200,
                json!({ "record": record("record-1", "Edited text"), "revision": {
                    "id": "version/2", "kind": "correction", "state": "current", "final_text": "Edited text"
                }}),
            ),
        )]);
        let mut displayed: Record =
            serde_json::from_value(record("record-1", "Displayed\ntext")).unwrap();
        let mut versions: Vec<Version> = serde_json::from_value(json!([
            {"id":"original", "kind":"original", "state":"current", "final_text":"Displayed\ntext"},
            {"id":"version/2", "kind":"correction", "state":"pending", "final_text":"Edited text"}
        ]))
        .unwrap();
        assert!(Adoption::prepare(&displayed, &versions, "original").is_none());
        assert!(Adoption::prepare(&displayed, &versions, "unknown").is_none());
        let adopted = Adoption::prepare(&displayed, &versions, "version/2")
            .unwrap()
            .send(&client)
            .unwrap();
        adopted.apply(&mut displayed, &mut versions);
        assert_eq!(displayed.final_text, "Edited text");
        assert_eq!(versions[0].state, VersionState::Superseded);
        assert_eq!(versions[1].state, VersionState::Current);
        assert!(Adoption::prepare(&displayed, &versions, "version/2").is_none());
        let seen = fake.seen();
        assert_eq!(seen.len(), 1);
        let body: Value = serde_json::from_str(seen[0].body.as_deref().unwrap()).unwrap();
        assert_eq!(body, json!({ "expected": "Displayed\ntext" }));
    }
}
