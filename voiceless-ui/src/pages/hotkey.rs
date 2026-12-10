use std::time::Duration;

use gpui::{
    AnyElement, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, Modifiers, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::{VoicelessApp, config::ConfigDraft};
use crate::{
    api::client::{ApiError, ConsoleClient},
    theme::Palette,
    ui::{TextChanged, TextInput, button},
};

const INJECTION_DELAY_MS: u64 = 3_000;
const INPUT_REFRESH: Duration = Duration::from_secs(2);

struct Gesture {
    field: &'static str,
    path: &'static str,
    title: (&'static str, &'static str),
    record_id: &'static str,
    clear_id: &'static str,
}

const GESTURES: [Gesture; 6] = [
    Gesture {
        field: "key",
        path: "hotkey.key",
        title: ("按住或点按", "Hold or tap"),
        record_id: "record-key",
        clear_id: "clear-key",
    },
    Gesture {
        field: "hold_key",
        path: "hotkey.hold_key",
        title: ("按住说话", "Hold to talk"),
        record_id: "record-hold-key",
        clear_id: "clear-hold-key",
    },
    Gesture {
        field: "toggle_key",
        path: "hotkey.toggle_key",
        title: ("点按切换", "Toggle dictation"),
        record_id: "record-toggle-key",
        clear_id: "clear-toggle-key",
    },
    Gesture {
        field: "cancel_key",
        path: "hotkey.cancel_key",
        title: ("取消录音", "Cancel dictation"),
        record_id: "record-cancel-key",
        clear_id: "clear-cancel-key",
    },
    Gesture {
        field: "raw_key",
        path: "hotkey.raw_key",
        title: ("原文直出", "Dictate without processing"),
        record_id: "record-raw-key",
        clear_id: "clear-raw-key",
    },
    Gesture {
        field: "repaste_key",
        path: "hotkey.repaste_key",
        title: ("重贴上次结果", "Paste last result"),
        record_id: "record-repaste-key",
        clear_id: "clear-repaste-key",
    },
];

const METHODS: [(&str, &str, &str); 4] = [
    ("fcitx5", "输入法", "Input method"),
    ("clipboard", "剪贴板粘贴", "Clipboard paste"),
    ("wtype", "模拟按键", "Simulated typing"),
    ("copy", "只复制到剪贴板", "Copy to clipboard"),
];

const COMMANDS: [(&str, &str, &str, &str); 6] = [
    ("inject.paste_tool", "粘贴工具", "Paste tool", "wtype"),
    (
        "inject.paste_command",
        "粘贴参数",
        "Paste arguments",
        "-M ctrl -k v",
    ),
    (
        "inject.wl_copy_command",
        "Wayland 剪贴板",
        "Wayland clipboard",
        "wl-copy",
    ),
    (
        "inject.wtype_command",
        "模拟按键工具",
        "Typing tool",
        "wtype",
    ),
    (
        "inject.x11_clipboard_command",
        "X11 剪贴板",
        "X11 clipboard",
        "xsel --clipboard --input",
    ),
    (
        "inject.focus_command",
        "粘贴前聚焦",
        "Focus before pasting",
        "",
    ),
];

#[derive(Deserialize)]
struct KeyChoice {
    code: String,
    evdev: String,
}

#[derive(Deserialize, PartialEq)]
struct NamedChoice {
    id: String,
    #[serde(alias = "name")]
    label: String,
}

#[derive(Default, Deserialize, PartialEq)]
struct AudioDevices {
    microphones: Vec<NamedChoice>,
    effective: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct OverlaySupport {
    available: bool,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct InjectionResult {
    ok: bool,
    method: String,
    message: String,
    delivery: String,
}

#[derive(Default)]
enum InjectionTest {
    #[default]
    Ready,
    Running(u64),
    Finished(Result<InjectionResult, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Input,
    NormalMode,
    CtrlMode,
    Key(usize),
}

enum CaptureIssue {
    Unsupported(String),
    Conflict(String, usize),
    ModifierSide,
}

struct Recording {
    gesture: usize,
    modifiers: u8,
    _blur: Subscription,
    _activation: Subscription,
}

struct CommandInput {
    input: Entity<TextInput>,
    applied: String,
    _subscription: Subscription,
}

pub(super) struct HotkeyPage {
    audio: Option<Result<AudioDevices, String>>,
    modes: Option<Result<Vec<NamedChoice>, String>>,
    keys: Option<Result<Vec<KeyChoice>, String>>,
    overlay: Option<Result<OverlaySupport, String>>,
    options_task: Option<Task<()>>,
    audio_task: Option<Task<()>>,
    picker: Option<Picker>,
    commands_open: bool,
    cli_open: bool,
    recording: Option<Recording>,
    capture_issue: Option<CaptureIssue>,
    record_focus: [FocusHandle; GESTURES.len()],
    pause_focus: FocusHandle,
    pending_pause_focus: bool,
    command_inputs: Option<[CommandInput; COMMANDS.len()]>,
    test_input: Option<Entity<TextInput>>,
    injection_test: InjectionTest,
}

impl HotkeyPage {
    pub(super) fn new(cx: &mut Context<VoicelessApp>) -> Self {
        Self {
            audio: None,
            modes: None,
            keys: None,
            overlay: None,
            options_task: None,
            audio_task: None,
            picker: None,
            commands_open: false,
            cli_open: false,
            recording: None,
            capture_issue: None,
            record_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            pause_focus: cx.focus_handle().tab_stop(true),
            pending_pause_focus: false,
            command_inputs: None,
            test_input: None,
            injection_test: InjectionTest::Ready,
        }
    }

    pub(super) fn is_recording(&self) -> bool {
        self.recording.is_some()
    }
}

fn load<T: DeserializeOwned>(console: &ConsoleClient, path: &str) -> Result<T, String> {
    decode(console.get(path))
}

fn decode<T: DeserializeOwned>(response: Result<Value, ApiError>) -> Result<T, String> {
    serde_json::from_value(response.map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

fn text<'a>(draft: &'a ConfigDraft, path: &str) -> &'a str {
    draft
        .value(path)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn toggle_value(draft: &ConfigDraft, path: &str) -> bool {
    draft
        .value(path)
        .and_then(Value::as_bool)
        .unwrap_or_default()
}

impl VoicelessApp {
    pub(super) fn load_hotkey_page(&mut self, cx: &mut Context<Self>) {
        self.load_settings(cx);
        let Some(console) = self.console.clone() else {
            return;
        };
        if self.hotkeys.audio_task.is_some() {
            return;
        }
        let audio_console = console.clone();
        self.hotkeys.audio_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let console = audio_console.clone();
                let audio = cx
                    .background_spawn(async move { load(&console, "/api/desktop/audio") })
                    .await;
                if this
                    .update(cx, |app, cx| {
                        if app.hotkeys.audio.as_ref() != Some(&audio) {
                            app.hotkeys.audio = Some(audio);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(INPUT_REFRESH).await;
            }
        }));
        let key_console = console.clone();
        let mode_console = console.clone();
        let keys = cx.background_spawn(async move { load(&key_console, "/api/hotkey/keys") });
        let modes = cx.background_spawn(async move { load(&mode_console, "/api/modes") });
        let overlay = cx.background_spawn(async move { load(&console, "/api/desktop/overlay") });
        self.hotkeys.options_task = Some(cx.spawn(async move |this, cx| {
            let (keys, modes, overlay) = futures_util::join!(keys, modes, overlay);
            let _ = this.update(cx, |app, cx| {
                app.hotkeys.keys = Some(keys);
                app.hotkeys.modes = Some(modes);
                app.hotkeys.overlay = Some(overlay);
                cx.notify();
            });
        }));
    }

    pub(super) fn deactivate_hotkey_page(&mut self, cx: &mut Context<Self>) {
        self.hotkeys.audio_task = None;
        self.hotkeys.options_task = None;
        self.hotkeys.picker = None;
        self.hotkeys.capture_issue = None;
        self.hotkeys.pending_pause_focus = false;
        self.cancel_hotkey_recording(cx);
    }

    pub(super) fn focus_pause_media(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_hotkey_recording(cx);
        self.hotkeys.pending_pause_focus = self.settings.draft.is_none();
        if !self.hotkeys.pending_pause_focus {
            self.hotkeys.pause_focus.focus(window);
        }
        cx.notify();
    }

    fn cancel_hotkey_recording(&mut self, cx: &mut Context<Self>) {
        if self.hotkeys.recording.take().is_some() {
            cx.notify();
        }
    }

    fn start_hotkey_recording(
        &mut self,
        gesture: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_recording = self
            .hotkeys
            .recording
            .as_ref()
            .is_some_and(|current| current.gesture == gesture);
        self.cancel_hotkey_recording(cx);
        self.hotkeys.picker = None;
        self.hotkeys.capture_issue = None;
        if !was_recording {
            let focus = self.hotkeys.record_focus[gesture].clone();
            focus.focus(window);
            let blur = cx.on_blur(&focus, window, |app, _, cx| app.cancel_hotkey_recording(cx));
            let activation = cx.observe_window_activation(window, |app, window, cx| {
                if !window.is_window_active() {
                    app.cancel_hotkey_recording(cx);
                }
            });
            self.hotkeys.recording = Some(Recording {
                gesture,
                modifiers: 0,
                _blur: blur,
                _activation: activation,
            });
        }
        cx.notify();
    }

    fn capture_hotkey_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(recording) = self.hotkeys.recording.as_ref() else {
            return;
        };
        let gesture = recording.gesture;
        if !self.hotkeys.record_focus[gesture].is_focused(window) {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        if event.is_held {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = key_mapping::modifier_bits(event.keystroke.modifiers) | recording.modifiers;
        self.cancel_hotkey_recording(cx);
        if key == "escape" && modifiers == 0 && GESTURES[gesture].field != "cancel_key" {
            return;
        }
        let Some(evdev) = key_mapping::from_gpui(key) else {
            self.hotkeys.capture_issue = Some(CaptureIssue::Unsupported(key.to_owned()));
            return;
        };
        if self
            .hotkeys
            .keys
            .as_ref()
            .and_then(|keys| keys.as_ref().ok())
            .is_some_and(|keys| !keys.iter().any(|key| key.evdev == evdev))
        {
            self.hotkeys.capture_issue = Some(CaptureIssue::Unsupported(key.to_owned()));
            return;
        }
        self.commit_hotkey(gesture, key_mapping::chord(&evdev, modifiers), window, cx);
    }

    fn capture_hotkey_modifiers(
        &mut self,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(recording) = self.hotkeys.recording.as_mut() else {
            return;
        };
        if !self.hotkeys.record_focus[recording.gesture].is_focused(window) {
            return;
        }
        let current = key_mapping::modifier_bits(modifiers);
        let previous = std::mem::replace(&mut recording.modifiers, current);
        if previous & !current == 0 {
            return;
        }
        let gesture = recording.gesture;
        self.cancel_hotkey_recording(cx);
        if cfg!(target_os = "linux") && previous.count_ones() > 1 {
            let (key, modifiers) = key_mapping::modifier_chord(previous);
            self.commit_hotkey(gesture, key_mapping::chord(key, modifiers), window, cx);
        } else {
            self.hotkeys.capture_issue = Some(CaptureIssue::ModifierSide);
        }
    }

    fn commit_hotkey(
        &mut self,
        gesture: usize,
        chord: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = &self.settings.draft else {
            return;
        };
        if let Some((other, _)) = GESTURES.iter().enumerate().find(|(other, binding)| {
            *other != gesture
                && key_mapping::overlap(
                    gesture == 0,
                    &chord,
                    *other == 0,
                    text(draft, binding.path),
                )
        }) {
            self.hotkeys.capture_issue = Some(CaptureIssue::Conflict(chord, other));
            cx.notify();
            return;
        }
        self.hotkeys.picker = None;
        self.hotkeys.capture_issue = None;
        self.edit_setting(GESTURES[gesture].path, chord.into(), window, cx);
    }
}

fn control(
    id: impl Into<gpui::ElementId>,
    label: impl IntoElement,
    p: Palette,
) -> gpui::Stateful<Div> {
    button(id, label, p)
        .tab_index(0)
        .border_1()
        .border_color(p.edge)
        .focus(move |style| style.border_color(p.accent))
}

fn group(title: &'static str, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .min_w_0()
        .w_full()
        .bg(p.card)
        .border_1()
        .border_color(p.edge)
        .rounded(px(16.))
        .p(px(14.))
        .child(div().text_size(px(16.)).child(title))
}

fn row(label: &'static str) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(div().child(label))
}

fn options() -> Div {
    div().flex().flex_wrap().gap(px(6.))
}

fn label_choice(selected: bool, label: impl AsRef<str>) -> String {
    if selected {
        format!("✓ {}", label.as_ref())
    } else {
        label.as_ref().to_owned()
    }
}

impl VoicelessApp {
    pub(super) fn render_hotkeys(
        &mut self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let language = self.language;
        let t = |zh, en| language.text(zh, en);
        if self.settings.draft.is_none() {
            return self.render_settings_unavailable(p, cx).into_any_element();
        }
        if self.hotkeys.pending_pause_focus {
            self.hotkeys.pending_pause_focus = false;
            let target = self.hotkeys.pause_focus.clone();
            window.on_next_frame(move |window, _| target.focus(window));
        }
        self.sync_hotkey_inputs(p, window, cx);
        let draft = self.settings.draft.as_ref().unwrap();
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(14.))
            .text_color(p.text)
            .capture_key_down(cx.listener(Self::capture_hotkey_key_down))
            .on_modifiers_changed(cx.listener(
                |app, event: &gpui::ModifiersChangedEvent, window, cx| {
                    app.capture_hotkey_modifiers(event.modifiers, window, cx);
                },
            ))
            .child(
                div()
                    .text_size(px(25.))
                    .child(t("快捷键与上屏", "Shortcuts and text delivery")),
            )
            .child(self.render_settings_status(draft, p, cx))
            .child(self.render_hotkey_audio(draft, p, cx))
            .child(self.render_microphone(draft, p, cx))
            .child(self.render_gestures(draft, p, cx))
            .child(self.render_injection(draft, p, cx))
            .child(self.render_injection_test(p, cx))
            .into_any_element()
    }

    fn render_hotkey_audio(&self, draft: &ConfigDraft, p: Palette, cx: &mut Context<Self>) -> Div {
        let language = self.language;
        let t = |zh, en| language.text(zh, en);
        let overlay = match self.hotkeys.overlay.as_ref() {
            Some(Ok(support)) if support.available => {
                let current = draft.value("audio.overlay").and_then(Value::as_bool);
                row(t("录音浮层", "Recording overlay"))
                    .child(
                        options().children(
                            [
                                ("overlay-default", None, t("跟随桌面", "Desktop default")),
                                ("overlay-show", Some(true), t("显示", "Show")),
                                ("overlay-hide", Some(false), t("关闭", "Hide")),
                            ]
                            .into_iter()
                            .map(|(id, value, title)| {
                                control(id, label_choice(current == value, title), p).on_click(
                                    cx.listener(move |app, _, window, cx| {
                                        app.edit_setting("audio.overlay", json!(value), window, cx);
                                    }),
                                )
                            }),
                        ),
                    )
                    .into_any_element()
            }
            Some(Ok(_)) if !cfg!(target_os = "linux") => div()
                .text_color(p.muted)
                .child(t(
                    "录音状态显示在 Voiceless 窗口中",
                    "Recording status appears in the Voiceless window",
                ))
                .into_any_element(),
            Some(Ok(support)) => div()
                .text_color(p.muted)
                .child(support.reason.clone().unwrap_or_else(|| {
                    t("录音浮层不可用", "Recording overlay is unavailable").to_owned()
                }))
                .into_any_element(),
            Some(Err(error)) => div()
                .text_color(p.err)
                .child(error.clone())
                .into_any_element(),
            None => div()
                .text_color(p.muted)
                .child(t("正在检查录音浮层…", "Checking recording overlay…"))
                .into_any_element(),
        };
        group(t("声音", "Audio behavior"), p)
            .child(self.hotkey_toggle(
                "audio.pause_media",
                t("录音时暂停播放", "Pause media while recording"),
                draft,
                p,
                cx,
            ))
            .child(self.hotkey_toggle(
                "audio.cues",
                t("开始与结束提示音", "Start and stop sounds"),
                draft,
                p,
                cx,
            ))
            .child(overlay)
    }

    fn hotkey_toggle(
        &self,
        path: &'static str,
        title: &'static str,
        draft: &ConfigDraft,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = toggle_value(draft, path);
        let state = if enabled {
            self.language.text("开", "On")
        } else {
            self.language.text("关", "Off")
        };
        let toggle = control(path, format!("{title} · {state}"), p).on_click(cx.listener(
            move |app, _, window, cx| {
                if let Some(draft) = &app.settings.draft {
                    app.edit_setting(path, (!toggle_value(draft, path)).into(), window, cx);
                }
            },
        ));
        if path == "audio.pause_media" {
            toggle
                .track_focus(&self.hotkeys.pause_focus)
                .debug_selector(|| "pause-media-toggle".to_owned())
                .into_any_element()
        } else {
            toggle.into_any_element()
        }
    }

    fn toggle_hotkey_picker(&mut self, picker: Picker, cx: &mut Context<Self>) {
        self.cancel_hotkey_recording(cx);
        self.hotkeys.picker = (self.hotkeys.picker != Some(picker)).then_some(picker);
        cx.notify();
    }

    fn render_microphone(&self, draft: &ConfigDraft, p: Palette, cx: &mut Context<Self>) -> Div {
        let language = self.language;
        let t = |zh, en| language.text(zh, en);
        let devices = self
            .hotkeys
            .audio
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let selected = text(draft, "audio.source");
        let microphones = devices.map_or(&[][..], |audio| audio.microphones.as_slice());
        let default = t("跟随系统默认", "Follow system default");
        let selected_label = if selected.is_empty() {
            default.to_owned()
        } else if let Some(microphone) = microphones.iter().find(|mic| mic.id == selected) {
            microphone.label.clone()
        } else if devices.is_some() {
            format!("{selected} · {}", t("未连接", "Disconnected"))
        } else {
            selected.to_owned()
        };
        let mut section = group(t("麦克风", "Microphone"), p).child(
            row(t("输入设备", "Input device")).child(
                control("audio-source", selected_label, p)
                    .debug_selector(|| "audio-source".to_owned())
                    .on_click(
                        cx.listener(|app, _, _, cx| app.toggle_hotkey_picker(Picker::Input, cx)),
                    ),
            ),
        );
        if self.hotkeys.picker == Some(Picker::Input) {
            section =
                section.child(
                    options()
                        .child(
                            control(
                                "audio-select-default",
                                label_choice(selected.is_empty(), default),
                                p,
                            )
                            .debug_selector(|| "audio-select-default".to_owned())
                            .on_click(cx.listener(
                                |app, _, window, cx| app.select_microphone(None, window, cx),
                            )),
                        )
                        .children(microphones.iter().map(|mic| {
                            let id = mic.id.clone();
                            control(
                                SharedString::from(format!("audio-select-{id}")),
                                label_choice(selected == mic.id, &mic.label),
                                p,
                            )
                            .on_click(cx.listener(
                                move |app, _, window, cx| {
                                    app.select_microphone(Some(id.clone()), window, cx)
                                },
                            ))
                        })),
                );
        }
        if let Some(effective) = devices.and_then(|audio| audio.effective.as_ref()) {
            let label = microphones
                .iter()
                .find(|mic| &mic.id == effective)
                .map_or(effective, |mic| &mic.label);
            section = section.child(div().text_color(p.muted).child(format!(
                "{} · {label}",
                t("当前麦克风", "Active microphone")
            )));
        }
        let error = match self.hotkeys.audio.as_ref() {
            Some(Ok(audio)) => audio.error.as_deref(),
            Some(Err(error)) => Some(error.as_str()),
            None if self.console.is_none() => Some(t("守护进程未连接", "Daemon is disconnected")),
            None => Some(t("正在读取麦克风…", "Reading microphones…")),
        };
        section.children(error.map(|message| div().text_color(p.muted).child(message.to_owned())))
    }

    fn select_microphone(
        &mut self,
        source: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hotkeys.picker = None;
        if self.settings.draft.as_ref().is_some_and(|draft| {
            text(draft, "audio.source") != source.as_deref().unwrap_or_default()
        }) {
            self.edit_setting("audio.source", json!(source), window, cx);
        }
        cx.notify();
    }

    fn render_gestures(&self, draft: &ConfigDraft, p: Palette, cx: &mut Context<Self>) -> Div {
        let language = self.language;
        let t = |zh, en| language.text(zh, en);
        let mut section = group(t("快捷键", "Shortcuts"), p)
            .children(
                GESTURES
                    .iter()
                    .enumerate()
                    .map(|(index, binding)| self.render_gesture(index, binding, draft, p, cx)),
            )
            .child(self.render_hotkey_listener(p))
            .child(self.render_hotkey_mode(Picker::NormalMode, draft, p, cx))
            .child(self.render_hotkey_mode(Picker::CtrlMode, draft, p, cx));
        if let Some(issue) = &self.hotkeys.capture_issue {
            let message = match issue {
                CaptureIssue::Unsupported(key) => format!(
                    "{} · {key}",
                    t("无法录制该键", "This key could not be recorded")
                ),
                CaptureIssue::Conflict(chord, other) => {
                    let (zh, en) = GESTURES[*other].title;
                    format!(
                        "{chord} · {} {}",
                        t("已用于", "Already used for"),
                        t(zh, en)
                    )
                }
                CaptureIssue::ModifierSide => t(
                    "请从按键列表选择单独的修饰键",
                    "Use the key list to select a standalone modifier",
                )
                .to_owned(),
            };
            section = section.child(div().text_color(p.err).child(message));
        }
        let threshold = draft
            .value("hotkey.hold_threshold_ms")
            .and_then(Value::as_u64)
            .unwrap_or(350);
        section = section
            .child(
                row(t("按住阈值", "Hold threshold")).child(
                    options()
                        .child(
                            control("hold-threshold-shorter", t("缩短", "Shorter"), p).on_click(
                                cx.listener(move |app, _, window, cx| {
                                    if threshold > 100 {
                                        app.edit_setting(
                                            "hotkey.hold_threshold_ms",
                                            threshold.saturating_sub(10).max(100).into(),
                                            window,
                                            cx,
                                        );
                                    }
                                }),
                            ),
                        )
                        .child(div().px(px(6.)).child(format!("{threshold} ms")))
                        .child(
                            control("hold-threshold-longer", t("延长", "Longer"), p).on_click(
                                cx.listener(move |app, _, window, cx| {
                                    if threshold < 1_000 {
                                        app.edit_setting(
                                            "hotkey.hold_threshold_ms",
                                            (threshold + 10).min(1_000).into(),
                                            window,
                                            cx,
                                        );
                                    }
                                }),
                            ),
                        ),
                ),
            )
            .child(
                control(
                    "hotkey-cli",
                    t("快捷键的 CLI 命令", "Shortcut CLI commands"),
                    p,
                )
                .on_click(cx.listener(|app, _, _, cx| {
                    app.hotkeys.cli_open = !app.hotkeys.cli_open;
                    cx.notify();
                })),
            );
        if self.hotkeys.cli_open {
            section = section.children(
                [
                    (1, "voiceless ctl start / voiceless ctl stop"),
                    (2, "voiceless ctl toggle"),
                    (3, "voiceless ctl cancel"),
                    (4, "voiceless ctl toggle --mode raw"),
                    (5, "voiceless ctl repaste"),
                ]
                .map(|(gesture, command)| {
                    let (zh, en) = GESTURES[gesture].title;
                    row(t(zh, en)).child(div().text_color(p.muted).child(command))
                }),
            );
        }
        section
    }

    fn render_gesture(
        &self,
        index: usize,
        binding: &Gesture,
        draft: &ConfigDraft,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let language = self.language;
        let t = |zh, en| language.text(zh, en);
        let recording = self
            .hotkeys
            .recording
            .as_ref()
            .is_some_and(|recording| recording.gesture == index);
        let chord = text(draft, binding.path);
        let (zh, en) = binding.title;
        let keys = self
            .hotkeys
            .keys
            .as_ref()
            .and_then(|keys| keys.as_ref().ok());
        let binding_status = self.runtime.status.as_ref().and_then(|status| {
            status.hotkey["bindings"]
                .as_array()?
                .iter()
                .find(|value| value["field"].as_str() == Some(binding.field))
        });
        let record_title = if recording {
            t("取消录制", "Cancel recording")
        } else {
            t("录制", "Record")
        };
        let mut actions = options()
            .items_center()
            .child(div().text_color(p.muted).child(if recording {
                t("按键…", "Press a key…").to_owned()
            } else if chord.is_empty() {
                t("未设置", "Unassigned").to_owned()
            } else {
                key_label(chord, keys)
            }))
            .child(
                control(binding.record_id, record_title, p)
                    .track_focus(&self.hotkeys.record_focus[index])
                    .debug_selector(move || GESTURES[index].record_id.to_owned())
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.start_hotkey_recording(index, window, cx)
                    })),
            );
        if !chord.is_empty() {
            actions = actions.child(
                control(binding.clear_id, t("清除", "Clear"), p)
                    .debug_selector(move || GESTURES[index].clear_id.to_owned())
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.cancel_hotkey_recording(cx);
                        app.hotkeys.capture_issue = None;
                        app.hotkeys.picker = None;
                        app.edit_setting(GESTURES[index].path, Value::Null, window, cx);
                    })),
            );
        }
        if keys.is_some_and(|keys| !keys.is_empty()) {
            actions = actions.child(
                control(
                    SharedString::from(format!("pick-{}", binding.field)),
                    t("选择按键", "Choose key"),
                    p,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.toggle_hotkey_picker(Picker::Key(index), cx)
                })),
            );
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(row(t(zh, en)).child(actions));
        if let Some(active) = binding_status
            .and_then(|value| Some((value["chord"].as_str()?, value["keyboards"].as_u64()?)))
        {
            let label = if active.1 > 0 {
                t("生效", "Active")
            } else {
                t("不可用", "Unavailable")
            };
            let color = if active.1 > 0 { p.accent } else { p.err };
            section = section.child(
                div()
                    .text_size(px(12.))
                    .text_color(color)
                    .child(format!("{label} · {}", key_label(active.0, keys))),
            );
        }
        if self.hotkeys.picker == Some(Picker::Key(index)) {
            section = section.child(options().children(keys.into_iter().flatten().map(|key| {
                let evdev = key.evdev.clone();
                control(
                    SharedString::from(format!("choose-{evdev}")),
                    key.code.clone(),
                    p,
                )
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.commit_hotkey(index, evdev.clone(), window, cx)
                }))
            })));
        }
        section
    }

    fn render_hotkey_listener(&self, p: Palette) -> Div {
        let language = self.language;
        let t = |zh, en| language.text(zh, en);
        let mut listener = div().text_size(px(13.)).text_color(p.muted);
        if let Some(status) = self
            .runtime
            .status
            .as_ref()
            .filter(|status| status.hotkey.is_object())
        {
            if let Some(error) = status.hotkey["error"].as_str() {
                listener = listener.child(div().text_color(p.err).child(error.to_owned()));
            }
            let portal = &status.hotkey["portal"];
            if let Some(trigger) = portal["trigger"].as_str() {
                listener = listener.child(div().child(format!(
                    "{} · {trigger}",
                    t("系统快捷键", "System shortcut")
                )));
            }
            if let Some(error) = portal["error"].as_str() {
                listener = listener.child(div().child(format!(
                    "{} · {error}",
                    t("系统快捷键不可用", "System shortcut unavailable")
                )));
            }
        } else {
            listener = listener.child(t(
                "等待运行时快捷键状态",
                "Waiting for active shortcut status",
            ));
        }
        if let Some(Err(error)) = &self.hotkeys.keys {
            listener = listener.child(div().child(error.clone()));
        }
        listener
    }

    fn render_hotkey_mode(
        &self,
        picker: Picker,
        draft: &ConfigDraft,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let language = self.language;
        let t = |zh, en| language.text(zh, en);
        let ctrl = picker == Picker::CtrlMode;
        let path = if ctrl {
            "hotkey.ctrl_mode"
        } else {
            "hotkey.mode"
        };
        let label = if ctrl {
            t("Ctrl 模式", "Ctrl mode")
        } else {
            t("点按与按住模式", "Hold and tap mode")
        };
        let current = text(draft, path);
        let modes = self
            .hotkeys
            .modes
            .as_ref()
            .and_then(|modes| modes.as_ref().ok());
        let choices = std::iter::once(("", t("默认", "Default")))
            .filter(|_| !ctrl)
            .chain(
                modes
                    .into_iter()
                    .flatten()
                    .filter(|mode| mode.id != "raw")
                    .map(|mode| (mode.id.as_str(), mode.label.as_str())),
            )
            .chain(std::iter::once(("raw", t("原文直出", "Raw text"))));
        let current_title = choices
            .clone()
            .find(|(id, _)| *id == current)
            .map_or(current, |(_, title)| title);
        let mut section =
            div().flex().flex_col().gap(px(6.)).child(row(label).child(
                control(path, current_title.to_owned(), p).on_click(
                    cx.listener(move |app, _, _, cx| app.toggle_hotkey_picker(picker, cx)),
                ),
            ));
        if self.hotkeys.picker == Some(picker) {
            section = section.child(options().children(choices.map(|(id, title)| {
                let id = id.to_owned();
                control(
                    SharedString::from(format!("{path}-{id}")),
                    label_choice(current == id, title),
                    p,
                )
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.hotkeys.picker = None;
                    app.edit_setting(path, id.clone().into(), window, cx);
                }))
            })));
            if let Some(Err(error)) = &self.hotkeys.modes {
                section = section.child(div().text_color(p.err).child(error.clone()));
            }
        }
        section
    }
}

