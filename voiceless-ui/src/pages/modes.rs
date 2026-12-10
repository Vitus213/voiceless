use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use crate::api::client::{ApiError, ConsoleClient, encode_component};
use crate::app::config::{ConfigDraft, ConflictResolution, SaveOutcome};
use crate::platform::pick_files;
use crate::theme::Palette;
use crate::ui::input::{TextChanged, TextInput};
use crate::ui::{Language, actions, column, field, page_action, section};

pub(super) fn decode<T: DeserializeOwned>(body: Value) -> Result<T, ApiError> {
    serde_json::from_value(body).map_err(|error| ApiError {
        status: Some(200),
        message: error.to_string(),
        body: Value::Null,
    })
}

pub(super) fn compare_setting(config: &ConfigDraft, path: &str, l: Language, p: Palette) -> Div {
    let Some(conflict) = config.conflict() else {
        return div();
    };
    let unset = l.text("未设置", "Not set");
    let format_value = |value: Option<&Value>, secret: Option<bool>| match (value, secret) {
        (_, Some(true)) => l.text("已设置", "Configured").to_owned(),
        (_, Some(false)) | (None, None) => unset.to_owned(),
        (Some(Value::String(text)), None) => text.clone(),
        (Some(value), None) => {
            serde_json::to_string_pretty(value).expect("settings are JSON serializable")
        }
    };
    let current = format_value(conflict.value(path), conflict.secret_is_set(path));
    let edited = format_value(config.value(path), config.secret_is_set(path));
    column()
        .child(path.to_owned())
        .child(field(
            l.text("当前值", "Current value"),
            div().child(current),
            p,
        ))
        .child(field(l.text("修改值", "Your edit"), div().child(edited), p))
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct ModeFields {
    name: String,
    prompt: String,
    processing_label: String,
}

#[derive(Clone, Deserialize)]
pub(super) struct Mode {
    pub(super) id: String,
    #[serde(flatten)]
    fields: ModeFields,
    builtin: bool,
    sort_order: i64,
}

impl Mode {
    pub(super) fn name(&self, language: Language) -> &str {
        if self.builtin && matches!(language, Language::English) {
            match self.id.as_str() {
                "quick" => return "Quick input",
                "voice-polish" => return "Voice polish",
                "prompt-optimize" => return "Prompt optimization",
                "translate-en" => return "Translate to English",
                _ => {}
            }
        }
        if self.fields.name.is_empty() {
            &self.id
        } else {
            &self.fields.name
        }
    }
}

pub(super) fn load_modes(console: &ConsoleClient) -> Result<Vec<Mode>, ApiError> {
    let mut modes = decode::<Vec<Mode>>(console.get("/api/modes")?)?;
    modes.sort_by_key(|mode| mode.sort_order);
    Ok(modes)
}

#[derive(Default)]
struct ModeCatalog {
    modes: Vec<Mode>,
    pending_delete: Option<String>,
}

impl ModeCatalog {
    fn get(&self, id: &str) -> Option<&Mode> {
        self.modes.iter().find(|mode| mode.id == id)
    }

    fn request_delete(&mut self, id: &str) -> bool {
        if self.get(id).is_none_or(|mode| mode.builtin) {
            return false;
        }
        self.pending_delete = Some(id.to_owned());
        true
    }

    fn confirm_delete(&mut self) -> Option<ModeRequest> {
        let id = self.pending_delete.take()?;
        self.get(&id).filter(|mode| !mode.builtin)?;
        Some(ModeRequest::Delete(id))
    }

    fn apply(&mut self, change: ModeChange) {
        match change {
            ModeChange::Upsert(mode) => {
                if let Some(existing) = self.modes.iter_mut().find(|item| item.id == mode.id) {
                    *existing = mode;
                } else {
                    self.modes.push(mode);
                }
                self.modes.sort_by_key(|mode| mode.sort_order);
            }
            ModeChange::Remove(id) => self.modes.retain(|mode| mode.id != id),
        }
    }
}

enum ModeRequest {
    Create(ModeFields),
    Update(String, ModeFields),
    Delete(String),
}

enum ModeChange {
    Upsert(Mode),
    Remove(String),
}

impl ModeRequest {
    fn send(self, console: &ConsoleClient) -> Result<ModeChange, ApiError> {
        match self {
            Self::Create(fields) => {
                decode(console.post("/api/modes", Some(&json!(fields)))?).map(ModeChange::Upsert)
            }
            Self::Update(id, fields) => {
                decode(console.put(&mode_path(&id), &json!(fields))?).map(ModeChange::Upsert)
            }
            Self::Delete(id) => {
                let response = console.delete(&mode_path(&id))?;
                if response["ok"].as_bool() != Some(true) {
                    return Err(ApiError {
                        status: Some(200),
                        message: "Invalid mode deletion response".into(),
                        body: response,
                    });
                }
                Ok(ModeChange::Remove(id))
            }
        }
    }
}

fn mode_path(id: &str) -> String {
    format!("/api/modes/{}", encode_component(id))
}

#[derive(Clone, Serialize, Deserialize)]
struct Rule {
    #[serde(default)]
    app_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    mode: String,
    enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Step {
    Fillers,
    Hotwords,
    Replace,
    Regex,
    Ending,
    Trim,
    Model,
    Script,
}

impl Step {
    const CLEANUP: [Self; 6] = [
        Self::Fillers,
        Self::Hotwords,
        Self::Replace,
        Self::Regex,
        Self::Ending,
        Self::Trim,
    ];
    const ALL: [Self; 8] = [
        Self::Fillers,
        Self::Hotwords,
        Self::Replace,
        Self::Regex,
        Self::Ending,
        Self::Trim,
        Self::Model,
        Self::Script,
    ];

    fn label(self, l: Language) -> &'static str {
        match self {
            Self::Fillers => l.text("清理语气词", "Remove filler words"),
            Self::Hotwords => l.text("纠正热词", "Correct hotwords"),
            Self::Replace => l.text("替换词语", "Replace words"),
            Self::Regex => l.text("应用正则", "Apply regular expressions"),
            Self::Ending => l.text("清理句末标点", "Clean up trailing punctuation"),
            Self::Trim => l.text("去掉首尾空白", "Trim whitespace"),
            Self::Model => l.text("模型处理", "Process with model"),
            Self::Script => l.text("本地脚本", "Run local script"),
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Script {
    source: String,
    timeout_ms: u64,
    allowed: bool,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            source: String::new(),
            timeout_ms: 500,
            allowed: false,
        }
    }
}

impl Script {
    fn set_source(&mut self, source: String) {
        if self.source != source {
            self.source = source;
            self.allowed = false;
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Pipeline {
    mode: String,
    steps: Vec<Step>,
    allow_model: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    script: Option<Script>,
}

impl Pipeline {
    fn default_for(mode: &str) -> Self {
        let mut steps = Step::CLEANUP.to_vec();
        if mode != "quick" {
            steps.push(Step::Model);
        }
        Self {
            mode: mode.to_owned(),
            steps,
            allow_model: false,
            script: None,
        }
    }

    fn toggle(&mut self, step: Step) {
        if let Some(index) = self.steps.iter().position(|&existing| existing == step) {
            self.steps.remove(index);
        } else {
            self.steps.push(step);
        }
    }

    fn move_step(&mut self, step: Step, delta: isize) {
        if let Some(index) = self.steps.iter().position(|&existing| existing == step)
            && let Some(next) = index.checked_add_signed(delta)
            && next < self.steps.len()
        {
            self.steps.swap(index, next);
        }
    }
}

#[derive(Clone, Copy)]
enum RuleField {
    App,
    Site,
    Project,
}

impl RuleField {
    fn set(self, rule: &mut Rule, text: String) {
        match self {
            Self::App => rule.app_id = text,
            Self::Site => rule.site = nonempty(text.trim()),
            Self::Project => rule.project = nonempty(text.trim()),
        }
    }
}

fn nonempty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModeTarget {
    Rule(usize),
    Pipeline,
    Preview,
}

#[derive(Deserialize)]
struct OutputPreview {
    text: String,
    error: Option<String>,
    trace: OutputTrace,
}

#[derive(Deserialize)]
struct OutputTrace {
    selection: Selection,
    steps: Vec<StepReceipt>,
}

#[derive(Deserialize)]
struct Selection {
    mode: String,
    source: String,
    app_id: Option<String>,
    site: Option<String>,
    project: Option<String>,
}

#[derive(Deserialize)]
struct StepReceipt {
    step: Step,
    elapsed_ms: u64,
    before: Option<String>,
    after: Option<String>,
    error: Option<String>,
}

const OUTPUT_PATHS: [&str; 4] = ["rules", "pipelines", "allow_opencode", "allow_site_context"];

#[derive(Clone, Copy)]
enum ProcessingField {
    Prompt,
    Model,
    Endpoint,
    Key,
    KeyEnv,
    Timeout,
}

impl ProcessingField {
    const ALL: [Self; 6] = [
        Self::Prompt,
        Self::Model,
        Self::Endpoint,
        Self::Key,
        Self::KeyEnv,
        Self::Timeout,
    ];

    fn path(self) -> &'static str {
        match self {
            Self::Prompt => "processing.prompt",
            Self::Model => "processing.model",
            Self::Endpoint => "processing.base_url",
            Self::Key => "processing.api_key",
            Self::KeyEnv => "processing.api_key_env",
            Self::Timeout => "processing.timeout_seconds",
        }
    }
}

struct ProcessingInputs {
    prompt: Entity<TextInput>,
    model: Entity<TextInput>,
    endpoint: Entity<TextInput>,
    key: Entity<TextInput>,
    key_env: Entity<TextInput>,
    timeout: Entity<TextInput>,
}

impl ProcessingInputs {
    fn get(&self, field: ProcessingField) -> &Entity<TextInput> {
        match field {
            ProcessingField::Prompt => &self.prompt,
            ProcessingField::Model => &self.model,
            ProcessingField::Endpoint => &self.endpoint,
            ProcessingField::Key => &self.key,
            ProcessingField::KeyEnv => &self.key_env,
            ProcessingField::Timeout => &self.timeout,
        }
    }
}

struct ModeEditor {
    id: Option<String>,
    name: Entity<TextInput>,
    prompt: Entity<TextInput>,
    processing_label: Entity<TextInput>,
}

pub struct ModesChanged;

pub struct ModesPage {
    console: ConsoleClient,
    palette: Palette,
    language: Language,
    catalog: ModeCatalog,
    editor: Option<ModeEditor>,
    catalog_loading: bool,
    config_loading: bool,
    writing_mode: bool,
    mode_error: Option<String>,
    settings_error: Option<String>,
    mode_notice: Option<ModeNotice>,
    config_saved: bool,
    config: Option<ConfigDraft>,
    processing: ProcessingInputs,
    effective_prompt: String,
    invalid_processing_timeout: bool,
    clear_api_key: bool,
    rule_inputs: Vec<[Entity<TextInput>; 3]>,
    mode_target: Option<ModeTarget>,
    pipeline_mode: String,
    script_source: Entity<TextInput>,
    script_timeout: Entity<TextInput>,
    invalid_script_timeout: bool,
    importing_script: bool,
    preview_mode: String,
    preview_app: Entity<TextInput>,
    preview_site: Entity<TextInput>,
    preview_project: Entity<TextInput>,
    sample: Entity<TextInput>,
    send_model: bool,
    preview: Option<Result<OutputPreview, ApiError>>,
    preview_pending: bool,
    preview_generation: u64,
    palette_changed: bool,
}

#[derive(Clone, Copy)]
enum ModeNotice {
    Created,
    Updated,
    Deleted,
}

impl EventEmitter<ModesChanged> for ModesPage {}

impl ModesPage {
    pub fn new(console: ConsoleClient, palette: Palette, cx: &mut Context<Self>) -> Self {
        let mut new_input = |multiline, masked| {
            cx.new(|cx| {
                TextInput::new("", "", palette, cx)
                    .multiline(multiline)
                    .masked(masked)
            })
        };
        let processing = ProcessingInputs {
            prompt: new_input(true, false),
            model: new_input(false, false),
            endpoint: new_input(false, false),
            key: new_input(false, true),
            key_env: new_input(false, false),
            timeout: new_input(false, false),
        };
        let script_source = new_input(true, false);
        let script_timeout = new_input(false, false);
        let preview_app = new_input(false, false);
        let preview_site = new_input(false, false);
        let preview_project = new_input(false, false);
        let sample = new_input(true, false);
        for field in ProcessingField::ALL {
            cx.subscribe(
                processing.get(field),
                move |page, input, _: &TextChanged, cx| {
                    let text = input.read(cx).text().to_owned();
                    page.edit_processing(field, &text, cx);
                },
            )
            .detach();
        }
        cx.subscribe(&script_source, |page, input, _: &TextChanged, cx| {
            let source = input.read(cx).text().to_owned();
            page.change_pipeline(
                |pipeline| {
                    pipeline
                        .script
                        .get_or_insert_with(Script::default)
                        .set_source(source)
                },
                cx,
            );
        })
        .detach();
        cx.subscribe(&script_timeout, |page, input, _: &TextChanged, cx| {
            let text = input.read(cx).text();
            let timeout = text.parse::<u64>().ok().filter(|n| (1..=5_000).contains(n));
            page.invalid_script_timeout = timeout.is_none();
            if let Some(timeout) = timeout {
                page.change_pipeline(
                    |pipeline| {
                        pipeline
                            .script
                            .get_or_insert_with(Script::default)
                            .timeout_ms = timeout
                    },
                    cx,
                );
            } else {
                page.invalidate_preview();
                cx.notify();
            }
        })
        .detach();
        for input in [&preview_app, &preview_site, &preview_project, &sample] {
            cx.subscribe(input, |page, _, _: &TextChanged, cx| {
                page.invalidate_preview();
                cx.notify();
            })
            .detach();
        }
        let mut page = Self {
            console,
            palette,
            language: Language::Chinese,
            catalog: ModeCatalog::default(),
            editor: None,
            catalog_loading: false,
            config_loading: false,
            writing_mode: false,
            mode_error: None,
            settings_error: None,
            mode_notice: None,
            config_saved: false,
            config: None,
            processing,
            effective_prompt: String::new(),
            invalid_processing_timeout: false,
            clear_api_key: false,
            rule_inputs: Vec::new(),
            mode_target: None,
            pipeline_mode: "quick".into(),
            script_source,
            script_timeout,
            invalid_script_timeout: false,
            importing_script: false,
            preview_mode: String::new(),
            preview_app,
            preview_site,
            preview_project,
            sample,
            send_model: false,
            preview: None,
            preview_pending: false,
            preview_generation: 0,
            palette_changed: false,
        };
        page.reload(cx);
        page
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        self.palette_changed = true;
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    fn settings_dirty(&self) -> bool {
        self.invalid_processing_timeout
            || self.invalid_script_timeout
            || self.importing_script
            || self
                .config
                .as_ref()
                .is_some_and(|config| config.is_dirty() || config.is_saving())
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.editor.is_none() && self.catalog.pending_delete.is_none() {
            self.refresh_catalog(cx);
        }
        if !self.settings_dirty() {
            self.load_config(cx);
        }
    }

    fn refresh_catalog(&mut self, cx: &mut Context<Self>) {
        if self.catalog_loading || self.writing_mode {
            return;
        }
        self.catalog_loading = true;
        self.mode_error = None;
        let console = self.console.clone();
        let fetch = cx.background_spawn(async move { load_modes(&console) });
        cx.spawn(async move |this, cx| {
            let answer = fetch.await;
            let _ = this.update(cx, |page, cx| {
                page.catalog_loading = false;
                match answer {
                    Ok(modes) => {
                        page.catalog.modes = modes;
                        page.sync_selected_modes(cx);
                    }
                    Err(error) => page.mode_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_config(&mut self, cx: &mut Context<Self>) {
        if self.config_loading
            || self.importing_script
            || self.config.as_ref().is_some_and(ConfigDraft::is_saving)
        {
            return;
        }
        self.config_loading = true;
        self.settings_error = None;
        let console = self.console.clone();
        let config_client = console.clone();
        let config = cx.background_spawn(async move { config_client.get("/api/config") });
        let prompt = cx.background_spawn(async move { console.get("/api/prompt") });
        cx.spawn(async move |this, cx| {
            let config = config.await;
            let prompt = prompt.await;
            let _ = this.update(cx, |page, cx| {
                page.config_loading = false;
                match config {
                    Ok(response) => {
                        if let Some(config) = ConfigDraft::from_config(response) {
                            page.config = Some(config);
                            page.config_saved = false;
                            page.clear_api_key = false;
                            page.processing
                                .key
                                .update(cx, |input, cx| input.set_text("", cx));
                            page.effective_prompt = match prompt {
                                Ok(response) => {
                                    response["prompt"].as_str().unwrap_or_default().to_owned()
                                }
                                Err(error) => {
                                    page.settings_error = Some(error.to_string());
                                    String::new()
                                }
                            };
                            page.rebuild_settings(cx);
                        } else {
                            page.settings_error = Some(page.invalid_response().to_owned());
                        }
                    }
                    Err(error) => page.settings_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn invalid_response(&self) -> &'static str {
        self.language
            .text("设置接口返回无效数据", "Invalid settings response")
    }

    fn sync_selected_modes(&mut self, cx: &mut Context<Self>) {
        if !self.pipeline_mode.is_empty() && self.catalog.get(&self.pipeline_mode).is_none() {
            self.pipeline_mode = self
                .catalog
                .modes
                .first()
                .map(|mode| mode.id.clone())
                .unwrap_or_default();
            self.sync_script_inputs(cx);
        }
        if self.pipeline_mode.is_empty()
            && let Some(mode) = self.catalog.modes.first()
        {
            self.pipeline_mode.clone_from(&mode.id);
            self.sync_script_inputs(cx);
        }
        if !self.preview_mode.is_empty() && self.catalog.get(&self.preview_mode).is_none() {
            self.preview_mode.clear();
        }
        self.invalidate_preview();
    }

    fn edit_mode(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing_mode || self.catalog_loading {
            return;
        }
        let initial = match id {
            Some(id) => {
                let Some(mode) = self.catalog.get(id).filter(|mode| !mode.builtin) else {
                    return;
                };
                mode.fields.clone()
            }
            None => ModeFields::default(),
        };
        let p = self.palette;
        let name = cx.new(|cx| TextInput::new(initial.name, "", p, cx));
        let processing_label = cx.new(|cx| TextInput::new(initial.processing_label, "", p, cx));
        let prompt = cx.new(|cx| TextInput::new(initial.prompt, "", p, cx).multiline(true));
        for input in [&name, &prompt] {
            cx.subscribe(input, |_, _, _: &TextChanged, cx| cx.notify())
                .detach();
        }
        name.read(cx).focus(window);
        self.editor = Some(ModeEditor {
            id: id.map(str::to_owned),
            name,
            prompt,
            processing_label,
        });
        self.mode_error = None;
        self.mode_notice = None;
        self.catalog.pending_delete = None;
        cx.notify();
    }

    fn save_mode(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        let name = editor.name.read(cx).text().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let fields = ModeFields {
            name,
            prompt: editor.prompt.read(cx).text().to_owned(),
            processing_label: editor.processing_label.read(cx).text().to_owned(),
        };
        let (request, notice) = match &editor.id {
            Some(id) => (ModeRequest::Update(id.clone(), fields), ModeNotice::Updated),
            None => (ModeRequest::Create(fields), ModeNotice::Created),
        };
        self.run_mode_request(request, notice, cx);
    }

    fn delete_mode(&mut self, cx: &mut Context<Self>) {
        if self.writing_mode || self.catalog_loading {
            return;
        }
        if let Some(request) = self.catalog.confirm_delete() {
            self.run_mode_request(request, ModeNotice::Deleted, cx);
        }
    }

    fn run_mode_request(
        &mut self,
        request: ModeRequest,
        notice: ModeNotice,
        cx: &mut Context<Self>,
    ) {
        if self.writing_mode || self.catalog_loading {
            return;
        }
        self.writing_mode = true;
        self.mode_error = None;
        self.mode_notice = None;
        let console = self.console.clone();
        let pending = cx.background_spawn(async move { request.send(&console) });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |page, cx| {
                page.writing_mode = false;
                match result {
                    Ok(change) => {
                        page.catalog.apply(change);
                        page.editor = None;
                        page.mode_notice = Some(notice);
                        page.sync_selected_modes(cx);
                        cx.emit(ModesChanged);
                    }
                    Err(error) => page.mode_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn edit_processing(&mut self, field: ProcessingField, text: &str, cx: &mut Context<Self>) {
        let value = if matches!(field, ProcessingField::Timeout) {
            let timeout = text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| std::time::Duration::try_from_secs_f64(*value).is_ok());
            self.invalid_processing_timeout = timeout.is_none();
            let Some(timeout) = timeout else {
                cx.notify();
                return;
            };
            json!(timeout)
        } else {
            if matches!(field, ProcessingField::Key) {
                self.clear_api_key = false;
            }
            json!(text)
        };
        self.edit_setting(field.path(), value, cx);
    }

    fn edit_setting(&mut self, path: &str, value: Value, cx: &mut Context<Self>) {
        if let Some(config) = &mut self.config {
            config.edit(path, value);
            self.config_saved = false;
            self.invalidate_preview();
            cx.notify();
        }
    }

    fn rebuild_settings(&mut self, cx: &mut Context<Self>) {
        let Some(config) = &self.config else { return };
        for field in ProcessingField::ALL {
            let value = config.value(field.path());
            let text = match field {
                ProcessingField::Timeout => value
                    .and_then(Value::as_f64)
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                ProcessingField::Key => continue,
                _ => value.and_then(Value::as_str).unwrap_or_default().to_owned(),
            };
            self.processing
                .get(field)
                .update(cx, |input, cx| input.set_text(text, cx));
        }
        self.invalid_processing_timeout = false;
        self.rebuild_rules(cx);
        self.sync_script_inputs(cx);
        self.invalidate_preview();
    }

    fn rules(&self) -> Vec<Rule> {
        self.config
            .as_ref()
            .and_then(|config| config.value("output.rules"))
            .and_then(|value| Vec::deserialize(value).ok())
            .unwrap_or_default()
    }

    fn rebuild_rules(&mut self, cx: &mut Context<Self>) {
        self.rule_inputs = self
            .rules()
            .into_iter()
            .enumerate()
            .map(|(index, rule)| {
                let p = self.palette;
                [
                    (RuleField::App, rule.app_id),
                    (RuleField::Site, rule.site.unwrap_or_default()),
                    (RuleField::Project, rule.project.unwrap_or_default()),
                ]
                .map(|(field, text)| {
                    let input = cx.new(|cx| TextInput::new(text, "", p, cx));
                    cx.subscribe(&input, move |page, input, _: &TextChanged, cx| {
                        let value = input.read(cx).text().to_owned();
                        page.edit_rules(
                            false,
                            |rules| {
                                if let Some(rule) = rules.get_mut(index) {
                                    field.set(rule, value);
                                }
                            },
                            cx,
                        );
                    })
                    .detach();
                    input
                })
            })
            .collect();
    }

    fn edit_rules(
        &mut self,
        rebuild: bool,
        update: impl FnOnce(&mut Vec<Rule>),
        cx: &mut Context<Self>,
    ) {
        let mut rules = self.rules();
        update(&mut rules);
        self.edit_setting("output.rules", json!(rules), cx);
        if rebuild {
            self.mode_target = None;
            self.rebuild_rules(cx);
        }
    }

    fn pipelines(&self) -> Vec<Pipeline> {
        self.config
            .as_ref()
            .and_then(|config| config.value("output.pipelines"))
            .and_then(|value| Vec::deserialize(value).ok())
            .unwrap_or_default()
    }

    fn configured_pipeline(&self) -> Option<Pipeline> {
        self.config
            .as_ref()?
            .value("output.pipelines")?
            .as_array()?
            .iter()
            .find(|value| value["mode"].as_str() == Some(self.pipeline_mode.as_str()))
            .and_then(|value| Pipeline::deserialize(value).ok())
    }

    fn pipeline(&self) -> Pipeline {
        self.configured_pipeline()
            .unwrap_or_else(|| Pipeline::default_for(&self.pipeline_mode))
    }

    fn change_pipeline(&mut self, update: impl FnOnce(&mut Pipeline), cx: &mut Context<Self>) {
        if self.pipeline_mode.is_empty() {
            return;
        }
        let mut pipelines = self.pipelines();
        if let Some(pipeline) = pipelines
            .iter_mut()
            .find(|pipeline| pipeline.mode == self.pipeline_mode)
        {
            update(pipeline);
        } else {
            let mut pipeline = Pipeline::default_for(&self.pipeline_mode);
            update(&mut pipeline);
            pipelines.push(pipeline);
        }
        self.edit_setting("output.pipelines", json!(pipelines), cx);
    }

    fn sync_script_inputs(&mut self, cx: &mut Context<Self>) {
        let script = self.pipeline().script.unwrap_or_default();
        self.script_source
            .update(cx, |input, cx| input.set_text(script.source, cx));
        self.script_timeout.update(cx, |input, cx| {
            input.set_text(script.timeout_ms.to_string(), cx)
        });
        self.invalid_script_timeout = false;
    }

    fn choose_mode(&mut self, target: ModeTarget, id: &str, cx: &mut Context<Self>) {
        self.mode_target = None;
        match target {
            ModeTarget::Rule(index) => self.edit_rules(
                false,
                |rules| {
                    if let Some(rule) = rules.get_mut(index) {
                        rule.mode = id.to_owned();
                    }
                },
                cx,
            ),
            ModeTarget::Pipeline => {
                self.pipeline_mode = id.to_owned();
                self.sync_script_inputs(cx);
            }
            ModeTarget::Preview => {
                self.preview_mode = id.to_owned();
                self.invalidate_preview();
            }
        }
        cx.notify();
    }

    fn import_script(&mut self, cx: &mut Context<Self>) {
        if self.importing_script || self.pipeline_mode.is_empty() {
            return;
        }
        self.importing_script = true;
        self.settings_error = None;
        let picker = pick_files(cx, false);
        let executor = cx.background_executor().clone();
        let pipeline_mode = self.pipeline_mode.clone();
        let original = self.script_source.read(cx).text().to_owned();
        let l = self.language;
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Some(paths)) => {
                    executor
                        .spawn(async move {
                            const LIMIT: u64 = 16 * 1024;
                            let path = paths.first().ok_or_else(|| {
                                l.text("未选择脚本文件", "No script file selected")
                                    .to_owned()
                            })?;
                            let too_large = l.text(
                                "脚本文件不得超过 16 KiB",
                                "Script files must be at most 16 KiB",
                            );
                            let source = read_local_file(path, LIMIT, too_large, l)
                                .map_err(|error| error.to_string())?;
                            let source =
                                String::from_utf8(source).map_err(|error| error.to_string())?;
                            Ok(Some(source))
                        })
                        .await
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update(cx, |page, cx| {
                page.importing_script = false;
                match result {
                    Ok(Some(source))
                        if page.pipeline_mode == pipeline_mode
                            && page.script_source.read(cx).text() == original =>
                    {
                        page.script_source
                            .update(cx, |input, cx| input.set_text(source.clone(), cx));
                        page.change_pipeline(
                            |pipeline| {
                                pipeline
                                    .script
                                    .get_or_insert_with(Script::default)
                                    .set_source(source)
                            },
                            cx,
                        );
                    }
                    Ok(Some(_)) => {
                        page.settings_error = Some(
                            page.language
                                .text(
                                    "脚本编辑期间有更改，请重新导入。",
                                    "The script changed while importing. Import it again.",
                                )
                                .to_owned(),
                        )
                    }
                    Ok(None) => {}
                    Err(error) => page.settings_error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn invalidate_preview(&mut self) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.preview_pending = false;
        self.preview = None;
    }

    fn preview_output(&mut self, cx: &mut Context<Self>) {
        let Some(config) = &self.config else { return };
        if self.invalid_script_timeout {
            return;
        }
        let output = OUTPUT_PATHS
            .iter()
            .filter_map(|&key| {
                config
                    .value(&format!("output.{key}"))
                    .map(|value| (key.to_owned(), value.clone()))
            })
            .collect::<Map<_, _>>();
        let wire = json!({
            "text": self.sample.read(cx).text(), "mode": self.preview_mode,
            "app_id": self.preview_app.read(cx).text(), "site": self.preview_site.read(cx).text(),
            "project": self.preview_project.read(cx).text(), "output": output,
            "send_model": std::mem::take(&mut self.send_model),
        });
        self.invalidate_preview();
        let generation = self.preview_generation;
        self.preview_pending = true;
        let console = self.console.clone();
        let fetch = cx.background_spawn(async move {
            decode(console.post_long("/api/modes/preview", Some(&wire))?)
        });
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            let _ = this.update(cx, |page, cx| {
                if page.preview_generation == generation {
                    page.preview_pending = false;
                    page.preview = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn save_settings(&mut self, cx: &mut Context<Self>) {
        if self.config_loading
            || self.importing_script
            || self.invalid_processing_timeout
            || self.invalid_script_timeout
        {
            return;
        }
        let Some(request) = self.config.as_mut().and_then(ConfigDraft::begin_save) else {
            return;
        };
        let key_sent = request
            .fields
            .get("processing.api_key")
            .map(|value| value.as_str().unwrap_or_default().to_owned());
        self.settings_error = None;
        self.config_saved = false;
        let id = request.id;
        let console = self.console.clone();
        let save = cx.background_spawn(async move {
            console.put_config_fields(&request.revision, request.fields)
        });
        cx.spawn(async move |this, cx| {
            let answer = save.await;
            let _ = this.update(cx, |page, cx| {
                if let Some(config) = &mut page.config {
                    match config.finish_save(id, answer) {
                        SaveOutcome::Saved => {
                            page.config_saved = true;
                            if key_sent.as_deref() == Some(page.processing.key.read(cx).text()) {
                                page.processing
                                    .key
                                    .update(cx, |input, cx| input.set_text("", cx));
                                page.clear_api_key = false;
                            }
                            if !config.is_dirty()
                                && !page.invalid_processing_timeout
                                && !page.invalid_script_timeout
                            {
                                page.rebuild_settings(cx);
                            }
                        }
                        SaveOutcome::InvalidResponse => {
                            page.settings_error = Some(page.invalid_response().to_owned())
                        }
                        _ => {}
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn resolve_conflict(&mut self, resolution: ConflictResolution, cx: &mut Context<Self>) {
        let Some(config) = &mut self.config else {
            return;
        };
        let use_current_key = matches!(resolution, ConflictResolution::UseCurrent)
            && config.conflict().is_some_and(|conflict| {
                conflict
                    .fields
                    .iter()
                    .any(|path| path == "processing.api_key")
            });
        if config.resolve_conflict(resolution) {
            if use_current_key {
                self.processing
                    .key
                    .update(cx, |input, cx| input.set_text("", cx));
                self.clear_api_key = false;
            }
            self.rebuild_settings(cx);
            if matches!(resolution, ConflictResolution::Overwrite) {
                self.save_settings(cx);
            }
            cx.notify();
        }
    }
}

impl ModesPage {
    fn name(&self, id: &str) -> String {
        self.catalog
            .get(id)
            .map_or(id, |mode| mode.name(self.language))
            .to_owned()
    }

    fn render_catalog(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let l = self.language;
        let may_edit = !self.writing_mode
            && !self.catalog_loading
            && self.editor.is_none()
            && self.catalog.pending_delete.is_none();
        let mut group = section(l.text("模式", "Modes"), p).child(
            actions()
                .child(page_action(
                    p,
                    "modes-create",
                    l.text("新建模式", "New mode"),
                    may_edit,
                    cx,
                    |page, window, cx| page.edit_mode(None, window, cx),
                ))
                .child(page_action(
                    p,
                    "modes-refresh",
                    l.text("刷新模式", "Refresh modes"),
                    may_edit,
                    cx,
                    |page, _, cx| page.refresh_catalog(cx),
                )),
        );
        if let Some(error) = &self.mode_error {
            group = group.child(div().text_color(p.err).child(error.clone()));
        }
        if self.catalog_loading {
            group = group.child(l.text("读取模式…", "Loading modes…"));
        } else if self.writing_mode {
            group = group.child(l.text("正在保存模式…", "Saving mode…"));
        } else if let Some(notice) = self.mode_notice {
            group = group.child(match notice {
                ModeNotice::Created => l.text("模式已创建", "Mode created"),
                ModeNotice::Updated => l.text("模式已更新", "Mode updated"),
                ModeNotice::Deleted => l.text("模式已删除", "Mode deleted"),
            });
        }
        if let Some(editor) = self.editor.as_ref().filter(|_| !self.writing_mode) {
            let creating = editor.id.is_none();
            let can_save = !editor.name.read(cx).text().trim().is_empty();
            let without_text = !editor.prompt.read(cx).text().contains("{text}");
            group = group.child(
                section(
                    if creating {
                        l.text("新建模式", "New mode")
                    } else {
                        l.text("编辑模式", "Edit mode")
                    },
                    p,
                )
                .child(field(l.text("名称", "Name"), editor.name.clone(), p))
                .child(field(
                    l.text("处理中提示", "Processing label"),
                    editor.processing_label.clone(),
                    p,
                ))
                .child(field(
                    l.text("提示词模板", "Prompt template"),
                    editor.prompt.clone(),
                    p,
                ))
                .when(without_text, |form| {
                    form.child(div().text_color(p.muted).child(l.text(
                        "在提示词中加入 {text} 可插入识别结果。",
                        "Use {text} to insert the transcript into the prompt.",
                    )))
                })
                .child(
                    actions()
                        .child(page_action(
                            p,
                            "modes-save-mode",
                            if creating {
                                l.text("创建", "Create")
                            } else {
                                l.text("保存模式", "Save mode")
                            },
                            can_save,
                            cx,
                            |page, _, cx| page.save_mode(cx),
                        ))
                        .child(page_action(
                            p,
                            "modes-cancel-edit",
                            l.text("取消编辑", "Cancel edit"),
                            true,
                            cx,
                            |page, _, cx| {
                                page.editor = None;
                                page.mode_error = None;
                                cx.notify();
                            },
                        )),
                ),
            );
        }
        if let Some(id) = &self.catalog.pending_delete {
            let title = match l {
                Language::Chinese => format!("删除模式“{}”？", self.name(id)),
                Language::English => format!("Delete the mode “{}”?", self.name(id)),
            };
            group = group.child(
                section(title, p).child(
                    actions()
                        .child(
                            page_action(
                                p,
                                "modes-confirm-delete",
                                l.text("确认删除", "Confirm deletion"),
                                true,
                                cx,
                                |page, _, cx| page.delete_mode(cx),
                            )
                            .text_color(p.err),
                        )
                        .child(page_action(
                            p,
                            "modes-cancel-delete",
                            l.text("取消", "Cancel"),
                            true,
                            cx,
                            |page, _, cx| {
                                page.catalog.pending_delete = None;
                                cx.notify();
                            },
                        )),
                ),
            );
        }
        if self.catalog.modes.is_empty() && !self.catalog_loading && self.mode_error.is_none() {
            group = group.child(l.text("没有可用模式", "No modes available"));
        }
        group.children(self.catalog.modes.iter().enumerate().map(|(index, mode)| {
            let name = mode.name(l).to_owned();
            let builtin = if mode.builtin {
                l.text("内置", "Built-in")
            } else {
                l.text("自定义", "Custom")
            };
            let mut item = column()
                .p(px(10.))
                .rounded_md()
                .bg(p.card_2)
                .child(div().text_size(px(15.)).child(name))
                .child(
                    div()
                        .text_color(p.muted)
                        .child(format!("{builtin} · {}", mode.id)),
                );
            if !mode.fields.prompt.is_empty() {
                item = item.child(div().child(mode.fields.prompt.clone()));
            } else if mode.id == "quick" {
                item = item.child(l.text(
                    "清理识别结果后直接输出。",
                    "Run text cleanup and output the transcript.",
                ));
            }
            if !mode.builtin {
                let edit = mode.id.clone();
                let delete = mode.id.clone();
                item = item
                    .child(field(
                        l.text("处理中提示", "Processing label"),
                        div().child(mode.fields.processing_label.clone()),
                        p,
                    ))
                    .child(
                        actions()
                            .child(page_action(
                                p,
                                ("modes-edit", index),
                                l.text("编辑", "Edit"),
                                may_edit,
                                cx,
                                move |page, window, cx| page.edit_mode(Some(&edit), window, cx),
                            ))
                            .child(page_action(
                                p,
                                ("modes-delete", index),
                                l.text("删除", "Delete"),
                                may_edit,
                                cx,
                                move |page, _, cx| {
                                    page.catalog.request_delete(&delete);
                                    page.mode_notice = None;
                                    page.mode_error = None;
                                    cx.notify();
                                },
                            )),
                    );
            }
            item
        }))
    }

    fn render_processing(&self, config: &ConfigDraft, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let l = self.language;
        let provider = config
            .value("processing.provider")
            .and_then(Value::as_str)
            .unwrap_or("none");
        let mut providers = actions();
        for (id, label) in [
            ("none", l.text("不用", "Disabled")),
            (
                "openai-compatible",
                l.text("OpenAI 兼容", "OpenAI compatible"),
            ),
            ("ollama", "Ollama"),
        ] {
            providers = providers.child(
                page_action(p, id, label, true, cx, move |page, _, cx| {
                    page.edit_setting("processing.provider", json!(id), cx);
                })
                .when(id == provider, |button| button.bg(p.accent_dim)),
            );
        }
        if !matches!(provider, "none" | "openai-compatible" | "ollama") {
            providers = providers.child(div().text_color(p.muted).child(provider.to_owned()));
        }
        let default_prompt = self
            .catalog
            .get("prompt-optimize")
            .map_or(self.effective_prompt.as_str(), |mode| {
                mode.fields.prompt.as_str()
            });
        let prompt = section(l.text("提示词优化", "Prompt optimization"), p)
            .child(field(
                l.text("自定义模板", "Custom template"),
                self.processing.prompt.clone(),
                p,
            ))
            .child(div().text_color(p.muted).child(l.text(
                "使用 {text} 插入识别结果。留空时使用内置提示词。",
                "Use {text} to insert the transcript. Leave blank to use the built-in prompt.",
            )))
            .when(
                self.processing.prompt.read(cx).text().trim().is_empty()
                    && !default_prompt.is_empty(),
                |group| {
                    group.child(field(
                        l.text("内置模板", "Built-in template"),
                        div().child(default_prompt.to_owned()),
                        p,
                    ))
                },
            );
        let key_status = if self.clear_api_key {
            l.text("保存时清除密钥", "Key will be cleared on save")
        } else if !self.processing.key.read(cx).text().is_empty() {
            l.text("保存时更新密钥", "Key will be updated on save")
        } else if config.secret_is_set("processing.api_key") == Some(true) {
            l.text("已设置", "Configured")
        } else {
            l.text("未设置", "Not configured")
        };
        let allow_clear_key = self.clear_api_key
            || config.secret_is_set("processing.api_key") == Some(true)
            || !self.processing.key.read(cx).text().is_empty();
        let service = section(l.text("处理服务", "Processing service"), p)
            .child(field(l.text("提供商", "Provider"), providers, p))
            .child(field(
                l.text("模型", "Model"),
                self.processing.model.clone(),
                p,
            ))
            .child(field(
                l.text("接口地址", "Endpoint URL"),
                self.processing.endpoint.clone(),
                p,
            ))
            .child(field(
                l.text("API 密钥", "API key"),
                self.processing.key.clone(),
                p,
            ))
            .child(
                actions()
                    .child(div().text_color(p.muted).child(key_status))
                    .child(page_action(
                        p,
                        "modes-clear-key",
                        if self.clear_api_key {
                            l.text("保留密钥", "Keep key")
                        } else {
                            l.text("清除密钥", "Clear key")
                        },
                        allow_clear_key,
                        cx,
                        |page, _, cx| {
                            page.clear_api_key = !page.clear_api_key;
                            let value = if page.clear_api_key {
                                Value::Null
                            } else {
                                json!("")
                            };
                            page.processing
                                .key
                                .update(cx, |input, cx| input.set_text("", cx));
                            page.edit_setting("processing.api_key", value, cx);
                        },
                    )),
            )
            .child(field(
                l.text("密钥环境变量", "API key environment variable"),
                self.processing.key_env.clone(),
                p,
            ))
            .child(field(
                l.text("超时（秒）", "Timeout (seconds)"),
                self.processing.timeout.clone(),
                p,
            ))
            .when(self.invalid_processing_timeout, |group| {
                group.child(div().text_color(p.err).child(l.text(
                    "请输入有效的超时秒数。",
                    "Enter a valid timeout in seconds.",
                )))
            });
        column().child(prompt).child(service)
    }

    fn mode_picker(&self, target: ModeTarget, id: &str, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let (key, index, automatic) = match target {
            ModeTarget::Rule(index) => ("modes-pick-rule", index, false),
            ModeTarget::Pipeline => ("modes-pick-pipeline", 0, false),
            ModeTarget::Preview => ("modes-pick-preview", 0, true),
        };
        let automatic_label = l.text("自动选择", "Automatic");
        let name = if id.is_empty() && automatic {
            automatic_label.to_owned()
        } else {
            self.name(id)
        };
        let open = self.mode_target == Some(target);
        let mut picker = column().child(actions().child(page_action(
            p,
            (key, index),
            format!("{name} {}", if open { "▴" } else { "▾" }),
            !self.catalog.modes.is_empty(),
            cx,
            move |page, _, cx| {
                page.mode_target = (page.mode_target != Some(target)).then_some(target);
                cx.notify();
            },
        )));
        if open {
            let mut options = actions();
            if automatic {
                options = options.child(
                    page_action(
                        p,
                        "modes-pick-auto",
                        automatic_label,
                        true,
                        cx,
                        move |page, _, cx| page.choose_mode(target, "", cx),
                    )
                    .when(id.is_empty(), |button| button.bg(p.accent_dim)),
                );
            }
            for (option, mode) in self.catalog.modes.iter().enumerate() {
                let value = mode.id.clone();
                let selected = id == value;
                options = options.child(
                    page_action(
                        p,
                        ("modes-pick-option", option),
                        mode.name(l).to_owned(),
                        true,
                        cx,
                        move |page, _, cx| page.choose_mode(target, &value, cx),
                    )
                    .when(selected, |button| button.bg(p.accent_dim)),
                );
            }
            picker = picker.child(options);
        }
        picker
    }

    fn render_rules(&self, config: &ConfigDraft, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let l = self.language;
        let entries = self.rules();
        let mut group = section(l.text("应用与网站规则", "App and site routing"), p).child(
            div().text_color(p.muted).child(l.text(
                "按显示顺序使用首条匹配规则。",
                "The first matching rule in this order wins.",
            )),
        );
        for (index, (rule, inputs)) in entries.iter().zip(&self.rule_inputs).enumerate() {
            let enabled = rule.enabled;
            let rule_name = l.text("规则模式", "Rule mode");
            let mut commands = actions().child(page_action(
                p,
                ("modes-toggle-rule", index),
                if enabled {
                    l.text("✓ 已启用", "✓ Enabled")
                } else {
                    l.text("○ 已停用", "○ Disabled")
                },
                true,
                cx,
                move |page, _, cx| {
                    page.edit_rules(
                        false,
                        |rules| {
                            if let Some(rule) = rules.get_mut(index) {
                                rule.enabled = !rule.enabled;
                            }
                        },
                        cx,
                    );
                },
            ));
            for (delta, id, label, enabled) in [
                (
                    -1isize,
                    "modes-rule-up",
                    l.text("上移", "Move up"),
                    index > 0,
                ),
                (
                    1isize,
                    "modes-rule-down",
                    l.text("下移", "Move down"),
                    index + 1 < entries.len(),
                ),
            ] {
                commands = commands.child(page_action(
                    p,
                    (id, index),
                    label,
                    enabled,
                    cx,
                    move |page, _, cx| {
                        page.edit_rules(
                            true,
                            |rules| {
                                if let Some(next) = index.checked_add_signed(delta)
                                    && index < rules.len()
                                    && next < rules.len()
                                {
                                    rules.swap(index, next);
                                }
                            },
                            cx,
                        );
                    },
                ));
            }
            commands = commands.child(page_action(
                p,
                ("modes-rule-remove", index),
                l.text("删除规则", "Remove rule"),
                true,
                cx,
                move |page, _, cx| {
                    page.edit_rules(
                        true,
                        |rules| {
                            if index < rules.len() {
                                rules.remove(index);
                            }
                        },
                        cx,
                    );
                },
            ));
            group = group.child(
                column()
                    .p(px(10.))
                    .rounded_md()
                    .bg(p.card_2)
                    .child(field(l.text("应用 ID", "App ID"), inputs[0].clone(), p))
                    .child(field(
                        l.text("网站主机名", "Site hostname"),
                        inputs[1].clone(),
                        p,
                    ))
                    .child(field(l.text("项目", "Project"), inputs[2].clone(), p))
                    .child(field(
                        rule_name,
                        self.mode_picker(ModeTarget::Rule(index), &rule.mode, cx),
                        p,
                    ))
                    .child(commands),
            );
        }
        let mut commands = actions().child(page_action(
            p,
            "modes-rule-add",
            l.text("添加规则", "Add rule"),
            !self.catalog.modes.is_empty(),
            cx,
            |page, window, cx| {
                let mode = page
                    .catalog
                    .modes
                    .first()
                    .map(|mode| mode.id.clone())
                    .unwrap_or_default();
                page.edit_rules(
                    true,
                    |rules| {
                        rules.push(Rule {
                            app_id: String::new(),
                            site: None,
                            project: None,
                            mode,
                            enabled: true,
                        })
                    },
                    cx,
                );
                if let Some(inputs) = page.rule_inputs.last() {
                    inputs[0].read(cx).focus(window);
                }
            },
        ));
        for (key, label) in [
            (
                "output.allow_site_context",
                l.text(
                    "允许本机调用提供网站主机名",
                    "Allow local callers to provide site hostnames",
                ),
            ),
            (
                "output.allow_opencode",
                l.text(
                    "允许 OpenCode 使用本机输出预览",
                    "Allow OpenCode to use local output preview",
                ),
            ),
        ] {
            let enabled = config.value(key).and_then(Value::as_bool).unwrap_or(false);
            commands = commands.child(
                page_action(
                    p,
                    key,
                    format!("{} {label}", if enabled { "✓" } else { "○" }),
                    true,
                    cx,
                    move |page, _, cx| {
                        page.edit_setting(key, json!(!enabled), cx);
                    },
                )
                .when(enabled, |button| button.bg(p.accent_dim)),
            );
        }
        group.child(commands)
    }

    fn render_pipeline(&self, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let mut group = section(l.text("输出步骤", "Output steps"), p);
        if self.pipeline_mode.is_empty() {
            return group.child(l.text("没有可用模式", "No modes available"));
        }
        group = group.child(field(
            l.text("编辑步骤的模式", "Mode to edit"),
            self.mode_picker(ModeTarget::Pipeline, &self.pipeline_mode, cx),
            p,
        ));
        let configured = self.configured_pipeline();
        let uses_default = configured.is_none();
        let pipeline = configured.unwrap_or_else(|| Pipeline::default_for(&self.pipeline_mode));
        let mut steps = pipeline.steps.clone();
        steps.extend(Step::ALL.into_iter().filter(|step| {
            (*step != Step::Model || self.pipeline_mode != "quick")
                && !pipeline.steps.contains(step)
        }));
        for (index, step) in steps.into_iter().enumerate() {
            let enabled = index < pipeline.steps.len();
            let label = step.label(l);
            let mut move_buttons = actions().child(
                page_action(
                    p,
                    ("modes-step-toggle", index),
                    format!("{} {label}", if enabled { "✓" } else { "○" }),
                    true,
                    cx,
                    move |page, _, cx| {
                        page.change_pipeline(|pipeline| pipeline.toggle(step), cx);
                        if step == Step::Script {
                            page.sync_script_inputs(cx);
                        }
                    },
                )
                .when(enabled, |button| button.bg(p.accent_dim)),
            );
            for (delta, id, label, can_move) in [
                (
                    -1isize,
                    "modes-step-up",
                    l.text("上移", "Move up"),
                    enabled && index > 0,
                ),
                (
                    1isize,
                    "modes-step-down",
                    l.text("下移", "Move down"),
                    enabled && index + 1 < pipeline.steps.len(),
                ),
            ] {
                move_buttons = move_buttons.child(page_action(
                    p,
                    (id, index),
                    label,
                    can_move,
                    cx,
                    move |page, _, cx| {
                        page.change_pipeline(|pipeline| pipeline.move_step(step, delta), cx);
                    },
                ));
            }
            group = group.child(move_buttons);
        }
        if pipeline.steps.contains(&Step::Model) {
            let allowed = pipeline.allow_model;
            let label = l.text(
                "允许该模式将文字发送给模型",
                "Allow this mode to send text to the model",
            );
            group = group.child(
                actions().child(
                    page_action(
                        p,
                        "modes-allow-model",
                        format!("{} {label}", if allowed { "✓" } else { "○" }),
                        true,
                        cx,
                        |page, _, cx| {
                            page.change_pipeline(
                                |pipeline| pipeline.allow_model = !pipeline.allow_model,
                                cx,
                            )
                        },
                    )
                    .when(allowed, |button| button.bg(p.accent_dim)),
                ),
            );
            if uses_default {
                group = group.child(div().text_color(p.muted).child(l.text(
                    "默认步骤允许手动或默认模式发送文本。自动路由需要明确授权。",
                    "Default steps allow model processing for manual or default selection. Automatic routing requires explicit permission.",
                )));
            }
        }
        if pipeline.steps.contains(&Step::Script) {
            let allowed = pipeline.script.is_some_and(|script| script.allowed);
            let label = l.text(
                "允许脚本读取并改写文字",
                "Allow script to read and rewrite text",
            );
            group = group
                .child(field(
                    l.text("脚本代码", "Script source"),
                    self.script_source.clone(),
                    p,
                ))
                .child(field(
                    l.text("脚本时限（毫秒）", "Script timeout (ms)"),
                    self.script_timeout.clone(),
                    p,
                ))
                .when(self.invalid_script_timeout, |group| {
                    group.child(div().text_color(p.err).child(l.text(
                        "请输入 1 到 5000 毫秒。",
                        "Enter a value between 1 and 5000 ms.",
                    )))
                })
                .child(
                    actions()
                        .child(page_action(
                            p,
                            "modes-script-import",
                            l.text("导入脚本", "Import script"),
                            !self.importing_script,
                            cx,
                            |page, _, cx| page.import_script(cx),
                        ))
                        .child(
                            page_action(
                                p,
                                "modes-script-permission",
                                format!("{} {label}", if allowed { "✓" } else { "○" }),
                                true,
                                cx,
                                |page, _, cx| {
                                    page.change_pipeline(
                                        |pipeline| {
                                            let script =
                                                pipeline.script.get_or_insert_with(Script::default);
                                            script.allowed = !script.allowed;
                                        },
                                        cx,
                                    );
                                },
                            )
                            .when(allowed, |button| button.bg(p.accent_dim)),
                        ),
                );
        }
        group
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let label = l.text(
            "允许本次预览将示例发送给模型",
            "Allow this preview to send the sample to the model",
        );
        let mut group = section(l.text("输出预览", "Output preview"), p)
            .child(field(
                l.text("预览模式", "Preview mode"),
                self.mode_picker(ModeTarget::Preview, &self.preview_mode, cx),
                p,
            ))
            .child(field(
                l.text("应用 ID", "App ID"),
                self.preview_app.clone(),
                p,
            ))
            .child(field(
                l.text("网站主机名", "Site hostname"),
                self.preview_site.clone(),
                p,
            ))
            .child(field(
                l.text("项目", "Project"),
                self.preview_project.clone(),
                p,
            ))
            .child(field(
                l.text("示例文本", "Sample text"),
                self.sample.clone(),
                p,
            ))
            .child(
                actions()
                    .child(
                        page_action(
                            p,
                            "modes-preview-send-model",
                            format!("{} {label}", if self.send_model { "✓" } else { "○" }),
                            !self.preview_pending,
                            cx,
                            |page, _, cx| {
                                page.send_model = !page.send_model;
                                cx.notify();
                            },
                        )
                        .when(self.send_model, |button| button.bg(p.accent_dim)),
                    )
                    .child(page_action(
                        p,
                        "modes-preview-run",
                        l.text("预览输出", "Preview output"),
                        !self.preview_pending && !self.invalid_script_timeout,
                        cx,
                        |page, _, cx| page.preview_output(cx),
                    )),
            );
        if self.preview_pending {
            group = group.child(l.text("预览中…", "Previewing…"));
        }
        match &self.preview {
            Some(Ok(result)) => {
                let selection = &result.trace.selection;
                let source = match selection.source.as_str() {
                    "manual" => l.text("手动选择", "Manual selection"),
                    "application-rule" => l.text("应用规则", "App rule"),
                    "site-rule" => l.text("网站规则", "Site rule"),
                    "default" => l.text("默认模式", "Default mode"),
                    other => other,
                };
                let mode = self.name(&selection.mode);
                let route = [
                    Some(mode.as_str()),
                    Some(source),
                    selection.app_id.as_deref(),
                    selection.site.as_deref(),
                    selection.project.as_deref(),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
                group = group
                    .child(div().child(route))
                    .children(result.trace.steps.iter().map(|step| {
                        let mut row = column().p(px(8.)).rounded_md().bg(p.card_2).child(format!(
                            "{} · {} ms",
                            step.step.label(l),
                            step.elapsed_ms
                        ));
                        if let Some(error) = &step.error {
                            row = row.child(div().text_color(p.err).child(error.clone()));
                        }
                        if step.before != step.after {
                            if let Some(before) = &step.before {
                                row = row.child(field(
                                    l.text("处理前", "Before"),
                                    div().child(before.clone()),
                                    p,
                                ));
                            }
                            if let Some(after) = &step.after {
                                row = row.child(field(
                                    l.text("处理后", "After"),
                                    div().child(after.clone()),
                                    p,
                                ));
                            }
                        }
                        row
                    }))
                    .child(field(
                        l.text("预览结果", "Preview result"),
                        div().child(result.text.clone()),
                        p,
                    ));
                if let Some(error) = &result.error {
                    group = group.child(div().text_color(p.err).child(error.clone()));
                }
            }
            Some(Err(error)) => {
                group = group.child(div().text_color(p.err).child(error.to_string()))
            }
            None => {}
        }
        group
    }

    fn render_save(&self, config: &ConfigDraft, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let mut group = column().child(div().text_color(p.muted).child(format!(
            "{} · {}",
            l.text("配置修订", "Config revision"),
            config.revision()
        )));
        if let Some(error) = config.save_error() {
            group = group.child(div().text_color(p.err).child(error.to_owned()));
        }
        if let Some(conflict) = config.conflict() {
            group = group
                .child(div().text_color(p.err).child(l.text(
                    "这些设置已被其他入口修改。",
                    "These settings were changed elsewhere.",
                )))
                .children(
                    conflict
                        .fields
                        .iter()
                        .map(|path| compare_setting(config, path, l, p)),
                )
                .child(
                    actions()
                        .child(page_action(
                            p,
                            "modes-use-current",
                            l.text("采用当前值", "Use current values"),
                            true,
                            cx,
                            |page, _, cx| page.resolve_conflict(ConflictResolution::UseCurrent, cx),
                        ))
                        .child(page_action(
                            p,
                            "modes-overwrite",
                            l.text("确认覆盖", "Confirm overwrite"),
                            true,
                            cx,
                            |page, _, cx| page.resolve_conflict(ConflictResolution::Overwrite, cx),
                        )),
                );
        }
        let can_save = config.is_dirty()
            && !config.is_saving()
            && config.conflict().is_none()
            && !self.invalid_processing_timeout
            && !self.invalid_script_timeout
            && !self.importing_script;
        group = group.child(
            actions()
                .child(page_action(
                    p,
                    "modes-save-settings",
                    l.text("保存设置", "Save settings"),
                    can_save,
                    cx,
                    |page, _, cx| page.save_settings(cx),
                ))
                .child(page_action(
                    p,
                    "modes-discard-settings",
                    l.text("放弃更改", "Discard changes"),
                    !self.importing_script
                        && !config.is_saving()
                        && (self.settings_dirty() || config.conflict().is_some()),
                    cx,
                    |page, _, cx| page.load_config(cx),
                )),
        );
        if config.is_saving() {
            group = group.child(l.text("正在保存…", "Saving…"));
        } else if self.config_saved {
            group = group.child(l.text("设置已保存", "Settings saved"));
        }
        group
    }
}

impl Render for ModesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let l = self.language;
        if std::mem::take(&mut self.palette_changed) {
            for input in
                ProcessingField::ALL
                    .iter()
                    .map(|field| self.processing.get(*field))
                    .chain(self.rule_inputs.iter().flatten())
                    .chain([
                        &self.script_source,
                        &self.script_timeout,
                        &self.preview_app,
                        &self.preview_site,
                        &self.preview_project,
                        &self.sample,
                    ])
                    .chain(self.editor.iter().flat_map(|editor| {
                        [&editor.name, &editor.prompt, &editor.processing_label]
                    }))
            {
                input.update(cx, |input, cx| input.set_palette(p, cx));
            }
        }
        let mut page = column()
            .w_full()
            .text_color(p.text)
            .child(
                div()
                    .text_size(px(22.))
                    .child(l.text("模式与提示词", "Modes and prompts")),
            )
            .child(self.render_catalog(cx));
        if let Some(error) = &self.settings_error {
            page = page.child(div().text_color(p.err).child(error.clone()));
        }
        if self.config_loading {
            return page.child(l.text("读取设置…", "Loading settings…"));
        }
        let Some(config) = &self.config else {
            return page.child(actions().child(page_action(
                p,
                "modes-settings-retry",
                l.text("重新读取设置", "Retry settings"),
                true,
                cx,
                |page, _, cx| page.load_config(cx),
            )));
        };
        if config.is_saving() || config.conflict().is_some() {
            return page.child(self.render_save(config, cx));
        }
        page.child(self.render_processing(config, cx))
            .child(self.render_rules(config, cx))
            .child(self.render_pipeline(cx))
            .child(self.render_preview(cx))
            .child(self.render_save(config, cx))
    }
}

pub(super) fn read_local_file(
    path: &Path,
    limit: u64,
    too_large: &'static str,
    l: Language,
) -> io::Result<Vec<u8>> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::other(
            l.text("请选择普通文件", "Select a regular file"),
        ));
    }
    if metadata.len() > limit {
        return Err(io::Error::other(too_large));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other(too_large));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::api::client::{Endpoint, Method};
    use crate::api::fake::{Answer, FakeConsole};

    use super::*;

    #[test]
    fn creates_updates_and_confirms_deletion_of_custom_modes() {
        let custom = json!({
            "id": "test/mode", "name": "Notes", "prompt": "Summarize {text}", "processing_label": "Summarizing",
            "builtin": false, "sort_order": 4
        });
        let mut updated = custom.clone();
        updated["name"] = json!("Meeting notes");
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "POST http://127.0.0.1:8790/api/modes",
                    Answer::Json(200, custom),
                ),
                (
                    "PUT http://127.0.0.1:8790/api/modes/test%2Fmode",
                    Answer::Json(200, updated),
                ),
                (
                    "DELETE http://127.0.0.1:8790/api/modes/test%2Fmode",
                    Answer::Json(200, json!({"ok": true})),
                ),
            ],
            [],
        ));
        let client = ConsoleClient::new(
            Endpoint {
                base: "http://127.0.0.1:8790".into(),
                token: "test-token".into(),
            },
            fake.clone(),
        );
        let builtin = serde_json::from_value(json!({
            "id": "quick", "name": "快速输入", "builtin": true, "sort_order": 0
        }))
        .unwrap();
        let mut catalog = ModeCatalog {
            modes: vec![builtin],
            ..ModeCatalog::default()
        };
        assert!(!catalog.request_delete("quick"));
        assert!(catalog.confirm_delete().is_none());
        assert!(fake.seen().is_empty());

        let form = ModeFields {
            name: "Notes".into(),
            prompt: "Summarize {text}".into(),
            processing_label: "Summarizing".into(),
        };
        let created = ModeRequest::Create(form).send(&client).unwrap();
        catalog.apply(created);
        assert_eq!(catalog.modes[1].id, "test/mode");
        let fields = ModeFields {
            name: "Meeting notes".into(),
            ..catalog.modes[1].fields.clone()
        };
        let updated = ModeRequest::Update("test/mode".into(), fields)
            .send(&client)
            .unwrap();
        catalog.apply(updated);
        assert_eq!(catalog.modes[1].fields.name, "Meeting notes");
        assert!(catalog.request_delete("test/mode"));
        assert_eq!(fake.seen().len(), 2);
        catalog.pending_delete = None;
        assert!(catalog.confirm_delete().is_none());
        assert!(catalog.request_delete("test/mode"));
        let removed = catalog.confirm_delete().unwrap().send(&client).unwrap();
        catalog.apply(removed);
        assert!(catalog.confirm_delete().is_none());
        assert_eq!(catalog.modes.len(), 1);
        assert_eq!(catalog.modes[0].id, "quick");
        let requests = fake.seen();
        assert_eq!(
            requests
                .iter()
                .map(|request| request.method)
                .collect::<Vec<_>>(),
            [Method::Post, Method::Put, Method::Delete]
        );
        let body: Value = serde_json::from_str(requests[0].body.as_deref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"name": "Notes", "prompt": "Summarize {text}", "processing_label": "Summarizing"})
        );
    }

    #[test]
    fn pipeline_edits_preserve_enabled_order_and_revoke_permission_when_script_changes() {
        let mut pipeline = Pipeline::default_for("voice-polish");
        pipeline.toggle(Step::Script);
        pipeline.move_step(Step::Script, -1);
        assert_eq!(&pipeline.steps[6..], &[Step::Script, Step::Model]);
        let script = pipeline.script.get_or_insert_with(Script::default);
        script.allowed = true;
        script.set_source("text.trim()".into());
        assert!(!script.allowed);
        pipeline.toggle(Step::Model);
        assert!(!pipeline.steps.contains(&Step::Model));
        assert!(!Pipeline::default_for("quick").steps.contains(&Step::Model));
    }
}
