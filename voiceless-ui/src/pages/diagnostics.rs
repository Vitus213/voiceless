use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, ClickEvent, ClipboardItem, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::client::{ApiError, ConsoleClient};
use crate::platform;
use crate::theme::Palette;
use crate::ui::{Language, TextInput, button};

const REPORT_NAME: &str = "voiceless-diagnostics.json";

#[derive(Default)]
enum Load<T> {
    #[default]
    Idle,
    Pending,
    Ready(T),
    Failed(ApiError),
}

impl<T> From<Result<T, ApiError>> for Load<T> {
    fn from(result: Result<T, ApiError>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(error) => Self::Failed(error),
        }
    }
}

#[derive(Deserialize)]
struct Check {
    name: String,
    present: bool,
    required: bool,
    detail: String,
}

#[derive(Deserialize)]
struct Logs {
    lines: Vec<String>,
}

#[derive(Deserialize)]
struct Benchmark {
    engine: String,
    mean_rtf: Option<f64>,
    mean_cer: Option<f64>,
    #[serde(rename = "results")]
    rows: Vec<ReplayRow>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ReplayRow {
    Decoded {
        audio_seconds: f64,
        decode_seconds: f64,
        rtf: f64,
        cer: f64,
        reference: String,
        text: String,
    },
    Failed {
        error: String,
    },
}

pub struct DiagnosticsPage {
    console: ConsoleClient,
    palette: Palette,
    language: Language,
    checks: Load<Vec<Check>>,
    status: Load<Value>,
    status_pending: bool,
    status_refresh_queued: bool,
    logs: Load<Logs>,
    log_scroll: ScrollHandle,
    logs_copied: bool,
    benchmark: Load<Benchmark>,
    limit: Entity<TextInput>,
    saving: bool,
    export_result: Option<Result<(), String>>,
}

impl DiagnosticsPage {
    pub fn new(console: ConsoleClient, palette: Palette, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            console,
            palette,
            language: Language::Chinese,
            checks: Load::Idle,
            status: Load::Idle,
            status_pending: false,
            status_refresh_queued: false,
            logs: Load::Idle,
            log_scroll: ScrollHandle::new(),
            logs_copied: false,
            benchmark: Load::Idle,
            limit: cx.new(|cx| TextInput::new("10", "1–50", palette, cx)),
            saving: false,
            export_result: None,
        };
        page.check_environment(cx);
        page.refresh_status(cx);
        page.refresh_logs(cx);
        page
    }

    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        self.palette = palette;
        self.limit
            .update(cx, |input, cx| input.set_palette(palette, cx));
        cx.notify();
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        cx.notify();
    }

    fn check_environment(&mut self, cx: &mut Context<Self>) {
        if matches!(self.checks, Load::Pending) {
            return;
        }
        self.checks = Load::Pending;
        self.load(
            cx,
            |console| decode(console.get("/api/doctor")),
            |page, result, _| page.checks = result.into(),
        );
    }

    pub fn refresh_status(&mut self, cx: &mut Context<Self>) {
        if self.status_pending {
            self.status_refresh_queued = true;
            return;
        }
        self.status_pending = true;
        self.load(
            cx,
            |console| console.get("/api/status"),
            |page, result, cx| {
                page.status_pending = false;
                page.status = result.into();
                if std::mem::take(&mut page.status_refresh_queued) {
                    page.refresh_status(cx);
                }
            },
        );
    }

    fn refresh_logs(&mut self, cx: &mut Context<Self>) {
        if matches!(self.logs, Load::Pending) {
            return;
        }
        self.logs = Load::Pending;
        self.logs_copied = false;
        self.load(
            cx,
            |console| decode(console.get("/api/logs")),
            |page, result, _| {
                if result.is_ok() {
                    page.log_scroll.scroll_to_bottom();
                }
                page.logs = result.into();
            },
        );
    }

    fn copy_logs(&mut self, cx: &mut Context<Self>) {
        if let Load::Ready(logs) = &self.logs
            && !logs.lines.is_empty()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(logs.lines.join("\n")));
            self.logs_copied = true;
            cx.notify();
        }
    }

    fn run_benchmark(&mut self, cx: &mut Context<Self>) {
        if matches!(self.benchmark, Load::Pending) {
            return;
        }
        let limit = self
            .limit
            .read(cx)
            .text()
            .trim()
            .parse::<i64>()
            .unwrap_or(10)
            .clamp(1, 50);
        self.benchmark = Load::Pending;
        self.load(
            cx,
            move |console| {
                decode(console.post_long("/api/benchmark", Some(&json!({ "limit": limit }))))
            },
            |page, result, _| page.benchmark = result.into(),
        );
    }

    fn load<T: Send + 'static>(
        &self,
        cx: &mut Context<Self>,
        request: impl FnOnce(ConsoleClient) -> Result<T, ApiError> + Send + 'static,
        apply: impl FnOnce(&mut Self, Result<T, ApiError>, &mut Context<Self>) + 'static,
    ) {
        let console = self.console.clone();
        let request = cx.background_spawn(async move { request(console) });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |page, cx| {
                apply(page, result, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn export_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Load::Ready(status) = &self.status else {
            return;
        };
        self.export_result = None;
        let bytes = match serde_json::to_vec_pretty(&redacted_report(status)) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.export_result = Some(Err(error.to_string()));
                cx.notify();
                return;
            }
        };
        self.saving = true;
        let save = platform::save_file(cx, REPORT_NAME, bytes);
        cx.spawn(async move |this, cx| {
            let result = save
                .await
                .map(|path| path.map(|_| ()))
                .map_err(|error| error.to_string());
            let _ = this.update(cx, |page, cx| {
                page.saving = false;
                page.export_result = result.transpose();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn action(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        run: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        button(id, label, p)
            .debug_selector(move || id.into())
            .when(enabled, |button| {
                button
                    .tab_index(0)
                    .focus(move |style| style.border_color(p.accent))
                    .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| run(page, cx)))
            })
            .border_1()
            .border_color(p.edge)
            .opacity(if enabled { 1. } else { 0.5 })
    }

    fn render_checks(&self) -> Div {
        let lang = self.language;
        let p = self.palette;
        match &self.checks {
            Load::Ready(checks) => column().children(checks.iter().map(|check| {
                let (status, color) = match (check.present, check.required) {
                    (true, _) => (lang.text("已就绪", "Ready"), p.accent),
                    (false, true) => (lang.text("缺少，必需", "Missing, required"), p.err),
                    (false, false) => (lang.text("未安装，可选", "Missing, optional"), p.muted),
                };
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        actions()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(check.name.clone()),
                            )
                            .child(div().text_color(color).child(status)),
                    )
                    .when(!check.detail.is_empty(), |row| {
                        row.child(div().text_color(p.text_2).child(check.detail.clone()))
                    })
            })),
            Load::Failed(error) => self.error(error),
            _ => div()
                .text_color(p.muted)
                .child(lang.text("正在检查环境…", "Checking environment…")),
        }
    }

    fn render_status(&self) -> Div {
        let lang = self.language;
        let p = self.palette;
        let status = match &self.status {
            Load::Ready(status) => status,
            Load::Failed(error) => return self.error(error),
            _ => {
                return div()
                    .text_color(p.muted)
                    .child(lang.text("正在读取引擎状态…", "Reading engine status…"));
            }
        };
        let recognition = Recognition::from_status(status);
        let backend_label = if status["session_id"].is_null() {
            lang.text("有效后端", "Effective backend")
        } else {
            lang.text("当前后端", "Current backend")
        };
        let mut fields = column();
        for (label, value) in [
            (
                lang.text("守护进程版本", "Daemon version"),
                status["version"].as_str(),
            ),
            (
                lang.text("配置后端", "Configured backend"),
                status["backend"].as_str(),
            ),
            (backend_label, recognition.backend),
            (
                lang.text("识别模型", "Recognition model"),
                recognition.model,
            ),
            (
                lang.text("请求设备", "Requested device"),
                recognition
                    .requested
                    .map(|device| device_label(device, lang)),
            ),
        ] {
            if let Some(value) = value {
                fields = fields.child(self.field(label, value.to_owned()));
            }
        }
        if recognition.model.is_none()
            && let Some(description) = status["engine"]["description"].as_str()
        {
            fields = fields.child(self.field(lang.text("引擎", "Engine"), description.to_owned()));
        }
        let primary = &recognition.devices["primary"];
        let preview = &recognition.devices["preview"];
        if let Some(device) = device_description(primary, lang) {
            fields = fields.child(self.field(lang.text("识别设备", "Recognition device"), device));
        } else if recognition.requested.is_some() {
            let state = if recognition.error.is_some() {
                lang.text("加载失败", "Load failed")
            } else {
                lang.text("等待加载", "Awaiting load")
            };
            fields = fields.child(self.field(lang.text("识别设备", "Recognition device"), state));
        }
        if let Some(device) = device_description(preview, lang) {
            fields = fields.child(self.field(
                lang.text("预览设备", "Preview device"),
                format!("SenseVoice · {device}"),
            ));
        }
        if let Some(reason) = primary["cpu_fallback"].as_str() {
            fields = fields.child(
                div()
                    .text_color(p.amber)
                    .child(cpu_fallback(reason, lang).to_owned()),
            );
        }
        if let Some(primary) = recognition.fallback["primary"].as_str() {
            fields = fields.child(div().text_color(p.amber).child(self.field(
                lang.text("已切换后端", "Switched backend"),
                format!("{primary} → {}", recognition.backend.unwrap_or("—")),
            )));
        }
        if let Some(reason) = recognition.fallback["reason"].as_str() {
            fields = fields.child(div().text_color(p.amber).child(reason.to_owned()));
        }
        if let Some(error) = recognition.error {
            fields = fields.child(self.error(error));
        }
        if let Some(gpus) = status["gpu"].as_array() {
            fields = fields.children(gpus.iter().filter_map(|gpu| {
                let name = gpu["name"].as_str()?;
                let used = gpu["memory_used_mib"].as_u64()?;
                let total = gpu["memory_total_mib"].as_u64()?;
                Some(self.field(name.to_owned(), format!("{used} / {total} MiB")))
            }));
        }
        fields
    }

    fn render_logs(&self) -> Div {
        let lang = self.language;
        let p = self.palette;
        match &self.logs {
            Load::Ready(logs) if logs.lines.is_empty() => div()
                .text_color(p.muted)
                .child(lang.text("暂无日志", "No logs yet")),
            Load::Ready(logs) => div().child(
                div()
                    .id("diagnostics-log-output")
                    .track_scroll(&self.log_scroll)
                    .overflow_y_scroll()
                    .h(px(186.))
                    .min_w_0()
                    .bg(p.bg)
                    .rounded(px(8.))
                    .p(px(8.))
                    .font_family("monospace")
                    .text_size(px(12.))
                    .text_color(p.text_2)
                    .child(
                        column().gap(px(0.)).children(
                            logs.lines
                                .iter()
                                .map(|line| div().min_w_0().child(line.clone())),
                        ),
                    ),
            ),
            Load::Failed(error) => self.error(error),
            _ => div()
                .text_color(p.muted)
                .child(lang.text("正在读取日志…", "Reading logs…")),
        }
    }

    fn render_benchmark(&self) -> Div {
        let lang = self.language;
        let p = self.palette;
        let result = match &self.benchmark {
            Load::Idle => return div(),
            Load::Pending => {
                return div()
                    .text_color(p.muted)
                    .child(lang.text("正在回放录音…", "Replaying recordings…"));
            }
            Load::Ready(result) if !result.rows.is_empty() => result,
            Load::Ready(_) => {
                return div()
                    .text_color(p.muted)
                    .child(lang.text("历史记录中没有保存的录音", "No saved audio in history"));
            }
            Load::Failed(error) => {
                return match error.status {
                    Some(404) if error.message == "no history records with saved audio" => self
                        .error(lang.text("历史记录中没有保存的录音", "No saved audio in history")),
                    Some(503) => column()
                        .child(self.error(lang.text(
                            "回放需要守护进程加载本地离线引擎",
                            "Replay requires the daemon to load a local offline engine",
                        )))
                        .child(div().text_color(p.text_2).child(error.to_string())),
                    _ => self.error(error),
                };
            }
        };
        let rtf = result
            .mean_rtf
            .map_or_else(|| "—".to_owned(), |value| format!("{value:.3}"));
        let cer = result.mean_cer.map_or_else(|| "—".to_owned(), percent);
        column()
            .child(self.field(
                lang.text("回放引擎", "Replay engine"),
                result.engine.clone(),
            ))
            .child(self.field(
                lang.text(
                    "平均实时率（识别耗时 ÷ 语音时长）",
                    "Mean RTF (decode time ÷ audio duration)",
                ),
                rtf,
            ))
            .child(self.field(lang.text("平均字错率", "Mean character error rate"), cer))
            .child(self.field(
                lang.text("回放条数", "Recordings replayed"),
                result.rows.len().to_string(),
            ))
            .children(result.rows.iter().map(|row| {
                let content = match row {
                    ReplayRow::Failed { error } => self.error(error),
                    ReplayRow::Decoded {
                        audio_seconds,
                        decode_seconds,
                        rtf,
                        cer,
                        reference,
                        text,
                    } => column()
                        .child(
                            actions()
                                .child(self.field(
                                    lang.text("语音时长", "Audio"),
                                    format!("{audio_seconds:.2} s"),
                                ))
                                .child(self.field(
                                    lang.text("识别耗时", "Decode"),
                                    format!("{decode_seconds:.2} s"),
                                ))
                                .child(self.field(lang.text("实时率", "RTF"), format!("{rtf:.3}")))
                                .child(self.field(lang.text("字错率", "CER"), percent(*cer))),
                        )
                        .child(
                            self.transcript(
                                lang.text("参考原文", "Reference transcript"),
                                reference,
                            ),
                        )
                        .child(self.transcript(lang.text("本次识别", "Replay transcript"), text)),
                };
                content.bg(p.card_2).rounded(px(10.)).p(px(10.))
            }))
    }

    fn field(&self, label: impl IntoElement, value: impl IntoElement) -> Div {
        actions()
            .child(div().text_color(self.palette.muted).child(label))
            .child(div().min_w_0().child(value))
    }

    fn transcript(&self, label: &'static str, text: &str) -> Div {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(div().text_color(self.palette.muted).child(label))
            .child(if text.is_empty() {
                "—".to_owned()
            } else {
                text.to_owned()
            })
    }

    fn error(&self, error: impl std::fmt::Display) -> Div {
        div()
            .min_w_0()
            .text_color(self.palette.err)
            .child(error.to_string())
    }
}

