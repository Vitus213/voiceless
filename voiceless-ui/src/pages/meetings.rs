use std::time::Duration;

use gpui::{
    AppContext as _, Context, Div, EventEmitter, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::jobs::decode;
use crate::api::client::{ApiError, ConsoleClient, encode_component as component};
use crate::theme::Palette;
use crate::ui::{Language, button};

const MEETINGS: &str = "/api/meetings";
const SOURCES: &str = "/api/meetings/sources";

pub struct ReviewRequested;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum MeetingState {
    Recording,
    Stopping,
    Completed,
    Interrupted,
    Recovered,
}

impl MeetingState {
    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Recording => language.text("录制中", "Recording"),
            Self::Stopping => language.text("正在停止", "Stopping"),
            Self::Completed => language.text("已完成", "Completed"),
            Self::Interrupted => language.text("录制中断", "Interrupted"),
            Self::Recovered => language.text("已恢复", "Recovered"),
        }
    }

    fn active(self) -> bool {
        matches!(self, Self::Recording | Self::Stopping)
    }

    fn reviewable(self) -> bool {
        matches!(self, Self::Completed | Self::Recovered)
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub(super) enum TrackKind {
    Microphone,
    System,
}

impl TrackKind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Microphone => "microphone",
            Self::System => "system",
        }
    }

    pub(super) fn label(self, language: Language) -> &'static str {
        match self {
            Self::Microphone => language.text("麦克风", "Microphone"),
            Self::System => language.text("系统音频", "System audio"),
        }
    }
}

