use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::Path;
use std::time::Duration;

use gpui::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px, relative,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::client::{ApiError, ConsoleClient, encode_component};
use crate::app::config::{ApplyState, ConfigDraft, ConflictResolution, SaveOutcome};
use crate::app::runtime::RuntimeState;
use crate::platform::{pick_files, save_file};
use crate::theme::Palette;
use crate::ui::{Language, TextChanged, TextInput, button};

const DEFAULT_DEVICE: &str = "";
const BACKENDS: [(&str, &str, &str); 4] = [
    ("local-offline", "本地离线", "Local offline"),
    ("cloud-realtime", "百炼实时", "DashScope realtime"),
    ("doubao-realtime", "豆包流式", "Doubao streaming"),
    ("local-streaming", "本地流式", "Local streaming"),
];

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Model {
    pub id: String,
    name: String,
    kind: String,
    pub devices: Vec<String>,
    languages: Vec<String>,
    version: String,
    size_bytes: u64,
    license_status: String,
    pub installed: bool,
    pub installing: bool,
    progress: Option<f64>,
    pub error: Option<String>,
    imported: bool,
    in_use: bool,
}

impl Model {
    pub(super) fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }

    pub(super) fn offline(&self) -> bool {
        matches!(self.kind.as_str(), "gguf" | "sherpa")
    }

    pub(super) fn runnable_offline(&self) -> bool {
        self.offline() && !self.devices.is_empty()
    }

    pub(super) fn choose(&self, draft: &mut ConfigDraft, setup: bool) {
        if !setup && config_text(draft, "local.model") == self.id {
            return;
        }
        draft.edit("local.model", json!(self.id));
        if let Some(device) = self.provider_edit(draft, setup) {
            draft.edit("local.provider", device);
        }
    }

    pub(super) fn provider_edit(&self, draft: &ConfigDraft, setup: bool) -> Option<Value> {
        let device = config_text(draft, "local.provider");
        if setup && self.kind == "sherpa" && device != "cpu" {
            Some(json!("cpu"))
        } else if !device.is_empty() && !self.devices.iter().any(|supported| supported == device) {
            Some(Value::Null)
        } else {
            None
        }
    }

    fn has_gpu(&self) -> bool {
        self.devices
            .iter()
            .any(|device| !matches!(device.as_str(), "cpu" | "auto"))
    }

    pub(super) fn progress_percent(&self) -> Option<u8> {
        self.progress
            .map(|ratio| (ratio.clamp(0., 1.) * 100.).round() as u8)
    }

    pub(super) fn status(&self, language: Language) -> String {
        let t = |zh, en| language.text(zh, en);
        if self.installing {
            self.progress_percent().map_or_else(
                || t("校验中", "Verifying").to_owned(),
                |percent| format!("{percent}%"),
            )
        } else if let Some(error) = &self.error {
            format!("{} · {error}", t("下载失败", "Download failed"))
        } else if self.in_use {
            t("使用中", "In use").into()
        } else if self.offline() && self.devices.is_empty() {
            t("当前构建不可用", "Unavailable in this build").into()
        } else if self.imported && self.installed {
            t("已导入", "Imported").into()
        } else if self.installed {
            t("已下载", "Downloaded").into()
        } else {
            t("未下载", "Not downloaded").into()
        }
    }
}

pub(super) fn list_models(console: &ConsoleClient) -> Result<Vec<Model>, ApiError> {
    serde_json::from_value(console.get("/api/models")?)
        .map_err(|error| ApiError::not_connected(format!("Invalid model catalog: {error}")))
}

pub(super) fn install_model(console: &ConsoleClient, id: &str) -> Result<Value, ApiError> {
    console.post(
        &format!("/api/models/{}/install", encode_component(id)),
        None,
    )
}

pub(super) fn config_text<'a>(draft: &'a ConfigDraft, path: &str) -> &'a str {
    draft
        .value(path)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(super) fn section(title: &str, palette: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(14.))
        .rounded_lg()
        .bg(palette.card)
        .child(
            div()
                .text_size(px(16.))
                .text_color(palette.text)
                .child(title.to_owned()),
        )
}

pub(super) fn actions() -> Div {
    div().flex().flex_wrap().gap(px(8.))
}

pub(super) fn action(
    id: impl Into<SharedString>,
    label: impl IntoElement,
    enabled: bool,
    palette: Palette,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    if enabled {
        button(id, label, palette)
            .tab_index(0)
            .focus(move |style| style.bg(palette.card_hover).shadow_sm())
    } else {
        div()
            .id(id)
            .px(px(12.))
            .py(px(6.))
            .rounded_full()
            .text_size(px(13.))
            .text_color(palette.muted)
            .bg(palette.card_2)
            .child(label)
    }
    .debug_selector(move || selector.to_string())
}

pub(super) fn meter(id: impl Into<SharedString>, level: f32, palette: Palette) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .h(px(6.))
        .w_full()
        .rounded_full()
        .bg(palette.card_2)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(level.clamp(0., 1.)))
                .bg(palette.accent),
        )
        .debug_selector(move || selector.to_string())
}

pub(super) fn apply_message(state: ApplyState<'_>, language: Language) -> String {
    let t = |zh, en| language.text(zh, en);
    match state {
        ApplyState::Unknown => t("等待运行时状态", "Waiting for runtime status").into(),
        ApplyState::Pending => t("已保存，待生效", "Saved, waiting to apply").into(),
        ApplyState::Queued => t(
            "等待当前会话结束后生效",
            "Apply queued until the current session ends",
        )
        .into(),
        ApplyState::Loading => t("正在验证设置", "Validating settings").into(),
        ApplyState::Applied => t("已生效", "Settings applied").into(),
        ApplyState::Failed(error) => match error {
            Some(error) => format!("{} · {error}", t("应用失败", "Apply failed")),
            None => t("应用失败", "Apply failed").into(),
        },
    }
}