impl Render for DiagnosticsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.language;
        let p = self.palette;
        let export = self.action(
            "diagnostics-export",
            if self.saving {
                lang.text("正在导出…", "Exporting…")
            } else {
                lang.text("导出诊断", "Export diagnostics")
            },
            matches!(self.status, Load::Ready(_)) && !self.saving,
            Self::export_diagnostics,
            cx,
        );
        let doctor = self.action(
            "diagnostics-doctor",
            lang.text("重新检查", "Recheck environment"),
            !matches!(self.checks, Load::Pending),
            Self::check_environment,
            cx,
        );
        let status = self.action(
            "diagnostics-status",
            lang.text("刷新状态", "Refresh status"),
            !self.status_pending,
            Self::refresh_status,
            cx,
        );
        let refresh_logs = self.action(
            "diagnostics-logs",
            lang.text("刷新日志", "Refresh logs"),
            !matches!(self.logs, Load::Pending),
            Self::refresh_logs,
            cx,
        );
        let copy = self.action(
            "diagnostics-copy",
            lang.text("复制日志", "Copy logs"),
            matches!(&self.logs, Load::Ready(logs) if !logs.lines.is_empty()),
            Self::copy_logs,
            cx,
        );
        let benchmark = self.action(
            "diagnostics-benchmark",
            lang.text("运行回放基准", "Run replay benchmark"),
            !matches!(self.benchmark, Load::Pending),
            Self::run_benchmark,
            cx,
        );

        column()
            .gap(px(14.))
            .text_color(p.text)
            .text_size(px(13.))
            .child(
                actions()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(25.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(lang.text("诊断", "Diagnostics")),
                    )
                    .child(export),
            )
            .when_some(self.export_result.as_ref(), |page, result| {
                page.child(match result {
                    Ok(()) => div()
                        .text_color(p.accent)
                        .child(lang.text("已导出脱敏的诊断信息", "Redacted diagnostics exported")),
                    Err(error) => self.error(error),
                })
            })
            .child(section(
                lang.text("环境检查", "Environment checks"),
                p,
                actions().child(doctor),
                self.render_checks(),
            ))
            .child(section(
                lang.text("引擎与版本", "Engine and version"),
                p,
                actions().child(status),
                self.render_status(),
            ))
            .child(section(
                lang.text("后台日志", "Daemon logs"),
                p,
                actions().child(refresh_logs).child(copy),
                self.render_logs().when(self.logs_copied, |logs| {
                    logs.child(
                        div()
                            .text_color(p.accent)
                            .child(lang.text("日志已复制", "Logs copied")),
                    )
                }),
            ))
            .child(section(
                lang.text("回放基准", "Replay benchmark"),
                p,
                actions()
                    .child(
                        div()
                            .text_color(p.text_2)
                            .child(lang.text("最近录音条数", "Recent recordings")),
                    )
                    .child(div().w(px(70.)).child(self.limit.clone()))
                    .child(benchmark),
                self.render_benchmark(),
            ))
    }
}

