use std::fmt::Write as _;
use std::fs::File;
use std::path::{Path, PathBuf};

use gpui::{
    AppContext as _, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};
use serde::Deserialize;
use serde_json::Value;

use crate::api::TextExport;
use crate::api::client::{ApiError, ConsoleClient, encode_component as component};
use crate::api::models::{Model, cloud_model, installed_models};
use crate::platform::pick_files;
use crate::theme::Palette;
use crate::ui::{Language, button};

const EXPORT_FORMATS: [&str; 4] = ["txt", "json", "srt", "vtt"];

fn job_path(id: &str) -> String {
    format!("/api/jobs/{}", component(id))
}

fn reselection_path(id: &str) -> String {
    format!("{}/reselect", job_path(id))
}

fn export_job(console: &ConsoleClient, id: &str, format: &str) -> Result<TextExport, ApiError> {
    console.get(&format!("{}/export/{format}", job_path(id)))
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Destination {
    Local,
    Cloud,
}

impl Destination {
    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Local => language.text("本地转写", "Local transcription"),
            Self::Cloud => language.text("云端转写", "Cloud transcription"),
        }
    }
}

fn submission_path(
    name: &str,
    model: &str,
    destination: Destination,
    language: &str,
    consent: bool,
) -> Option<String> {
    let cloud = destination == Destination::Cloud;
    if model.trim().is_empty() || (cloud && !consent) {
        return None;
    }
    let transport = if cloud { "cloud" } else { "local" };
    let mut path = format!(
        "/api/jobs?name={}&model={}&transport={transport}&cloud_authorized={cloud}",
        component(name),
        component(model)
    );
    if !cloud && language != "auto" {
        let _ = write!(path, "&language={}", component(language));
    }
    Some(path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JobCommand {
    Pause,
    Resume,
    Cancel,
    Retry,
    Remove,
}

impl JobCommand {
    fn verb(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Cancel => "cancel",
            Self::Retry => "retry",
            Self::Remove => "remove",
        }
    }

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Pause => language.text("暂停", "Pause"),
            Self::Resume => language.text("继续", "Resume"),
            Self::Cancel => language.text("取消转写", "Cancel transcription"),
            Self::Retry => language.text("重试", "Retry"),
            Self::Remove => language.text("移除任务", "Remove job"),
        }
    }

    fn send(self, console: &ConsoleClient, id: &str) -> Result<Value, ApiError> {
        let path = job_path(id);
        if self == Self::Remove {
            console.delete(&path)
        } else {
            console.post(&format!("{path}/{}", self.verb()), None)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum JobStatus {
    Queued,
    Running,
    Paused,
    Cancelled,
    Completed,
    Failed,
}

impl JobStatus {
    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Queued => language.text("排队中", "Queued"),
            Self::Running => language.text("正在转写", "Transcribing"),
            Self::Paused => language.text("已暂停", "Paused"),
            Self::Cancelled => language.text("已取消", "Cancelled"),
            Self::Completed => language.text("已完成", "Completed"),
            Self::Failed => language.text("转写失败", "Transcription failed"),
        }
    }
}

#[derive(Deserialize)]
struct Job {
    id: String,
    status: JobStatus,
    activity: Option<String>,
    input: JobInput,
    progress: JobProgress,
    model: String,
    language: String,
    transport: Destination,
    error: Option<JobFailure>,
}

impl Job {
    fn commands(&self) -> &[JobCommand] {
        use JobCommand::{Cancel, Pause, Remove, Resume, Retry};
        match self.status {
            JobStatus::Queued | JobStatus::Running => &[Pause, Cancel],
            JobStatus::Paused => &[Resume, Cancel, Remove],
            JobStatus::Cancelled => &[Retry, Remove],
            JobStatus::Failed if !self.has_error("cloud-not-authorized") => &[Retry, Remove],
            JobStatus::Failed | JobStatus::Completed => &[Remove],
        }
    }

    fn has_error(&self, code: &str) -> bool {
        self.error.as_ref().is_some_and(|error| error.code == code)
    }

    fn can_reselect(&self) -> bool {
        self.error.as_ref().is_some_and(|error| {
            matches!(
                error.code.as_str(),
                "source-unavailable"
                    | "source-mismatch"
                    | "unreadable"
                    | "corrupt"
                    | "unsupported"
                    | "no-audio"
            )
        })
    }

    fn has_result(&self) -> bool {
        self.progress.segments > 0 || self.status == JobStatus::Completed
    }
}

#[derive(Deserialize)]
struct JobInput {
    name: String,
}

#[derive(Deserialize)]
struct JobProgress {
    position_seconds: f64,
    fraction: Option<f64>,
    segments: usize,
}

#[derive(Deserialize)]
struct JobFailure {
    code: String,
    message: String,
    remedy: Option<String>,
}

