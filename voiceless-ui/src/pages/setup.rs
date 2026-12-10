use std::time::Duration;

use gpui::{
    AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::client::{ApiError, ConsoleClient};
use crate::app::config::{ApplyState, ConfigDraft, ConflictResolution, SaveOutcome};
use crate::app::runtime::{RuntimeState, Session};
use crate::theme::Palette;
use crate::ui::{Language, TextChanged, TextInput};

use super::engine::{
    Model, action, actions, apply_message, config_text, conflict_details, install_model,
    list_models, meter, section,
};

const LOCAL_KEYS: [&str; 3] = ["asr.streaming_backend", "local.model", "local.provider"];

#[derive(Default, Deserialize)]
struct AudioDevices {
    microphones: Vec<Microphone>,
    system_default: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Microphone {
    id: String,
    label: String,
}

pub struct SetupPage {
    console: ConsoleClient,
    palette: Palette,
    language: Language,
    runtime: RuntimeState,
    apply_report: Value,
    report_version: u64,
    draft: Option<ConfigDraft>,
    audio: Option<AudioDevices>,
    models: Vec<Model>,
    visible: bool,
    loading: bool,
    applying: bool,
    preparing: bool,
    commanding: bool,
    testing_output: bool,
    prefer_offline: Option<bool>,
    offline_model: Option<String>,
    poll: Option<Task<()>>,
    armed: Option<Task<()>>,
    leave_generation: u64,
    awaiting_session: Option<u64>,
    transcript_session: Option<(String, u64)>,
    practice_step: Option<(&'static str, &'static str)>,
    result: Entity<TextInput>,
    _result_subscription: Subscription,
    request_error: Option<String>,
    load_error: Option<String>,
    output_status: Option<String>,
}

impl SetupPage {
    pub fn new(console: ConsoleClient, palette: Palette, cx: &mut Context<Self>) -> Self {
        let result = cx.new(|cx| TextInput::new("", "练习结果", palette, cx).multiline(true));
        let subscription = cx.subscribe(&result, |_, _, _: &TextChanged, cx| cx.notify());
        let mut page = Self {
            console,
            palette,
            language: Language::Chinese,
            runtime: RuntimeState::default(),
            apply_report: Value::Null,
            report_version: 0,
            draft: None,
            audio: None,
            models: Vec::new(),
            visible: true,
            loading: false,
            applying: false,
            preparing: false,
            commanding: false,
            testing_output: false,
            prefer_offline: None,
            offline_model: None,
            poll: None,
            armed: None,
            leave_generation: 0,
            awaiting_session: None,
            transcript_session: None,
            practice_step: None,
            result,
            _result_subscription: subscription,
            request_error: None,
            load_error: None,
            output_status: None,
        };
        page.load(cx);
        page
    }

    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        self.palette = palette;
        self.result
            .update(cx, |input, cx| input.set_palette(palette, cx));
        cx.notify();
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        self.result.update(cx, |input, cx| {
            input.set_hint(language.text("练习结果", "Practice result"), cx)
        });
        cx.notify();
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.draft.as_ref().is_some_and(ConfigDraft::is_dirty) || self.recognition_changed()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        self.load(cx);
    }

    pub fn on_leave(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.poll = None;
        self.leave_generation += 1;
        self.disarm(cx);
    }

    pub fn on_event(&mut self, event: &Value, cx: &mut Context<Self>) {
        if event.is_null() {
            self.runtime.disconnect();
            self.set_apply(Value::Null);
            self.armed = None;
            self.awaiting_session = None;
            cx.notify();
            return;
        }
        if matches!(
            event["type"].as_str(),
            Some("log" | "output" | "backend-selected" | "devices-loaded")
        ) {
            return;
        }
        if event["type"] == "snapshot"
            && self.runtime.status.as_ref().is_some_and(|status| {
                event["status"]["runtime_id"].as_str() != Some(&status.runtime_id)
            })
        {
            self.armed = None;
            self.awaiting_session = None;
            self.practice_step = None;
        }
        if !self.runtime.apply(event.clone()) {
            return;
        }
        if matches!(
            event["type"].as_str(),
            Some("snapshot" | "config-apply" | "engine")
        ) {
            let report = self
                .runtime
                .status
                .as_ref()
                .map(|status| status.config_apply.clone())
                .unwrap_or_default();
            if report != self.apply_report {
                self.set_apply(report);
            }
            self.default_selection();
        }
        if let Some(status) = &self.runtime.status {
            if status.state != "idle" {
                self.armed = None;
            }
            if let Some(session) = &status.session {
                if self.awaiting_session == Some(session.id) {
                    self.awaiting_session = None;
                }
                if session.practice {
                    match session.phase.as_str() {
                        "preparing" => {
                            self.practice_step =
                                Some(("麦克风启动失败", "Microphone failed to start"))
                        }
                        "recording" => {
                            self.practice_step = Some(("录音中断", "Recording interrupted"))
                        }
                        "recognizing" | "processing" => {
                            self.practice_step = Some(("识别失败", "Recognition failed"))
                        }
                        _ => {}
                    }
                    if session.phase == "completed"
                        && let Some(transcript) = &session.transcript
                        && transcript.is_final
                        && self
                            .transcript_session
                            .as_ref()
                            .is_none_or(|(instance, id)| {
                                *instance != status.runtime_id || *id != session.id
                            })
                    {
                        self.transcript_session = Some((status.runtime_id.clone(), session.id));
                        let (text, _) = transcript.display();
                        self.result
                            .update(cx, |result, cx| result.set_text(text, cx));
                    }
                }
            }
        }
        cx.notify();
    }

    fn set_apply(&mut self, report: Value) {
        self.report_version += 1;
        if let Some(draft) = &mut self.draft {
            draft.update_apply(&report);
        }
        self.apply_report = report;
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.applying || self.preparing || !self.visible {
            return;
        }
        self.poll = None;
        self.loading = true;
        let read_config = !self.has_unsaved_changes();
        let revision = self.draft.as_ref().map(|draft| draft.revision().to_owned());
        let console = self.console.clone();
        let settings = read_config.then(|| {
            let console = console.clone();
            cx.background_spawn(async move { console.get("/api/config") })
        });
        let audio_console = console.clone();
        let audio = cx.background_spawn(async move {
            serde_json::from_value::<AudioDevices>(audio_console.get("/api/desktop/audio")?)
                .map_err(|error| {
                    ApiError::not_connected(format!("Invalid microphone report: {error}"))
                })
        });
        let models = cx.background_spawn(async move { list_models(&console) });
        cx.spawn(async move |this, cx| {
            let config = match settings {
                Some(settings) => Some(settings.await),
                None => None,
            };
            let audio = audio.await;
            let models = models.await;
            let _ = this.update(cx, |page, cx| {
                page.loading = false;
                page.load_error = None;
                if let Some(config) = config
                    && !page.applying
                    && !page.has_unsaved_changes()
                    && page.draft.as_ref().map(ConfigDraft::revision) == revision.as_deref()
                {
                    match config {
                        Ok(value) => {
                            if let Some(mut draft) = ConfigDraft::from_config(value) {
                                draft.update_apply(&page.apply_report);
                                if page
                                    .draft
                                    .as_ref()
                                    .is_none_or(|old| old.revision() != draft.revision())
                                {
                                    page.draft = Some(draft);
                                }
                            } else {
                                page.load_error = Some(
                                    page.language
                                        .text(
                                            "配置缺少修订标识",
                                            "Configuration response has no revision",
                                        )
                                        .into(),
                                );
                            }
                        }
                        Err(error) => page.load_error = Some(error.to_string()),
                    }
                }
                match audio {
                    Ok(devices) => page.audio = Some(devices),
                    Err(error) => {
                        page.audio = None;
                        page.load_error = Some(error.to_string());
                    }
                }
                match models {
                    Ok(models) => page.models = models,
                    Err(error) => page.load_error = Some(error.to_string()),
                }
                page.default_selection();
                page.schedule_poll(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn schedule_poll(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        let delay = if self.models.iter().any(|model| model.installing) {
            700
        } else {
            2_500
        };
        let timer = cx.background_executor().timer(Duration::from_millis(delay));
        self.poll = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |page, cx| {
                if let Some(task) = page.poll.take() {
                    task.detach();
                }
                page.load(cx);
            });
        }));
    }

    fn default_selection(&mut self) {
        let Some(draft) = &self.draft else { return };
        if let Some(status) = &self.runtime.status {
            self.prefer_offline.get_or_insert(!status.configured);
        }
        if self.offline_model.as_ref().is_some_and(|id| {
            self.models
                .iter()
                .any(|model| model.id == *id && model.runnable_offline())
        }) {
            return;
        }
        let candidates = self.models.iter().filter(|model| model.runnable_offline());
        let saved = config_text(draft, "local.model");
        self.offline_model = candidates
            .clone()
            .find(|model| model.installed && model.id == saved)
            .or_else(|| candidates.clone().find(|model| model.installed))
            .or_else(|| {
                candidates
                    .clone()
                    .find(|model| model.id == "qwen3-asr-0.6b-gguf")
            })
            .or_else(|| {
                candidates
                    .clone()
                    .find(|model| model.id == "sense-voice-int8")
            })
            .or_else(|| candidates.clone().next())
            .map(|model| model.id.clone());
    }

    fn local_mode(&self) -> bool {
        self.prefer_offline == Some(true)
    }

    fn selected_model(&self) -> Option<&Model> {
        self.models.iter().find(|model| {
            self.offline_model.as_deref() == Some(&model.id) && model.runnable_offline()
        })
    }

    fn selected_microphone(&self) -> &str {
        self.draft
            .as_ref()
            .map(|draft| config_text(draft, "audio.source"))
            .unwrap_or_default()
    }

    fn microphone(&self) -> Option<&Microphone> {
        let audio = self.audio.as_ref()?;
        let selected = self.selected_microphone();
        let effective = if selected.is_empty() {
            audio.system_default.as_deref()?
        } else {
            selected
        };
        audio.microphones.iter().find(|mic| mic.id == effective)
    }

    fn required_models(&self) -> Vec<&str> {
        let (Some(draft), true) = (&self.draft, self.local_mode()) else {
            return Vec::new();
        };
        let mut ids = vec!["silero-vad"];
        if let Some(model) = self.selected_model() {
            ids.push(&model.id);
        }
        if draft.value("local.denoise") == Some(&Value::Bool(true)) {
            ids.push("gtcrn");
        }
        if draft.value("local.fast_preview") == Some(&Value::Bool(true))
            && !ids.contains(&"sense-voice-int8")
        {
            ids.push("sense-voice-int8");
        }
        ids
    }

    fn missing_models(&self) -> bool {
        self.local_mode()
            && (self.selected_model().is_none()
                || self.required_models().into_iter().any(|id| {
                    !self
                        .models
                        .iter()
                        .any(|model| model.id == id && model.installed && !model.installing)
                }))
    }

    fn recognition_changed(&self) -> bool {
        let (Some(draft), Some(model), true) =
            (&self.draft, self.selected_model(), self.local_mode())
        else {
            return false;
        };
        config_text(draft, "asr.streaming_backend") != "local-offline"
            || config_text(draft, "local.model") != model.id
            || model.provider_edit(draft, true).is_some()
    }

    fn backend_ready(&self) -> bool {
        let (Some(status), Some(draft)) = (&self.runtime.status, &self.draft) else {
            return false;
        };
        if self.local_mode() && status.backend != "local-offline" {
            return false;
        }
        let secret = |path| draft.secret_is_set(path) == Some(true);
        match status.backend.as_str() {
            "cloud-realtime" => secret("cloud.api_key"),
            "doubao-realtime" => {
                secret("doubao.api_key")
                    || (secret("doubao.access_key")
                        && !config_text(draft, "doubao.app_key").is_empty())
            }
            _ => status.engine["loaded"].as_bool() == Some(true),
        }
    }

    fn runtime_applying(&self) -> bool {
        matches!(
            self.apply_report["state"].as_str(),
            Some("queued" | "loading")
        )
    }

    fn ready(&self) -> bool {
        self.runtime
            .status
            .as_ref()
            .is_some_and(|status| status.state == "idle" && !status.paused)
            && !self.runtime_applying()
            && !self.applying
            && !self.preparing
            && !self.commanding
            && !self.testing_output
            && self.awaiting_session.is_none()
            && self.armed.is_none()
            && self.microphone().is_some()
            && !self.missing_models()
            && !self.has_unsaved_changes()
            && self.backend_ready()
            && self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.apply_state() == ApplyState::Applied)
    }

    fn settings_editable(&self) -> bool {
        !self.applying
            && !self.preparing
            && self.active_practice().is_none()
            && self.armed.is_none()
            && !self.commanding
            && self.awaiting_session.is_none()
    }

    fn change_mode(&mut self, offline: bool, cx: &mut Context<Self>) {
        if !self.settings_editable() {
            return;
        }
        self.prefer_offline = Some(offline);
        if !offline && let Some(draft) = &mut self.draft {
            for key in LOCAL_KEYS {
                draft.discard_edit(key);
            }
        }
        self.request_error = None;
        cx.notify();
    }

    fn select_microphone(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.settings_editable() {
            return;
        }
        if let Some(draft) = &mut self.draft {
            if id.is_empty() {
                draft.discard_edit("audio.source");
                if !config_text(draft, "audio.source").is_empty() {
                    draft.edit("audio.source", Value::Null);
                }
            } else {
                draft.edit("audio.source", json!(id));
            }
            self.request_error = None;
            cx.notify();
        }
    }

    fn prepare_models(&mut self, cx: &mut Context<Self>) {
        if !self.settings_editable()
            || self.loading
            || !self.local_mode()
            || self.selected_model().is_none()
        {
            return;
        }
        let ids: Vec<_> = self
            .required_models()
            .into_iter()
            .filter(|id| {
                self.models
                    .iter()
                    .any(|model| model.id == *id && !model.installed && !model.installing)
            })
            .map(str::to_owned)
            .collect();
        if ids.is_empty() {
            return;
        }
        self.preparing = true;
        self.request_error = None;
        let console = self.console.clone();
        let job = cx.background_spawn(async move {
            for id in ids {
                install_model(&console, &id)?;
            }
            Ok::<_, ApiError>(())
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                page.preparing = false;
                if let Err(error) = result {
                    page.request_error = Some(error.to_string());
                }
                page.load(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn can_apply(&self) -> bool {
        self.runtime.status.is_some()
            && self.settings_editable()
            && self.microphone().is_some()
            && !self.missing_models()
            && !self.runtime_applying()
            && self.draft.as_ref().is_some_and(|draft| {
                draft.conflict().is_none()
                    && !matches!(
                        draft.apply_state(),
                        ApplyState::Queued | ApplyState::Loading
                    )
                    && (self.has_unsaved_changes() || draft.apply_revision().is_some())
            })
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if !self.can_apply() {
            return;
        }
        let model = self
            .models
            .iter()
            .find(|model| self.offline_model.as_deref() == Some(&model.id));
        let Some(draft) = &mut self.draft else { return };
        if self.prefer_offline == Some(true)
            && let Some(model) = model
        {
            draft.edit("asr.streaming_backend", json!("local-offline"));
            model.choose(draft, true);
        }
        self.applying = true;
        self.request_error = None;
        if let Some(request) = draft.begin_save() {
            let id = request.id;
            let console = self.console.clone();
            let save = cx.background_spawn(async move {
                console.put_config_fields(&request.revision, request.fields)
            });
            cx.spawn(async move |this, cx| {
                let response = save.await;
                let _ = this.update(cx, |page, cx| {
                    let Some(draft) = &mut page.draft else { return };
                    match draft.finish_save(id, response) {
                        SaveOutcome::Saved => page.reload(cx),
                        outcome => {
                            page.applying = false;
                            if outcome == SaveOutcome::InvalidResponse {
                                page.request_error = Some(
                                    page.language
                                        .text("保存响应无效", "Invalid save response")
                                        .into(),
                                );
                            }
                            page.schedule_poll(cx);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.reload(cx);
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(revision) = self
            .draft
            .as_ref()
            .and_then(ConfigDraft::apply_revision)
            .map(str::to_owned)
        else {
            self.applying = false;
            self.schedule_poll(cx);
            return;
        };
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
                        page.set_apply(reply["config_apply"].take());
                    }
                    Ok(_) => {}
                    Err(error) => page.request_error = Some(error.to_string()),
                }
                page.schedule_poll(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn resolve(&mut self, resolution: ConflictResolution, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else { return };
        let recognition_conflict = draft.conflict().is_some_and(|conflict| {
            conflict
                .fields
                .iter()
                .any(|key| LOCAL_KEYS.contains(&key.as_str()))
        });
        if !draft.resolve_conflict(resolution) {
            return;
        }
        if matches!(resolution, ConflictResolution::UseCurrent) && recognition_conflict {
            self.change_mode(false, cx);
        } else if matches!(resolution, ConflictResolution::Overwrite) {
            self.apply(cx);
        }
        cx.notify();
    }

    fn active_practice(&self) -> Option<&Session> {
        let status = self.runtime.status.as_ref()?;
        status
            .session
            .as_ref()
            .filter(|session| session.practice && status.session_id == Some(session.id))
    }

    fn available_shortcut(&self) -> Option<&str> {
        let hotkey = &self.runtime.status.as_ref()?.hotkey;
        hotkey["bindings"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|binding| {
                binding["keyboards"].as_u64().unwrap_or(0) > 0
                    && matches!(
                        binding["field"].as_str(),
                        Some("key" | "hold_key" | "toggle_key" | "raw_key")
                    )
            })
            .and_then(|binding| binding["chord"].as_str())
            .or_else(|| hotkey["portal"]["trigger"].as_str())
    }

    fn practice(&mut self, arm: bool, cx: &mut Context<Self>) {
        if !self.ready() || (arm && self.available_shortcut().is_none()) {
            return;
        }
        let Some(status) = &self.runtime.status else {
            return;
        };
        let runtime = status.runtime_id.clone();
        let scope = json!({"runtime_id": runtime, "arm": arm});
        let leave_generation = self.leave_generation;
        self.commanding = true;
        self.request_error = None;
        self.output_status = None;
        let console = self.console.clone();
        let job =
            cx.background_spawn(async move { console.post("/api/session/practice", Some(&scope)) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                page.commanding = false;
                let Some(status) = page.runtime.status.as_ref().filter(|status| status.runtime_id == runtime) else { cx.notify(); return };
                match result {
                    Ok(reply) => {
                        if let Some(ms) = reply["armed_for_ms"].as_u64() {
                            if page.leave_generation != leave_generation {
                                page.request_disarm(&runtime, cx);
                            } else if status.state == "idle" {
                                let timer = cx.background_executor().timer(Duration::from_millis(ms));
                                page.armed = Some(cx.spawn(async move |this, cx| {
                                    timer.await;
                                    let _ = this.update(cx, |page, cx| {
                                        if let Some(task) = page.armed.take() { task.detach(); }
                                        page.request_error = Some(page.language.text("等待快捷键超时，请重试。", "Timed out waiting for the shortcut. Try again.").into());
                                        cx.notify();
                                    });
                                }));
                            }
                        } else if let Some(id) = reply["session_id"].as_u64()
                            && status.session.as_ref().is_none_or(|session| session.id < id)
                        {
                            page.awaiting_session = Some(id);
                        }
                    }
                    Err(error) => page.request_error = Some(error.to_string()),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn end_practice(&mut self, stop: bool, cx: &mut Context<Self>) {
        if self.commanding {
            return;
        }
        let Some(session) = self.active_practice() else {
            return;
        };
        let Some(status) = &self.runtime.status else {
            return;
        };
        if stop && status.state != "recording" {
            return;
        }
        let scope = json!({"runtime_id": status.runtime_id, "session_id": session.id});
        self.commanding = true;
        self.request_error = None;
        let path = if stop {
            "/api/session/stop"
        } else {
            "/api/session/cancel"
        };
        let console = self.console.clone();
        let job = cx.background_spawn(async move { console.post(path, Some(&scope)) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                page.commanding = false;
                if let Err(error) = result {
                    page.request_error = Some(error.to_string());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn disarm(&mut self, cx: &mut Context<Self>) {
        if self.armed.take().is_some()
            && let Some(status) = &self.runtime.status
        {
            let runtime_id = status.runtime_id.clone();
            self.request_disarm(&runtime_id, cx);
        }
    }

    fn request_disarm(&mut self, runtime_id: &str, cx: &mut Context<Self>) {
        self.commanding = true;
        let console = self.console.clone();
        let scope = json!({"runtime_id": runtime_id});
        let job = cx.background_spawn(async move {
            console.post("/api/session/disarm-practice", Some(&scope))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                page.commanding = false;
                if page.visible
                    && let Err(error) = result
                {
                    page.request_error = Some(error.to_string());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn test_output(&mut self, cx: &mut Context<Self>) {
        let text = self.result.read(cx).text();
        if !self.can_test_output(text) {
            return;
        }
        let body = json!({"text": text, "delay_ms": 3000});
        self.testing_output = true;
        self.output_status = None;
        let console = self.console.clone();
        let job = cx.background_spawn(async move { console.post("/api/inject/test", Some(&body)) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |page, cx| {
                page.testing_output = false;
                page.output_status = Some(match result {
                    Ok(reply) => delivery(&reply["injection"], page.language),
                    Err(error) => error.to_string(),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn delivery(injection: &Value, language: Language) -> String {
    let t = |zh, en| language.text(zh, en);
    let status = match injection["delivery"].as_str() {
        Some("committed") => t("目标输入框已接收文字", "The target input accepted the text"),
        Some("unconfirmed") => t(
            "已尝试发送，请检查目标输入框",
            "Send attempted. Check the target input.",
        ),
        Some("copied") => t("文字已复制到剪贴板", "Text copied to the clipboard"),
        Some("not-delivered") => t("文字未送达", "Text was not delivered"),
        _ => t("上屏测试响应无效", "Invalid typing test response"),
    };
    injection["message"]
        .as_str()
        .filter(|detail| !detail.is_empty())
        .map_or_else(|| status.into(), |detail| format!("{status} · {detail}"))
}

impl SetupPage {
    fn microphone_section(&self, cx: &Context<Self>) -> Div {
        let t = |zh, en| self.language.text(zh, en);
        let palette = self.palette;
        let selected = self.selected_microphone();
        let editable = self.draft.is_some() && self.settings_editable();
        let options = self.audio.iter().flat_map(|audio| &audio.microphones);
        let mic = self.microphone();
        let message = if let Some(mic) = mic {
            mic.label.clone()
        } else if !selected.is_empty() {
            format!(
                "{} · {selected}",
                t("所选麦克风不可用", "Selected microphone unavailable")
            )
        } else {
            self.audio
                .as_ref()
                .and_then(|audio| audio.error.clone())
                .unwrap_or_else(|| t("未找到可用麦克风", "No available microphone").into())
        };
        let level = if self.active_practice().is_some() {
            self.runtime.level
        } else {
            0.
        };
        let system = t("跟随系统默认", "Use system default");
        let system = if selected.is_empty() {
            format!("✓ {system}")
        } else {
            system.to_owned()
        };
        section(t("麦克风", "Microphone"), palette)
            .child(t("输入设备", "Input device"))
            .child(
                actions()
                    .child(
                        action(
                            "setup-system-microphone",
                            system,
                            editable && !selected.is_empty(),
                            palette,
                        )
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if !page.selected_microphone().is_empty() {
                                page.select_microphone("", cx);
                            }
                        })),
                    )
                    .children(options.map(|mic| {
                        let id = mic.id.clone();
                        let label = if selected == id {
                            format!("✓ {}", mic.label)
                        } else {
                            mic.label.clone()
                        };
                        action(
                            format!("setup-microphone-{id}"),
                            label,
                            editable && selected != id,
                            palette,
                        )
                        .on_click(
                            cx.listener(move |page, _, _, cx| page.select_microphone(&id, cx)),
                        )
                    })),
            )
            .child(
                div()
                    .text_color(if mic.is_some() {
                        palette.muted
                    } else {
                        palette.amber
                    })
                    .child(message),
            )
            .child(t("麦克风电平", "Microphone level"))
            .child(meter("setup-microphone-level", level, palette))
            .child(
                actions().child(
                    action(
                        "setup-refresh",
                        t("刷新设备", "Refresh devices"),
                        !self.loading,
                        palette,
                    )
                    .on_click(cx.listener(|page, _, _, cx| page.refresh(cx))),
                ),
            )
    }

    fn recognition_section(&self, cx: &Context<Self>) -> Div {
        let t = |zh, en| self.language.text(zh, en);
        let palette = self.palette;
        let editable = self.draft.is_some() && self.settings_editable();
        let draft = self.draft.as_ref();
        let mut card = section(t("识别", "Recognition"), palette).child(
            actions().children(
                [
                    (false, t("当前配置", "Current configuration")),
                    (true, t("本地离线", "Local offline")),
                ]
                .map(|(offline, label)| {
                    let selected = self.prefer_offline == Some(offline);
                    let label = if selected {
                        format!("✓ {label}")
                    } else {
                        label.to_owned()
                    };
                    let id = if offline {
                        "setup-use-offline"
                    } else {
                        "setup-use-current"
                    };
                    action(id, label, editable && !selected, palette)
                        .on_click(cx.listener(move |page, _, _, cx| page.change_mode(offline, cx)))
                }),
            ),
        );
        if self.local_mode() {
            let models = self.models.iter().filter(|model| model.runnable_offline());
            card = card
                .child(t("本地模型", "Local model"))
                .child(actions().children(models.clone().map(|model| {
                    let id = model.id.clone();
                    let selected = self.offline_model.as_deref() == Some(&id);
                    let label = if selected {
                        format!("✓ {}", model.label())
                    } else {
                        model.label().to_owned()
                    };
                    action(
                        format!("setup-model-{id}"),
                        label,
                        editable && !selected,
                        palette,
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if page.settings_editable() && page.offline_model.as_deref() != Some(&id) {
                            if let Some(draft) = &mut page.draft {
                                for key in LOCAL_KEYS {
                                    draft.discard_edit(key);
                                }
                            }
                            page.offline_model = Some(id.clone());
                            page.request_error = None;
                            cx.notify();
                        }
                    }))
                })))
                .children(
                    models
                        .clone()
                        .next()
                        .is_none()
                        .then_some(t("没有可运行的本地模型", "No supported local models")),
                );
            let required = self.required_models();
            let dependencies: Vec<_> = required
                .iter()
                .map(|id| (*id, self.models.iter().find(|model| model.id == *id)))
                .collect();
            let waiting = dependencies
                .iter()
                .any(|(_, model)| model.is_some_and(|model| model.installing));
            let failed = dependencies
                .iter()
                .any(|(_, model)| model.is_some_and(|model| model.error.is_some()));
            card = card.children(dependencies.into_iter().map(|(id, model)| {
                let Some(model) = model else {
                    return div().text_color(palette.amber).child(format!(
                        "{id} · {}",
                        t("模型目录中缺失", "Missing from catalog")
                    ));
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .text_color(if model.error.is_some() {
                        palette.err
                    } else {
                        palette.muted
                    })
                    .child(format!(
                        "{} · {}",
                        model.label(),
                        model.status(self.language)
                    ))
                    .children(model.progress_percent().filter(|_| model.installing).map(
                        |percent| {
                            meter(
                                format!("setup-progress-{id}"),
                                f32::from(percent) / 100.,
                                palette,
                            )
                        },
                    ))
            }));
            if self.missing_models() {
                card = card.child(
                    actions().child(
                        action(
                            "setup-prepare",
                            if failed {
                                t("重试下载", "Retry download")
                            } else {
                                t("准备模型", "Prepare models")
                            },
                            editable
                                && !self.loading
                                && !waiting
                                && self.selected_model().is_some(),
                            palette,
                        )
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if !waiting {
                                page.prepare_models(cx);
                            }
                        })),
                    ),
                );
            }
        }
        let message = if self.has_unsaved_changes() && !self.missing_models() {
            t(
                "应用设置后可开始试说",
                "Apply settings before starting practice",
            )
            .to_owned()
        } else if let Some(draft) = draft {
            apply_message(draft.apply_state(), self.language)
        } else {
            t("等待读取配置", "Waiting for configuration").to_owned()
        };
        card = card.child(div().text_color(palette.muted).child(message));
        if let Some(draft) = draft {
            card = card
                .children(
                    draft
                        .save_error()
                        .map(|error| div().text_color(palette.err).child(error.to_owned())),
                )
                .children(conflict_details(draft, self.language, palette));
            if draft.conflict().is_some() {
                return card.child(
                    actions()
                        .child(
                            action(
                                "setup-use-current-settings",
                                t("采用当前值", "Use current values"),
                                editable,
                                palette,
                            )
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    if editable {
                                        page.resolve(ConflictResolution::UseCurrent, cx);
                                    }
                                },
                            )),
                        )
                        .child(
                            action(
                                "setup-overwrite-settings",
                                t("确认覆盖", "Confirm overwrite"),
                                editable,
                                palette,
                            )
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    if editable {
                                        page.resolve(ConflictResolution::Overwrite, cx);
                                    }
                                },
                            )),
                        ),
                );
            }
        }
        card.child(
            actions().child(
                action(
                    "setup-apply",
                    if self.applying {
                        t("正在提交设置", "Submitting settings")
                    } else {
                        t("应用设置", "Apply settings")
                    },
                    self.can_apply(),
                    palette,
                )
                .on_click(cx.listener(|page, _, _, cx| page.apply(cx))),
            ),
        )
    }

    fn can_test_output(&self, text: &str) -> bool {
        !self.testing_output
            && !text.trim().is_empty()
            && self.active_practice().is_none()
            && !self.commanding
            && self.armed.is_none()
            && self.awaiting_session.is_none()
    }

    fn practice_section(&self, cx: &Context<Self>) -> Div {
        let t = |zh, en| self.language.text(zh, en);
        let palette = self.palette;
        let mut controls = actions()
            .child(
                action(
                    "setup-practice",
                    t("开始试说", "Start practice"),
                    self.ready(),
                    palette,
                )
                .on_click(cx.listener(|page, _, _, cx| page.practice(false, cx))),
            )
            .child(
                action(
                    "setup-arm",
                    t("用快捷键试说", "Practice with shortcut"),
                    self.ready() && self.available_shortcut().is_some(),
                    palette,
                )
                .on_click(cx.listener(|page, _, _, cx| page.practice(true, cx))),
            );
        if self.armed.is_some() {
            controls = controls.child(
                action(
                    "setup-disarm",
                    t("取消等待", "Cancel shortcut wait"),
                    true,
                    palette,
                )
                .on_click(cx.listener(|page, _, _, cx| page.disarm(cx))),
            );
        }
        if self.active_practice().is_some() {
            controls = controls
                .child(
                    action(
                        "setup-stop",
                        t("完成试说", "Finish practice"),
                        !self.commanding
                            && self
                                .runtime
                                .status
                                .as_ref()
                                .is_some_and(|status| status.state == "recording"),
                        palette,
                    )
                    .on_click(cx.listener(|page, _, _, cx| page.end_practice(true, cx))),
                )
                .child(
                    action(
                        "setup-cancel",
                        t("取消试说", "Cancel practice"),
                        !self.commanding,
                        palette,
                    )
                    .on_click(cx.listener(|page, _, _, cx| page.end_practice(false, cx))),
                );
        }
        let status = self.runtime.status.as_ref();
        let session = status
            .and_then(|status| status.session.as_ref())
            .filter(|session| session.practice);
        let progress = if status.is_none() {
            t("等待连接守护进程", "Waiting for daemon connection").to_owned()
        } else if status.is_some_and(|status| status.paused) {
            t(
                "听写已暂停，请先继续",
                "Dictation is paused. Resume to practice.",
            )
            .to_owned()
        } else if self.armed.is_some() {
            t(
                "现在按下快捷键开始试说",
                "Press the shortcut now to start practice",
            )
            .to_owned()
        } else if self.awaiting_session.is_some() {
            t("正在准备麦克风", "Preparing the microphone").to_owned()
        } else if let Some(session) = session {
            match session.phase.as_str() {
                "preparing" => t("正在准备麦克风", "Preparing the microphone").into(),
                "recording" => t("正在聆听", "Listening").into(),
                "completed" => t("试说完成", "Practice complete").into(),
                "cancelled" => t("已取消", "Cancelled").into(),
                "no-speech" => t(
                    "没有识别到语音，请再试一次",
                    "No speech detected. Try again.",
                )
                .into(),
                "failed" => {
                    let (zh, en) = self
                        .practice_step
                        .unwrap_or(("试说失败", "Practice failed"));
                    let message = t(zh, en);
                    session
                        .error
                        .as_ref()
                        .map_or_else(|| message.into(), |error| format!("{message} · {error}"))
                }
                _ => t("正在识别", "Recognizing").into(),
            }
        } else if !self.backend_ready() {
            status
                .and_then(|status| status.engine["error"].as_str())
                .unwrap_or_else(|| t("识别尚未就绪", "Recognition is not ready"))
                .into()
        } else if self.ready() {
            t("试着说一句话", "Try saying a short sentence").into()
        } else {
            String::new()
        };
        let transcript = self
            .active_practice()
            .and_then(|session| session.transcript.as_ref())
            .filter(|transcript| !transcript.is_final);
        section(t("练习", "Practice"), palette)
            .child(
                div()
                    .text_color(palette.muted)
                    .child(self.available_shortcut().map_or_else(
                        || t("没有可用的听写快捷键", "No dictation shortcut available").to_owned(),
                        |shortcut| format!("{} · {shortcut}", t("快捷键", "Shortcut")),
                    )),
            )
            .child(controls)
            .children((!progress.is_empty()).then(|| {
                div()
                    .text_color(
                        if session.is_some_and(|session| session.phase == "failed") {
                            palette.err
                        } else {
                            palette.muted
                        },
                    )
                    .child(progress)
            }))
            .children(transcript.map(|transcript| {
                let (mut text, partial) = transcript.display();
                text.push_str(partial);
                div().text_color(palette.muted).child(text)
            }))
            .child(t("练习结果", "Practice result"))
            .child(self.result.clone())
            .child(
                actions().child(
                    action(
                        "setup-test-output",
                        t("测试上屏", "Test typing"),
                        self.can_test_output(self.result.read(cx).text()),
                        palette,
                    )
                    .on_click(cx.listener(|page, _, _, cx| page.test_output(cx))),
                ),
            )
            .children(self.testing_output.then_some(t(
                "请在 3 秒内切换到目标输入框",
                "Focus the target input within 3 seconds",
            )))
            .children(self.output_status.clone())
    }
}

impl Render for SetupPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .w_full()
            .min_w(px(0.))
            .text_size(px(13.))
            .text_color(p.text)
            .child(
                div()
                    .text_size(px(24.))
                    .child(self.language.text("首次试说", "First phrase")),
            )
            .children(
                self.load_error
                    .iter()
                    .chain(self.request_error.iter())
                    .map(|error| div().text_color(p.err).child(error.clone())),
            )
            .child(self.microphone_section(cx))
            .child(self.recognition_section(cx))
            .child(self.practice_section(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{Modifiers, TestAppContext, size};

    use super::*;
    use crate::api::{
        client::Endpoint,
        fake::{Answer, FakeConsole},
    };
    use crate::theme::ThemeMode;

    #[gpui::test]
    fn practice_waits_for_applied_settings_and_a_microphone(cx: &mut TestAppContext) {
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "GET http://127.0.0.1:17853/api/config",
                    Answer::Json(
                        200,
                        json!({
                            "revision": "r2", "audio": {}, "local": {"model": "sense-voice-int8"},
                        }),
                    ),
                ),
                (
                    "GET http://127.0.0.1:17853/api/desktop/audio",
                    Answer::Json(
                        200,
                        json!({
                            "microphones": [{"id": "mic", "label": "Microphone"}], "system_default": "mic",
                        }),
                    ),
                ),
                (
                    "GET http://127.0.0.1:17853/api/models",
                    Answer::Json(200, json!([])),
                ),
                (
                    "POST http://127.0.0.1:17853/api/session/practice",
                    Answer::Json(200, json!({"ok": true, "session_id": 1})),
                ),
                (
                    "POST http://127.0.0.1:17853/api/inject/test",
                    Answer::Json(
                        200,
                        json!({"ok": true, "injection": {"delivery": "unconfirmed"}}),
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
            SetupPage::new(client, Palette::for_mode(ThemeMode::Dark), cx)
        });
        cx.simulate_resize(size(px(720.), px(1080.)));
        cx.run_until_parked();

        let snapshot = |revision: &str| {
            json!({
                "type": "snapshot", "status": {
                    "runtime_id": "runtime", "event_sequence": 3,
                    "state": "idle", "mode": "raw", "paused": false, "configured": true,
                    "backend": "local-offline", "engine": {"loaded": true}, "hotkey": {},
                    "config_apply": {"state": "applied", "active_revision": revision}, "last_session": null,
                }
            })
        };
        page.update(cx, |page, cx| page.on_event(&snapshot("r1"), cx));
        cx.run_until_parked();
        let bounds = cx.debug_bounds("setup-practice").expect("practice control");
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(
            !fake
                .seen()
                .iter()
                .any(|request| request.url.ends_with("/api/session/practice"))
        );

        page.update(cx, |page, cx| {
            page.on_event(&snapshot("r2"), cx);
            assert!(page.ready());
            let connected = page.audio.take();
            assert!(!page.ready());
            page.audio = connected;
            page.on_event(&Value::Null, cx);
            assert!(!page.ready());
            page.on_event(&snapshot("r2"), cx);
            assert!(page.ready());
        });
        cx.run_until_parked();
        let bounds = cx.debug_bounds("setup-practice").expect("practice control");
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        let request = fake
            .seen()
            .into_iter()
            .find(|request| request.url.ends_with("/api/session/practice"))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(request.body.as_deref().unwrap()).unwrap(),
            json!({"arm": false, "runtime_id": "runtime"})
        );

        page.update(cx, |page, cx| {
            for event in [
                json!({"type": "state", "event_sequence": 4, "state": "recording", "phase": "recording", "practice": true}),
                json!({"type": "level", "event_sequence": 5, "rms": 0.6}),
                json!({"type": "transcript", "event_sequence": 6, "transcript": {"authoritative_text": "First phrase", "is_final": true}}),
                json!({"type": "finalized", "event_sequence": 7}),
                json!({"type": "state", "event_sequence": 8, "state": "idle", "phase": "completed"}),
            ] {
                let mut event = event;
                event["runtime_id"] = json!("runtime");
                event["session_id"] = json!(1);
                page.on_event(&event, cx);
                if event["type"] == "level" { assert_eq!(page.runtime.level, 0.6); }
            }
            assert_eq!(page.result.read(cx).text(), "First phrase");
        });
        cx.run_until_parked();
        let bounds = cx
            .debug_bounds("setup-test-output")
            .expect("typing test control");
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        let request = fake
            .seen()
            .into_iter()
            .find(|request| request.url.ends_with("/api/inject/test"))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(request.body.as_deref().unwrap()).unwrap(),
            json!({"text": "First phrase", "delay_ms": 3000})
        );
    }
}