fn column() -> Div {
    div().w_full().min_w_0().flex().flex_col().gap(px(8.))
}

fn actions() -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
}

fn section(title: &'static str, p: Palette, controls: Div, content: Div) -> Div {
    column()
        .bg(p.card)
        .border_1()
        .border_color(p.edge)
        .rounded(px(14.))
        .p(px(14.))
        .child(
            actions()
                .justify_between()
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(controls),
        )
        .child(content)
}

fn decode<T: serde::de::DeserializeOwned>(
    response: Result<Value, ApiError>,
) -> Result<T, ApiError> {
    serde_json::from_value(response?).map_err(|error| ApiError {
        status: Some(200),
        message: format!("Invalid console response ({error})"),
        body: Value::Null,
    })
}

fn percent(value: f64) -> String {
    format!("{:.1}%", value * 100.)
}

struct Recognition<'a> {
    backend: Option<&'a str>,
    model: Option<&'a str>,
    requested: Option<&'a str>,
    devices: &'a Value,
    fallback: &'a Value,
    error: Option<&'a str>,
}

impl<'a> Recognition<'a> {
    fn from_status(status: &'a Value) -> Self {
        let session = &status["session"];
        let engine = &status["engine"];
        let selection = &session["backend_selection"];
        let (source, devices) = if selection.is_object() {
            (selection, &session["devices"])
        } else {
            (engine, &engine["devices"])
        };
        let warm_backend = status["backend"]
            .as_str()
            .filter(|_| engine["loaded"] == true);
        Self {
            backend: selection["backend"].as_str().or(warm_backend),
            model: selection["model"]
                .as_str()
                .or_else(|| engine["model"].as_str()),
            requested: source["requested_device"].as_str(),
            devices,
            fallback: &selection["fallback"],
            error: session["error"]
                .as_str()
                .filter(|error| !error.is_empty())
                .or_else(|| engine["error"].as_str().filter(|error| !error.is_empty())),
        }
    }
}