pub(super) fn conflict_details(
    draft: &ConfigDraft,
    language: Language,
    palette: Palette,
) -> Option<Div> {
    let conflict = draft.conflict()?;
    let t = |zh, en| language.text(zh, en);
    let display = |value: Option<&Value>, secret| match secret {
        Some(true) => t("已设置", "Set").to_owned(),
        Some(false) => t("未设置", "Unset").to_owned(),
        None => value
            .map(Value::to_string)
            .unwrap_or_else(|| t("默认", "Default").to_owned()),
    };
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_color(palette.amber)
            .child(t("设置已在其他入口修改", "Settings changed elsewhere"))
            .children(conflict.fields.iter().map(|key| {
                let current = display(conflict.value(key), conflict.secret_is_set(key));
                let edit = display(draft.value(key), draft.secret_is_set(key));
                div().child(format!(
                    "{key} · {} {current} · {} {edit}",
                    t("当前", "Current"),
                    t("草稿", "Draft")
                ))
            })),
    )
}

#[derive(Clone, Copy)]
enum FieldKind {
    Text,
    NullableText,
    Number,
    NullableNumber,
    NullableDecimal,
    Words,
    Secret,
}

#[derive(Clone, Copy)]
struct Field {
    key: &'static str,
    zh: &'static str,
    en: &'static str,
    kind: FieldKind,
}

const fn field(key: &'static str, zh: &'static str, en: &'static str, kind: FieldKind) -> Field {
    Field { key, zh, en, kind }
}

use FieldKind::{NullableDecimal, NullableNumber, NullableText, Number, Secret, Text, Words};

const BACKEND_FIELDS: [Field; 2] = [
    field(
        "asr.local_model_dir",
        "流式模型目录",
        "Streaming model directory",
        NullableText,
    ),
    field(
        "asr.batch_model_dir",
        "批量模型目录",
        "Batch model directory",
        NullableText,
    ),
];
const LOCAL_FIELDS: [Field; 4] = [
    field("local.num_threads", "线程", "Threads", Number),
    field(
        "local.partial_interval_ms",
        "出字间隔（毫秒）",
        "Preview interval (ms)",
        Number,
    ),
    field(
        "local.max_segment_seconds",
        "单句上限（秒）",
        "Maximum segment (seconds)",
        NullableDecimal,
    ),
    field(
        "local.hotwords",
        "热词（每行一项）",
        "Hotwords (one per line)",
        Words,
    ),
];
const CLOUD_FIELDS: [Field; 6] = [
    field("cloud.api_key", "API Key", "API key", Secret),
    field("cloud.realtime_model", "实时模型", "Realtime model", Text),
    field(
        "cloud.realtime_endpoint",
        "实时接口",
        "Realtime endpoint",
        Text,
    ),
    field("cloud.model", "批量模型", "Batch model", Text),
    field("cloud.base_url", "批量接口", "Batch endpoint", Text),
    field(
        "cloud.timeout_seconds",
        "超时（秒）",
        "Timeout (seconds)",
        Number,
    ),
];
const DOUBAO_FIELDS: [Field; 7] = [
    field("doubao.api_key", "APP Key", "APP key", Secret),
    field("doubao.app_key", "App ID", "App ID", Text),
    field("doubao.access_key", "Access Token", "Access token", Secret),
    field("doubao.resource_id", "资源 ID", "Resource ID", Text),
    field("doubao.endpoint", "接口地址", "Endpoint", Text),
    field(
        "doubao.end_window_size",
        "断句静音（毫秒）",
        "Sentence-end silence (ms)",
        NullableNumber,
    ),
    field(
        "doubao.hotwords",
        "热词（每行一项）",
        "Hotwords (one per line)",
        Words,
    ),
];