#[derive(Deserialize)]
struct JobList {
    jobs: Vec<Job>,
    native_formats: String,
    additional_formats: Option<String>,
    max_upload_bytes: u64,
}

#[derive(Deserialize)]
struct Segment {
    start: u64,
    end: u64,
    text: std::sync::Arc<str>,
}

#[derive(Deserialize)]
struct JobResult {
    segments: Vec<Segment>,
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn upload(
    console: &ConsoleClient,
    path: &Path,
    route: &str,
    name: &str,
    limit: u64,
) -> Result<(), String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > limit {
        return Err(format!(
            "Choose a non-empty media file up to {limit} bytes."
        ));
    }
    console
        .upload_file(route, name, file)
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn media_stamp(samples: u64) -> String {
    let seconds = samples / 16_000;
    let hundredths = samples % 16_000 / 160;
    format!("{}:{:02}.{hundredths:02}", seconds / 60, seconds % 60)
}

pub struct JobsPage {
    console: ConsoleClient,
    palette: Palette,
    language: Language,
    list: Option<JobList>,
    list_error: Option<String>,
    catalog_error: Option<String>,
    models: Vec<Model>,
    cloud_model: String,
    model: String,
    recognition_language: String,
    destination: Destination,
    consent: bool,
    files: Vec<PathBuf>,
    transfer: Option<String>,
    operation_message: Option<String>,
    operation_errors: Vec<String>,
    selected: Option<String>,
    result: Option<JobResult>,
    result_offset: usize,
    result_error: Option<String>,
    result_generation: u64,
    refreshing: bool,
    refresh_again: bool,
    catalog_loading: bool,
    busy: bool,
    confirm_remove: Option<String>,
}

impl JobsPage {
    pub fn new(console: ConsoleClient, palette: Palette, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            console,
            palette,
            language: Language::Chinese,
            list: None,
            list_error: None,
            catalog_error: None,
            models: Vec::new(),
            cloud_model: String::new(),
            model: String::new(),
            recognition_language: "auto".into(),
            destination: Destination::Local,
            consent: false,
            files: Vec::new(),
            transfer: None,
            operation_message: None,
            operation_errors: Vec::new(),
            selected: None,
            result: None,
            result_offset: 0,
            result_error: None,
            result_generation: 0,
            refreshing: false,
            refresh_again: false,
            catalog_loading: false,
            busy: false,
            confirm_remove: None,
        };
        page.refresh(cx);
        page.load_catalog(cx);
        page
    }

    pub fn poll(&mut self, cx: &mut Context<Self>) {
        if !self.refreshing {
            self.refresh(cx);
        }
    }

    pub fn set_style(&mut self, palette: Palette, language: Language, cx: &mut Context<Self>) {
        self.palette = palette;
        self.language = language;
        cx.notify();
    }

    pub fn on_event(&mut self, event: &Value, cx: &mut Context<Self>) {
        match event["type"].as_str() {
            Some("snapshot" | "meeting") => self.refresh(cx),
            Some("config-apply" | "engine") => self.load_catalog(cx),
            _ => {}
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.refreshing = true;
        let console = self.console.clone();
        crate::ui::request(
            cx,
            move || console.get::<JobList>("/api/jobs"),
            move |page, reply, cx| {
                page.refreshing = false;
                match reply {
                    Ok(list) => {
                        if let Some(id) = page.selected.clone() {
                            let lookup = |jobs: &JobList| {
                                jobs.jobs
                                    .iter()
                                    .find(|job| job.id == id)
                                    .map(|job| (job.status, job.progress.segments))
                            };
                            if lookup(&list).is_none() {
                                page.clear_result();
                            } else if page.list.as_ref().and_then(lookup) != lookup(&list) {
                                page.show_result(id, cx);
                            }
                        }
                        page.list = Some(list);
                        page.list_error = None;
                    }
                    Err(error) => page.list_error = Some(error.to_string()),
                }
                if std::mem::take(&mut page.refresh_again) {
                    page.refresh(cx);
                }
            },
        );
    }

    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        if self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        let console = self.console.clone();
        let models_console = console.clone();
        let models = cx.background_spawn(async move { installed_models(&models_console) });
        let config = cx.background_spawn(async move { cloud_model(&console) });
        cx.spawn(async move |this, cx| {
            let models = models.await;
            let config = config.await;
            let _ = this.update(cx, |page, cx| {
                page.catalog_loading = false;
                let mut errors = Vec::new();
                match models {
                    Ok(models) => {
                        page.models = models;
                        if !page.models.iter().any(|model| model.id == page.model) {
                            page.model = page
                                .models
                                .first()
                                .map_or(String::new(), |model| model.id.clone());
                            page.recognition_language = "auto".into();
                        }
                    }
                    Err(error) => errors.push(error.to_string()),
                }
                match config {
                    Ok(model) => {
                        if page.cloud_model != model {
                            page.cloud_model = model;
                            page.consent = false;
                        }
                    }
                    Err(error) => errors.push(error.to_string()),
                }
                page.catalog_error = (!errors.is_empty()).then(|| errors.join(" · "));
                cx.notify();
            });
        })
        .detach();
    }