fn device_label(api: &str, lang: Language) -> &str {
    match api {
        "auto" => lang.text("自动", "Automatic"),
        "cpu" => "CPU",
        "cuda" => "CUDA",
        "vulkan" => "Vulkan",
        _ => api,
    }
}

fn device_description(device: &Value, lang: Language) -> Option<String> {
    let api = device["api"].as_str()?;
    let label = if api == "other" {
        device["backend"].as_str().unwrap_or(api)
    } else {
        device_label(api, lang)
    };
    if let Some(description) = device["description"]
        .as_str()
        .filter(|description| *description != label)
    {
        Some(format!("{label} · {description}"))
    } else {
        Some(label.to_owned())
    }
}

fn cpu_fallback(reason: &str, lang: Language) -> &str {
    match reason {
        "build_without_gpu" => lang.text(
            "已回退到 CPU（当前构建未包含 CUDA 或 Vulkan）",
            "Fell back to CPU (this build has no CUDA or Vulkan engine)",
        ),
        "no_gpu_device" => lang.text(
            "已回退到 CPU（未找到有可用驱动的 GPU）",
            "Fell back to CPU (no GPU with a usable driver was found)",
        ),
        "gpu_initialization_failed" => lang.text(
            "已回退到 CPU（GPU 初始化失败）",
            "Fell back to CPU (GPU initialization failed)",
        ),
        _ => reason,
    }
}