impl FieldKind {
    fn parse(self, text: &str) -> Option<Value> {
        let trimmed = text.trim();
        match self {
            Text | Secret => Some(json!(text)),
            NullableText if trimmed.is_empty() => Some(Value::Null),
            NullableText => Some(json!(text)),
            NullableNumber | NullableDecimal if trimmed.is_empty() => Some(Value::Null),
            Number | NullableNumber => trimmed.parse::<i64>().ok().map(Value::from),
            NullableDecimal => trimmed
                .parse()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number),
            Words => Some(json!(
                text.lines()
                    .map(str::trim)
                    .filter(|word| !word.is_empty())
                    .collect::<Vec<_>>()
            )),
        }
    }

    fn display(self, draft: &ConfigDraft, key: &str) -> String {
        let Some(value) = draft.value(key) else {
            return String::new();
        };
        match self {
            Number | NullableNumber | NullableDecimal => value
                .as_number()
                .map(ToString::to_string)
                .unwrap_or_default(),
            Words => value
                .as_array()
                .map(|words| {
                    words
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default(),
            _ => value.as_str().unwrap_or_default().to_owned(),
        }
    }
}

pub struct EnginePage {
    console: ConsoleClient,
    palette: Palette,
    language: Language,
    runtime: RuntimeState,
    report_version: u64,
    apply_report: Value,
    draft: Option<ConfigDraft>,
    inputs: BTreeMap<&'static str, Entity<TextInput>>,
    subscriptions: Vec<Subscription>,
    invalid: BTreeSet<&'static str>,
    loading_config: bool,
    applying: bool,
    restoring: bool,
    confirm_restore: bool,
    models: Vec<Model>,
    loading_models: bool,
    poll: Option<gpui::Task<()>>,
    model_action: Option<String>,
    confirm_remove: Option<String>,
    language_filter: Option<String>,
    device_filter: Option<&'static str>,
    importing: bool,
    exporting: bool,
    config_message: Option<String>,
    config_error: Option<String>,
    models_message: Option<String>,
    models_error: Option<String>,
    catalog_error: Option<String>,
    export_message: Option<String>,
}

impl EnginePage {
    pub fn new(console: ConsoleClient, palette: Palette, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            console,
            palette,
            language: Language::Chinese,
            runtime: RuntimeState::default(),
            report_version: 0,
            apply_report: Value::Null,
            draft: None,
            inputs: BTreeMap::new(),
            subscriptions: Vec::new(),
            invalid: BTreeSet::new(),
            loading_config: false,
            applying: false,
            restoring: false,
            confirm_restore: false,
            models: Vec::new(),
            loading_models: false,
            poll: None,
            model_action: None,
            confirm_remove: None,
            language_filter: None,
            device_filter: None,
            importing: false,
            exporting: false,
            config_message: None,
            config_error: None,
            models_message: None,
            models_error: None,
            catalog_error: None,
            export_message: None,
        };
        for spec in BACKEND_FIELDS
            .into_iter()
            .chain(LOCAL_FIELDS)
            .chain(CLOUD_FIELDS)
            .chain(DOUBAO_FIELDS)
        {
            let input = cx.new(|cx| {
                TextInput::new("", "", palette, cx)
                    .masked(matches!(spec.kind, Secret))
                    .multiline(matches!(spec.kind, Words))
            });
            page.subscriptions.push(cx.subscribe(
                &input,
                move |page, input, _: &TextChanged, cx| {
                    let text = input.read(cx).text();
                    if let Some(value) = spec.kind.parse(text) {
                        page.invalid.remove(spec.key);
                        page.edit(spec.key, value, cx);
                    } else {
                        page.invalid.insert(spec.key);
                        cx.notify();
                    }
                },
            ));
            page.inputs.insert(spec.key, input);
        }
        page.refresh(cx);
        page
    }

    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        self.palette = palette;
        for input in self.inputs.values() {
            input.update(cx, |input, cx| input.set_palette(palette, cx));
        }
        cx.notify();
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        cx.notify();
    }

    pub fn has_unsaved_changes(&self) -> bool {
        !self.invalid.is_empty() || self.draft.as_ref().is_some_and(ConfigDraft::is_dirty)
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_config(cx);
        self.load_models(cx);
    }

    pub fn on_event(&mut self, event: &Value, cx: &mut Context<Self>) {
        if event.is_null() {
            self.runtime.disconnect();
            self.update_apply(Value::Null);
        } else if matches!(
            event["type"].as_str(),
            Some("snapshot" | "config-apply" | "engine")
        ) && self.runtime.apply(event.clone())
        {
            let report = self
                .runtime
                .status
                .as_ref()
                .map(|status| status.config_apply.clone())
                .unwrap_or_default();
            if report != self.apply_report {
                self.update_apply(report);
            }
        } else {
            return;
        }
        cx.notify();
    }

    fn update_apply(&mut self, report: Value) {
        self.report_version += 1;
        if let Some(draft) = &mut self.draft {
            draft.update_apply(&report);
        }
        self.apply_report = report;
    }

    fn load_config(&mut self, cx: &mut Context<Self>) {
        if self.loading_config || self.restoring || self.applying || self.has_unsaved_changes() {
            return;
        }
        self.loading_config = true;
        self.config_error = None;
        let console = self.console.clone();
        let request = cx.background_spawn(async move { console.get("/api/config") });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |page, cx| {
                page.loading_config = false;
                match result {
                    Ok(value) => {
                        if let Some(mut draft) = ConfigDraft::from_config(value) {
                            draft.update_apply(&page.apply_report);
                            if page
                                .draft
                                .as_ref()
                                .is_none_or(|old| old.revision() != draft.revision())
                            {
                                page.draft = Some(draft);
                                page.sync_inputs(true, cx);
                            }
                        } else {
                            page.config_error = Some(
                                page.language
                                    .text(
                                        "配置缺少修订标识",
                                        "Configuration response has no revision",
                                    )
                                    .into(),
                            );
                        }
                    }
                    Err(error) => page.config_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn sync_inputs(&self, clear_secrets: bool, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        for spec in BACKEND_FIELDS
            .into_iter()
            .chain(LOCAL_FIELDS)
            .chain(CLOUD_FIELDS)
            .chain(DOUBAO_FIELDS)
        {
            if self.invalid.contains(spec.key) || (!clear_secrets && matches!(spec.kind, Secret)) {
                continue;
            }
            let value = spec.kind.display(draft, spec.key);
            self.inputs[spec.key].update(cx, |input, cx| input.set_text(value, cx));
        }
    }

    fn edit(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        if let Some(draft) = &mut self.draft {
            if value.is_null()
                && !matches!(
                    key,
                    "cloud.api_key" | "doubao.api_key" | "doubao.access_key"
                )
            {
                draft.discard_edit(key);
                if draft.value(key).is_some_and(|saved| !saved.is_null()) {
                    draft.edit(key, value);
                }
            } else {
                draft.edit(key, value);
            }
            self.config_message = None;
            cx.notify();
        }
    }

    fn editable(&self) -> bool {
        !self.loading_config
            && !self.restoring
            && !self.draft.as_ref().is_some_and(ConfigDraft::is_saving)
    }

    fn select_model(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        if let Some(draft) = &mut self.draft
            && let Some(model) = self
                .models
                .iter()
                .find(|model| model.id == id && model.installed && model.runnable_offline())
        {
            model.choose(draft, false);
            self.config_message = None;
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.editable() || !self.invalid.is_empty() {
            return;
        }
        let Some(request) = self.draft.as_mut().and_then(ConfigDraft::begin_save) else {
            return;
        };
        let console = self.console.clone();
        let id = request.id;
        let job = cx.background_spawn(async move {
            console.put_config_fields(&request.revision, request.fields)
        });
        self.config_error = None;
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                if let Some(draft) = &mut page.draft {
                    match draft.finish_save(id, result) {
                        SaveOutcome::Saved => {
                            page.config_message =
                                Some(page.language.text("设置已保存", "Settings saved").into());
                            page.sync_inputs(true, cx);
                        }
                        SaveOutcome::InvalidResponse => {
                            page.config_error = Some(
                                page.language
                                    .text("保存响应无效", "Invalid save response")
                                    .into(),
                            );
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

    fn resolve(&mut self, resolution: ConflictResolution, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else { return };
        let discarded_secrets = draft
            .conflict()
            .into_iter()
            .flat_map(|conflict| &conflict.fields)
            .filter(|key| draft.secret_is_set(key).is_some())
            .cloned()
            .collect::<Vec<_>>();
        if !draft.resolve_conflict(resolution) {
            return;
        }
        self.sync_inputs(false, cx);
        if matches!(resolution, ConflictResolution::UseCurrent) {
            for key in discarded_secrets {
                if let Some(input) = self.inputs.get(key.as_str()) {
                    input.update(cx, |input, cx| input.set_text("", cx));
                }
            }
        } else {
            self.save(cx);
        }
        cx.notify();
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if self.applying || self.restoring || self.loading_config {
            return;
        }
        let Some(revision) = self
            .draft
            .as_ref()
            .and_then(ConfigDraft::apply_revision)
            .map(str::to_owned)
        else {
            return;
        };
        self.applying = true;
        self.config_error = None;
        let console = self.console.clone();
        let report_version = self.report_version;
        let job = cx.background_spawn(async move {
            console.post("/api/engine/reload", Some(&json!({"revision": revision})))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                page.applying = false;
                match result {
                    Ok(mut reply)
                        if page.report_version == report_version
                            && reply["config_apply"].is_object() =>
                    {
                        page.update_apply(reply["config_apply"].take());
                    }
                    Ok(_) => {}
                    Err(error) => page.config_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn restore(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        if !self.confirm_restore
            || !self.editable()
            || self.applying
            || draft.active_revision().is_none()
        {
            return;
        }
        self.confirm_restore = false;
        self.restoring = true;
        self.config_error = None;
        let revision = draft.revision().to_owned();
        let console = self.console.clone();
        let job = cx.background_spawn(async move {
            console.post("/api/config/restore", Some(&json!({"revision": revision})))?;
            console.get("/api/config")
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                page.restoring = false;
                match result {
                    Ok(value) => {
                        if let Some(mut draft) = ConfigDraft::from_config(value) {
                            draft.update_apply(&page.apply_report);
                            page.draft = Some(draft);
                            page.invalid.clear();
                            page.sync_inputs(true, cx);
                            page.config_message = Some(
                                page.language
                                    .text("已恢复运行中的设置", "Restored running settings")
                                    .into(),
                            );
                        } else {
                            page.config_error = Some(
                                page.language
                                    .text(
                                        "配置缺少修订标识",
                                        "Configuration response has no revision",
                                    )
                                    .into(),
                            );
                        }
                    }
                    Err(error) => page.config_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn load_models(&mut self, cx: &mut Context<Self>) {
        if self.loading_models || self.model_action.is_some() || self.importing {
            return;
        }
        self.poll = None;
        self.loading_models = true;
        let console = self.console.clone();
        let job = cx.background_spawn(async move { list_models(&console) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                page.loading_models = false;
                page.accept_models(result, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn accept_models(&mut self, result: Result<Vec<Model>, ApiError>, cx: &mut Context<Self>) {
        match result {
            Ok(models) => {
                self.catalog_error = None;
                self.models = models;
            }
            Err(error) => self.catalog_error = Some(error.to_string()),
        }
        if self.models.iter().any(|model| model.installing) {
            let timer = cx.background_executor().timer(Duration::from_millis(1_500));
            self.poll = Some(cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |page, cx| {
                    if let Some(task) = page.poll.take() {
                        task.detach();
                    }
                    page.load_models(cx);
                });
            }));
        }
        cx.notify();
    }

    fn change_model_store(&mut self, id: String, remove: bool, cx: &mut Context<Self>) {
        if self.loading_models || self.model_action.is_some() || self.importing {
            return;
        }
        let Some(model) = self.models.iter().find(|model| model.id == id) else {
            return;
        };
        let permitted = if remove {
            model.installed && !model.in_use && self.confirm_remove.as_deref() == Some(&id)
        } else {
            !model.installed && !model.installing && !model.imported
        };
        if !permitted {
            return;
        }
        self.confirm_remove = None;
        self.model_action = Some(id.clone());
        self.models_error = None;
        self.models_message = None;
        let console = self.console.clone();
        let job = cx.background_spawn(async move {
            if remove {
                console.delete(&format!("/api/models/{}", encode_component(&id)))
            } else {
                install_model(&console, &id)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                page.model_action = None;
                match result {
                    Ok(_) => {
                        page.models_message = Some(
                            if remove {
                                page.language.text("模型已移除", "Model removed")
                            } else {
                                page.language.text("已请求下载", "Download requested")
                            }
                            .into(),
                        );
                    }
                    Err(error) => page.models_error = Some(error.to_string()),
                }
                page.load_models(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        if self.importing
            || self.loading_models
            || self.model_action.is_some()
            || !self.supports_gguf()
        {
            return;
        }
        self.importing = true;
        self.models_error = None;
        self.models_message = None;
        let pick = pick_files(cx, false);
        let console = self.console.clone();
        cx.spawn(async move |this, cx| {
            let result = match pick.await {
                Ok(Some(paths)) => {
                    let executor = cx.background_executor().clone();
                    executor
                        .spawn(async move {
                            let path = &paths[0];
                            let name = path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .ok_or_else(|| "The model requires a UTF-8 filename".to_owned())?;
                            if !Path::new(name)
                                .extension()
                                .is_some_and(|extension| extension.eq_ignore_ascii_case("gguf"))
                            {
                                return Err("Select a .gguf model file".into());
                            }
                            let file = File::open(path).map_err(|error| error.to_string())?;
                            let reply = console
                                .upload_file("/api/models/import", name, file)
                                .map_err(|error| error.to_string())?;
                            reply["id"]
                                .as_str()
                                .map(|id| Some(id.to_owned()))
                                .ok_or_else(|| "Import response has no model ID".into())
                        })
                        .await
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update(cx, |page, cx| {
                page.importing = false;
                match result {
                    Ok(Some(id)) => {
                        page.models_message = Some(format!(
                            "{} · {id}",
                            page.language.text("已导入", "Imported")
                        ));
                        page.load_models(cx);
                    }
                    Ok(None) => {}
                    Err(error) => page.models_error = Some(error),
                }
                if page.poll.is_none()
                    && !page.loading_models
                    && page.models.iter().any(|model| model.installing)
                {
                    page.load_models(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn supports_gguf(&self) -> bool {
        self.models
            .iter()
            .any(|model| model.kind == "gguf" && !model.devices.is_empty())
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        self.exporting = true;
        self.export_message = None;
        let console = self.console.clone();
        let job = cx.background_spawn(async move {
            let reply = console
                .get("/api/config/template")
                .map_err(|error| error.to_string())?;
            reply["toml"]
                .as_str()
                .map(|toml| toml.as_bytes().to_vec())
                .ok_or_else(|| "Invalid configuration template response".to_owned())
        });
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(toml) => {
                    let Ok(dialog) =
                        this.update(cx, |_, cx| save_file(cx, "voiceless-config.toml", toml))
                    else {
                        return;
                    };
                    dialog.await.map_err(|error| error.to_string())
                }
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |page, cx| {
                page.exporting = false;
                page.export_message = match result {
                    Ok(Some(path)) => Some(format!(
                        "{} · {}",
                        page.language.text("模板已保存", "Template saved"),
                        path.display()
                    )),
                    Ok(None) => None,
                    Err(error) => Some(error),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl EnginePage {
    fn setting_options(
        &self,
        key: &'static str,
        title: &'static str,
        options: impl IntoIterator<Item = (&'static str, &'static str)>,
        cx: &Context<Self>,
    ) -> Div {
        let selected = self
            .draft
            .as_ref()
            .map(|draft| config_text(draft, key))
            .unwrap_or_default();
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(title)
            .child(
                actions().children(options.into_iter().map(|(value, label)| {
                    let enabled = self.editable() && selected != value;
                    let label = if selected == value {
                        format!("✓ {label}")
                    } else {
                        label.to_owned()
                    };
                    action(format!("engine-{key}-{value}"), label, enabled, palette).on_click(
                        cx.listener(move |page, _, _, cx| {
                            if enabled {
                                page.edit(
                                    key,
                                    if value.is_empty() {
                                        Value::Null
                                    } else {
                                        json!(value)
                                    },
                                    cx,
                                );
                            }
                        }),
                    )
                })),
            )
    }

    fn text_fields(&self, fields: &[Field], cx: &Context<Self>) -> Div {
        let t = |zh, en| self.language.text(zh, en);
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(fields.iter().map(|field| {
                let input = &self.inputs[field.key];
                let draft = self
                    .draft
                    .as_ref()
                    .expect("settings loaded before rendering fields");
                let mut row = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(t(field.zh, field.en));
                if matches!(field.kind, Secret) {
                    let key = field.key;
                    let present = draft.secret_is_set(key).unwrap_or(false);
                    let typed = !input.read(cx).text().is_empty();
                    row = row.child(
                        actions()
                            .child(div().text_color(palette.muted).child(if present {
                                t("已设置", "Set")
                            } else {
                                t("未设置", "Unset")
                            }))
                            .child(
                                action(
                                    format!("engine-secret-{key}"),
                                    if present {
                                        t("清除", "Clear")
                                    } else {
                                        t("撤销清除", "Undo clear")
                                    },
                                    self.editable(),
                                    palette,
                                )
                                .on_click(cx.listener(
                                    move |page, _, _, cx| {
                                        if page.editable() {
                                            page.inputs[key]
                                                .update(cx, |input, cx| input.set_text("", cx));
                                            page.edit(
                                                key,
                                                if present { Value::Null } else { json!("") },
                                                cx,
                                            );
                                        }
                                    },
                                )),
                            ),
                    );
                    if !self.editable() || (!present && !typed) {
                        row = row.child(
                            div()
                                .text_color(palette.muted)
                                .child(t("凭据仅写入", "Write-only credential")),
                        );
                    }
                }
                if self.editable() {
                    row = row.child(input.clone());
                } else if !matches!(field.kind, Secret) {
                    row = row.child(
                        div()
                            .text_color(palette.muted)
                            .child(field.kind.display(draft, field.key)),
                    );
                }
                row.children(self.invalid.contains(field.key).then(|| {
                    div()
                        .text_color(palette.err)
                        .child(t("请输入有效数字", "Enter a valid number"))
                }))
            }))
    }

    fn toggle(&self, key: &'static str, label: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        let t = |zh, en| self.language.text(zh, en);
        let on = self
            .draft
            .as_ref()
            .and_then(|draft| draft.value(key))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        action(
            format!("engine-{key}"),
            format!(
                "{label} · {}",
                if on { t("开", "On") } else { t("关", "Off") }
            ),
            self.editable(),
            self.palette,
        )
        .on_click(cx.listener(move |page, _, _, cx| page.edit(key, json!(!on), cx)))
    }

    fn settings_form(&self, draft: &ConfigDraft, cx: &Context<Self>) -> Div {
        let t = |zh, en| self.language.text(zh, en);
        let palette = self.palette;
        let backend_options = BACKENDS.map(|(value, zh, en)| (value, t(zh, en)));
        let current = config_text(draft, "local.model");
        let available = self.models.iter().find(|model| model.id == current);
        let devices = [
            (DEFAULT_DEVICE, t("默认", "Default")),
            ("auto", t("自动", "Auto")),
            ("cpu", "CPU"),
            ("cuda", "CUDA"),
            ("vulkan", "Vulkan"),
        ];
        let options = devices.into_iter().filter(|(value, _)| {
            value.is_empty()
                || available.is_some_and(|model| model.devices.iter().any(|device| device == value))
        });
        let provider = config_text(draft, "local.provider");
        let stale_provider =
            !provider.is_empty() && !options.clone().any(|(value, _)| value == provider);
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                section(t("识别方式", "Recognition backends"), palette)
                    .child(self.setting_options(
                        "asr.streaming_backend",
                        t("主要后端", "Primary backend"),
                        backend_options,
                        cx,
                    ))
                    .child(self.setting_options(
                        "asr.fallback_backend",
                        t("备用后端", "Fallback backend"),
                        [("", t("不用", "None"))].into_iter().chain(backend_options),
                        cx,
                    ))
                    .child(self.setting_options(
                        "asr.batch_backend",
                        t("整段转写", "Batch transcription"),
                        [("cloud", "DashScope"), ("local", t("本地", "Local"))],
                        cx,
                    ))
                    .child(self.text_fields(&BACKEND_FIELDS, cx)),
            )
            .child(
                section(t("本地设置", "Local settings"), palette)
                    .child(format!(
                        "{} · {}",
                        t("所选模型", "Selected model"),
                        if current.is_empty() {
                            t("未选择", "None")
                        } else {
                            current
                        }
                    ))
                    .children(stale_provider.then(|| {
                        div().text_color(palette.amber).child(format!(
                            "{provider} · {}",
                            t(
                                "当前模型的设备不可用或未知",
                                "Device unavailable or unknown for this model"
                            )
                        ))
                    }))
                    .child(self.setting_options("local.provider", t("设备", "Device"), options, cx))
                    .child(self.text_fields(&LOCAL_FIELDS, cx))
                    .child(
                        actions()
                            .child(self.toggle(
                                "local.denoise",
                                t("远讲降噪", "Noise suppression"),
                                cx,
                            ))
                            .child(self.toggle(
                                "local.fast_preview",
                                t("快速预览", "Fast preview"),
                                cx,
                            )),
                    ),
            )
            .child(
                section(t("百炼", "DashScope"), palette).child(self.text_fields(&CLOUD_FIELDS, cx)),
            )
            .child(
                section(t("豆包", "Doubao"), palette)
                    .child(self.text_fields(&DOUBAO_FIELDS, cx))
                    .child(
                        actions()
                            .child(self.toggle("doubao.enable_punc", t("标点", "Punctuation"), cx))
                            .child(self.toggle(
                                "doubao.enable_itn",
                                t("数字规整", "Text normalization"),
                                cx,
                            ))
                            .child(self.toggle(
                                "doubao.enable_ddc",
                                t("语义顺滑", "Semantic smoothing"),
                                cx,
                            ))
                            .child(self.toggle(
                                "doubao.enable_nonstream",
                                t("二遍识别", "Second-pass recognition"),
                                cx,
                            )),
                    ),
            )
    }

    fn settings_actions(&self, cx: &Context<Self>) -> Div {
        let t = |zh, en| self.language.text(zh, en);
        let palette = self.palette;
        let mut panel = section(t("设置状态", "Settings status"), palette);
        if let Some(status) = &self.runtime.status {
            let engine = &status.engine;
            let recognized = BACKENDS
                .iter()
                .find(|(id, _, _)| *id == status.backend)
                .map(|(_, zh, en)| t(zh, en));
            panel =
                panel
                    .child(format!(
                        "{} · {}",
                        t("运行中的后端", "Running backend"),
                        recognized.unwrap_or(&status.backend)
                    ))
                    .children(engine["devices"]["primary"]["api"].as_str().map(|device| {
                        format!("{} · {device}", t("识别设备", "Recognition device"))
                    }))
                    .children(
                        engine["error"]
                            .as_str()
                            .map(|error| div().text_color(palette.err).child(error.to_owned())),
                    );
        }
        panel = panel
            .children(
                self.config_error
                    .as_ref()
                    .map(|error| div().text_color(palette.err).child(error.clone())),
            )
            .children(
                self.config_message
                    .as_ref()
                    .map(|message| div().text_color(palette.accent).child(message.clone())),
            );
        let Some(draft) = &self.draft else {
            return panel.child(if self.loading_config {
                t("正在读取设置", "Reading settings")
            } else {
                t("未读取到设置", "Settings unavailable")
            });
        };
        panel = panel
            .child(apply_message(draft.apply_state(), self.language))
            .children(
                draft
                    .save_error()
                    .map(|error| div().text_color(palette.err).child(error.to_owned())),
            )
            .children(conflict_details(draft, self.language, palette));
        if draft.conflict().is_some() {
            return panel.child(
                actions()
                    .child(
                        action(
                            "engine-use-current",
                            t("采用当前值", "Use current values"),
                            true,
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.resolve(ConflictResolution::UseCurrent, cx)
                        })),
                    )
                    .child(
                        action(
                            "engine-overwrite",
                            t("确认覆盖", "Confirm overwrite"),
                            true,
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.resolve(ConflictResolution::Overwrite, cx)
                        })),
                    ),
            );
        }
        let can_save = self.editable() && draft.is_dirty() && self.invalid.is_empty();
        let can_apply = !self.applying
            && !self.restoring
            && !self.loading_config
            && draft.apply_revision().is_some();
        let can_restore = !self.applying
            && self.editable()
            && matches!(
                draft.apply_state(),
                ApplyState::Pending | ApplyState::Failed(_)
            )
            && draft
                .active_revision()
                .is_some_and(|active| active != draft.revision());
        panel
            .child(
                actions()
                    .child(
                        action(
                            "engine-save",
                            if draft.is_saving() {
                                t("正在保存", "Saving")
                            } else {
                                t("保存设置", "Save settings")
                            },
                            can_save,
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| page.save(cx))),
                    )
                    .child(
                        action(
                            "engine-apply",
                            if self.applying {
                                t("正在提交", "Submitting")
                            } else {
                                t("应用已保存设置", "Apply saved settings")
                            },
                            can_apply,
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| page.apply(cx))),
                    )
                    .children(can_restore.then(|| {
                        action(
                            "engine-restore",
                            t("恢复运行中的设置", "Restore running settings"),
                            true,
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.confirm_restore = true;
                            cx.notify();
                        }))
                    })),
            )
            .children((self.confirm_restore && can_restore).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(t(
                        "将用运行中的设置替换已保存的配置，并丢弃草稿。",
                        "Restore the running settings and discard the draft?",
                    ))
                    .child(
                        actions()
                            .child(
                                action(
                                    "engine-confirm-restore",
                                    t("确认恢复", "Confirm restore"),
                                    true,
                                    palette,
                                )
                                .on_click(cx.listener(|page, _, _, cx| page.restore(cx))),
                            )
                            .child(
                                action("engine-cancel-restore", t("取消", "Cancel"), true, palette)
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.confirm_restore = false;
                                        cx.notify();
                                    })),
                            ),
                    )
            }))
    }

    fn model_row(&self, model: &Model, cx: &Context<Self>) -> Div {
        let t = |zh, en| self.language.text(zh, en);
        let palette = self.palette;
        let busy = self.loading_models || self.model_action.is_some() || self.importing;
        let selected = self
            .draft
            .as_ref()
            .is_some_and(|draft| config_text(draft, "local.model") == model.id);
        let confirm_remove = self.confirm_remove.as_deref() == Some(&model.id);
        let mut controls = actions();
        if model.installed && model.offline() {
            let id = model.id.clone();
            let enabled =
                self.draft.is_some() && self.editable() && model.runnable_offline() && !selected;
            controls = controls.child(
                action(
                    format!("model-select-{id}"),
                    if selected {
                        t("已选用", "Selected")
                    } else {
                        t("选用", "Select")
                    },
                    enabled,
                    palette,
                )
                .on_click(cx.listener(move |page, _, _, cx| page.select_model(&id, cx))),
            );
        }
        if !model.installed && !model.installing && !model.imported {
            let id = model.id.clone();
            controls =
                controls.child(
                    action(
                        format!("model-install-{id}"),
                        if model.error.is_some() {
                            t("重试", "Retry")
                        } else {
                            t("下载", "Download")
                        },
                        !busy,
                        palette,
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.change_model_store(id.clone(), false, cx)
                    })),
                );
        } else if model.installed && !confirm_remove {
            let id = model.id.clone();
            let enabled = !busy && !model.in_use;
            controls = controls.child(
                action(
                    format!("model-remove-{id}"),
                    t("移除", "Remove"),
                    enabled,
                    palette,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    if enabled {
                        page.confirm_remove = Some(id.clone());
                        cx.notify();
                    }
                })),
            );
        }
        if confirm_remove {
            let id = model.id.clone();
            controls = controls
                .child(
                    action(
                        format!("model-confirm-remove-{id}"),
                        t("确认移除", "Confirm removal"),
                        !busy && !model.in_use,
                        palette,
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.change_model_store(id.clone(), true, cx)
                    })),
                )
                .child(
                    action("model-cancel-remove", t("取消", "Cancel"), true, palette).on_click(
                        cx.listener(|page, _, _, cx| {
                            page.confirm_remove = None;
                            cx.notify();
                        }),
                    ),
                );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(10.))
            .rounded_md()
            .bg(palette.bg)
            .child(div().text_size(px(14.)).child(model.label().to_owned()))
            .child(
                div()
                    .text_color(if model.error.is_some() {
                        palette.err
                    } else {
                        palette.muted
                    })
                    .child(model.status(self.language)),
            )
            .children(
                (model.name != model.id && !model.name.is_empty())
                    .then(|| div().text_color(palette.muted).child(model.id.clone())),
            )
            .child(div().text_color(palette.muted).child(model_details(model)))
            .children((!model.license_status.is_empty()).then(|| {
                div()
                    .text_color(palette.muted)
                    .child(model.license_status.clone())
            }))
            .children(
                model
                    .progress_percent()
                    .filter(|_| model.installing)
                    .map(|percent| {
                        meter(
                            format!("model-progress-{}", model.id),
                            f32::from(percent) / 100.,
                            palette,
                        )
                    }),
            )
            .child(controls)
    }

    fn catalog(&self, cx: &Context<Self>) -> Div {
        let t = |zh, en| self.language.text(zh, en);
        let palette = self.palette;
        let busy = self.loading_models || self.model_action.is_some() || self.importing;
        let filtered = self.models.iter().filter(|model| {
            self.language_filter
                .as_ref()
                .is_none_or(|language| model.languages.contains(language))
                && match self.device_filter {
                    Some("gpu") => model.has_gpu(),
                    Some("cpu") => model.devices.iter().any(|device| device == "cpu"),
                    _ => true,
                }
        });
        let mut catalog = section(t("模型目录", "Model catalog"), palette)
            .child(
                actions()
                    .child(
                        action(
                            "engine-import",
                            if self.importing {
                                t("正在上传并校验…", "Uploading and verifying…")
                            } else {
                                t("导入 GGUF", "Import GGUF")
                            },
                            !busy && self.supports_gguf(),
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| page.import(cx))),
                    )
                    .child(
                        action(
                            "engine-refresh-models",
                            t("刷新模型", "Refresh models"),
                            !busy,
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| page.load_models(cx))),
                    ),
            )
            .children(
                self.models_message
                    .as_ref()
                    .map(|message| div().text_color(palette.accent).child(message.clone())),
            )
            .children(
                self.models_error
                    .iter()
                    .chain(self.catalog_error.iter())
                    .map(|error| div().text_color(palette.err).child(error.clone())),
            );
        if self.models.is_empty() {
            return catalog.child(if self.loading_models {
                t("正在读取模型", "Reading model catalog")
            } else {
                t("没有可显示的模型", "No models to show")
            });
        }
        let languages: BTreeSet<_> = self
            .models
            .iter()
            .flat_map(|model| &model.languages)
            .collect();
        if !languages.is_empty() {
            catalog = catalog.child(t("语言", "Language")).child(
                actions()
                    .child(
                        action(
                            "model-language-all",
                            t("全部", "All"),
                            self.language_filter.is_some(),
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.language_filter = None;
                            cx.notify();
                        })),
                    )
                    .children(languages.into_iter().map(|language| {
                        let language = language.clone();
                        action(
                            format!("model-language-{language}"),
                            language.clone(),
                            self.language_filter.as_ref() != Some(&language),
                            palette,
                        )
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.language_filter = Some(language.clone());
                            cx.notify();
                        }))
                    })),
            );
        }
        catalog
            .child(t("设备", "Device"))
            .child(
                actions().children(
                    [
                        (None, t("全部", "All")),
                        (Some("cpu"), "CPU"),
                        (Some("gpu"), "GPU"),
                    ]
                    .map(|(value, label)| {
                        action(
                            format!("model-device-{}", value.unwrap_or("all")),
                            label,
                            self.device_filter != value,
                            palette,
                        )
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.device_filter = value;
                            cx.notify();
                        }))
                    }),
                ),
            )
            .children(
                filtered
                    .clone()
                    .next()
                    .is_none()
                    .then_some(t("没有符合筛选条件的模型", "No matching models")),
            )
            .children(filtered.map(|model| self.model_row(model, cx)))
    }
}

fn model_details(model: &Model) -> String {
    let size = if model.size_bytes >= 1_073_741_824 {
        format!("{:.1} GiB", model.size_bytes as f64 / 1_073_741_824.)
    } else if model.size_bytes > 0 {
        format!("{:.1} MiB", model.size_bytes as f64 / 1_048_576.)
    } else {
        String::new()
    };
    let languages = model.languages.join(", ");
    let devices = model.devices.join(", ");
    [
        model.kind.as_str(),
        &model.version,
        &size,
        &languages,
        &devices,
    ]
    .into_iter()
    .filter(|value| !value.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

impl Render for EnginePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = |zh, en| self.language.text(zh, en);
        let palette = self.palette;
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .w_full()
            .min_w(px(0.))
            .text_size(px(13.))
            .text_color(palette.text)
            .child(
                div()
                    .text_size(px(24.))
                    .child(t("识别引擎", "Recognition engine")),
            )
            .child(
                actions()
                    .child(
                        action(
                            "engine-export",
                            t("导出设置模板", "Export settings template"),
                            !self.exporting,
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| page.export(cx))),
                    )
                    .child(
                        action(
                            "engine-refresh",
                            t("刷新设置", "Refresh settings"),
                            !self.loading_config && !self.has_unsaved_changes(),
                            palette,
                        )
                        .on_click(cx.listener(|page, _, _, cx| page.load_config(cx))),
                    ),
            )
            .children(
                self.export_message
                    .as_ref()
                    .map(|message| div().text_color(palette.muted).child(message.clone())),
            )
            .child(self.settings_actions(cx))
            .child(self.catalog(cx))
            .children(
                self.draft
                    .as_ref()
                    .map(|draft| self.settings_form(draft, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, size};

    use super::*;
    use crate::api::{
        client::Endpoint,
        fake::{Answer, FakeConsole},
    };
    use crate::theme::ThemeMode;

    #[gpui::test]
    fn model_progress_selection_save_and_apply_use_the_console(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "GET http://127.0.0.1:17853/api/config",
                    Answer::Json(
                        200,
                        json!({
                            "revision": "r1", "local": {"model": "previous", "provider": "vulkan"},
                        }),
                    ),
                ),
                (
                    "GET http://127.0.0.1:17853/api/models",
                    Answer::Json(
                        200,
                        json!([
                            {"id": "next", "name": "Local model", "kind": "sherpa", "installed": true, "devices": ["cpu"]},
                            {"id": "downloading", "name": "Downloading model", "kind": "sherpa", "installing": true, "progress": 0.42},
                            {"id": "retry", "kind": "vad", "error": "failed to download"},
                        ]),
                    ),
                ),
                (
                    "POST http://127.0.0.1:17853/api/models/retry/install",
                    Answer::Json(200, json!({"ok": true})),
                ),
                (
                    "PUT http://127.0.0.1:17853/api/config",
                    Answer::Json(
                        200,
                        json!({
                            "ok": true, "revision": "r2", "restart_engine": true, "config": {"local": {"model": "next"}},
                        }),
                    ),
                ),
                (
                    "POST http://127.0.0.1:17853/api/engine/reload",
                    Answer::Json(
                        200,
                        json!({
                            "ok": true, "config_apply": {"state": "queued", "active_revision": "r1", "target_revision": "r2"},
                        }),
                    ),
                ),
            ],
            [],
        ));
        let client = ConsoleClient::new(
            Endpoint {
                base: "http://127.0.0.1:17853".into(),
                token: "test".into(),
            },
            fake.clone(),
        );
        let (page, cx) = cx.add_window_view(|_, cx| {
            EnginePage::new(client, Palette::for_mode(ThemeMode::Dark), cx)
        });
        cx.simulate_resize(size(px(720.), px(1080.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("model-progress-downloading").is_some());
        page.read_with(cx, |page, _| {
            assert_eq!(page.models[1].progress_percent(), Some(42))
        });

        click(cx, "model-install-retry");
        click(cx, "model-select-next");
        click(cx, "engine-save");
        click(cx, "engine-apply");

        let requests = fake.seen();
        assert!(
            requests
                .iter()
                .any(|request| request.url.ends_with("/api/models/retry/install"))
        );
        let body = |path: &str| {
            let request = requests
                .iter()
                .find(|request| request.url.ends_with(path) && request.body.is_some())
                .unwrap();
            serde_json::from_str::<Value>(request.body.as_deref().unwrap()).unwrap()
        };
        assert_eq!(
            body("/api/config"),
            json!({"revision": "r1", "fields": {"local.model": "next", "local.provider": null}})
        );
        assert_eq!(body("/api/engine/reload"), json!({"revision": "r2"}));
        page.read_with(cx, |page, _| {
            assert_eq!(
                page.draft.as_ref().unwrap().apply_state(),
                ApplyState::Queued
            )
        });
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }
}