    fn languages(&self) -> &[String] {
        if self.destination == Destination::Local && self.model == "sense-voice-int8" {
            self.models
                .iter()
                .find(|model| model.id == self.model)
                .map_or(&[], |model| model.languages.as_slice())
        } else {
            &[]
        }
    }

    fn clear_operation(&mut self) {
        self.operation_message = None;
        self.operation_errors.clear();
    }

    fn select_files(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let picker = pick_files(cx, true);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(Some(files)) => {
                        page.clear_operation();
                        page.files = files;
                        page.consent = false;
                    }
                    Ok(None) => {}
                    Err(error) => page.operation_errors.push(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(limit) = self
            .list
            .as_ref()
            .filter(|_| self.list_error.is_none())
            .map(|list| list.max_upload_bytes)
        else {
            return;
        };
        if self.busy || self.files.is_empty() {
            return;
        }
        let cloud = self.destination == Destination::Cloud;
        let model = if cloud {
            &self.cloud_model
        } else {
            &self.model
        };
        let requests: Vec<_> = self
            .files
            .iter()
            .map(|file| {
                let name = file_name(file);
                let path = submission_path(
                    &name,
                    model,
                    self.destination,
                    &self.recognition_language,
                    self.consent,
                )?;
                Some((file.clone(), name, path))
            })
            .collect::<Option<_>>()
            .unwrap_or_default();
        if requests.is_empty() {
            return;
        }
        self.busy = true;
        self.consent = false;
        self.clear_operation();
        let console = self.console.clone();
        let executor = cx.background_executor().clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut failures = Vec::new();
            let mut queued = 0;
            let total = requests.len();
            for (index, (file, name, path)) in requests.into_iter().enumerate() {
                if this
                    .update(cx, |page, cx| {
                        page.transfer = Some(format!("{}/{total} · {name}", index + 1));
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                let result = executor
                    .spawn({
                        let (console, file, name) = (console.clone(), file.clone(), name.clone());
                        async move { upload(&console, &file, &path, &name, limit) }
                    })
                    .await;
                match result {
                    Ok(()) => queued += 1,
                    Err(error) => failures.push((file, format!("{name} · {error}"))),
                }
            }
            let _ = this.update(cx, |page, cx| {
                page.busy = false;
                page.transfer = None;
                let (files, errors) = failures.into_iter().unzip();
                page.files = files;
                page.operation_errors = errors;
                if queued > 0 {
                    page.operation_message = Some(format!(
                        "{} · {queued}",
                        page.language.text("已加入队列", "Added to queue")
                    ));
                }
                page.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn reselect(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(limit) = self.list.as_ref().map(|list| list.max_upload_bytes) else {
            return;
        };
        if self.busy || self.list_error.is_some() {
            return;
        }
        self.busy = true;
        self.clear_operation();
        let picker = pick_files(cx, false);
        let console = self.console.clone();
        let executor = cx.background_executor().clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Some(files)) => {
                    let file = files.into_iter().next().expect("picker returned a file");
                    let name = file_name(&file);
                    let _ = this.update(cx, |page, cx| {
                        page.transfer = Some(name.clone());
                        cx.notify();
                    });
                    executor
                        .spawn(async move {
                            upload(&console, &file, &reselection_path(&id), &name, limit)
                        })
                        .await
                        .map(|()| true)
                }
                Ok(None) => Ok(false),
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update(cx, |page, cx| {
                page.busy = false;
                page.transfer = None;
                match result {
                    Ok(true) => page.refresh(cx),
                    Ok(false) => {}
                    Err(error) => page.operation_errors.push(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn command(&mut self, id: String, command: JobCommand, cx: &mut Context<Self>) {
        if self.busy || self.list_error.is_some() {
            return;
        }
        self.busy = true;
        self.confirm_remove = None;
        self.clear_operation();
        let console = self.console.clone();
        cx.notify();
        crate::ui::request(
            cx,
            move || command.send(&console, &id),
            move |page, result, cx| {
                page.busy = false;
                if let Err(error) = result {
                    page.operation_errors.push(error.to_string());
                }
                page.refresh(cx);
            },
        );
    }

    fn clear_result(&mut self) {
        self.selected = None;
        self.result = None;
        self.result_offset = 0;
        self.result_error = None;
        self.result_generation += 1;
    }

    fn show_result(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected.as_ref() != Some(&id) {
            self.clear_result();
        }
        self.selected = Some(id.clone());
        self.result_generation += 1;
        let generation = self.result_generation;
        let console = self.console.clone();
        cx.notify();
        crate::ui::request(
            cx,
            move || console.get::<JobResult>(&job_path(&id)),
            move |page, result, _| {
                if page.result_generation != generation {
                    return;
                }
                match result {
                    Ok(result) => {
                        page.result = Some(result);
                        page.result_error = None;
                    }
                    Err(error) => page.result_error = Some(error.to_string()),
                }
            },
        );
    }

    fn export(&mut self, id: String, format: &'static str, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.clear_operation();
        let console = self.console.clone();
        crate::ui::files::export(
            cx,
            move || {
                export_job(&console, &id, format)
                    .map(TextExport::into_reader)
                    .map_err(|e| e.to_string())
            },
            |page, result, _| {
                page.busy = false;
                match result {
                    Ok(Some(path)) => page.operation_message = Some(path.display().to_string()),
                    Ok(None) => {}
                    Err(error) => page.operation_errors.push(error),
                }
            },
        );
    }

    fn render_inputs(&self, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let choice = |id: String, label: String, selected: bool| {
            let id = SharedString::from(id);
            let control = button(id.clone(), label, p).debug_selector(move || id.to_string());
            if selected {
                control.bg(p.accent_dim).text_color(p.accent)
            } else {
                control
            }
        };
        let mut configuration = div().flex().flex_col().gap(px(8.));
        if !self.busy {
            configuration = configuration.child(
                crate::ui::actions().children(
                    [("local", Destination::Local), ("cloud", Destination::Cloud)]
                        .into_iter()
                        .map(|(id, destination)| {
                            choice(
                                format!("jobs-{id}"),
                                destination.label(l).into(),
                                self.destination == destination,
                            )
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    if page.destination != destination {
                                        page.destination = destination;
                                        page.recognition_language = "auto".into();
                                        page.consent = false;
                                        cx.notify();
                                    }
                                },
                            ))
                        }),
                ),
            );
        } else {
            configuration = configuration.child(self.destination.label(l));
        }
        match self.destination {
            Destination::Local => {
                configuration = configuration.child(l.text("本地模型", "Local model"));
                if self.models.is_empty() {
                    configuration = configuration.child(div().text_color(p.muted).child(l.text(
                        "请先安装当前版本支持的本地模型",
                        "Install a local model supported by this build",
                    )));
                } else if self.busy {
                    configuration = configuration.children(
                        self.models
                            .iter()
                            .find(|model| model.id == self.model)
                            .map(|model| model.label().to_owned()),
                    );
                } else {
                    configuration = configuration.child(crate::ui::actions().children(
                        self.models.iter().map(|model| {
                            let id = model.id.clone();
                            choice(
                                format!("jobs-model-{id}"),
                                model.label().to_owned(),
                                self.model == id,
                            )
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.model.clone_from(&id);
                                    page.recognition_language = "auto".into();
                                    cx.notify();
                                },
                            ))
                        }),
                    ));
                }
            }
            Destination::Cloud => {
                let model = if self.cloud_model.is_empty() {
                    l.text(
                        "请先配置云端识别模型",
                        "Configure a cloud recognition model first",
                    )
                } else {
                    &self.cloud_model
                };
                configuration = configuration.child(model.to_owned());
                if !self.busy {
                    configuration = configuration.child(choice(
                        "jobs-cloud-consent".into(),
                        format!("{} {}", if self.consent { "☑" } else { "☐" }, l.text("允许将所选文件发送到已配置的云端识别服务", "Allow sending selected files to the configured cloud recognition service")),
                        self.consent,
                    ).on_click(cx.listener(|page, _, _, cx| { page.consent = !page.consent; cx.notify(); })));
                }
            }
        }
        let auto = l.text("自动检测语言", "Detect language automatically");
        let languages = self.languages();
        configuration = configuration.child(l.text("语言", "Language"));
        if self.busy || languages.is_empty() {
            configuration = configuration.child(if self.recognition_language == "auto" {
                auto.into()
            } else {
                self.recognition_language.clone()
            });
        } else {
            configuration = configuration.child(
                crate::ui::actions().children(
                    std::iter::once(("auto", auto))
                        .chain(
                            languages
                                .iter()
                                .filter(|code| code.as_str() != "auto")
                                .map(|code| (code.as_str(), code.as_str())),
                        )
                        .map(|(code, label)| {
                            let code = code.to_owned();
                            choice(
                                format!("jobs-language-{code}"),
                                label.into(),
                                self.recognition_language == code,
                            )
                            .on_click(cx.listener(
                                move |page, _, _, cx| {
                                    page.recognition_language.clone_from(&code);
                                    cx.notify();
                                },
                            ))
                        }),
                ),
            );
        }
        let can_submit = !self.files.is_empty()
            && self.list.is_some()
            && self.list_error.is_none()
            && match self.destination {
                Destination::Local => !self.model.is_empty(),
                Destination::Cloud => !self.cloud_model.is_empty() && self.consent,
            };
        if !self.busy {
            let mut actions = crate::ui::actions()
                .gap(px(6.))
                .child(
                    button(
                        "jobs-pick",
                        l.text("选择音视频文件", "Choose media files"),
                        p,
                    )
                    .on_click(cx.listener(|page, _, _, cx| page.select_files(cx))),
                )
                .child(
                    button("jobs-refresh", l.text("刷新", "Refresh"), p).on_click(cx.listener(
                        |page, _, _, cx| {
                            page.load_catalog(cx);
                            page.refresh(cx);
                        },
                    )),
                );
            if can_submit {
                actions = actions.child(
                    button(
                        "jobs-submit",
                        l.text("加入转写队列", "Add to transcription queue"),
                        p,
                    )
                    .bg(p.accent_dim)
                    .on_click(cx.listener(|page, _, _, cx| page.submit(cx))),
                );
            }
            configuration = configuration.child(actions);
        }
        configuration
            .children(
                self.files
                    .iter()
                    .map(|file| div().text_color(p.text_2).child(file_name(file))),
            )
            .children(self.list.iter().map(|list| {
                div().text_color(p.muted).child(format!(
                    "{} · {}",
                    list.native_formats,
                    list.additional_formats.as_deref().unwrap_or(l.text(
                        "安装 FFmpeg 可识别更多格式",
                        "Install FFmpeg for additional formats"
                    ))
                ))
            }))
    }

    fn render_job(&self, job: &Job, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let id = &job.id;
        let progress = &job.progress;
        let fraction = progress.fraction.map(|fraction| fraction.clamp(0., 1.));
        let mut card = crate::ui::card(p)
            .child(div().text_color(p.text).child(job.input.name.clone()))
            .child(div().text_color(p.muted).child(format!(
                "{} · {} · {} · {}",
                job.status.label(l),
                job.transport.label(l),
                job.model,
                if job.language == "auto" {
                    l.text("自动检测语言", "Auto language")
                } else {
                    &job.language
                }
            )))
            .child(div().text_color(p.text_2).child(format!(
                "{}{:.1} s · {} {}",
                fraction.map_or_else(String::new, |fraction| format!(
                    "{:.0}% · ",
                    fraction * 100.
                )),
                progress.position_seconds,
                progress.segments,
                l.text("段", "segments")
            )));
        if let Some(fraction) = fraction {
            card = card.child(
                div().w_full().h(px(4.)).rounded_full().bg(p.edge).child(
                    div()
                        .w(relative(fraction as f32))
                        .h_full()
                        .rounded_full()
                        .bg(p.accent),
                ),
            );
        }
        if let Some(activity) = job.activity.as_deref() {
            let label = match activity {
                "waiting-for-resource" => l.text(
                    "等待实时听写释放识别资源",
                    "Waiting for live dictation to release recognition resources",
                ),
                "copying" => l.text("正在导入音视频", "Importing media"),
                "probing" => l.text("正在读取音视频", "Reading media"),
                _ => "",
            };
            if !label.is_empty() {
                card = card.child(div().text_color(p.muted).child(label));
            }
        }
        if let Some(error) = &job.error {
            card = card.child(
                div()
                    .text_color(p.err)
                    .child(error.message.clone())
                    .children(error.remedy.iter().cloned()),
            );
        }
        if self.busy || self.list_error.is_some() {
            return card.children(
                (self.selected.as_ref() == Some(id)).then(|| self.render_result(id, cx)),
            );
        }
        let mut actions = crate::ui::actions()
            .gap(px(6.))
            .children(job.commands().iter().map(|&command| {
                let id = id.clone();
                button(
                    SharedString::from(format!("jobs-{}-{id}", command.verb())),
                    command.label(l),
                    p,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    if command == JobCommand::Remove {
                        page.confirm_remove = Some(id.clone());
                        cx.notify();
                    } else {
                        page.command(id.clone(), command, cx);
                    }
                }))
            }));
        if job.can_reselect() {
            let id = id.clone();
            actions = actions.child(
                button(
                    SharedString::from(format!("jobs-reselect-{id}")),
                    l.text("重新选择源文件", "Choose replacement source"),
                    p,
                )
                .on_click(cx.listener(move |page, _, _, cx| page.reselect(id.clone(), cx))),
            );
        }
        if job.has_result() {
            let selected = self.selected.as_ref() == Some(id);
            let id = id.clone();
            let label = if selected {
                l.text("收起结果", "Hide transcript")
            } else {
                l.text("查看结果", "View transcript")
            };
            actions = actions.child(
                button(SharedString::from(format!("jobs-result-{id}")), label, p).on_click(
                    cx.listener(move |page, _, _, cx| {
                        if selected {
                            page.clear_result();
                            cx.notify();
                        } else {
                            page.show_result(id.clone(), cx);
                        }
                    }),
                ),
            );
        }
        card = card.child(actions);
        if self.confirm_remove.as_ref() == Some(id) {
            let id = id.clone();
            card = card.child(
                crate::ui::column()
                    .gap(px(6.))
                    .child(l.text(
                        "移除此任务及其导入的副本？",
                        "Remove this job and its imported copy?",
                    ))
                    .child(
                        crate::ui::actions()
                            .gap(px(6.))
                            .child(
                                button("jobs-confirm-remove", l.text("移除", "Remove"), p)
                                    .text_color(p.err)
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.command(id.clone(), JobCommand::Remove, cx)
                                    })),
                            )
                            .child(button("jobs-keep", l.text("保留", "Keep"), p).on_click(
                                cx.listener(|page, _, _, cx| {
                                    page.confirm_remove = None;
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }
        card.children((self.selected.as_ref() == Some(id)).then(|| self.render_result(id, cx)))
    }

    fn result_page(&self) -> Option<(crate::ui::PageRange, &[Segment])> {
        let segments = &self.result.as_ref()?.segments;
        let page = crate::ui::PageRange::new(segments.len(), self.result_offset, 24);
        let visible = &segments[page.indices.clone()];
        Some((page, visible))
    }

    fn render_result(&self, id: &str, cx: &mut Context<Self>) -> Div {
        let (l, p) = (self.language, self.palette);
        let mut details = crate::ui::column().rounded(px(10.)).p(px(8.)).bg(p.card_2);
        if let Some(error) = &self.result_error {
            details = details.child(div().text_color(p.err).child(error.clone()));
        }
        if let Some((range, segments)) = self.result_page() {
            if !self.busy && self.list_error.is_none() {
                details =
                    details.child(crate::ui::actions().children(EXPORT_FORMATS.map(|format| {
                        let id = id.to_owned();
                        button(
                            SharedString::from(format!("jobs-export-{format}")),
                            format.to_uppercase(),
                            p,
                        )
                        .on_click(
                            cx.listener(move |page, _, _, cx| page.export(id.clone(), format, cx)),
                        )
                    })));
            }
            details = details
                .children(range.controls("segments", l, p, cx, |page, offset, cx| {
                    page.result_offset = offset;
                    cx.notify();
                }))
                .children(segments.iter().map(|segment| {
                    crate::ui::column()
                        .gap(px(2.))
                        .child(div().text_color(p.muted).child(format!(
                            "{} – {}",
                            media_stamp(segment.start),
                            media_stamp(segment.end)
                        )))
                        .child(SharedString::new(segment.text.clone()))
                }));
        } else if self.result_error.is_none() {
            details = details.child(l.text("正在读取分段…", "Loading transcript segments…"));
        }
        details
    }
}

impl Render for JobsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = self.language;
        let p = self.palette;
        let mut page = crate::ui::column()
            .w_full()
            .gap(px(12.))
            .text_color(p.text)
            .child(crate::ui::page_heading(
                l.text("文件转写", "File transcription"),
                p,
            ))
            .child(
                crate::ui::section(l.text("导入音视频", "Import audio or video"), p)
                    .child(self.render_inputs(cx))
                    .children(self.transfer.iter().map(|name| {
                        div()
                            .text_color(p.text_2)
                            .child(format!("{} · {name}", l.text("正在上传", "Uploading")))
                    }))
                    .children(
                        self.operation_message
                            .iter()
                            .map(|message| div().text_color(p.accent).child(message.clone())),
                    )
                    .children(
                        self.operation_errors
                            .iter()
                            .chain(self.catalog_error.iter())
                            .map(|error| div().text_color(p.err).child(error.clone())),
                    ),
            );
        if let Some(error) = &self.list_error {
            page = page.child(div().text_color(p.err).child(error.clone()));
        }
        if let Some(list) = &self.list {
            if list.jobs.is_empty() {
                page = page.child(
                    div()
                        .text_color(p.muted)
                        .child(l.text("没有转写任务", "No transcription jobs")),
                );
            }
            page = page.children(list.jobs.iter().map(|job| self.render_job(job, cx)));
        } else if self.list_error.is_none() {
            page = page.child(l.text("正在读取转写队列…", "Loading the transcription queue…"));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::client::Endpoint;
    use crate::api::fake::{Answer, FakeConsole};
    use serde_json::json;
    use std::sync::Arc;

    #[gpui::test]
    fn transcript_keeps_its_page_on_refresh_and_resets_when_closed(cx: &mut gpui::TestAppContext) {
        let segments: Vec<_> = (0..65)
            .map(|i| json!({"start":i*16000,"end":(i+1)*16000,"text":format!("Line{i}")}))
            .collect();
        let list = json!({"native_formats":"wav","max_upload_bytes":4096,"jobs":[{
            "id":"j1","input":{"name":"talk.wav"},"status":"completed","model":"cpu","language":"auto",
            "transport":"local","progress":{"position_seconds":65,"segments":65}
        }]});
        let fake = Arc::new(FakeConsole::new(
            [
                ("GET http://localhost/api/jobs", Answer::Json(200, list)),
                (
                    "GET http://localhost/api/jobs/j1",
                    Answer::Json(200, json!({"segments":segments})),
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
        let (page, cx) = cx.add_window_view(|_, cx| {
            JobsPage::new(
                console,
                Palette::for_mode(crate::theme::ThemeMode::Dark),
                cx,
            )
        });
        cx.simulate_resize(gpui::size(px(1000.), px(2400.)));
        cx.run_until_parked();
        page.update(cx, |page, cx| page.show_result("j1".into(), cx));
        cx.run_until_parked();
        let last = cx.debug_bounds("segments-last").unwrap();
        cx.simulate_click(last.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        // GPUI keeps old debug bounds after navigation. Check the displayed slice.
        let visible = |cx: &mut gpui::VisualTestContext| {
            page.read_with(cx, |page, _| {
                page.result_page()
                    .unwrap()
                    .1
                    .iter()
                    .map(|s| s.text.to_string())
                    .collect::<Vec<_>>()
            })
        };
        let last_page: Vec<_> = (48..65).map(|i| format!("Line{i}")).collect();
        assert_eq!(visible(cx), last_page);
        page.update(cx, |page, cx| page.show_result("j1".into(), cx));
        cx.run_until_parked();
        assert_eq!(visible(cx), last_page);
        page.update(cx, |page, cx| {
            page.clear_result();
            page.show_result("j1".into(), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            visible(cx),
            (0..24).map(|i| format!("Line{i}")).collect::<Vec<_>>()
        );
    }

    #[gpui::test]
    fn file_choices_skip_unsupported_models_and_keep_legacy_choices(cx: &mut gpui::TestAppContext) {
        let console = ConsoleClient::new(
            Endpoint {
                base: "http://localhost".into(),
                token: "test".into(),
            },
            Arc::new(FakeConsole::new(
                [
                    (
                        "GET http://localhost/api/models",
                        Answer::Json(
                            200,
                            json!([
                                {"id":"unsupported", "name":"Unavailable", "kind":"gguf", "installed":true, "languages":[], "devices":[]},
                                {"id":"cpu", "name":"CPU", "kind":"sherpa", "installed":true, "languages":[], "devices":["cpu"]},
                                {"id":"legacy", "name":"", "kind":"gguf", "installed":true, "languages":[]},
                                {"id":"vad", "name":"VAD", "kind":"vad", "installed":true, "languages":[], "devices":["cpu"]},
                                {"id":"missing", "name":"Missing", "kind":"sherpa", "installed":false, "languages":[], "devices":["cpu"]}
                            ]),
                        ),
                    ),
                    (
                        "GET http://localhost/api/config?cloud_model_only=true",
                        Answer::Json(
                            200,
                            json!({"cloud":{"model":"updated"},"text":{"hotwords":["one"]}}),
                        ),
                    ),
                    (
                        "GET http://localhost/api/jobs",
                        Answer::Json(
                            200,
                            json!({"jobs":[],"native_formats":"wav","max_upload_bytes":4096}),
                        ),
                    ),
                ],
                [],
            )),
        );
        let (page, cx) = cx.add_window_view(|_, cx| {
            let mut page = JobsPage::new(
                console,
                Palette::for_mode(crate::theme::ThemeMode::Dark),
                cx,
            );
            page.cloud_model = "old".into();
            page.consent = true;
            page
        });
        cx.run_until_parked();
        page.read_with(cx, |page, _| {
            assert_eq!(page.cloud_model, "updated");
            assert!(!page.consent);
            assert_eq!(page.model, "cpu");
            assert_eq!(
                page.models
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>(),
                ["cpu", "legacy"]
            );
        });
        assert!(cx.debug_bounds("jobs-model-unsupported").is_none());
        let legacy = cx.debug_bounds("jobs-model-legacy").unwrap();
        cx.simulate_click(legacy.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        page.read_with(cx, |page, _| assert_eq!(page.model, "legacy"));
    }

    #[test]
    fn submission_encodes_filename_and_model_and_requires_cloud_consent() {
        let path = submission_path(
            "会议 & agenda.wav",
            "model/2026",
            Destination::Local,
            "zh",
            false,
        )
        .unwrap();
        assert_eq!(
            path,
            "/api/jobs?name=%E4%BC%9A%E8%AE%AE%20%26%20agenda.wav&model=model%2F2026&transport=local&cloud_authorized=false&language=zh"
        );
        assert!(submission_path("meeting.wav", "cloud", Destination::Cloud, "zh", false).is_none());
        assert_eq!(
            submission_path("meeting.wav", "cloud", Destination::Cloud, "zh", true).unwrap(),
            "/api/jobs?name=meeting.wav&model=cloud&transport=cloud&cloud_authorized=true"
        );
    }

    #[test]
    fn queue_actions_use_the_console_routes_and_methods() {
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "POST http://localhost/api/jobs/job%2F1/pause",
                    Answer::Json(200, json!({})),
                ),
                (
                    "POST http://localhost/api/jobs/job%2F1/resume",
                    Answer::Json(200, json!({})),
                ),
                (
                    "POST http://localhost/api/jobs/job%2F1/cancel",
                    Answer::Json(200, json!({})),
                ),
                (
                    "POST http://localhost/api/jobs/job%2F1/retry",
                    Answer::Json(200, json!({})),
                ),
                (
                    "DELETE http://localhost/api/jobs/job%2F1",
                    Answer::Json(200, json!({})),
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
        for command in [
            JobCommand::Pause,
            JobCommand::Resume,
            JobCommand::Cancel,
            JobCommand::Retry,
            JobCommand::Remove,
        ] {
            command.send(&console, "job/1").unwrap();
        }
        assert_eq!(fake.seen().len(), 5);
        assert_eq!(reselection_path("job/1"), "/api/jobs/job%2F1/reselect");
    }

    #[test]
    fn uploads_a_raw_file_for_submission_and_reselection_and_downloads_each_format() {
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "POST http://localhost/api/jobs?name=audio.wav&model=sense-voice-int8&transport=local&cloud_authorized=false",
                    Answer::Json(200, json!({"id":"j1"})),
                ),
                (
                    "POST http://localhost/api/jobs/j1/reselect",
                    Answer::Json(200, json!({"ok":true})),
                ),
                (
                    "GET http://localhost/api/jobs/j1/export/txt",
                    Answer::Json(200, json!({"name":"audio.txt","text":"hello"})),
                ),
                (
                    "GET http://localhost/api/jobs/j1/export/json",
                    Answer::Json(200, json!({"name":"audio.json","text":"{}"})),
                ),
                (
                    "GET http://localhost/api/jobs/j1/export/srt",
                    Answer::Json(200, json!({"name":"audio.srt","text":"1"})),
                ),
                (
                    "GET http://localhost/api/jobs/j1/export/vtt",
                    Answer::Json(200, json!({"name":"audio.vtt","text":"WEBVTT"})),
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
        let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        let size = path.metadata().unwrap().len();
        let submit = submission_path(
            "audio.wav",
            "sense-voice-int8",
            Destination::Local,
            "auto",
            false,
        )
        .unwrap();
        upload(&console, path, &submit, "audio.wav", size).unwrap();
        upload(&console, path, &reselection_path("j1"), "audio.wav", size).unwrap();
        assert!(upload(&console, path, &submit, "audio.wav", size - 1).is_err());
        for format in EXPORT_FORMATS {
            assert_eq!(
                export_job(&console, "j1", format).unwrap().name,
                format!("audio.{format}")
            );
        }
        let requests = fake.seen();
        assert_eq!(requests.len(), 6);
        for request in &requests[..2] {
            assert_eq!(
                request.header("content-type"),
                Some("application/octet-stream")
            );
            assert_eq!(
                request.header("content-length"),
                Some(size.to_string().as_str())
            );
        }
    }

    #[test]
    fn exposes_actions_for_running_paused_completed_and_failed_jobs() {
        let job = |status, error| {
            serde_json::from_value::<Job>(json!({
                "id":"job", "status":status, "input":{"name":"video.mkv"},
                "progress":{"position_seconds":5.0,"fraction":0.5,"segments":1},
                "model":"sense-voice-int8", "language":"auto", "transport":"local", "error":error
            }))
            .unwrap()
        };
        assert_eq!(
            job("running", Value::Null).commands(),
            [JobCommand::Pause, JobCommand::Cancel]
        );
        assert_eq!(
            job("paused", Value::Null).commands(),
            [JobCommand::Resume, JobCommand::Cancel, JobCommand::Remove]
        );
        assert_eq!(
            job("completed", Value::Null).commands(),
            [JobCommand::Remove]
        );
        let failed = job(
            "failed",
            json!({"code":"source-mismatch", "message":"Source changed"}),
        );
        assert!(failed.can_reselect());
        assert_eq!(failed.commands(), [JobCommand::Retry, JobCommand::Remove]);
    }
}