fn redacted_report(status: &Value) -> Value {
    let recognition = Recognition::from_status(status);
    let device = |value: &Value| {
        value.is_object().then(|| {
            json!({
                "engine": value["engine"].as_str(),
                "requested": value["requested"].as_str(),
                "api": value["api"].as_str(),
                "cpu_fallback": value["cpu_fallback"].as_str(),
            })
        })
    };
    json!({
        "version": status["version"].as_str(),
        "configured_backend": status["backend"].as_str(),
        "effective_backend": recognition.backend,
        "requested_device": recognition.requested,
        "primary_device": device(&recognition.devices["primary"]),
        "preview_device": device(&recognition.devices["preview"]),
        "fallback_from": recognition.fallback["primary"].as_str(),
        "engine_error": recognition.error.is_some(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, size};
    use serde_json::json;

    use crate::api::client::Endpoint;
    use crate::api::fake::{Answer, FakeConsole};
    use crate::theme::ThemeMode;

    use super::*;

    #[gpui::test]
    async fn diagnostics_actions_use_the_daemon_console(cx: &mut TestAppContext) {
        const BASE: &str = "http://127.0.0.1:17853";
        let console = Arc::new(FakeConsole::new(
            [
                (
                    "GET http://127.0.0.1:17853/api/doctor",
                    Answer::Json(
                        200,
                        json!([
                            {"name": "pw-record", "present": true, "required": true, "detail": "available"}
                        ]),
                    ),
                ),
                (
                    "GET http://127.0.0.1:17853/api/status",
                    Answer::Json(
                        200,
                        json!({
                            "version": "0.2.1", "backend": "local-offline", "engine": {"loaded": true}
                        }),
                    ),
                ),
                (
                    "GET http://127.0.0.1:17853/api/logs",
                    Answer::Json(200, json!({"lines": ["ready", "idle"]})),
                ),
                (
                    "POST http://127.0.0.1:17853/api/benchmark",
                    Answer::Json(
                        200,
                        json!({
                            "ok": true, "engine": "sense-voice-int8", "mean_rtf": 0.25, "mean_cer": 0.5,
                            "results": [
                                {"id": "a", "audio_seconds": 2.0, "decode_seconds": 0.5, "rtf": 0.25,
                                 "reference": "hello", "text": "hallo", "cer": 0.5},
                                {"id": "b", "error": "could not read audio"}
                            ]
                        }),
                    ),
                ),
            ],
            [],
        ));
        let client = ConsoleClient::new(
            Endpoint {
                base: BASE.into(),
                token: "diagnostics-token".into(),
            },
            console.clone(),
        );
        let (page, cx) = cx.add_window_view(|_, cx| {
            DiagnosticsPage::new(client, Palette::for_mode(ThemeMode::Dark), cx)
        });
        cx.simulate_resize(size(px(760.), px(1140.)));
        cx.run_until_parked();

        let mut initial: Vec<_> = console
            .seen()
            .iter()
            .map(|request| request.url_key())
            .collect();
        initial.sort();
        assert_eq!(
            initial,
            [
                "GET http://127.0.0.1:17853/api/doctor",
                "GET http://127.0.0.1:17853/api/logs",
                "GET http://127.0.0.1:17853/api/status",
            ]
        );

        click(cx, "diagnostics-doctor");
        click(cx, "diagnostics-status");
        click(cx, "diagnostics-logs");
        click(cx, "diagnostics-copy");
        page.update(cx, |page, cx| {
            page.limit.update(cx, |input, cx| input.set_text("51", cx));
        });
        click(cx, "diagnostics-benchmark");

        let seen = console.seen();
        let actions: Vec<_> = seen[3..].iter().map(|request| request.url_key()).collect();
        assert_eq!(
            actions,
            [
                "GET http://127.0.0.1:17853/api/doctor",
                "GET http://127.0.0.1:17853/api/status",
                "GET http://127.0.0.1:17853/api/logs",
                "POST http://127.0.0.1:17853/api/benchmark",
            ]
        );
        assert_eq!(
            serde_json::from_str::<Value>(seen.last().unwrap().body.as_deref().unwrap()).unwrap(),
            json!({"limit": 50}),
        );
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().as_deref(),
            Some("ready\nidle")
        );
        page.read_with(cx, |page, _| {
            let Load::Ready(result) = &page.benchmark else {
                panic!("benchmark results missing")
            };
            assert_eq!(result.mean_rtf, Some(0.25));
            assert_eq!(result.rows.len(), 2);
            assert!(matches!(&result.rows[1], ReplayRow::Failed { .. }));
        });

        // The real save entry point opens a file chooser without another HTTP request.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _runtime = runtime.enter();
        click(cx, "diagnostics-export");
        assert!(cx.did_prompt_for_new_path());
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert_eq!(console.seen().len(), seen.len());
        page.read_with(cx, |page, _| {
            assert!(!page.saving);
            assert!(page.export_result.is_none());
        });
    }

    #[test]
    fn export_contains_only_allowlisted_status_fields() {
        let status = json!({
            "version": "0.2.1", "backend": "cloud-realtime", "api_key": "PRIVATE_KEY",
            "engine": {"loaded": false, "error": "/home/PRIVATE_PATH"},
            "gpu": [{"name": "PRIVATE_HARDWARE"}],
            "session": {
                "transcript": {"authoritative_text": "PRIVATE_TRANSCRIPT"},
                "backend_selection": {
                    "backend": "local-offline", "model": "PRIVATE_MODEL", "requested_device": "auto",
                    "fallback": {"primary": "cloud-realtime", "reason": "PRIVATE_REASON"}
                },
                "devices": {
                    "primary": {"engine": "transcribe-cpp", "requested": "auto", "api": "cpu",
                                "description": "PRIVATE_HARDWARE", "cpu_fallback": "no_gpu_device"},
                    "preview": {"engine": "sherpa-onnx", "requested": "cpu", "api": "cpu"}
                }
            }
        });
        let report = redacted_report(&status);
        assert_eq!(
            report,
            json!({
                "version": "0.2.1", "configured_backend": "cloud-realtime", "effective_backend": "local-offline",
                "requested_device": "auto", "fallback_from": "cloud-realtime", "engine_error": true,
                "primary_device": {"engine": "transcribe-cpp", "requested": "auto", "api": "cpu", "cpu_fallback": "no_gpu_device"},
                "preview_device": {"engine": "sherpa-onnx", "requested": "cpu", "api": "cpu", "cpu_fallback": null},
            })
        );
        assert!(!report.to_string().contains("PRIVATE_"));
    }

    #[test]
    fn cloud_session_does_not_show_the_warm_local_devices() {
        let status = json!({
            "backend": "local-offline",
            "engine": {"loaded": true, "requested_device": "vulkan", "devices": {"primary": {"api": "vulkan"}}},
            "session": {"backend_selection": {"backend": "cloud-realtime", "requested_device": null}, "devices": null}
        });
        let report = redacted_report(&status);
        assert_eq!(report["effective_backend"], "cloud-realtime");
        assert!(report["requested_device"].is_null());
        assert!(report["primary_device"].is_null());
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }
}