fn key_label(chord: &str, keys: Option<&Vec<KeyChoice>>) -> String {
    chord
        .split('+')
        .map(|part| {
            keys.and_then(|keys| keys.iter().find(|key| key.evdev == part))
                .map_or_else(
                    || part.strip_prefix("KEY_").unwrap_or(part),
                    |key| key.code.as_str(),
                )
        })
        .collect::<Vec<_>>()
        .join("+")
}

impl VoicelessApp {
    fn sync_hotkey_inputs(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) {
        let language = self.language;
        let hint = language.text("测试文字", "Test text");
        let test_input = self.hotkeys.test_input.get_or_insert_with(|| {
            cx.new(|cx| {
                TextInput::new(
                    language.text("Voiceless 上屏测试 ✓", "Voiceless delivery test ✓"),
                    hint,
                    p,
                    cx,
                )
            })
        });
        test_input.update(cx, |input, cx| {
            input.set_palette(p, cx);
            input.set_hint(hint, cx);
        });
        if !cfg!(target_os = "linux") || !self.hotkeys.commands_open {
            return;
        }
        let Some(draft) = &self.settings.draft else {
            return;
        };
        let inputs = self.hotkeys.command_inputs.get_or_insert_with(|| {
            COMMANDS.map(|(path, _, _, hint)| {
                let applied = text(draft, path).to_owned();
                let input = cx.new(|cx| TextInput::new(applied.clone(), hint, p, cx));
                let subscription = cx.subscribe_in(
                    &input,
                    window,
                    move |app, input, _: &TextChanged, window, cx| {
                        let value = input.read(cx).text().to_owned();
                        app.edit_setting(path, value.into(), window, cx);
                    },
                );
                CommandInput {
                    input,
                    applied,
                    _subscription: subscription,
                }
            })
        });
        for ((path, _, _, _), command) in COMMANDS.into_iter().zip(inputs) {
            let value = text(draft, path);
            command.input.update(cx, |input, cx| {
                input.set_palette(p, cx);
                if command.applied != value {
                    if input.text() != value {
                        input.set_text(value.to_owned(), cx);
                    }
                    command.applied = value.to_owned();
                }
            });
        }
    }