#[derive(Deserialize)]
struct Track {
    kind: TrackKind,
    label: String,
    status: String,
    received_bytes: u64,
    job_id: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Failure {
    kind: String,
    node: Option<String>,
    reason: Option<String>,
    remedy: Option<String>,
}

impl Failure {
    fn details(&self, language: Language) -> String {
        let text = match self.kind.as_str() {
            "graph-unreadable" => language.text("音源不可用", "Audio sources unavailable"),
            "source-missing" => {
                language.text("所选音源已断开", "Selected audio source disconnected")
            }
            "no-recorder" => language.text("无法启动录制", "Could not start recording"),
            "permission-denied" => {
                language.text("音源访问被拒绝", "Access to the audio source was denied")
            }
            "stream-unconnected" => language.text("音频流未连接", "Audio stream did not connect"),
            "stream-ended" => language.text("音频流结束", "Audio stream ended"),
            "recorder-failed" => language.text("录制失败", "Recording failed"),
            "data-unwritable" => language.text("无法保存录音", "Could not save the recording"),
            "process-interrupted" => {
                language.text("录制进程中断", "Recording process was interrupted")
            }
            _ => &self.kind,
        };
        [
            Some(text),
            self.node.as_deref(),
            self.reason.as_deref(),
            self.remedy.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

#[derive(Deserialize)]
struct Meeting {
    id: String,
    state: MeetingState,
    started_at: String,
    data_location: String,
    tracks: Vec<Track>,
    failure: Option<Failure>,
    actions: Vec<String>,
}

impl Meeting {
    fn allows(&self, action: MeetingAction) -> bool {
        match action {
            MeetingAction::Stop => self.state == MeetingState::Recording,
            MeetingAction::Recover | MeetingAction::Discard => {
                self.state == MeetingState::Interrupted
                    && self.actions.iter().any(|allowed| allowed == action.path())
            }
            MeetingAction::Retry => {
                self.state.reviewable()
                    && self
                        .tracks
                        .iter()
                        .any(|track| track.status == "finalized" && track.job_id.is_none())
            }
        }
    }
}

#[derive(Deserialize)]
struct MeetingList {
    runtime_id: String,
    data_location: String,
    meetings: Vec<Meeting>,
}

impl MeetingList {
    fn is_recording(&self) -> bool {
        self.meetings.iter().any(|meeting| meeting.state.active())
    }

    fn apply_event(&mut self, event: &Value) {
        let Some(id) = event["meeting_id"].as_str() else {
            return;
        };
        if event["state"] == "discarded" {
            self.meetings.retain(|meeting| meeting.id != id);
        } else if let Some(meeting) = self.meetings.iter_mut().find(|meeting| meeting.id == id)
            && let Ok(state) = MeetingState::deserialize(&event["state"])
        {
            meeting.state = state;
        }
    }
}

#[derive(Deserialize)]
struct Source {
    node: String,
    label: String,
}

#[derive(Default, Deserialize)]
struct Sources {
    microphones: Vec<Source>,
    system_outputs: Vec<Source>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MeetingAction {
    Stop,
    Recover,
    Discard,
    Retry,
}

impl MeetingAction {
    fn path(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Recover => "recover",
            Self::Discard => "discard",
            Self::Retry => "retry",
        }
    }

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Stop => language.text("停止录制", "Stop recording"),
            Self::Recover => language.text("恢复已保存音频", "Recover saved audio"),
            Self::Discard => language.text("丢弃会议", "Discard meeting"),
            Self::Retry => language.text(
                "重试加入本地转写队列",
                "Retry adding to the local transcription queue",
            ),
        }
    }
}

enum MeetingCommand {
    Start {
        microphone: String,
        system: Option<String>,
    },
    Action {
        id: String,
        command: MeetingAction,
    },
}

impl MeetingCommand {
    fn send(self, console: &ConsoleClient, runtime: &str) -> Result<Value, ApiError> {
        match self {
            Self::Start { microphone, system } => console.post_long(
                "/api/meetings/start",
                Some(&json!({"runtime_id": runtime, "microphone": microphone, "system": system})),
            ),
            Self::Action { id, command } => console.post_long(
                &format!("{MEETINGS}/{}/{}", component(&id), command.path()),
                Some(&json!({"runtime_id": runtime})),
            ),
        }
    }
}

pub struct MeetingsPage {
    console: ConsoleClient,
    palette: Palette,
    language: Language,
    list: Option<MeetingList>,
    runtime: Option<String>,
    sources: Sources,
    microphone: Option<String>,
    system: Option<String>,
    list_error: Option<String>,
    source_error: Option<String>,
    operation_error: Option<String>,
    event_error: Option<String>,
    refreshing: bool,
    refresh_again: bool,
    loading_sources: bool,
    busy: bool,
    command_finished: bool,
    confirm_discard: Option<String>,
    review_id: Option<String>,
}

impl EventEmitter<ReviewRequested> for MeetingsPage {}

impl MeetingsPage {
    pub fn new(console: ConsoleClient, palette: Palette, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            console,
            palette,
            language: Language::Chinese,
            list: None,
            runtime: None,
            sources: Sources::default(),
            microphone: None,
            system: None,
            list_error: None,
            source_error: None,
            operation_error: None,
            event_error: None,
            refreshing: false,
            refresh_again: false,
            loading_sources: false,
            busy: false,
            confirm_discard: None,
            review_id: None,
            command_finished: false,
        };
        page.refresh(cx);
        page.load_sources(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1200))
                    .await;
                if this
                    .update(cx, |page, cx| {
                        if !page.refreshing
                            && (page.list.as_ref().is_none_or(MeetingList::is_recording)
                                || page.list_error.is_some())
                        {
                            page.refresh(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        page
    }

    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        self.palette = palette;
        cx.notify();
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        cx.notify();
    }

    pub fn take_review_id(&mut self) -> Option<String> {
        self.review_id.take()
    }

    pub fn on_event(&mut self, event: &Value, cx: &mut Context<Self>) {
        match event["type"].as_str() {
            Some("snapshot") => {
                if let Some(runtime_id) = event["status"]["runtime_id"].as_str() {
                    if self
                        .list
                        .as_ref()
                        .is_some_and(|list| list.runtime_id != runtime_id)
                    {
                        self.list = None;
                        self.event_error = None;
                        self.confirm_discard = None;
                    }
                    self.runtime = Some(runtime_id.into());
                }
                self.load_sources(cx);
            }
            Some("meeting") => {
                let runtime_id = event["runtime_id"].as_str();
                if self
                    .runtime
                    .as_deref()
                    .is_some_and(|runtime| runtime_id != Some(runtime))
                {
                    return;
                }
                if let Some(list) = &mut self.list {
                    if runtime_id != Some(list.runtime_id.as_str()) {
                        return;
                    }
                    list.apply_event(event);
                }
                self.event_error = event["error"].as_str().map(str::to_owned);
            }
            None if event.is_null() => {
                self.runtime = None;
                self.list = None;
                self.confirm_discard = None;
                self.event_error = None;
                self.list_error = Some(
                    self.language
                        .text("会议状态连接已断开", "Disconnected from meeting status")
                        .into(),
                );
            }
            _ => return,
        }
        self.refresh(cx);
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.refreshing = true;
        let runtime = self.runtime.clone();
        let console = self.console.clone();
        let task =
            cx.background_spawn(async move { decode::<MeetingList>(console.get(MEETINGS)?) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |page, cx| {
                page.refreshing = false;
                let superseded = std::mem::take(&mut page.refresh_again);
                if runtime == page.runtime && !superseded {
                    if std::mem::take(&mut page.command_finished) {
                        page.busy = false;
                    }
                    match result {
                        Ok(list) => {
                            if page
                                .runtime
                                .as_ref()
                                .is_some_and(|runtime| *runtime != list.runtime_id)
                            {
                                page.event_error = None;
                                page.confirm_discard = None;
                            }
                            page.runtime = Some(list.runtime_id.clone());
                            page.list = Some(list);
                            page.list_error = None;
                        }
                        Err(error) => page.list_error = Some(error.to_string()),
                    }
                }
                if superseded {
                    page.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_sources(&mut self, cx: &mut Context<Self>) {
        if self.loading_sources {
            return;
        }
        self.loading_sources = true;
        let console = self.console.clone();
        let task = cx.background_spawn(async move { decode::<Sources>(console.get(SOURCES)?) });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |page, cx| {
                page.loading_sources = false;
                match result {
                    Ok(sources) => {
                        if page.microphone.as_ref().is_some_and(|id| {
                            !sources.microphones.iter().any(|source| &source.node == id)
                        }) {
                            page.microphone = None;
                        }
                        if page.system.as_ref().is_some_and(|id| {
                            !sources
                                .system_outputs
                                .iter()
                                .any(|source| &source.node == id)
                        }) {
                            page.system = None;
                        }
                        page.sources = sources;
                        page.source_error = None;
                    }
                    Err(error) => page.source_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn can_start(&self) -> bool {
        self.list.as_ref().is_some_and(|list| !list.is_recording())
            && self.microphone.is_some()
            && !self.loading_sources
            && self.source_error.is_none()
            && self.list_error.is_none()
            && !self.busy
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if !self.can_start() {
            return;
        }
        let Some(microphone) = self.microphone.clone() else {
            return;
        };
        self.run(
            MeetingCommand::Start {
                microphone,
                system: self.system.clone(),
            },
            cx,
        );
    }

    fn action(&mut self, id: String, command: MeetingAction, cx: &mut Context<Self>) {
        if self.list.as_ref().is_some_and(|list| {
            list.meetings
                .iter()
                .any(|meeting| meeting.id == id && meeting.allows(command))
        }) {
            self.run(MeetingCommand::Action { id, command }, cx);
        }
    }

    fn run(&mut self, command: MeetingCommand, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        if self.busy || self.list_error.is_some() {
            return;
        }
        self.busy = true;
        self.confirm_discard = None;
        self.operation_error = None;
        self.event_error = None;
        let console = self.console.clone();
        let task = cx.background_spawn(async move { command.send(&console, &runtime) });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |page, cx| {
                page.command_finished = true;
                if let Err(error) = result {
                    page.operation_error = Some(error.to_string());
                }
                page.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_sources(&self, kind: TrackKind, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let (sources, selected) = match kind {
            TrackKind::Microphone => (&self.sources.microphones, &self.microphone),
            TrackKind::System => (&self.sources.system_outputs, &self.system),
        };
        let mut picks = div().flex().flex_wrap().gap(px(6.));
        if kind == TrackKind::System {
            let mut control = button(
                "meetings-no-system",
                l.text("不录制系统音频", "No system audio"),
                p,
            );
            if selected.is_none() {
                control = control.bg(p.accent_dim).text_color(p.accent);
            }
            picks = picks.child(control.on_click(cx.listener(|page, _, _, cx| {
                page.system = None;
                cx.notify();
            })));
        } else if sources.is_empty() {
            picks = picks.child(
                div()
                    .text_color(p.muted)
                    .child(l.text("没有可用麦克风", "No microphones available")),
            );
        }
        picks = picks.children(sources.iter().map(|source| {
            let id = source.node.clone();
            let mut control = button(
                SharedString::from(format!("meetings-source-{}-{id}", kind.name())),
                source.label.clone(),
                p,
            );
            if selected.as_ref() == Some(&id) {
                control = control.bg(p.accent_dim).text_color(p.accent);
            }
            control.on_click(cx.listener(move |page, _, _, cx| {
                match kind {
                    TrackKind::Microphone => page.microphone = Some(id.clone()),
                    TrackKind::System => page.system = Some(id.clone()),
                }
                cx.notify();
            }))
        }));
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(kind.label(l))
            .child(picks)
    }

    fn render_meeting(&self, meeting: &Meeting, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let mut card = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(7.))
            .rounded(px(10.))
            .p(px(12.))
            .bg(p.card)
            .child(format!(
                "{} · {}",
                meeting.state.label(l),
                meeting.started_at
            ))
            .child(
                div()
                    .text_color(p.muted)
                    .child(meeting.data_location.clone()),
            )
            .children(meeting.tracks.iter().map(|track| {
                let status = match track.status.as_str() {
                    "recording" => l.text("录制中", "Recording"),
                    "finalized" => l.text("已保存", "Saved"),
                    "empty" => l.text("无音频", "No audio"),
                    "failed" => l.text("录制失败", "Failed"),
                    "unfinished" => l.text("待恢复", "Needs recovery"),
                    _ => &track.status,
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(format!(
                        "{} · {} · {:.1} s · {status}",
                        track.kind.label(l),
                        track.label,
                        track.received_bytes as f64 / 32_000.
                    ))
                    .children(
                        track
                            .error
                            .iter()
                            .map(|error| div().text_color(p.err).child(error.clone())),
                    )
            }));
        if let Some(failure) = &meeting.failure {
            card = card.child(div().text_color(p.err).child(failure.details(l)));
        }
        let mut actions = div().flex().flex_wrap().gap(px(6.));
        if !self.busy && self.list_error.is_none() {
            actions = actions.children(
                [
                    MeetingAction::Stop,
                    MeetingAction::Recover,
                    MeetingAction::Discard,
                    MeetingAction::Retry,
                ]
                .into_iter()
                .filter(|action| meeting.allows(*action))
                .map(|action| {
                    let id = meeting.id.clone();
                    button(
                        SharedString::from(format!("meetings-{}-{id}", action.path())),
                        action.label(l),
                        p,
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if action == MeetingAction::Discard {
                            page.confirm_discard = Some(id.clone());
                            cx.notify();
                        } else {
                            page.action(id.clone(), action, cx);
                        }
                    }))
                }),
            );
        }
        if meeting.state.reviewable() {
            let id = meeting.id.clone();
            actions = actions.child(
                button(
                    SharedString::from(format!("meetings-review-{id}")),
                    l.text("校对会议", "Review meeting"),
                    p,
                )
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.review_id = Some(id.clone());
                    cx.emit(ReviewRequested);
                })),
            );
        }
        if self.confirm_discard.as_ref() == Some(&meeting.id)
            && meeting.allows(MeetingAction::Discard)
        {
            let id = meeting.id.clone();
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(l.text(
                        "丢弃此会议已保存的音频？",
                        "Discard the saved audio for this meeting?",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(
                                button("meetings-confirm-discard", l.text("丢弃", "Discard"), p)
                                    .text_color(p.err)
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.action(id.clone(), MeetingAction::Discard, cx)
                                    })),
                            )
                            .child(
                                button("meetings-keep-audio", l.text("保留", "Keep"), p).on_click(
                                    cx.listener(|page, _, _, cx| {
                                        page.confirm_discard = None;
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
            );
        }
        card.child(actions)
    }
}

impl Render for MeetingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = self.language;
        let p = self.palette;
        let mut actions = div().flex().flex_wrap().gap(px(6.)).child(
            button(
                "meetings-refresh",
                l.text("刷新来源和会议", "Refresh sources and meetings"),
                p,
            )
            .on_click(cx.listener(|page, _, _, cx| {
                page.load_sources(cx);
                page.refresh(cx);
            })),
        );
        if self.can_start() {
            actions = actions.child(
                button(
                    "meetings-start",
                    l.text("开始会议录制", "Start meeting recording"),
                    p,
                )
                .bg(p.accent_dim)
                .on_click(cx.listener(|page, _, _, cx| page.start(cx))),
            );
        }
        let capture = div().min_w_0().flex().flex_col().gap(px(10.)).rounded(px(12.)).p(px(12.)).bg(p.card)
            .child(l.text("采集范围", "Recording sources"))
            .child(div().text_color(p.muted).child(l.text("Linux 录制需要 PipeWire 和所选音源的访问权限。停止后在本地转写。", "Recording on Linux requires PipeWire and access to the selected sources. Transcription runs locally after recording.")))
            .child(self.render_sources(TrackKind::Microphone, cx)).child(self.render_sources(TrackKind::System, cx)).child(actions)
            .children(self.list.iter().map(|list| div().text_color(p.muted).child(list.data_location.clone())))
            .children(self.source_error.iter().chain(self.operation_error.iter()).chain(self.event_error.iter()).map(|error| div().text_color(p.err).child(error.clone())));
        let mut page = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_color(p.text)
            .child(
                div()
                    .text_size(px(22.))
                    .child(l.text("会议录制", "Meeting recording")),
            )
            .child(capture);
        if let Some(error) = &self.list_error {
            page = page.child(div().text_color(p.err).child(error.clone()));
        }
        if let Some(list) = &self.list {
            if list.meetings.is_empty() {
                page = page.child(
                    div()
                        .text_color(p.muted)
                        .child(l.text("暂无会议", "No meetings yet")),
                );
            }
            page = page.children(
                list.meetings
                    .iter()
                    .rev()
                    .map(|meeting| self.render_meeting(meeting, cx)),
            );
        } else if self.list_error.is_none() {
            page = page.child(l.text("正在读取会议…", "Loading meetings…"));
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

    fn console(transport: Arc<FakeConsole>) -> ConsoleClient {
        ConsoleClient::new(
            Endpoint {
                base: "http://localhost".into(),
                token: "test".into(),
            },
            transport,
        )
    }

    #[gpui::test]
    fn stream_events_update_recording_controls_and_clear_discarded_meeting(
        cx: &mut TestAppContext,
    ) {
        let transport = Arc::new(FakeConsole::default());
        let page = cx.new(|cx| {
            MeetingsPage::new(console(transport), Palette::for_mode(ThemeMode::Dark), cx)
        });
        page.update(cx, |page, cx| {
            page.list = Some(decode(json!({
                "runtime_id":"one", "data_location":"meetings", "meetings":[{
                    "id":"m1", "state":"recording", "started_at":"today", "data_location":"meetings/m1",
                    "tracks":[], "actions":[]
                }]
            })).unwrap());
            assert!(page.list.as_ref().unwrap().is_recording());
            page.on_event(&json!({"type":"meeting", "runtime_id":"one", "state":"stopping", "meeting_id":"m1"}), cx);
            assert_eq!(page.list.as_ref().unwrap().meetings[0].state, MeetingState::Stopping);
            page.on_event(&json!({"type":"meeting", "runtime_id":"old", "state":"discarded", "meeting_id":"m1"}), cx);
            assert_eq!(page.list.as_ref().unwrap().meetings.len(), 1);
            page.on_event(&json!({"type":"meeting", "runtime_id":"one", "state":"discarded", "meeting_id":"m1"}), cx);
            assert!(page.list.as_ref().unwrap().meetings.is_empty());
        });
    }

    #[test]
    fn meeting_commands_scope_requests_to_the_displayed_runtime() {
        let transport = Arc::new(FakeConsole::new(
            [
                (
                    "POST http://localhost/api/meetings/start",
                    Answer::Json(200, json!({})),
                ),
                (
                    "POST http://localhost/api/meetings/m1/stop",
                    Answer::Json(200, json!({})),
                ),
                (
                    "POST http://localhost/api/meetings/m1/recover",
                    Answer::Json(200, json!({})),
                ),
                (
                    "POST http://localhost/api/meetings/m1/discard",
                    Answer::Json(200, json!({})),
                ),
                (
                    "POST http://localhost/api/meetings/m1/retry",
                    Answer::Json(200, json!({})),
                ),
            ],
            [],
        ));
        let console = console(transport.clone());
        MeetingCommand::Start {
            microphone: "mic".into(),
            system: Some("speaker-monitor".into()),
        }
        .send(&console, "instance")
        .unwrap();
        for command in [
            MeetingAction::Stop,
            MeetingAction::Recover,
            MeetingAction::Discard,
            MeetingAction::Retry,
        ] {
            MeetingCommand::Action {
                id: "m1".into(),
                command,
            }
            .send(&console, "instance")
            .unwrap();
        }
        let requests = transport.seen();
        let body = |index: usize| {
            serde_json::from_str::<Value>(requests[index].body.as_ref().unwrap()).unwrap()
        };
        assert_eq!(
            body(0),
            json!({"runtime_id":"instance", "microphone":"mic", "system":"speaker-monitor"})
        );
        for i in 1..requests.len() {
            assert_eq!(body(i), json!({"runtime_id":"instance"}));
        }
    }
}