    fn render_injection(&self, draft: &ConfigDraft, p: Palette, cx: &mut Context<Self>) -> Div {
        let language = self.language;
        let t = |zh, en| language.text(zh, en);
        let linux = cfg!(target_os = "linux");
        let prefer = text(draft, "inject.prefer");
        let effective = if !linux && prefer != "copy" {
            "clipboard"
        } else {
            prefer
        };
        let mut section = group(t("上屏方式", "Text delivery method"), p).child(
            options().children(
                METHODS
                    .into_iter()
                    .filter(|(id, _, _)| linux || matches!(*id, "clipboard" | "copy"))
                    .map(|(id, zh, en)| {
                        control(id, label_choice(effective == id, t(zh, en)), p).on_click(
                            cx.listener(move |app, _, window, cx| {
                                let selected = app
                                    .settings
                                    .draft
                                    .as_ref()
                                    .map(|draft| text(draft, "inject.prefer"));
                                if selected != Some(id)
                                    && (linux || id != "clipboard" || selected == Some("copy"))
                                {
                                    app.edit_setting("inject.prefer", id.into(), window, cx);
                                }
                            }),
                        )
                    }),
            ),
        );
        if !linux {
            return section;
        }
        if prefer == "fcitx5" {
            section = section.child(self.hotkey_toggle(
                "inject.preedit",
                t("输入框内实时预编辑", "Show live text in the target input"),
                draft,
                p,
                cx,
            ));
        }
        section = section
            .child(self.hotkey_toggle(
                "inject.clipboard_fallback",
                t("失败时回退剪贴板", "Use clipboard on failure"),
                draft,
                p,
                cx,
            ))
            .child(
                control("injection-commands", t("上屏命令", "Delivery commands"), p).on_click(
                    cx.listener(|app, _, _, cx| {
                        app.hotkeys.commands_open = !app.hotkeys.commands_open;
                        cx.notify();
                    }),
                ),
            );
        if self.hotkeys.commands_open
            && let Some(inputs) = &self.hotkeys.command_inputs
        {
            section = section.children(COMMANDS.iter().zip(inputs).map(
                |((_, zh, en, _), command)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(t(zh, en))
                        .child(command.input.clone())
                },
            ));
            let timeout = draft
                .value("inject.timeout_seconds")
                .and_then(Value::as_f64)
                .unwrap_or(10.0);
            section = section.child(
                row(t("上屏超时", "Delivery timeout")).child(
                    options()
                        .items_center()
                        .child(
                            control("inject-timeout-shorter", t("缩短", "Shorter"), p).on_click(
                                cx.listener(move |app, _, window, cx| {
                                    if timeout > 0.5 {
                                        app.edit_setting(
                                            "inject.timeout_seconds",
                                            json!((timeout - 0.5).max(0.5)),
                                            window,
                                            cx,
                                        );
                                    }
                                }),
                            ),
                        )
                        .child(div().child(format!("{timeout} s")))
                        .child(
                            control("inject-timeout-longer", t("延长", "Longer"), p).on_click(
                                cx.listener(move |app, _, window, cx| {
                                    if timeout < 60.0 {
                                        app.edit_setting(
                                            "inject.timeout_seconds",
                                            json!((timeout + 0.5).min(60.0)),
                                            window,
                                            cx,
                                        );
                                    }
                                }),
                            ),
                        ),
                ),
            );
        }
        section
    }

    fn render_injection_test(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let language = self.language;
        let t = |zh, en| language.text(zh, en);
        let section = group(t("上屏测试", "Delivery test"), p)
            .child(div().text_size(px(13.)).text_color(p.muted).child(t(
                "测试使用已保存的设置。开始后，切换到目标输入框。",
                "The test uses saved settings. After starting it, switch to the target input.",
            )))
            .children(self.hotkeys.test_input.iter().cloned());
        if let InjectionTest::Running(seconds) = self.hotkeys.injection_test {
            let message = if seconds > 0 {
                format!(
                    "{} · {seconds}",
                    t("请聚焦目标输入框", "Focus the target input")
                )
            } else {
                t("正在测试上屏…", "Testing delivery…").to_owned()
            };
            return section.child(div().text_color(p.accent).child(message));
        }
        let section = section.child(
            control("run-injection-test", t("开始测试", "Start test"), p)
                .on_click(cx.listener(|app, _, _, cx| app.start_injection_test(cx))),
        );
        match &self.hotkeys.injection_test {
            InjectionTest::Finished(Ok(result)) => {
                let method = METHODS
                    .iter()
                    .find(|(id, _, _)| *id == result.method)
                    .map_or(result.method.as_str(), |(_, zh, en)| t(zh, en));
                let status = match result.delivery.as_str() {
                    "committed" => t("已提交", "Committed"),
                    "copied" => t("已复制", "Copied"),
                    "unconfirmed" => t(
                        "上屏未确认，请检查目标输入框",
                        "Delivery unconfirmed. Check the target input.",
                    ),
                    _ => t("上屏失败", "Delivery failed"),
                };
                let mut status = if method.is_empty() {
                    status.to_owned()
                } else {
                    format!("{status} · {method}")
                };
                if !result.message.is_empty() {
                    status.push_str(" · ");
                    status.push_str(&result.message);
                }
                section.child(
                    div()
                        .text_color(if result.ok { p.accent } else { p.err })
                        .child(status),
                )
            }
            InjectionTest::Finished(Err(error)) => {
                section.child(div().text_color(p.err).child(error.clone()))
            }
            _ => section,
        }
    }

    fn start_injection_test(&mut self, cx: &mut Context<Self>) {
        if matches!(self.hotkeys.injection_test, InjectionTest::Running(_)) {
            return;
        }
        let language = self.language;
        let Some(console) = self.console.clone() else {
            self.hotkeys.injection_test = InjectionTest::Finished(Err(language
                .text("守护进程未连接", "Daemon is disconnected")
                .to_owned()));
            cx.notify();
            return;
        };
        let Some(input) = &self.hotkeys.test_input else {
            return;
        };
        let value = input.read(cx).text();
        if value.trim().is_empty() {
            self.hotkeys.injection_test = InjectionTest::Finished(Err(language
                .text("请输入测试文字", "Enter test text")
                .to_owned()));
            cx.notify();
            return;
        }
        let payload = json!({"text": value, "delay_ms": INJECTION_DELAY_MS});
        let seconds = INJECTION_DELAY_MS / 1_000;
        self.hotkeys.injection_test = InjectionTest::Running(seconds);
        cx.notify();
        let request = cx.background_spawn(async move {
            let mut response = console
                .post_long("/api/inject/test", Some(&payload))
                .map_err(|error| error.to_string())?;
            serde_json::from_value(response["injection"].take()).map_err(|error| error.to_string())
        });
        cx.spawn(async move |this, cx| {
            for remaining in (0..seconds).rev() {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this
                    .update(cx, |app, cx| {
                        app.hotkeys.injection_test = InjectionTest::Running(remaining);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = request.await;
            let _ = this.update(cx, |app, cx| {
                app.hotkeys.injection_test = InjectionTest::Finished(result);
                cx.notify();
            });
        })
        .detach();
    }
}

mod key_mapping {
    use gpui::Modifiers;

    const MODIFIERS: [(&str, &str, &str, u8); 4] = [
        ("Ctrl", "CTRL", "KEY_LEFTCTRL", 1),
        ("Alt", "ALT", "KEY_LEFTALT", 2),
        ("Shift", "SHIFT", "KEY_LEFTSHIFT", 4),
        ("Super", "META", "KEY_LEFTMETA", 8),
    ];

    // GPUI exposes XKB names with the keypad prefix stripped. The key
    // picker covers physical keys that GPUI cannot distinguish.
    pub(super) fn from_gpui(key: &str) -> Option<String> {
        let evdev = match key {
            "scroll_lock" | "scrolllock" => "KEY_SCROLLLOCK",
            "escape" => "KEY_ESC",
            "pause" => "KEY_PAUSE",
            "caps_lock" | "capslock" => "KEY_CAPSLOCK",
            "insert" => "KEY_INSERT",
            "print" | "printscreen" | "sys_req" => "KEY_SYSRQ",
            "menu" | "contextmenu" => "KEY_COMPOSE",
            "num_lock" | "numlock" => "KEY_NUMLOCK",
            "add" => "KEY_KPPLUS",
            "subtract" => "KEY_KPMINUS",
            "multiply" => "KEY_KPASTERISK",
            "divide" => "KEY_KPSLASH",
            "decimal" => "KEY_KPDOT",
            _ => {
                let number = key.strip_prefix('f')?.parse::<u8>().ok()?;
                return (1..=24).contains(&number).then(|| format!("KEY_F{number}"));
            }
        };
        Some(evdev.to_owned())
    }

    pub(super) fn modifier_bits(modifiers: Modifiers) -> u8 {
        u8::from(modifiers.control)
            | (u8::from(modifiers.alt) << 1)
            | (u8::from(modifiers.shift) << 2)
            | (u8::from(modifiers.platform) << 3)
    }

    pub(super) fn modifier_chord(bits: u8) -> (&'static str, u8) {
        let &(_, _, key, own) = MODIFIERS
            .iter()
            .rev()
            .find(|entry| bits & entry.3 != 0)
            .unwrap();
        (key, bits & !own)
    }

    pub(super) fn chord(key: &str, bits: u8) -> String {
        let mut chord = String::new();
        for (name, _, _, bit) in MODIFIERS {
            if bits & bit != 0 {
                chord.push_str(name);
                chord.push('+');
            }
        }
        chord.push_str(key);
        chord
    }

    fn canonical(chord: &str, legacy: bool) -> (&str, Option<u8>) {
        let Some((modifiers, key)) = chord.rsplit_once('+') else {
            return (chord, (!legacy).then_some(0));
        };
        let bits = modifiers.split('+').fold(0, |bits, name| {
            bits | MODIFIERS
                .iter()
                .find(|entry| entry.0 == name)
                .map_or(0, |entry| entry.3)
        });
        if cfg!(target_os = "linux") && bits > 0 {
            let suffix = key
                .strip_prefix("KEY_LEFT")
                .or_else(|| key.strip_prefix("KEY_RIGHT"));
            if let Some((_, _, _, own)) = MODIFIERS.iter().find(|entry| Some(entry.1) == suffix) {
                let (key, modifiers) = modifier_chord(bits | own);
                return (key, Some(modifiers));
            }
        }
        (key, Some(bits))
    }

    pub(super) fn overlap(legacy: bool, chord: &str, other_legacy: bool, other: &str) -> bool {
        let (key, modifiers) = canonical(chord, legacy);
        let (other_key, other_modifiers) = canonical(other, other_legacy);
        key == other_key
            && (modifiers.is_none() || other_modifiers.is_none() || modifiers == other_modifiers)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, px, size};
    use serde_json::{Value, json};

    use super::super::{Tab, e2e_tests::test_app};
    use super::*;

    #[test]
    fn maps_supported_gpui_keys_and_normalizes_modifier_chords() {
        assert_eq!(
            key_mapping::from_gpui("scroll_lock").as_deref(),
            Some("KEY_SCROLLLOCK")
        );
        assert_eq!(key_mapping::from_gpui("f24").as_deref(), Some("KEY_F24"));
        assert_eq!(key_mapping::from_gpui("add").as_deref(), Some("KEY_KPPLUS"));
        assert_eq!(key_mapping::from_gpui("0"), None);
        assert!(key_mapping::overlap(
            false,
            "Alt+Ctrl+KEY_F8",
            false,
            "Ctrl+Alt+KEY_F8"
        ));
        assert!(!key_mapping::overlap(false, "KEY_F8", false, "Ctrl+KEY_F8"));
        #[cfg(target_os = "linux")]
        assert!(key_mapping::overlap(
            false,
            "Ctrl+KEY_RIGHTMETA",
            false,
            "Super+KEY_LEFTCTRL"
        ));
    }

    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn typing_a_command_edits_the_draft_without_running_window_shortcuts(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut app = test_app(cx);
            app.tab = Tab::Hotkeys;
            app.hotkeys.commands_open = true;
            app.settings.draft = ConfigDraft::from_config(json!({
                "revision": "r1", "inject": {"paste_tool": ""},
            }));
            app
        });
        cx.simulate_resize(size(px(1100.), px(1350.)));
        cx.run_until_parked();
        let input = view.read_with(cx, |app, _| {
            app.hotkeys.command_inputs.as_ref().unwrap()[0]
                .input
                .clone()
        });
        cx.update(|window, cx| input.read(cx).focus(window));
        cx.simulate_keystrokes("t 2");
        view.read_with(cx, |app, _| {
            assert_eq!(app.tab, Tab::Hotkeys);
            assert_eq!(
                app.settings
                    .draft
                    .as_ref()
                    .unwrap()
                    .value("inject.paste_tool"),
                Some(&json!("t2"))
            );
        });
    }

    #[gpui::test]
    fn records_shortcut_into_draft_and_clears_it(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut app = test_app(cx);
            app.tab = Tab::Hotkeys;
            app.settings.draft = ConfigDraft::from_config(json!({
                "revision": "r1", "hotkey": {"key": "KEY_F8", "hold_key": "KEY_F7"},
            }));
            window.focus(&app.focus_handle);
            app
        });
        cx.simulate_resize(size(px(1100.), px(1100.)));
        cx.run_until_parked();
        let record = cx.debug_bounds("record-hold-key").unwrap().center();
        cx.simulate_click(record, Modifiers::none());
        cx.simulate_keystrokes("ctrl-f8");
        view.read_with(cx, |app, _| {
            assert_eq!(app.tab, Tab::Hotkeys);
            assert_eq!(
                app.settings
                    .draft
                    .as_ref()
                    .unwrap()
                    .value("hotkey.hold_key"),
                Some(&json!("KEY_F7"))
            );
            assert!(app.hotkeys.capture_issue.is_some());
        });
        cx.simulate_click(record, Modifiers::none());
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |app, _| assert!(!app.hotkeys.is_recording()));
        cx.simulate_click(record, Modifiers::none());
        cx.simulate_keystrokes("ctrl-shift-f9");
        view.read_with(cx, |app, _| {
            assert_eq!(
                app.settings
                    .draft
                    .as_ref()
                    .unwrap()
                    .value("hotkey.hold_key"),
                Some(&json!("Ctrl+Shift+KEY_F9"))
            );
        });
        let clear = cx.debug_bounds("clear-hold-key").unwrap().center();
        cx.simulate_click(clear, Modifiers::none());
        view.update(cx, |app, _| {
            let save = app.settings.draft.as_mut().unwrap().begin_save().unwrap();
            assert_eq!(
                save.fields,
                json!({"hotkey.hold_key": null})
                    .as_object()
                    .unwrap()
                    .clone()
            );
        });
    }

    #[gpui::test]
    fn disconnected_microphone_is_kept_until_the_user_selects_default(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut app = test_app(cx);
            app.tab = Tab::Hotkeys;
            app.settings.draft = ConfigDraft::from_config(json!({
                "revision": "r1", "audio": {"source": "unplugged"},
            }));
            app.hotkeys.audio = Some(Ok(AudioDevices {
                microphones: vec![NamedChoice {
                    id: "usb".into(),
                    label: "USB microphone".into(),
                }],
                effective: Some("usb".into()),
                ..Default::default()
            }));
            app
        });
        cx.simulate_resize(size(px(1100.), px(1100.)));
        cx.run_until_parked();
        view.read_with(cx, |app, _| {
            let draft = app.settings.draft.as_ref().unwrap();
            assert_eq!(draft.value("audio.source"), Some(&json!("unplugged")));
            assert!(!draft.is_dirty());
        });
        let source = cx.debug_bounds("audio-source").unwrap().center();
        cx.simulate_click(source, Modifiers::none());
        let default = cx.debug_bounds("audio-select-default").unwrap().center();
        cx.simulate_click(default, Modifiers::none());
        view.update(cx, |app, _| {
            let save = app.settings.draft.as_mut().unwrap().begin_save().unwrap();
            assert_eq!(save.fields.get("audio.source"), Some(&Value::Null));
        });
    }
}
