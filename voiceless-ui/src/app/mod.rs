//! Native desktop window and process lifecycle.

pub(crate) mod config;
mod dictation;
#[path = "../pages/hotkey.rs"]
mod hotkey;
#[path = "../pages/live.rs"]
mod live;
mod nav;
mod navigation;
mod page_views;
pub(crate) mod runtime;
mod settings;
pub(crate) use settings::ConfigEditor;
mod tray_action;

use crate::inbox;
use crate::noctalia::{self, Surface};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

use gpui::prelude::FluentBuilder;
use gpui::{
    Animation, AnimationExt, App, AppContext, Application, Bounds, ClipboardItem, Context,
    ElementId, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, ease_out_quint, px, size, svg,
};
use time::{Duration as TimeDuration, OffsetDateTime};

use crate::api::client::ConsoleClient;
use crate::api::control;
use crate::api::events::{FeedMsg, spawn_feed};
use crate::api::stats::{self, StatsSource};
use crate::assets::Assets;
use crate::chart::{DonutSlice, donut_chart};
use crate::data::{
    ConfigSnapshot, DaemonEvent, StatsSnapshot, backend_label, fmt_duration, fmt_num,
    fmt_short_time, format_ymd, load_config, load_stats, local_utc_offset, spawn_daemon_bridge,
};
use crate::theme::{Palette, ThemeMode};
use crate::tray::{TrayAction, TrayBridge, TrayState, spawn_tray};
use crate::ui::{DisplayPreferences, Language, actions, button, card, column, section_title};
use crate::{api, data};
use nav::Tab;

/// Preferred UI font on this machine (matches Noctalia's Maple Mono NF CN +
/// Noto Sans CJK SC crisp sans-serif hierarchy).
const UI_FONT: &str = "Noto Sans CJK SC";
const MONO_FONT: &str = "Maple Mono NF CN";
const SIDEBAR_WIDTH: Pixels = px(noctalia::RAIL_W);

fn recent_line(text: &SharedString) -> SharedString {
    let body = text.trim_start_matches(['\r', '\n']);
    let prefix = crate::ui::grapheme_prefix(body, 240);
    let line = prefix
        .split_once(['\r', '\n'])
        .map_or(prefix, |(first, _)| first);
    if line.len() == text.len() {
        text.clone()
    } else if line.len() < body.len() || body.is_empty() {
        format!("{line}…").into()
    } else {
        line.to_owned().into()
    }
}

/// Keep the label out of the flex measurement pass. GPUI shortens its font
/// runs when truncating, so an initial zero-width pass can spoil the final fit.
fn truncated_line(text: impl IntoElement, color: gpui::Hsla) -> gpui::Div {
    div().relative().w_full().h(px(22.)).child(
        div()
            .absolute()
            .inset_0()
            .text_size(px(13.5))
            .text_color(color)
            .truncate()
            .child(text),
    )
}

/// The `[hotkey] key` string as the docs name it: `"Ctrl+KEY_RIGHTMETA"`
/// reads "Ctrl+右Win". Keys without a friendlier name lose their `KEY_`
/// prefix; modifiers pass through unchanged.
fn hotkey_label(hotkey: &str) -> String {
    hotkey
        .split('+')
        .filter(|part| !part.is_empty())
        .map(|part| match part {
            "KEY_LEFTMETA" => "左Win",
            "KEY_RIGHTMETA" => "右Win",
            "KEY_LEFTALT" => "左Alt",
            "KEY_RIGHTALT" => "右Alt",
            "KEY_LEFTCTRL" => "左Ctrl",
            "KEY_RIGHTCTRL" => "右Ctrl",
            "KEY_LEFTSHIFT" => "左Shift",
            "KEY_RIGHTSHIFT" => "右Shift",
            "KEY_SCROLLLOCK" => "ScrollLock",
            "KEY_CAPSLOCK" => "CapsLock",
            "KEY_NUMLOCK" => "NumLock",
            "KEY_SYSRQ" => "PrtSc",
            "KEY_PAUSE" => "Pause",
            "KEY_INSERT" => "Insert",
            "KEY_COMPOSE" => "Menu",
            other => other.strip_prefix("KEY_").unwrap_or(other),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// At most one read in flight. A newer request invalidates its result immediately,
/// even if the user selects the original range again before the next poll.
#[derive(Default)]
struct StatsRefresh {
    pending: bool,
    running: bool,
}

impl StatsRefresh {
    fn begin(&mut self) -> bool {
        if self.running || !self.pending {
            return false;
        }
        self.pending = false;
        self.running = true;
        true
    }

    fn finish(&mut self) -> bool {
        self.running = false;
        !self.pending
    }
}

struct VoicelessApp {
    focus_handle: FocusHandle,
    tab: Tab,
    theme: ThemeMode,
    scheme: &'static str,
    language: Language,
    reduced_motion: bool,
    dictation: dictation::Dictation,
    navigation: navigation::Navigation,
    pages: page_views::PageViews,
    hotkeys: hotkey::HotkeyPage,
    stats: StatsSnapshot,
    activity: Activity,
    config: ConfigSnapshot,
    stats_source: Option<StatsSource>,
    refresh: StatsRefresh,
    wake: Arc<Notify>,
    console: Option<ConsoleClient>,
    window_days: i64,
    selected_date: Option<time::Date>,
    daemon_state: String,
    daemon_mode: String,
    runtime: runtime::Runtime,
    bus_paused: Option<bool>,
    settings: settings::Settings,
    live_details: live::LiveDetails,
    level: f32,
    level_bars: [f32; 16],
    transcript: data::Transcript,
    live_note: String,
    copied_id: Option<String>,
    toast: Option<String>,
    anim_epoch: u64,
    tray: TrayBridge,
}

/// Dense daily counts shared by the calendar and trend chart. Index once per
/// snapshot so rendering a microphone level never reparses dates or history.
struct Activity {
    start: time::Date,
    counts: Vec<i64>,
    peak: i64,
    chars: i64,
    records: i64,
}

impl Activity {
    fn new(stats: &StatsSnapshot, days: i64, today: time::Date) -> Self {
        let start = today - TimeDuration::days(days - 1);
        let mut counts = vec![0; days as usize];
        let mut chars = 0;
        let mut records = 0;
        for day in &stats.daily {
            if let Some(date) = data::parse_ymd(&day.date)
                && let Some(count) = counts.get_mut((date - start).whole_days() as usize)
            {
                *count = day.characters;
                chars += day.characters;
                records += day.records;
            }
        }
        let peak = counts.iter().copied().max().unwrap_or_default().max(1);
        Self {
            start,
            counts,
            peak,
            chars,
            records,
        }
    }

    fn level(&self, index: usize) -> usize {
        let ratio = self.counts[index] as f64 / self.peak as f64;
        [0., 0.25, 0.52, 0.78].partition_point(|&threshold| threshold < ratio)
    }
}

impl Focusable for VoicelessApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl VoicelessApp {
    fn new(
        initial_tab: Tab,
        initial_theme: ThemeMode,
        tray: TrayBridge,
        bus: tokio::sync::watch::Sender<bool>,
        cx: &mut Context<Self>,
    ) -> Self {
        let wake = Arc::new(Notify::new());
        let signal = wake.clone();
        let fallback = bus.clone();
        let listener = cx.spawn(async move |this, cx| {
            let (discovered_tx, discovered_rx) = inbox::channel(&signal);
            let mut next_probe = Instant::now();
            let mut next_fade = None;
            let mut discovering = false;
            let mut known_console: Option<ConsoleClient> = None;
            let mut feed: Option<(mpsc::Receiver<FeedMsg>, api::events::FeedStop)> = None;
            let mut connected = false;
            loop {
                if !connected && !discovering && Instant::now() >= next_probe {
                    discovering = true;
                    let tx = discovered_tx.clone();
                    cx.background_executor().spawn(async move {
                        let result = api::client::connect();
                        let bus_state = matches!(&result, Ok(None)).then(data::query_initial_daemon_state);
                        let _ = tx.send((result, bus_state));
                    }).detach();
                }
                let discovery = discovered_rx.try_recv().ok();
                if discovery.is_some() {
                    discovering = false;
                    next_probe = Instant::now() + Duration::from_secs(3);
                }
                let alive = this.update(cx, |app, cx| {
                    let mut changed = false;
                    if let Some((events, _stop)) = &feed {
                        for message in events.try_iter() {
                            let snapshot = matches!(&message, FeedMsg::Line(event) if event["type"] == "snapshot");
                            let disconnected = matches!(&message, FeedMsg::Disconnected { .. });
                            // Repeated HTTP failures must not clear a working bus session.
                            if disconnected && !connected && app.daemon_state != "down" { continue; }
                            let applied = app.handle_runtime_message(message, cx);
                            if snapshot && applied {
                                if !connected {
                                    fallback.send_replace(false);
                                    app.refresh_modes(cx);
                                    connected = true;
                                }
                                app.refresh.pending = true;
                                app.route_enter(cx);
                                if app.tab == Tab::Live { app.refresh_live_details(cx); }
                            } else if disconnected && connected {
                                connected = false;
                                fallback.send_replace(true);
                            }
                            changed |= applied;
                        }
                    }
                    if !connected && let Some((Ok(discovered), bus_state)) = discovery {
                        let previous = known_console.as_ref().and_then(ConsoleClient::endpoint);
                        let endpoint = discovered.as_ref().and_then(ConsoleClient::endpoint);
                        if previous.as_ref().map(|value| &value.base) != endpoint.as_ref().map(|value| &value.base) {
                            if let Some(client) = &known_console {
                                client.set_endpoint(endpoint);
                            } else {
                                known_console = discovered;
                            }
                            app.console = known_console.as_ref().filter(|client| client.endpoint().is_some()).cloned();
                            feed = app.console.clone().map(|client| spawn_feed(client, &signal));
                            app.refresh.pending = true;
                            if app.tab == Tab::Hotkeys { app.load_hotkey_page(cx); }
                            if app.tab == Tab::Settings { app.load_settings(cx); }
                            changed = true;
                        }
                        if let Some(state) = bus_state {
                            app.handle_daemon_event(DaemonEvent::Connected(state));
                            changed = true;
                        }
                    }
                    if app.refresh.begin() {
                        app.fetch_stats(cx);
                    }
                    if app.daemon_state != "recording" && app.level > 0.005 {
                        let now = Instant::now();
                        if next_fade.is_none_or(|due| now >= due) {
                            app.level *= 0.80;
                            for bar in &mut app.level_bars {
                                *bar *= 0.80;
                            }
                            next_fade = Some(now + Duration::from_millis(45));
                            changed = true;
                        }
                    } else {
                        next_fade = None;
                    }
                    if changed {
                        cx.notify();
                    }
                }).is_ok();
                if !alive {
                    break;
                }
                let probe = (!connected && !discovering).then_some(next_probe);
                if let Some(due) = probe.into_iter().chain(next_fade).min() {
                    tokio::select! {
                        _ = signal.notified() => {},
                        _ = cx.background_executor().timer(due.saturating_duration_since(Instant::now())) => {},
                    }
                } else {
                    signal.notified().await;
                }
            }
        });
        cx.on_release(move |_, _| {
            drop(listener);
            bus.send_if_modified(|enabled| !std::mem::replace(enabled, true));
        })
        .detach();

        let daemon_state = tray.borrow().daemon_state.clone();
        let bus_paused = tray.borrow().paused;
        let prefs = DisplayPreferences::load();
        Self {
            focus_handle: cx.focus_handle(),
            tab: initial_tab,
            scheme: noctalia::SCHEMES
                .into_iter()
                .find(|id| *id == prefs.scheme)
                .unwrap_or("default"),
            theme: if prefs.light {
                ThemeMode::Light
            } else {
                initial_theme
            },
            language: prefs.language,
            reduced_motion: prefs.reduced_motion,
            dictation: dictation::Dictation::default(),
            navigation: navigation::Navigation::default(),
            pages: page_views::PageViews::default(),
            hotkeys: hotkey::HotkeyPage::new(cx),
            stats: StatsSnapshot::default(),
            activity: Activity::new(
                &StatsSnapshot::default(),
                182,
                OffsetDateTime::now_utc().date(),
            ),
            stats_source: None,
            refresh: StatsRefresh {
                pending: true,
                running: false,
            },
            wake,
            console: None,
            config: ConfigSnapshot::default(),
            window_days: 182,
            selected_date: None,
            daemon_state,
            daemon_mode: "quick".to_owned(),
            runtime: Default::default(),
            bus_paused,
            settings: settings::Settings::default(),
            live_details: live::LiveDetails::default(),
            level: 0.0,
            level_bars: [0.0; 16],
            transcript: Default::default(),
            live_note: String::new(),
            copied_id: None,
            toast: None,
            anim_epoch: 1,
            tray,
        }
    }

    fn switch_tab(&mut self, next: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab != next {
            self.route_leave(cx);
            self.tab = next;
            self.route_enter(cx);
            self.anim_epoch = self.anim_epoch.wrapping_add(1);
            if next == Tab::Overview || next == Tab::History {
                self.reload_data();
            }
            if next == Tab::Settings && self.settings.draft.is_none() {
                self.load_settings(cx);
            }
            if next == Tab::Hotkeys {
                self.load_hotkey_page(cx);
            }
            if next == Tab::Live {
                self.refresh_live_details(cx);
            }
            window.refresh();
            cx.notify();
        }
    }

    fn palette(&self) -> Palette {
        Palette::for_scheme(self.theme, self.scheme)
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme = match self.theme {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        };
        self.update_page_style(cx);
        self.remember_display(cx);
        window.refresh();
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hotkeys.is_recording() {
            return;
        }
        let key = event.keystroke.key.as_str();
        if key == "k" && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform) {
            cx.stop_propagation();
            self.toggle_search(window, cx);
            return;
        }
        if key == "escape" && self.dismiss_navigation(window, cx) {
            return;
        }
        if key == "enter" && self.search_enter(window, cx) {
            return;
        }
        if key == "tab" {
            if event.keystroke.modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            cx.stop_propagation();
            return;
        }
        if !self.focus_handle.is_focused(window) {
            return;
        }
        match event.keystroke.key.as_str() {
            "1" => self.switch_tab(Tab::Overview, window, cx),
            "2" => self.switch_tab(Tab::Live, window, cx),
            "3" => self.switch_tab(Tab::History, window, cx),
            "4" => self.switch_tab(Tab::Settings, window, cx),
            "r" => {
                if self.tab == Tab::Settings {
                    self.load_settings(cx);
                } else {
                    self.reload_data();
                }
                self.set_toast("已刷新", cx);
            }
            "t" => self.toggle_theme(window, cx),
            _ => {}
        }
    }

    fn sync_tray(&self) {
        let runtime = self.runtime.borrow();
        let status = runtime.status.as_ref();
        self.tray.send_modify(|tray| {
            tray.daemon_state.clone_from(&self.daemon_state);
            tray.paused = status.map(|s| s.paused).or(self.bus_paused);
            if let Some(status) = status {
                tray.backend.clone_from(&status.backend);
            } else if self.stats_source.is_some() {
                tray.backend.clone_from(&self.config.streaming_backend);
            }
        });
    }

    fn phase_note(&self, phase: &str) -> &'static str {
        let l = self.language;
        match phase {
            "preparing" => l.text("正在准备…", "Preparing…"),
            "recording" => l.text("正在聆听…", "Listening…"),
            "recognizing" => l.text("正在识别…", "Recognizing…"),
            "processing" => l.text("正在处理…", "Processing…"),
            "delivering" => l.text("正在上屏…", "Typing…"),
            "completed" => l.text("识别完成", "Recognition complete"),
            "cancelled" => l.text("已取消", "Cancelled"),
            "no-speech" => l.text("没有检测到语音", "No speech detected"),
            _ => "",
        }
    }

    fn handle_runtime_message(&mut self, message: FeedMsg, cx: &mut Context<Self>) -> bool {
        let mut value = match message {
            FeedMsg::Line(value) => value,
            FeedMsg::Disconnected { error } => {
                let changed = self.daemon_state != "down" || self.live_note != error;
                if self.runtime.borrow().status.is_some() {
                    self.reset_live_details();
                    self.refresh.pending = true;
                }
                self.runtime.borrow_mut().disconnect();
                self.forward_page_event(&serde_json::Value::Null, false, cx);
                if let Some(draft) = &mut self.settings.draft {
                    draft.update_apply(&serde_json::Value::Null);
                }
                self.daemon_state = "down".to_owned();
                self.level = 0.0;
                self.level_bars.fill(0.0);
                self.transcript = Default::default();
                self.live_note = error;
                if changed {
                    self.sync_tray();
                }
                return changed;
            }
        };
        let replaced = value["type"] == "snapshot"
            && self
                .runtime
                .borrow()
                .status
                .as_ref()
                .is_some_and(|status| value["status"]["runtime_id"] != status.runtime_id);
        let log = if value["type"] == "log" {
            value["line"].take()
        } else {
            serde_json::Value::Null
        };
        let previous_sequence = self
            .runtime
            .borrow()
            .status
            .as_ref()
            .map(|status| status.event_sequence);
        let level = value["type"] == "level";
        let refresh = value["type"] == "session";
        let update_text = matches!(
            value["type"].as_str(),
            Some("snapshot" | "state" | "transcript" | "cancelled" | "phase")
        );
        let update_tray = matches!(
            value["type"].as_str(),
            Some("snapshot" | "state" | "paused" | "engine")
        );
        let update_settings = matches!(
            value["type"].as_str(),
            Some("snapshot" | "engine" | "config-apply")
        );
        let applied = self.runtime.borrow_mut().apply(&mut value);
        if !applied
            && self
                .runtime
                .borrow()
                .status
                .as_ref()
                .map(|status| status.event_sequence)
                == previous_sequence
        {
            return false;
        }
        if (applied && !refresh) || value["type"] == "meeting" {
            self.forward_page_event(&value, replaced, cx);
        }
        if !applied {
            // Runtime and sequence have been checked, including notices without a session.
            if matches!(value["type"].as_str(), Some("warning" | "error"))
                && value["session_id"].as_u64().is_none_or(|id| {
                    self.runtime
                        .borrow()
                        .status
                        .as_ref()
                        .and_then(|s| s.session_id)
                        == Some(id)
                })
                && let serde_json::Value::String(message) = value["message"].take()
            {
                self.live_note = message;
                return true;
            }
            return self.receive_live_log(log);
        }
        if replaced {
            self.reset_live_details();
            self.level = 0.0;
            self.level_bars.fill(0.0);
        }
        if level {
            let level = self.runtime.borrow().level;
            self.handle_daemon_event(DaemonEvent::Level { rms: level });
            return true;
        }
        if let Some(status) = &self.runtime.borrow().status {
            if update_settings && let Some(draft) = &mut self.settings.draft {
                draft.update_apply(&status.config_apply);
            }
            self.daemon_state.clone_from(&status.state);
            self.daemon_mode.clone_from(&status.mode);
            if update_text {
                self.transcript = status
                    .session
                    .as_ref()
                    .and_then(|session| session.transcript.clone())
                    .unwrap_or_default();
            }
            let session = status.session.as_ref();
            self.live_note = session
                .and_then(|session| {
                    session
                        .error
                        .as_deref()
                        .or_else(|| session.injection["message"].as_str())
                })
                .or_else(|| session.map(|session| self.phase_note(&session.phase)))
                .unwrap_or_default()
                .to_owned();
        }
        if refresh {
            self.reload_data();
        }
        if refresh || update_tray {
            self.sync_tray();
        }
        true
    }

    fn handle_daemon_event(&mut self, ev: DaemonEvent) {
        match ev {
            DaemonEvent::Connected(state) => {
                if self.daemon_state == "down" && state != "down" {
                    self.live_note.clear();
                }
                self.daemon_state = state;
                self.sync_tray();
            }
            DaemonEvent::Disconnected => {
                self.daemon_state = "down".to_owned();
                self.transcript = Default::default();
                self.bus_paused = None;
                self.sync_tray();
            }
            DaemonEvent::State { state, mode } => {
                if state == "recording" {
                    self.transcript = Default::default();
                    self.live_note = self.phase_note("recording").into();
                } else {
                    self.level = 0.0;
                }
                self.daemon_state = state;
                if !mode.is_empty() {
                    self.daemon_mode = mode;
                }
                self.sync_tray();
            }
            DaemonEvent::Paused { paused } => {
                self.bus_paused = Some(paused);
                self.sync_tray();
            }
            DaemonEvent::Level { rms } => {
                let scaled = (rms.max(0.0) * 3.2).powf(0.6).min(1.0);
                self.level = self.level * 0.4 + scaled * 0.6;
                for i in (1..self.level_bars.len()).rev() {
                    self.level_bars[i] = self.level_bars[i - 1] * 0.94;
                }
                self.level_bars[0] = self.level;
            }
            DaemonEvent::Transcript { transcript } => {
                if transcript.is_final {
                    self.live_note = self.phase_note("completed").into();
                }
                self.transcript = transcript;
            }
            DaemonEvent::Cancelled => {
                self.transcript = Default::default();
                self.live_note = self.phase_note("cancelled").into();
            }
            DaemonEvent::Finalized { injection } => {
                let label = if injection.ok {
                    self.language.text("已上屏", "Typed")
                } else {
                    self.language.text("上屏失败", "Typing failed")
                };
                self.live_note = format!("{label} · {}", injection.method);
            }
            DaemonEvent::SessionDone {} => {
                self.reload_data();
                self.sync_tray();
            }
            DaemonEvent::Message { message } => self.live_note = message,
            DaemonEvent::Other => {}
        }
    }

    fn reload_data(&mut self) {
        self.refresh.pending = true;
        self.wake.notify_one();
    }

    fn fetch_stats(&mut self, cx: &mut Context<Self>) {
        let client = self.console.clone();
        let days = self.window_days;
        crate::ui::request(
            cx,
            move || (stats::load_stats(client.as_ref(), days, 6), load_config()),
            |app, ((stats, source), config), _| app.accept_stats(stats, source, config),
        );
    }

    fn accept_stats(&mut self, stats: StatsSnapshot, source: StatsSource, config: ConfigSnapshot) {
        if !self.refresh.finish() {
            self.wake.notify_one();
            return;
        }
        let today = OffsetDateTime::now_utc()
            .to_offset(local_utc_offset())
            .date();
        self.activity = Activity::new(&stats, self.window_days, today);
        self.stats = stats;
        self.stats_source = Some(source);
        self.config = config;
        self.anim_epoch = self.anim_epoch.wrapping_add(1);
        self.tray.send_replace(TrayState::from_snapshot(
            self.daemon_state.clone(),
            self.runtime
                .borrow()
                .status
                .as_ref()
                .map_or(&self.config.streaming_backend, |s| &s.backend)
                .clone(),
            self.runtime
                .borrow()
                .status
                .as_ref()
                .map(|s| s.paused)
                .or(self.bus_paused),
            &self.stats,
        ));
    }

    fn set_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        let text = msg.into();
        self.toast = Some(text.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2200))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.toast.as_deref() == Some(&text) {
                    app.toast = None;
                    app.copied_id = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn copy_text(&mut self, id: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_id = Some(id);
        self.set_toast("已复制到剪贴板", cx);
    }

    fn state_display(&self) -> (&'static str, bool) {
        match self.daemon_state.as_str() {
            "idle" if self.paused() => (self.language.text("已暂停", "Paused"), true),
            "idle" => (self.language.text("就绪", "Ready"), true),
            "recording" => (self.language.text("聆听中", "Listening"), true),
            "stopping" => (self.language.text("识别中", "Recognizing"), true),
            "down" => (self.language.text("离线", "Offline"), false),
            _ => (self.language.text("连接中", "Connecting"), false),
        }
    }

    fn paused(&self) -> bool {
        self.runtime
            .borrow()
            .status
            .as_ref()
            .map(|status| status.paused)
            .or(self.bus_paused)
            .unwrap_or(false)
    }

    fn render_icon(path: &'static str, sz: Pixels, color: gpui::Hsla) -> impl IntoElement {
        svg().path(path).size(sz).text_color(color).flex_shrink_0()
    }

    fn icon_button(id: impl Into<ElementId>, p: Palette) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .cursor_pointer()
            .size(px(30.))
            .flex_shrink_0()
            .rounded_full()
            .hover(move |style| style.bg(p.card_hover))
            .flex()
            .items_center()
            .justify_center()
    }

    fn heading(icon: &'static str, label: &'static str, p: Palette) -> gpui::Div {
        actions().justify_between().child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .size(px(26.))
                        .rounded(px(9.))
                        .bg(p.card_2)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Self::render_icon(icon, px(14.), p.muted)),
                )
                .child(section_title(label, p)),
        )
    }

    fn choices<T: Copy + std::fmt::Display + 'static>(
        p: Palette,
        prefix: &'static str,
        options: impl IntoIterator<Item = (T, &'static str)>,
        active: impl Fn(T) -> bool,
        cx: &Context<Self>,
        select: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + Copy + 'static,
    ) -> gpui::Div {
        actions()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(16.))
            .bg(p.sidebar)
            .border_1()
            .border_color(p.edge)
            .children(options.into_iter().map(|(value, label)| {
                let selected = active(value);
                div()
                    .id(SharedString::from(format!("{prefix}-{value}")))
                    .tab_index(0)
                    .cursor_pointer()
                    .px(px(11.))
                    .py(px(5.))
                    .rounded_full()
                    .when(selected, |d| d.bg(p.accent_dim))
                    .focus(move |style| style.bg(p.accent_dim))
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if selected { p.text } else { p.muted })
                    .on_click(cx.listener(move |app, _, window, cx| select(app, value, window, cx)))
                    .child(label)
            }))
    }

    fn state_color(&self, p: Palette) -> gpui::Hsla {
        match self.daemon_state.as_str() {
            "idle" if self.paused() => p.amber,
            "idle" => p.mint,
            "recording" => p.rec,
            "stopping" => p.amber,
            "down" => p.err,
            _ => p.muted,
        }
    }

    fn state_badge(&self, p: Palette) -> gpui::Div {
        let recording = self.daemon_state == "recording";
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(4.))
            .rounded_full()
            .border_1()
            .bg(if recording { p.rec_dim } else { p.card })
            .border_color(if recording { p.rec } else { p.edge })
            .text_size(px(12.))
            .text_color(if recording { p.rec } else { p.text_2 })
            .child(div().size(px(7.)).rounded_full().bg(self.state_color(p)))
            .child(self.state_display().0)
    }

    fn render_sidebar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(SIDEBAR_WIDTH)
            .flex_none()
            .my(px(noctalia::PAD))
            .flex()
            .flex_col()
            .items_center()
            .map(|d| p.panel(d, Surface::Rail))
            .child(
                div().h(px(71.)).flex_none().flex().items_center().child(
                    div()
                        .size(px(40.))
                        .rounded(px(14.))
                        .bg(p.accent_dim)
                        .flex()
                        .items_center()
                        .justify_center()
                        .id("open-live")
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.switch_tab(Tab::Live, window, cx);
                        }))
                        .child(Self::render_icon(Assets::WAVE, px(22.), p.accent)),
                ),
            )
            .child(
                div()
                    .id("sidebar-pages")
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .w_full()
                    .pb(px(8.))
                    .gap(px(noctalia::NAV_GAP))
                    .children(Tab::ALL.into_iter().map(|t| {
                        let active = self.tab == t;
                        let label = t.label(self.language);
                        div()
                            .id(SharedString::from(format!("nav-{}", t.id_slug())))
                            .debug_selector(move || format!("nav-label-{label}"))
                            .tab_index(0)
                            .cursor_pointer()
                            .w(px(noctalia::NAV_W))
                            .h(px(noctalia::NAV_H))
                            .flex_none()
                            .rounded(px(noctalia::R_ROW))
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(3.))
                            .when(active, |d| p.panel(d, Surface::Selected))
                            .when(!active, |d| d.hover(|s| s.bg(p.card_hover)))
                            .focus(|s| s.bg(p.accent_dim))
                            .on_click(
                                cx.listener(move |app, _, window, cx| {
                                    app.switch_tab(t, window, cx)
                                }),
                            )
                            .child(Self::render_icon(
                                t.icon(),
                                px(18.),
                                if active { p.accent } else { p.text_2 },
                            ))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if active { p.accent } else { p.text_2 })
                                    .child(t.short_label(self.language)),
                            )
                    })),
            )
    }

    fn toolbar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let l = self.language;
        let control = |id: &'static str, text: &'static str, w| {
            button(id, text, p)
                .debug_selector(move || id.into())
                .w(px(w))
                .h(px(noctalia::CONTROL_H))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_none()
            .child(
                control("find-page", l.text("搜索  Ctrl K", "Find  Ctrl K"), 116.)
                    .on_click(cx.listener(|app, _, window, cx| app.toggle_search(window, cx))),
            )
            .child(
                control("display-options", l.text("外观", "Display"), 76.)
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_display(cx))),
            )
            .child(
                control("open-console", l.text("控制台", "Console"), 82.)
                    .on_click(cx.listener(|app, _, _, cx| app.open_console(cx))),
            )
            .child(
                Self::icon_button("btn-refresh", p)
                    .size(px(noctalia::CONTROL_H))
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.reload_data();
                        window.refresh();
                        app.set_toast(app.language.text("已刷新", "Refreshed"), cx);
                    }))
                    .child(Self::render_icon(Assets::REFRESH, px(16.), p.text_2)),
            )
            .child(
                Self::icon_button("btn-theme", p)
                    .size(px(noctalia::CONTROL_H))
                    .on_click(cx.listener(|app, _, window, cx| app.toggle_theme(window, cx)))
                    .child(Self::render_icon(
                        if self.theme == ThemeMode::Dark {
                            Assets::SUN
                        } else {
                            Assets::MOON
                        },
                        px(16.),
                        p.text_2,
                    )),
            )
    }

    /// The manual KPI card's main number: key-by-key typing only (`ime + direct`).
    fn manual_kpi_value(&self) -> String {
        fmt_num(self.stats.manual_today_chars)
    }

    fn manual_kpi_ime_label(&self) -> String {
        format!(
            "{} {}",
            self.language.t("输入法"),
            fmt_num(self.stats.manual_today_ime)
        )
    }

    fn manual_kpi_direct_label(&self) -> String {
        format!(
            "{} {}",
            self.language.t("直出"),
            fmt_num(self.stats.manual_today_direct)
        )
    }

    /// Today's pasted characters as the card's extra footer line, absent when
    /// nothing was pasted so the card renders exactly as it did before.
    fn manual_kpi_paste_label(&self) -> Option<String> {
        (self.stats.paste_today_chars > 0).then(|| {
            format!(
                "{} {} {}",
                self.language.text("粘贴", "Pasted"),
                fmt_num(self.stats.paste_today_chars),
                self.language.text("字", "chars")
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_kpi_card(
        &self,
        id: &'static str,
        foot_right_key: &'static str,
        icon: &'static str,
        ic_bg: gpui::Hsla,
        ic_fg: gpui::Hsla,
        badge: String,
        badge_ok: bool,
        value: String,
        unit: &'static str,
        foot_left: &'static str,
        foot_right: String,
        p: Palette,
    ) -> impl IntoElement {
        self.render_kpi_card_with_extra(
            id,
            foot_right_key,
            icon,
            ic_bg,
            ic_fg,
            badge,
            badge_ok,
            value,
            unit,
            foot_left,
            foot_right,
            None,
            p,
        )
    }

    /// `render_kpi_card` plus one optional extra line under the footer. The card
    /// keeps its height: the extra line is taken out of the footer row's gap.
    #[allow(clippy::too_many_arguments)]
    fn render_kpi_card_with_extra(
        &self,
        id: &'static str,
        foot_right_key: &'static str,
        icon: &'static str,
        ic_bg: gpui::Hsla,
        ic_fg: gpui::Hsla,
        badge: String,
        badge_ok: bool,
        value: String,
        unit: &'static str,
        foot_left: &'static str,
        foot_right: String,
        extra_line: Option<(&'static str, String)>,
        p: Palette,
    ) -> impl IntoElement {
        card(p)
            .id(id)
            .debug_selector(move || id.to_owned())
            .flex_1()
            .min_w(px(140.))
            .h(px(80.))
            .px(px(15.))
            .py(px(10.))
            .justify_between()
            .gap(px(3.))
            .hover(|s| s.bg(p.card_hover))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .size(px(26.))
                            .flex_none()
                            .rounded(px(9.))
                            .bg(ic_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Self::render_icon(icon, px(14.), ic_fg)),
                    )
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_size(px(19.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text)
                            .child(value),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.text_2)
                            .child(self.language.t(unit)),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .min_w_0()
                            .truncate()
                            .text_color(if badge_ok { p.accent } else { p.text_2 })
                            .text_size(px(11.))
                            .child(badge),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.))
                            .text_size(px(11.5))
                            .text_color(p.text_2)
                            .child(self.language.t(foot_left))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .debug_selector(move || foot_right_key.to_owned())
                                    .font_family(MONO_FONT)
                                    .child(foot_right),
                            ),
                    )
                    .when_some(extra_line, |this, (key, text)| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_size(px(10.5))
                                .line_height(px(12.))
                                .text_color(p.text_2)
                                .debug_selector(move || key.to_owned())
                                .child(text),
                        )
                    }),
            )
    }

    fn render_overview(
        &self,
        p: Palette,
        width: Pixels,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = &self.stats;
        let l = self.language;
        let chars = l.text("字", "chars");
        let sessions = |count| format!("{count}{}", l.text("次", " sessions"));

        let (week_badge, week_ok) = if s.prev_week_chars > 0 {
            let pct = (((s.week_chars - s.prev_week_chars) as f64 / s.prev_week_chars as f64)
                * 100.0)
                .round() as i64;
            if pct > 0 {
                (format!("+{pct}%"), true)
            } else {
                (format!("{pct}%"), false)
            }
        } else {
            (sessions(s.week_records), s.week_records > 0)
        };

        let speed_badge = if s.total_duration > 5.0 {
            let cpm = ((s.total_chars as f64 / s.total_duration) * 60.0).round() as i64;
            format!("{cpm}{}", l.text("/分", "/min"))
        } else {
            sessions(s.total_records)
        };

        let saved_mins = if s.total_chars > 0 {
            ((s.total_chars as f64 / 45.0) - (s.total_duration / 60.0))
                .max(0.0)
                .round() as i64
        } else {
            0
        };
        let saved_str = if saved_mins > 0 {
            match l {
                Language::Chinese => format!("省~{}分", fmt_num(saved_mins)),
                Language::English => format!("~{} min saved", fmt_num(saved_mins)),
            }
        } else {
            fmt_duration(s.total_duration)
        };

        let activity = &self.activity;
        let start = activity.start;
        let days = activity.counts.len();
        let pad_days = start.weekday().number_days_from_sunday() as usize;
        let total_cells = pad_days + days;
        let num_cols = total_cells.div_ceil(7);

        let gap = if compact { 2. } else { 3. };
        let target_cell = if days > 200 { 10.5 } else { 12.5 };
        let cell_sz = if compact {
            let width = f32::from(width);
            ((width - 84. + gap) / num_cols as f32 - gap).clamp(2., target_cell)
        } else {
            target_cell
        };

        let label_gap = if compact {
            (24. / (cell_sz + gap)).ceil() as usize
        } else {
            3
        };
        let mut last_label = None;
        let month_labels = (0..num_cols).map(|col| {
            // A column crosses a month boundary if its last date is in the first week.
            let last = ((col + 1) * 7 - pad_days).min(days) - 1;
            let date = start + TimeDuration::days(last as i64);
            if col > 0
                && (date.day() as usize > last + pad_days - col * 7 + 1
                    || last_label.is_some_and(|prev| col < prev + label_gap))
            {
                return String::new();
            }
            last_label = Some(col);
            let month = if col == 0 {
                start.month()
            } else {
                date.month()
            };
            match l {
                Language::Chinese => format!("{}月", u8::from(month)),
                Language::English => month.to_string().chars().take(3).collect(),
            }
        });
        let detail_text = if self.stats_source.is_none() || days != self.window_days as usize {
            l.text("正在读取…", "Loading…").to_owned()
        } else if let Some(date) = self.selected_date {
            let sel = format_ymd(date);
            if let Some(d) = s.daily.iter().find(|day| day.date == sel) {
                format!(
                    "{sel} · {} {chars} · {} · {}",
                    fmt_num(d.characters),
                    sessions(d.records),
                    fmt_duration(d.duration_seconds)
                )
            } else {
                format!("{sel} · 0 {chars}")
            }
        } else {
            format!(
                "{} {chars} · {}",
                fmt_num(activity.chars),
                sessions(activity.records)
            )
        };

        let trend = &activity.counts[days - 14..];
        let trend_max = trend.iter().copied().max().unwrap_or_default().max(1);

        let prov_total: i64 = s.providers.iter().map(|(_, n)| *n).sum::<i64>().max(1);

        column().w_full().gap(px(noctalia::GAP))
            // Row 1: 4 KPI Bento cards (wraps cleanly on narrow tiles)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(self.render_kpi_card(
                        "kpi-today",
                        "kpi-today-foot-right",
                        Assets::MIC,
                        p.accent_dim,
                        p.accent,
                        if s.manual_today_chars > 0 {
                            let total = (s.today_chars + s.manual_today_chars).max(1);
                            let pct = ((s.today_chars as f64 / total as f64) * 100.0).round() as i64;
                            format!("{} {pct}%", l.text("语音", "Voice"))
                        } else {
                            sessions(s.today_records)
                        },
                        true,
                        fmt_num(s.today_chars),
                        chars,
                        l.text("今日语音", "Voice today"),
                        if s.manual_today_chars > 0 {
                            format!("{} {} {chars}", l.text("手动", "Manual"), fmt_num(s.manual_today_chars))
                        } else {
                            fmt_duration(s.today_duration)
                        },
                        p,
                    ))
                    .child(self.render_kpi_card_with_extra(
                        "kpi-week",
                        "kpi-week-foot-right",
                        Assets::TREND,
                        p.blue_dim,
                        p.blue,
                        if s.manual_today_chars > 0 {
                            self.manual_kpi_ime_label()
                        } else {
                            week_badge
                        },
                        if s.manual_today_chars > 0 {
                            false
                        } else {
                            week_ok
                        },
                        if s.manual_today_chars > 0 {
                            self.manual_kpi_value()
                        } else {
                            fmt_num(s.week_chars)
                        },
                        chars,
                        if s.manual_today_chars > 0 {
                            l.text("今日手动", "Manual today")
                        } else {
                            l.text("近 7 天", "Last 7 days")
                        },
                        if s.manual_today_chars > 0 {
                            self.manual_kpi_direct_label()
                        } else {
                            sessions(s.week_records)
                        },
                        // Paste is its own number under the IME/direct split, only when it happened.
                        self.manual_kpi_paste_label()
                            .map(|text| ("kpi-week-paste", text)),
                        p,
                    ))
                    .child(self.render_kpi_card(
                        "kpi-streak",
                        "kpi-streak-foot-right",
                        Assets::FLAME,
                        p.amber_dim,
                        p.amber,
                        format!("{} {}{}", l.text("活跃", "Active"), s.active_days, l.text("天", " days")),
                        false,
                        s.streak_current.to_string(),
                        l.text("天", "days"),
                        l.text("连续", "Streak"),
                        format!("{} {}{}", l.text("最长", "Longest"), s.streak_longest, l.text("天", " days")),
                        p,
                    ))
                    .child(self.render_kpi_card(
                        "kpi-total",
                        "kpi-total-foot-right",
                        Assets::ZAP,
                        p.violet_dim,
                        p.violet,
                        speed_badge,
                        false,
                        fmt_num(s.total_chars),
                        chars,
                        l.text("累计", "All time"),
                        saved_str,
                        p,
                    )),
            )
            // Row 2: 14-day bars + Engine breakdown (responsive flex-wrap)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(noctalia::GAP))
                    // 14-day bars
                    .child(
                        card(p).debug_selector(||"trend-card".into())
                            .flex_1()
                            .min_w(px(if compact { 0. } else { 320. })).min_h(px(292.))
                            .gap(px(14.))
                            .child(
                                Self::heading(Assets::BAR_CHART, l.text("近 14 天", "Last 14 days"), p)
                                    .child(
                                        div()
                                            .px(px(9.))
                                            .py(px(2.))
                                            .rounded_full()
                                            .bg(p.card_2)
                                            .text_size(px(11.))
                                            .text_color(p.muted)
                                            .child(l.text("字数", "Characters")),
                                    ),
                            )
                            .child(
                                div().h(px(204.)).flex().items_end().gap(px(6.)).children(
                                    trend.iter().enumerate().map(
                                        |(idx, &chars)| {
                                            let day = (start + TimeDuration::days((days - 14 + idx) as i64)).day();
                                            let target_h = if chars > 0 {
                                                ((chars as f32 / trend_max as f32) * 172.0).max(8.0)
                                            } else {
                                                0.0
                                            };
                                            let anim_id = ("bar", self.anim_epoch.wrapping_mul(14) as usize + idx);
                                            div()
                                                .flex_1()
                                                .h_full()
                                                .flex()
                                                .flex_col()
                                                .items_center()
                                                .justify_end()
                                                .gap(px(6.))
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .h(px(176.))
                                                        .rounded_t(px(7.))
                                                        .rounded_b(px(3.))
                                                        .bg(p.card_2)
                                                        .px(px(2.))
                                                        .pt(px(2.))
                                                        .flex()
                                                        .items_end()
                                                        .child({
                                                            let bar = div().w_full().rounded_t(px(5.)).rounded_b(px(2.)).bg(p.accent);
                                                            if self.reduced_motion {
                                                                bar.h(px(target_h)).into_any_element()
                                                            } else {
                                                                bar.with_animation(
                                                                    anim_id,
                                                                    Animation::new(
                                                                        Duration::from_millis(
                                                                            360 + (idx as u64) * 18,
                                                                        ),
                                                                    )
                                                                    .with_easing(ease_out_quint()),
                                                                    move |el, delta| {
                                                                        el.h(px(target_h * delta))
                                                                    },
                                                                ).into_any_element()
                                                            }
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(MONO_FONT)
                                                        .text_size(px(12.))
                                                        .text_color(p.text_2)
                                                        .child(day.to_string()),
                                                )
                                        },
                                    ),
                                ),
                            ),
                    )
                    // Engine breakdown + quick runtime pills
                    .child(
                        card(p).debug_selector(||"engines-card".into())
                            .flex_1()
                            .min_w(px(250.))
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                column().gap(px(12.))
                                    .child(Self::heading(Assets::CPU, l.text("引擎", "Engines"), p))
                                    .child({
                                        let slices: Vec<DonutSlice> = s
                                            .providers
                                            .iter()
                                            .take(4)
                                            .enumerate()
                                            .map(|(i, (_, n))| DonutSlice {
                                                value: *n as f32,
                                                color: p.series[i % p.series.len()],
                                            })
                                            .collect();
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(16.))
                                            .child(donut_chart(slices, p.card_2, 136., 20.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(8.))
                                                    .children(
                                                        s.providers.iter().take(4).enumerate().map(
                                                            |(i, (k, n))| {
                                                                let ratio = (*n as f32
                                                                    / prov_total as f32)
                                                                    .clamp(0.0, 1.0);
                                                                let pct =
                                                                    (ratio * 100.0).round() as u32;
                                                                let col =
                                                                    p.series[i % p.series.len()];
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap(px(6.))
                                                                    .text_size(px(12.))
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap(px(6.))
                                                                            .child(
                                                                                div()
                                                                                    .size(px(8.))
                                                                                    .rounded_full()
                                                                                    .bg(col),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .text_color(
                                                                                        p.text_2,
                                                                                    )
                                                                                    .child(
                                                                                        l.t(backend_label(k)).to_owned(),
                                                                                    ),
                                                                            ),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .font_family(MONO_FONT)
                                                                            .text_color(p.muted)
                                                                            .child(format!(
                                                                                "{pct}%"
                                                                            )),
                                                                    )
                                                            },
                                                        ),
                                                    ),
                                            )
                                    }),
                            )
                            .child(
                                div()
                                    .pt(px(10.))
                                    .border_t_1()
                                    .border_color(p.edge_soft)
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .child(Self::meta_pill(
                                        Assets::CPU,
                                        l.t(backend_label(&self.config.streaming_backend)).to_owned(),
                                        p,
                                    ))
                                    .child(Self::meta_pill(
                                        Assets::KEYBOARD,
                                        hotkey_label(&self.config.hotkey),
                                        p,
                                    )),
                            ),
                    ),
            )
            // The calendar and recent transcript share a row on desktop.
            .child(div().w_full().flex().when(width<px(960.), |d|d.flex_col()).gap(px(noctalia::GAP))
            .child(
                card(p).debug_selector(||"activity-card".into())
                    .when(width>=px(960.),|d|d.flex_1()).min_w_0().justify_between()
                    .gap(px(12.))
                    .child(Self::heading(Assets::CALENDAR, l.text("活跃度", "Activity"), p).child(
                        Self::choices(
                            p,
                            "range",
                            [(90, l.text("90天", "90 days")), (182, l.text("半年", "6 months")), (365, l.text("全年", "1 year"))],
                            |days| self.window_days == days,
                            cx,
                            |app, days, _, cx| {
                                if app.window_days != days {
                                    app.window_days = days;
                                    app.selected_date = None;
                                    app.reload_data();
                                    cx.notify();
                                }
                            },
                        ),
                    ))
                    // Scrollable month header + 7-row week columns
                    .child(
                        div()
                            .id("heatmap-scroll")
                            .w_full()
                            .when(!compact, |d| d.overflow_x_scroll())
                            .pb(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(div().pl(px(24.)).flex().gap(px(gap)).children(
                                        month_labels.map(|lbl| {
                                            div()
                                                .w(px(cell_sz))
                                                .h(px(14.))
                                                .text_size(px(12.))
                                                .text_color(p.text_2)
                                                .whitespace_nowrap()
                                                .child(lbl)
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(6.))
                                            .child(
                                                div()
                                                    .w(px(18.))
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(gap))
                                                    .children(
                                                        ["", l.text("一", "M"), "", l.text("三", "W"), "", l.text("五", "F"), ""]
                                                            .into_iter()
                                                            .map(|t| {
                                                                div()
                                                                    .h(px(cell_sz))
                                                                    .text_size(px(12.))
                                                                    .text_color(p.text_2)
                                                                    .child(t)
                                                            }),
                                                    ),
                                            )
                                            .child(div().flex().gap(px(gap)).children(
                                                (0..num_cols).map(|col| {
                                                    div().flex().flex_col().gap(px(gap)).children(
                                                        (0..7_usize).map(|row| {
                                                            let idx = col * 7 + row;
                                                            if idx < pad_days || idx >= total_cells
                                                            {
                                                                return div()
                                                                    .size(px(cell_sz))
                                                                    .into_any_element();
                                                            }
                                                            let day = idx - pad_days;
                                                            let date = start + TimeDuration::days(day as i64);
                                                            div()
                                                                .id(("hm", day))
                                                                .cursor_pointer()
                                                                .size(px(cell_sz))
                                                                .rounded(px(3.5))
                                                                .bg(p.heat[activity.level(day)])
                                                                .when(self.selected_date == Some(date), |d| {
                                                                    d.border_1().border_color(p.text)
                                                                })
                                                                .on_mouse_down(MouseButton::Left, cx.listener(
                                                                    move |app, _, _, cx| {
                                                                        cx.stop_propagation();
                                                                        app.selected_date = (app.selected_date != Some(date)).then_some(date);
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                                .into_any_element()
                                                        }),
                                                    )
                                                }),
                                            )),
                                    ),
                            ),
                    )
                    // Heatmap footer
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(div().font_family(MONO_FONT).child(detail_text))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(l.text("少", "Less"))
                                    .children(
                                        (0..5).map(|i| {
                                            div().size(px(11.)).rounded(px(3.)).bg(p.heat[i])
                                        }),
                                    )
                                    .child(l.text("多", "More")),
                            ),
                    ),
            )
            // Recent dictations (bounded truncation so text never overflows)
            .child(
                card(p).debug_selector(||"recent-card".into())
                    .when(width>=px(960.),|d|d.flex_1()).min_w_0().min_h(px(316.))
                    .gap(px(10.))
                    .child(
                        Self::heading(Assets::CLOCK, l.text("最近", "Recent"), p)
                            .child(
                                div()
                                    .id("link-all-history")
                                    .cursor_pointer()
                                    .px(px(10.))
                                    .py(px(4.))
                                    .rounded_full()
                                    .hover(|s| s.bg(p.card_2))
                                    .text_size(px(12.))
                                    .text_color(p.muted)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|app, _, window, cx| {
                                            cx.stop_propagation();
                                            app.switch_tab(Tab::History, window, cx);
                                        }),
                                    )
                                    .child(l.text("全部 →", "View all →")),
                            ),
                    )
                    .when(s.recent.is_empty(),|d|d.child(div().flex_1().flex().justify_center().items_center().text_size(px(13.)).text_color(p.text_2).child(l.text("暂无听写记录","No recent dictations"))))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .children(s.recent.iter().take(6).map(|rec| {
                                let rec_id = rec.id.clone();
                                let text = SharedString::new(rec.final_text.clone());
                                let preview = recent_line(&text);
                                let copied = self.copied_id.as_deref() == Some(&rec.id);
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .px(px(10.))
                                    .py(px(9.))
                                    .rounded(px(14.))
                                    .hover(|s| s.bg(p.card_2))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .flex()
                                            .flex_col()
                                            .gap(px(3.))
                                            .child(truncated_line(preview, p.text).debug_selector(|| "recent-preview".into()))
                                            .child(
                                                actions()
                                                    .font_family(MONO_FONT)
                                                    .text_size(px(11.5))
                                                    .text_color(p.muted)
                                                    .child(fmt_short_time(&rec.created_at))
                                                    .child(format!("{} {chars}", rec.character_count))
                                                    .child(rec.processing_mode.clone())
                                                    .child(
                                                        div()
                                                            .px(px(8.))
                                                            .py(px(1.))
                                                            .rounded_full()
                                                            .bg(p.accent_dim)
                                                            .text_color(p.accent)
                                                            .font_family(UI_FONT)
                                                            .text_size(px(11.))
                                                            .flex_shrink_0()
                                                            .whitespace_nowrap()
                                                            .debug_selector(|| "recent-backend".into())
                                                            .child(
                                                                l.t(backend_label(&rec.asr_provider)).to_owned(),
                                                            ),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        Self::icon_button(SharedString::from(format!("cp-{}", rec.id)), p)
                                            .debug_selector(|| "recent-copy".into())
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |app, _, _, cx| {
                                                    cx.stop_propagation();
                                                    app.copy_text(rec_id.clone(), text.to_string(), cx);
                                                }),
                                            )
                                            .child(Self::render_icon(
                                                if copied { Assets::CHECK } else { Assets::COPY },
                                                px(14.),
                                                if copied { p.accent } else { p.muted },
                                            )),
                                    )
                            })),
                    ),
            ))
    }

    fn meta_pill(icon: &'static str, text: String, p: Palette) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(4.))
            .rounded_full()
            .bg(p.card_2)
            .flex()
            .items_center()
            .gap(px(5.))
            .child(Self::render_icon(icon, px(12.), p.muted))
            .child(
                div()
                    .font_family(MONO_FONT)
                    .text_size(px(11.5))
                    .text_color(p.text_2)
                    .child(text),
            )
    }

    fn render_toggle_row(
        id: &'static str,
        label: &'static str,
        path: &'static str,
        checked: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .debug_selector(|| id.into())
            .tab_index(0)
            .cursor_pointer()
            .px(px(14.))
            .py(px(12.))
            .rounded(px(14.))
            .bg(p.card_2)
            .hover(|s| s.bg(p.card_hover))
            .flex()
            .items_center()
            .justify_between()
            .on_click(cx.listener(move |app, _, window, cx| {
                app.edit_setting(path, (!checked).into(), window, cx);
            }))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text)
                    .child(label),
            )
            .child(
                div()
                    .w(px(38.))
                    .h(px(22.))
                    .rounded_full()
                    .bg(if checked { p.accent } else { p.edge })
                    .p(px(3.))
                    .flex()
                    .items_center()
                    .when(checked, |d| d.justify_end())
                    .child(div().size(px(16.)).rounded_full().bg(p.text)),
            )
    }

    fn render_settings(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(draft) = self.settings.draft.as_ref() else {
            return self.render_settings_unavailable(p, cx).into_any_element();
        };
        let field = |path: &str| draft.value(path).unwrap_or(&serde_json::Value::Null);
        let l = self.language;
        let backends = [
            ("local-offline", l.text("本地离线", "Local offline")),
            ("doubao-realtime", "Doubao"),
            ("cloud-realtime", l.text("百炼", "Bailian")),
            ("local-streaming", l.text("本地流式", "Local streaming")),
        ];
        let injects = [
            ("fcitx5", "fcitx5"),
            ("clipboard", l.text("剪贴板", "Clipboard")),
            ("copy", l.text("仅复制", "Copy only")),
            ("wtype", "wtype"),
        ];

        let picker = |prefix,
                      icon,
                      label,
                      path: &'static str,
                      options: [(&'static str, &'static str); 4]| {
            Self::heading(icon, label, p).child(Self::choices(
                p,
                prefix,
                options,
                |value| field(path) == value,
                cx,
                move |app, value, window, cx| app.edit_setting(path, value.into(), window, cx),
            ))
        };
        let toggles = [
            (
                "tg-hist",
                l.text("保存识别记录", "Save dictation history"),
                "history.enabled",
            ),
            (
                "tg-audio",
                l.text("保留录音文件", "Keep recordings"),
                "history.save_audio",
            ),
            (
                "tg-fillers",
                l.text("清理语气词", "Remove filler words"),
                "text.remove_fillers",
            ),
            (
                "tg-period",
                l.text("去掉句末句号", "Remove trailing periods"),
                "text.strip_trailing_period",
            ),
            (
                "tg-media",
                l.text("录音时暂停播放", "Pause playback while recording"),
                "audio.pause_media",
            ),
            (
                "tg-cues",
                l.text("开始/结束提示音", "Start and stop sounds"),
                "audio.cues",
            ),
        ];
        column()
            .w_full()
            .gap(px(16.))
            .child(crate::ui::page_heading(l.text("设置", "Settings"), p))
            .child(
                card(p)
                    .gap(px(14.))
                    .child(picker(
                        "be",
                        Assets::CPU,
                        l.text("识别引擎", "Recognition engine"),
                        "asr.streaming_backend",
                        backends,
                    ))
                    .child(picker(
                        "inj",
                        Assets::KEYBOARD,
                        l.text("上屏方式", "Text delivery"),
                        "inject.prefer",
                        injects,
                    )),
            )
            .child(
                card(p)
                    .gap(px(10.))
                    .children(toggles.into_iter().map(|(id, label, path)| {
                        Self::render_toggle_row(
                            id,
                            label,
                            path,
                            field(path).as_bool().unwrap_or_default(),
                            p,
                            cx,
                        )
                    })),
            )
            .child(self.render_settings_status(draft, p, cx))
            .into_any_element()
    }
}

impl Render for VoicelessApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let width = window.viewport_size().width;
        let compact = width < px(680.);
        let padding = px(if compact { 10. } else { noctalia::PAD });
        let available = width
            - padding * 2.
            - if compact {
                px(0.)
            } else {
                SIDEBAR_WIDTH + px(noctalia::GAP)
            };

        let content = match self.tab {
            Tab::Overview => self
                .render_overview(p, width, compact, cx)
                .into_any_element(),
            Tab::Live => self.render_live(p, cx).into_any_element(),
            Tab::Settings => self.render_settings(p, cx).into_any_element(),
            _ => self.render_native_page(p, window, cx),
        };

        div()
            .id("root-shell")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .size_full()
            .overflow_hidden()
            .font_family(UI_FONT)
            .bg(p.backdrop())
            .text_color(p.text)
            .flex()
            .relative()
            .when(compact, |d| {
                d.flex_col().child(self.render_compact_navigation(p, cx))
            })
            .px(padding)
            .when(!compact, |d| {
                d.gap(px(noctalia::GAP)).child(self.render_sidebar(p, cx))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.render_dictation_bar(p, compact, width < px(1120.), cx))
                    .child(
                        div()
                            .id("main-scroll")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .pb(px(if window.viewport_size().height < px(noctalia::MIN_H) {
                                22.
                            } else {
                                noctalia::PAD
                            }))
                            .flex()
                            .flex_col()
                            .child(crate::ui::page_column(available).child(content)),
                    ),
            )
            .children(self.render_navigation_overlay(p, window.viewport_size(), cx))
            .when_some(self.toast.clone(), |d, msg| {
                d.child(
                    div()
                        .absolute()
                        .right(px(22.))
                        .bottom(px(22.))
                        .px(px(16.))
                        .py(px(9.))
                        .map(|d| p.panel(d, Surface::Overlay))
                        .rounded_full()
                        .border_color(p.accent)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .child(msg),
                )
            })
    }
}

fn parse_cli_tab() -> Tab {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--tab"
            && let Some(val) = args.next()
        {
            if val == "settings" {
                return Tab::Engine;
            }
            return Tab::ALL
                .into_iter()
                .find(|tab| tab.id_slug() == val)
                .unwrap_or(Tab::Overview);
        }
    }
    Tab::Overview
}

fn parse_cli_theme() -> ThemeMode {
    if std::env::args().any(|a| a == "--light") {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

fn open_dashboard(
    cx: &mut App,
    initial_tab: Tab,
    initial_theme: ThemeMode,
    tray: TrayBridge,
    bus: tokio::sync::watch::Sender<bool>,
) -> Option<gpui::WindowHandle<VoicelessApp>> {
    let bounds = Bounds::centered(
        None,
        size(px(noctalia::WINDOW_W), px(noctalia::WINDOW_H)),
        cx,
    );
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(noctalia::MIN_W), px(noctalia::MIN_H))),
            app_id: Some("dev.voiceless.ui".to_owned()),
            titlebar: Some(TitlebarOptions {
                title: Some("Voiceless".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |window, cx| {
            let entity = cx.new(|cx| VoicelessApp::new(initial_tab, initial_theme, tray, bus, cx));
            let handle = entity.read(cx).focus_handle.clone();
            window.focus(&handle);
            entity
        },
    )
    .ok()
}

pub(crate) fn run() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|arg| arg == "--ctl") {
        std::process::exit(control::run_cli(&args[pos + 1..]));
    }
    if args.iter().any(|a| a == "--summary-json") {
        let cfg = load_config();
        let client = api::client::connect_with_config(&cfg).ok().flatten();
        let (stats, source) = stats::load_stats(client.as_ref(), 182, 15);
        let status = client
            .as_ref()
            .and_then(|client| client.get::<serde_json::Value>("/api/status").ok());
        let state = status
            .as_ref()
            .and_then(|status| status["state"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(data::query_initial_daemon_state);
        let mut json = data::build_summary_json(&state, &stats, &cfg);
        json["source"] = source.as_str().into();
        if let Some(status) = status {
            json["paused"] = status["paused"].clone();
        }
        println!("{json}");
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--donut") {
        let out_path = args
            .get(pos + 1)
            .cloned()
            .unwrap_or_else(|| "/tmp/voiceless-donut.png".to_owned());
        let logical_size = args
            .iter()
            .position(|a| a == "--size")
            .and_then(|i| args.get(i + 1))
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(136);
        let stats = load_stats(182, 1);
        let prefs = DisplayPreferences::load();
        let palette = noctalia::palette(
            &prefs.scheme,
            prefs.light || parse_cli_theme() == ThemeMode::Light,
        )
        .series
        .map(crate::theme::rgb_bytes);
        let bytes = if stats.manual_today_chars > 0 {
            let total = (stats.today_chars + stats.manual_today_chars).max(1);
            let pct = ((stats.today_chars as f64 / total as f64) * 100.0).round() as i64;
            let slices = vec![
                (stats.today_chars as f32, palette[0]),
                (stats.manual_today_chars as f32, palette[1]),
            ];
            let center_main = format!("{pct}%");
            crate::chart::render_donut_png(&slices, &center_main, "语音占比", logical_size)
        } else {
            let slices: Vec<(f32, [u8; 3])> = stats
                .providers
                .iter()
                .take(4)
                .enumerate()
                .map(|(i, (_, n))| (*n as f32, palette[i % palette.len()]))
                .collect();
            let center_main = fmt_num(stats.today_chars);
            crate::chart::render_donut_png(&slices, &center_main, "今日字数", logical_size)
        };
        let tmp = format!("{out_path}.tmp");
        if std::fs::write(&tmp, &bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &out_path);
        }
        return;
    }
    let start_in_tray = std::env::args().any(|a| a == "--tray");
    let initial_tab = parse_cli_tab();
    let initial_theme = parse_cli_theme();
    let wake = Arc::new(Notify::new());
    let (tray_bridge, tray_rx) = spawn_tray(&wake);
    let (bg_ev_tx, bg_ev_rx) = inbox::channel(&wake);
    let watcher = spawn_daemon_bridge(bg_ev_tx);
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let portal_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("desktop portal runtime");
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    let _portal = portal_runtime.enter();
    Application::new()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            crate::ui::input::register_keybindings(cx);
            let open = {
                let tray = tray_bridge.clone();
                move |cx: &mut App, tab| {
                    open_dashboard(cx, tab, initial_theme, tray.clone(), watcher.clone())
                }
            };
            let window = if start_in_tray {
                None
            } else {
                open(cx, initial_tab)
            };
            let win_ref = Rc::new(RefCell::new(window));
            cx.spawn(async move |cx| {
                let mut refresh = StatsRefresh {
                    pending: window.is_none(),
                    running: false,
                };
                let (loaded_tx, loaded_rx) = inbox::channel::<(StatsSnapshot, String)>(&wake);
                wake.notify_one();
                loop {
                    wake.notified().await;

                    // One D-Bus subscription serves the open window or the tray alone.
                    let mut events = bg_ev_rx.try_iter().peekable();
                    let current = *win_ref.borrow();
                    if events.peek().is_some()
                        && let Some(window) = current
                    {
                        let delivered = window.update(cx, |app, _, cx| {
                            if app.runtime.borrow().status.is_some() {
                                // Discard signals queued before the console snapshot arrived.
                                events.by_ref().for_each(drop);
                                return;
                            }
                            for event in events.by_ref() {
                                app.handle_daemon_event(event);
                            }
                            cx.notify();
                        });
                        if delivered.is_err() {
                            *win_ref.borrow_mut() = None;
                            refresh.pending = true;
                        }
                    }
                    for event in events {
                        refresh.pending |= matches!(event, DaemonEvent::Connected(_));
                        match event {
                            DaemonEvent::Connected(state) | DaemonEvent::State { state, .. } => {
                                tray_bridge.send_modify(|tray| tray.daemon_state = state);
                            }
                            DaemonEvent::Disconnected => tray_bridge.send_modify(|tray| {
                                tray.daemon_state = "down".to_owned();
                                tray.paused = None;
                            }),
                            DaemonEvent::Paused { paused } => tray_bridge.send_modify(|tray| {
                                tray.paused = Some(paused);
                            }),
                            DaemonEvent::SessionDone {} => refresh.pending = true,
                            _ => {}
                        }
                    }
                    if let Ok((stats, backend)) = loaded_rx.try_recv()
                        && refresh.finish()
                        && win_ref.borrow().is_none()
                    {
                        tray_bridge.send_modify(|tray| {
                            *tray = TrayState::from_snapshot(
                                tray.daemon_state.clone(),
                                backend,
                                tray.paused,
                                &stats,
                            );
                        });
                    }
                    if win_ref.borrow().is_none() && refresh.begin() {
                        let tx = loaded_tx.clone();
                        cx.background_executor()
                            .spawn(async move {
                                let _ = tx.send((
                                    data::load_tray_stats(),
                                    load_config().streaming_backend,
                                ));
                            })
                            .detach();
                    }

                    while let Ok(action) = tray_rx.try_recv() {
                        let _ = cx.update(|cx| match action {
                            TrayAction::Quit
                            | TrayAction::CancelAndQuit
                            | TrayAction::ToggleDictation
                            | TrayAction::SetPaused(_)
                            | TrayAction::Repaste => {
                                let open = win_ref.clone();
                                let task = cx
                                    .background_executor()
                                    .spawn(async move { tray_action::dispatch(action) });
                                cx.spawn(async move |cx| {
                                    let result = task.await;
                                    let _ = cx.update(|cx| match result {
                                        Ok(true) => cx.quit(),
                                        Ok(false) => {}
                                        Err(error) => {
                                            if let Some(window) = *open.borrow() {
                                                let _ = window.update(cx, |app, _, cx| {
                                                    app.set_toast(error, cx)
                                                });
                                            } else {
                                                eprintln!("Voiceless tray: {error}");
                                            }
                                        }
                                    });
                                })
                                .detach();
                            }
                            TrayAction::ToggleWindow => {
                                let existing = *win_ref.borrow();
                                if let Some(handle) = existing {
                                    let still_open = handle
                                        .update(cx, |_, window, _| {
                                            window.remove_window();
                                        })
                                        .is_ok();
                                    *win_ref.borrow_mut() = None;
                                    if still_open {
                                        return;
                                    }
                                }
                                *win_ref.borrow_mut() = open(cx, Tab::Overview);
                            }
                            TrayAction::OpenOverview
                            | TrayAction::OpenLive
                            | TrayAction::OpenHistory => {
                                let target = match action {
                                    TrayAction::OpenLive => Tab::Live,
                                    TrayAction::OpenHistory => Tab::History,
                                    _ => Tab::Overview,
                                };
                                let existing = *win_ref.borrow();
                                if let Some(handle) = existing {
                                    let ok = handle
                                        .update(cx, |app, window, cx| {
                                            app.switch_tab(target, window, cx);
                                            window.activate_window();
                                        })
                                        .is_ok();
                                    if ok {
                                        return;
                                    }
                                }
                                *win_ref.borrow_mut() = open(cx, target);
                            }
                        });
                    }
                }
            })
            .detach();
        });
}

#[cfg(test)]
mod e2e_tests {
    use super::*;
    use crate::data::DailyBucket;
    use gpui::{
        Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, VisualTestContext,
        point,
    };

    pub(super) fn test_app(cx: &mut Context<VoicelessApp>) -> VoicelessApp {
        let (tray, _) = tokio::sync::watch::channel(TrayState::default());
        let stats = StatsSnapshot {
            total_records: 42,
            total_chars: 12_345,
            total_duration: 600.0,
            today_chars: 621,
            today_records: 2,
            today_duration: 156.0,
            week_chars: 3_633,
            week_records: 34,
            prev_week_chars: 2_800,
            streak_current: 4,
            streak_longest: 10,
            active_days: 36,
            manual_today_chars: 1_240,
            manual_today_ime: 890,
            manual_today_direct: 350,
            manual_week_chars: 4_800,
            manual_total_chars: 15_000,
            paste_today_chars: 0,
            paste_week_chars: 0,
            paste_total_chars: 0,
            // Paste is zero in the fixture: the manual card shows no paste line by default.
            daily: vec![DailyBucket {
                date: format_ymd(
                    OffsetDateTime::now_utc()
                        .to_offset(local_utc_offset())
                        .date(),
                ),
                records: 2,
                characters: 621,
                duration_seconds: 156.0,
                manual_chars: 1_240,
                manual_ime_chars: 890,
                manual_direct_chars: 350,
                manual_paste_chars: 0,
            }],
            providers: vec![
                ("cloud-realtime".to_owned(), 30),
                ("local-offline".to_owned(), 12),
            ],
            recent: vec![data::HistoryRow {
                id: "rec-1".to_owned(),
                created_at: "2026-12-06T00:15:00Z".to_owned(),
                duration_seconds: 12.0,
                final_text: "这是一条用于端到端回归测试的语音转写记录".into(),
                character_count: 20,
                processing_mode: "quick".to_owned(),
                asr_provider: "cloud-realtime".to_owned(),
            }],
        };
        VoicelessApp {
            focus_handle: cx.focus_handle(),
            tab: Tab::Overview,
            scheme: "default",
            theme: ThemeMode::Dark,
            activity: Activity::new(&stats, 182, OffsetDateTime::now_utc().date()),
            stats,
            language: Language::Chinese,
            reduced_motion: false,
            dictation: dictation::Dictation::default(),
            navigation: navigation::Navigation::default(),
            pages: page_views::PageViews::default(),
            hotkeys: hotkey::HotkeyPage::new(cx),
            config: ConfigSnapshot {
                streaming_backend: "cloud-realtime".to_owned(),
                hotkey: "SCROLLLOCK".to_owned(),
                ..Default::default()
            },
            window_days: 182,
            stats_source: Some(StatsSource::History),
            refresh: StatsRefresh::default(),
            wake: Arc::default(),
            console: None,
            selected_date: None,
            daemon_state: "idle".to_owned(),
            daemon_mode: "quick".to_owned(),
            runtime: Default::default(),
            bus_paused: None,
            live_details: live::LiveDetails::default(),
            settings: settings::Settings {
                draft: config::ConfigDraft::from_config(serde_json::json!({"revision": "r1"})),
                ..Default::default()
            },
            level: 0.0,
            level_bars: [0.0; 16],
            transcript: Default::default(),
            live_note: String::new(),
            copied_id: None,
            toast: None,
            anim_epoch: 1,
            tray,
        }
    }

    #[test]
    fn activity_aligns_sparse_days_and_excludes_out_of_range_counts() {
        let today = time::Date::from_calendar_date(2026, time::Month::January, 1).unwrap();
        let bucket = |ago, characters| DailyBucket {
            date: format_ymd(today - TimeDuration::days(ago)),
            records: 1,
            characters,
            duration_seconds: 1.,
            manual_chars: 0,
            manual_ime_chars: 0,
            manual_direct_chars: 0,
            manual_paste_chars: 0,
        };
        let stats = StatsSnapshot {
            daily: vec![
                bucket(0, 100),
                bucket(90, 200),
                bucket(89, 25),
                bucket(2, 53),
            ],
            ..Default::default()
        };
        let activity = Activity::new(&stats, 90, today);
        assert_eq!((activity.chars, activity.records), (178, 3));
        assert_eq!(activity.level(0), 1);
        assert_eq!(activity.level(87), 3);
        assert_eq!(activity.level(88), 0);
        assert_eq!(activity.level(89), 4);
    }

    #[gpui::test]
    async fn range_changes_coalesce_and_discard_the_old_snapshot(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| test_app(cx));
        view.update(cx, |app, _| {
            use futures_util::FutureExt;
            app.reload_data();
            assert!(app.wake.notified().now_or_never().is_some());
            assert!(app.refresh.begin());
            // The first response has the right period again but predates the latest request.
            for days in [90, 365, 182] {
                app.window_days = days;
                app.reload_data();
                assert!(!app.refresh.begin());
            }
            assert!(app.wake.notified().now_or_never().is_some());
            let response = |total_chars| StatsSnapshot {
                total_chars,
                ..Default::default()
            };
            app.accept_stats(
                response(10),
                StatsSource::History,
                ConfigSnapshot::default(),
            );
            assert_eq!(app.stats.total_chars, 12_345);
            assert_eq!(app.config.streaming_backend, "cloud-realtime");
            assert!(app.wake.notified().now_or_never().is_some());
            assert!(app.refresh.begin());
            app.accept_stats(
                response(20),
                StatsSource::Runtime,
                ConfigSnapshot::default(),
            );
            assert_eq!(app.stats.total_chars, 20);
            assert_eq!(app.tray.borrow().total_chars, 20);
            assert!(!app.refresh.begin());
        });
    }

    pub(super) fn connected_page(
        tab: Tab,
        cx: &mut Context<VoicelessApp>,
        fake: Arc<api::fake::FakeConsole>,
    ) -> VoicelessApp {
        let mut app = test_app(cx);
        app.tab = tab;
        app.console = Some(ConsoleClient::new(
            api::client::Endpoint {
                base: "http://127.0.0.1:8790".into(),
                token: "test".into(),
            },
            fake,
        ));
        app.handle_runtime_message(practice_snapshot("old", true), cx);
        app.handle_runtime_message(practice_level("old", 2, 0.6), cx);
        app
    }

    fn practice_snapshot(id: &str, recording: bool) -> FeedMsg {
        FeedMsg::Line(serde_json::json!({"type":"snapshot", "status": {
            "runtime_id":id,"event_sequence":1,"mode":"quick","paused":false,"configured":true,
            "state": if recording {"recording"} else {"idle"}, "backend":"local-offline",
            "session_id":recording.then_some(4),"session":recording.then(||serde_json::json!({"id":4,"practice":true,"phase":"recording"})),
            "engine":{"loaded":true},"hotkey":{},"config_apply":{"state":"applied","active_revision":"first"},"last_session":null
        }}))
    }

    fn practice_level(id: &str, sequence: u64, rms: f32) -> FeedMsg {
        FeedMsg::Line(
            serde_json::json!({"type":"level", "runtime_id":id,"session_id":4,"event_sequence":sequence,"rms":rms}),
        )
    }

    #[gpui::test]
    fn settings_follow_the_window_console_and_isolate_edits(cx: &mut TestAppContext) {
        use api::fake::{Answer, FakeConsole};
        use serde_json::json;
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "GET http://127.0.0.1:8790/api/config",
                    Answer::Json(
                        200,
                        json!({"revision":"r1","history":{"enabled":false},"text":{"hotwords":["Voiceless"]}}),
                    ),
                ),
                (
                    "PUT http://127.0.0.1:8790/api/config",
                    Answer::Json(
                        200,
                        json!({"ok":true,"revision":"r2","restart_engine":false,"config":{"history":{"enabled":true}}}),
                    ),
                ),
                (
                    "GET http://127.0.0.1:8791/api/config",
                    Answer::Json(
                        200,
                        json!({"revision":"r1","history":{"enabled":true},"text":{"hotwords":["Changed"]}}),
                    ),
                ),
            ],
            [],
        ));
        let (app, cx) = cx.add_window_view(|_, cx| {
            let mut app = connected_page(Tab::Overview, cx, fake.clone());
            app.settings = Default::default();
            app.language = Language::English;
            app
        });
        cx.simulate_resize(size(px(1180.), px(1060.)));
        cx.run_until_parked();
        let click = |cx: &mut VisualTestContext, id| {
            let bounds = cx.debug_bounds(id).unwrap();
            cx.simulate_click(bounds.center(), Modifiers::none());
            cx.run_until_parked();
        };
        click(cx, "nav-label-Settings");
        let first = app.update(cx, |app, cx| {
            let first = app
                .settings
                .draft
                .take()
                .expect("load settings from window console");
            app.load_settings(cx);
            first
        });
        cx.run_until_parked();
        app.read_with(cx, |app, _| {
            let second = app.settings.draft.as_ref().unwrap();
            assert!(
                std::ptr::eq(
                    first.value("text.hotwords").unwrap(),
                    second.value("text.hotwords").unwrap()
                ),
                "retained duplicate vocabulary"
            );
        });
        click(cx, "tg-hist");
        click(cx, "settings-save");
        app.update(cx, |app, cx| {
            let saved = app.settings.draft.as_ref().unwrap();
            assert_eq!(saved.revision(), "r2");
            assert_eq!(saved.value("history.enabled"), Some(&json!(true)));
            app.console
                .as_ref()
                .unwrap()
                .set_endpoint(Some(Arc::new(api::client::Endpoint {
                    base: "http://127.0.0.1:8791".into(),
                    token: "test".into(),
                })));
            app.load_settings(cx);
        });
        cx.run_until_parked();
        app.read_with(cx, |app, _| {
            assert_eq!(
                app.settings.draft.as_ref().unwrap().value("text.hotwords"),
                Some(&json!(["Changed"]))
            )
        });
        assert_eq!(first.value("history.enabled"), Some(&json!(false)));
        assert_eq!(first.value("text.hotwords"), Some(&json!(["Voiceless"])));
    }

    #[gpui::test]
    fn media_refresh_follows_the_selected_tab(cx: &mut TestAppContext) {
        let fake = Arc::new(api::fake::FakeConsole::new(
            [
                (
                    "GET http://127.0.0.1:8790/api/meetings",
                    api::fake::Answer::Json(
                        200,
                        serde_json::json!({"runtime_id":"old", "data_location":"meetings", "meetings":[{
                            "id":"meeting-a", "state":"recording", "started_at":"today", "data_location":"meetings/a", "tracks":[],"actions":[]
                        }]}),
                    ),
                ),
                (
                    "GET http://127.0.0.1:8790/api/meetings/review",
                    api::fake::Answer::Json(
                        200,
                        serde_json::json!([{"id":"m1","started_at":"today"}]),
                    ),
                ),
                (
                    "GET http://127.0.0.1:8790/api/meetings/m1/review",
                    api::fake::Answer::Json(
                        200,
                        serde_json::json!({
                            "review":{"title":"Saved title","revision":7,"sources":[],"paragraphs":[]},
                            "jobs":[],"tracks":[{"kind":"microphone","label":"Input","path":"sample.wav"}],"data_location":"meetings/m1"
                        }),
                    ),
                ),
            ],
            [],
        ));
        let (app, cx) = cx.add_window_view(|_, cx| {
            let mut app = connected_page(Tab::Jobs, cx, fake.clone());
            app.language = Language::English;
            app
        });
        cx.simulate_resize(size(px(1180.), px(980.)));
        cx.run_until_parked();
        let visit = |cx: &mut VisualTestContext, id, tab| {
            let bounds = cx.debug_bounds(id).unwrap();
            cx.simulate_click(bounds.center(), Modifiers::none());
            cx.run_until_parked();
            assert_eq!(app.read_with(cx, |app, _| app.tab), tab);
        };
        let wait = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_millis(1250));
            cx.run_until_parked();
        };
        let reads = |path: &str| fake.seen().iter().filter(|r| r.url.ends_with(path)).count();
        assert_eq!(reads("/api/jobs"), 1);
        wait(cx);
        assert_eq!(reads("/api/jobs"), 2);
        visit(cx, "nav-label-Meeting capture", Tab::Meetings);
        assert_eq!(reads("/api/meetings"), 1);
        assert!(
            cx.debug_bounds("meeting-card-meeting-a").is_some(),
            "discarded the first matching meeting response"
        );
        wait(cx);
        assert_eq!(reads("/api/jobs"), 2, "left File transcription");
        assert_eq!(reads("/api/meetings"), 2);
        visit(cx, "nav-label-Meeting review", Tab::Review);
        wait(cx);
        assert_eq!(reads("/api/meetings"), 2, "left Meeting capture");
        wait(cx);
        wait(cx);
        assert_eq!(
            reads("/api/meetings/review"),
            2,
            "pending review refreshes while visible"
        );
        visit(cx, "nav-label-File transcription", Tab::Jobs);
        assert_eq!(reads("/api/jobs"), 3, "refresh immediately on return");
        wait(cx);
        assert_eq!(reads("/api/jobs"), 4, "only one active timer");
        visit(cx, "nav-label-Meeting review", Tab::Review);
        assert_eq!(reads("/api/meetings/review"), 3);
        visit(cx, "nav-label-Meeting capture", Tab::Meetings);
        assert_eq!(reads("/api/meetings"), 3);
        wait(cx);
        wait(cx);
        wait(cx);
        assert_eq!(reads("/api/meetings/review"), 3, "left Meeting review");
    }

    #[gpui::test]
    fn first_phrase_opens_with_the_current_level_and_follows_reconnect(cx: &mut TestAppContext) {
        let (app, cx) = cx.add_window_view(|_, cx| connected_page(Tab::Setup, cx, Arc::default()));
        cx.simulate_resize(size(px(1180.), px(1040.)));
        cx.run_until_parked();
        let level = |cx: &mut VisualTestContext| {
            let meter = cx.debug_bounds("setup-microphone-level").unwrap();
            let fill = cx.debug_bounds("setup-microphone-level-fill").unwrap();
            f32::from(fill.size.width) / f32::from(meter.size.width)
        };
        assert!(cx.debug_bounds("setup-stop").is_some());
        assert!(
            (level(cx) - 0.6).abs() < 0.01,
            "first frame was {}",
            level(cx)
        );
        let send = |cx: &mut VisualTestContext, msg| {
            app.update(cx, |app, cx| {
                app.handle_runtime_message(msg, cx);
                cx.notify();
            });
            cx.run_until_parked();
        };
        send(
            cx,
            FeedMsg::Disconnected {
                error: "closed".into(),
            },
        );
        assert_eq!(level(cx), 0.);
        send(cx, practice_snapshot("next", true));
        send(cx, practice_level("next", 2, 0.4));
        send(cx, practice_level("old", 3, 0.9));
        assert!((level(cx) - 0.4).abs() < 0.01);
    }

    #[gpui::test]
    fn opening_engine_with_an_active_revision_fetches_the_catalog_once(cx: &mut TestAppContext) {
        let fake = Arc::new(api::fake::FakeConsole::default());
        let (_, cx) = cx.add_window_view(|_, cx| connected_page(Tab::Engine, cx, fake.clone()));
        cx.run_until_parked();
        assert_eq!(
            fake.seen()
                .iter()
                .filter(|r| r.url.ends_with("/api/models"))
                .count(),
            1
        );
    }

    #[gpui::test]
    fn live_transcript_falls_back_to_authoritative_text_and_clears_on_cancel(
        cx: &mut TestAppContext,
    ) {
        use serde_json::json;
        let (view, cx) = cx.add_window_view(|_, cx| test_app(cx));
        view.update(cx, |app, cx| {
            app.handle_runtime_message(practice_snapshot("live", true), cx);
            for (sequence, transcript, confirmed, partial) in [
                (2, json!({"authoritative_text":"听写"}), "听写", ""),
                (3, json!({"confirmed_segments":["听", "写"],"partial_text":"中","authoritative_text":"听写中"}), "听写", "中"),
                (4, json!({"confirmed_segments":["听写"],"partial_text":"中","is_final":true}), "听写中", ""),
            ] {
                app.handle_runtime_message(FeedMsg::Line(json!({
                    "type":"transcript", "runtime_id":"live", "session_id":4,
                    "event_sequence":sequence, "transcript":transcript
                })), cx);
                assert_eq!(app.transcript.confirmed.as_ref(), confirmed);
                assert_eq!(app.transcript.partial.as_ref(), partial);
            }
            app.handle_runtime_message(FeedMsg::Line(json!({
                "type":"cancelled", "runtime_id":"live", "session_id":4, "event_sequence":5
            })), cx);
            assert!(app.transcript.confirmed.is_empty() && app.transcript.partial.is_empty());
            let final_text = serde_json::from_value(json!({
                "confirmed_segments": ["old"], "partial_text":" tail",
                "authoritative_text":"final", "is_final":true
            })).unwrap();
            app.handle_daemon_event(DaemonEvent::Transcript { transcript: final_text });
            assert_eq!(app.transcript.confirmed.as_ref(), "final");
            assert!(app.transcript.partial.is_empty());
            app.handle_daemon_event(DaemonEvent::Cancelled);
            assert!(app.transcript.confirmed.is_empty());
        });
    }

    #[gpui::test]
    fn live_notices_follow_the_active_stream_and_session(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| test_app(cx));
        let notice = |runtime, session, sequence, kind, message| {
            FeedMsg::Line(serde_json::json!({
                "runtime_id":runtime, "session_id":session, "event_sequence":sequence,
                "type":kind, "message":message
            }))
        };
        view.update(cx, |app, cx| {
            app.handle_runtime_message(practice_snapshot("new", true), cx);
            app.handle_runtime_message(notice("new", 4, 3, "warning", "Input changed"), cx);
            assert_eq!(app.live_note, "Input changed");
            for event in [
                notice("new", 4, 2, "warning", "stale"),
                notice("old", 4, 4, "error", "old daemon"),
                notice("new", 2, 5, "warning", "old session"),
            ] {
                app.handle_runtime_message(event, cx);
                assert_eq!(app.live_note, "Input changed");
            }
            app.handle_runtime_message(notice("new", 4, 6, "error", "Input failed"), cx);
            assert_eq!(app.live_note, "Input failed");
            app.handle_runtime_message(
                FeedMsg::Disconnected {
                    error: "closed".into(),
                },
                cx,
            );
            assert_eq!(app.live_note, "closed");
            app.handle_daemon_event(DaemonEvent::Connected("recording".into()));
            assert_ne!(app.live_note, "closed");
            app.handle_daemon_event(DaemonEvent::Message {
                message: "Bus warning".into(),
            });
            app.handle_daemon_event(DaemonEvent::Connected("recording".into()));
            assert_eq!(app.live_note, "Bus warning");
            app.language = Language::English;
            for (wire, expected) in [
                (r#"{"type":"state","state":"recording"}"#, "Listening…"),
                (
                    r#"{"type":"transcript","transcript":{"is_final":true}}"#,
                    "Recognition complete",
                ),
                (
                    r#"{"type":"finalized","injection":{"ok":true,"method":"Clipboard"}}"#,
                    "Typed · Clipboard",
                ),
                (
                    r#"{"type":"finalized","injection":{"ok":false,"method":"Clipboard"}}"#,
                    "Typing failed · Clipboard",
                ),
            ] {
                app.handle_daemon_event(serde_json::from_str(wire).unwrap());
                assert_eq!(app.live_note, expected);
            }
            app.handle_runtime_message(practice_snapshot("reconnected", true), cx);
            assert_eq!(app.live_note, "Listening…");
        });
    }

    #[gpui::test]
    async fn runtime_restart_clears_recording_and_rejects_old_events(cx: &mut TestAppContext) {
        use serde_json::json;

        let (view, cx) = cx.add_window_view(|_, cx| test_app(cx));
        view.update(cx, |app, cx| {
            let snapshot = |id: &str, sequence: u64, state: &str, paused: bool| {
                api::events::FeedMsg::Line(json!({
                    "type": "snapshot", "default_mode": "quick", "status": {
                        "runtime_id": id, "event_sequence": sequence, "state": state,
                        "mode": "quick", "paused": paused, "configured": true,
                        "backend": "local-offline", "engine": {}, "hotkey": {},
                        "config_apply": {}, "last_session": null,
                        "session_id": null, "session": null,
                    }
                }))
            };
            app.handle_runtime_message(snapshot("old", 70, "recording", false), cx);
            assert_eq!(app.state_display(), ("聆听中", true));
            app.handle_runtime_message(
                api::events::FeedMsg::Disconnected {
                    error: "closed".into(),
                },
                cx,
            );
            assert_eq!(app.state_display(), ("离线", false));
            let palette = Palette::for_mode(ThemeMode::Dark);
            assert_eq!(app.state_color(palette), palette.err);
            app.handle_runtime_message(snapshot("new", 0, "idle", true), cx);
            app.handle_runtime_message(
                api::events::FeedMsg::Line(json!({
                    "type": "state", "runtime_id": "old", "event_sequence": 71,
                    "state": "recording", "session_id": 4
                })),
                cx,
            );
            assert_eq!(app.state_display(), ("已暂停", true));
            assert_eq!(app.state_color(palette), palette.amber);
            cx.notify();
        });
    }

    #[gpui::test]
    async fn paused_and_stopping_present_the_right_controls(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut app = test_app(cx);
            app.tab = Tab::Live;
            app.runtime.borrow_mut().status = Some(runtime::Status {
                paused: true,
                ..Default::default()
            });
            app
        });
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked();
        assert!(cx.debug_bounds("dictation-resume").is_some());
        assert!(cx.debug_bounds("dictation-start").is_none());
        view.update(cx, |app, cx| {
            app.daemon_state = "stopping".into();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("dictation-cancel").is_some());
    }

    #[gpui::test]
    async fn search_focuses_media_pause_and_navigation_localizes(cx: &mut TestAppContext) {
        cx.update(crate::ui::input::register_keybindings);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let app = test_app(cx);
            window.focus(&app.focus_handle);
            app
        });
        cx.simulate_resize(size(px(1018.), px(820.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("nav-label-总览").is_some());
        cx.write_to_clipboard(ClipboardItem::new_string("暂停播放".into()));
        cx.simulate_keystrokes("ctrl-k");
        cx.run_until_parked();
        let input = cx.debug_bounds("text-input-control").unwrap();
        assert!(input.size.height >= px(34.), "clipped search: {input:?}");
        cx.simulate_keystrokes("ctrl-v enter");
        cx.run_until_parked();
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::Hotkeys));
        cx.simulate_keystrokes("space");
        view.read_with(cx, |app, _| {
            assert_eq!(
                app.settings
                    .draft
                    .as_ref()
                    .unwrap()
                    .value("audio.pause_media"),
                Some(&serde_json::json!(true))
            )
        });
        view.update(cx, |app, cx| {
            app.language = Language::English;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("nav-label-Overview").is_some());
    }

    #[gpui::test]
    fn history_export_controls_fit_after_resizing(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let mut app = test_app(cx);
            app.tab = Tab::History;
            app.language = Language::English;
            app.console = Some(ConsoleClient::new(
                api::client::Endpoint {
                    base: "http://127.0.0.1:8790".into(),
                    token: "test".into(),
                },
                Arc::new(api::fake::FakeConsole::default()),
            ));
            app
        });
        cx.simulate_resize(size(px(1180.), px(860.)));
        cx.run_until_parked();
        let export = cx.debug_bounds("open-export").unwrap();
        assert!(
            export.size.height < px(40.) && export.bottom() <= px(860.),
            "{export:?}"
        );
        cx.simulate_click(export.center(), Modifiers::default());
        for width in [390., 1180.] {
            cx.simulate_resize(size(px(width), px(780.)));
            cx.run_until_parked();
            let audio = cx.debug_bounds("export-with-audio").unwrap();
            assert!(
                audio.size.height < px(40.)
                    && audio.right() <= px(width)
                    && audio.bottom() <= px(780.),
                "{audio:?}"
            );
        }
    }

    #[gpui::test]
    async fn overview_fits_a_390_pixel_window_in_english(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|window, cx| {
            let mut app = test_app(cx);
            app.stats.recent[0].asr_provider = "local-streaming".into();
            app.language = Language::English;
            app.reduced_motion = true;
            window.focus(&app.focus_handle);
            app
        });
        cx.simulate_resize(size(px(390.), px(700.)));
        cx.run_until_parked();
        let page = cx.debug_bounds("page-column").unwrap();
        let card = cx.debug_bounds("kpi-today").unwrap();
        assert!(page.right() <= px(390.));
        assert!(card.left() >= page.left() && card.right() <= page.right());
        let provider = cx.debug_bounds("recent-backend").unwrap();
        assert!(
            provider.size.height <= px(24.),
            "wrapped backend label {provider:?}"
        );
        assert!(provider.left() >= page.left() && provider.right() <= page.right());
        assert!(cx.debug_bounds("nav-label-Overview").is_none());
    }

    #[gpui::test]
    async fn live_page_uses_runtime_engine_and_output_trace(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let mut app = test_app(cx);
            app.tab = Tab::Live;
            app.runtime.borrow_mut().status = Some(runtime::Status {
                backend: "local-offline".into(),
                session: Some(runtime::Session {
                    devices: serde_json::json!({"primary": {"api": "vulkan"}}),
                    backend_selection: serde_json::json!({"backend": "local-offline", "model": "qwen"}),
                    output: serde_json::json!({"steps": [{"step": "dictionary", "elapsed_ms": 2}]}),
                    ..Default::default()
                }),
                ..Default::default()
            });
            app
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("live-active-engine").is_some());
        assert!(cx.debug_bounds("live-output-trace").is_some());
    }

    #[gpui::test]
    fn tail_layout_and_anchored_search(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let app = test_app(cx);
            window.focus(&app.focus_handle);
            app
        });
        for (w, h) in [(1220., 800.), (860., 560.)] {
            cx.simulate_resize(size(px(w), px(h)));
            cx.run_until_parked();
            let page = cx.debug_bounds("page-column").unwrap();
            assert_eq!(
                (page.left(), page.top(), page.size.width),
                (px(100.), px(72.), px(w - 116.))
            );
            let nav = cx.debug_bounds("nav-label-总览").unwrap();
            assert_eq!(
                (nav.left(), nav.top(), nav.size),
                (px(23.), px(88.), size(px(58.), px(56.)))
            );
            assert_eq!(cx.debug_bounds("kpi-today").unwrap().size.height, px(80.));
            cx.simulate_keystrokes("ctrl-k");
            let popup = cx.debug_bounds("navigation-dialog").unwrap();
            assert_eq!(
                (popup.top(), popup.size),
                (px(62.), size(px(336.), px(360.)))
            );
            assert_eq!(
                popup.center().x,
                cx.debug_bounds("find-page").unwrap().center().x
            );
            cx.simulate_click(gpui::point(px(50.), px(180.)), Modifiers::none());
            // GPUI retains past debug bounds. Check the live render tree instead.
            view.update(cx, |app, cx| {
                assert!(
                    app.render_navigation_overlay(app.palette(), size(px(w), px(h)), cx)
                        .is_none()
                )
            });
            view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::Overview));
        }
    }

    #[gpui::test]
    fn overview_pairs_charts_and_activity_with_recent(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| test_app(cx));
        cx.simulate_resize(size(px(1220.), px(800.)));
        cx.run_until_parked();
        for (left, right) in [
            ("trend-card", "engines-card"),
            ("activity-card", "recent-card"),
        ] {
            let a = cx.debug_bounds(left).unwrap();
            let b = cx.debug_bounds(right).unwrap();
            assert_eq!(
                (a.left(), b.left(), a.size.width, b.size.width),
                (px(100.), px(658.), px(546.), px(546.))
            );
            assert_eq!(a.top(), b.top());
        }
        assert_eq!(cx.debug_bounds("trend-card").unwrap().top(), px(164.));
        assert_eq!(cx.debug_bounds("activity-card").unwrap().top(), px(468.));
    }

    #[gpui::test]
    fn tern_scheme_selection(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| test_app(cx));
        cx.simulate_resize(size(px(1220.), px(800.)));
        cx.run_until_parked();
        for selector in ["display-options", "scheme-lagoon", "display-theme"] {
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"));
            cx.simulate_click(bounds.center(), Modifiers::none());
        }
        assert!(cx.debug_bounds("selected-lagoon").is_some());
        view.read_with(cx, |app, _| {
            assert_eq!(app.scheme, "lagoon");
            assert_eq!(app.theme, ThemeMode::Light);
            assert_eq!(app.palette().accent, gpui::Hsla::from(gpui::rgb(0x026075)));
        });
    }

    #[gpui::test]
    fn noctalia_materials_follow_keyboard_theme_changes(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let app = test_app(cx);
            window.focus(&app.focus_handle);
            app
        });
        cx.simulate_resize(size(px(1018.), px(820.)));
        cx.run_until_parked();
        for (bg, accent) in [(0x131320, 0xc4b5fd), (0xf4f3fb, 0x6346b4)] {
            view.read_with(cx, |app, _| {
                let p = app.palette();
                assert_eq!(p.bg, gpui::Hsla::from(gpui::rgb(bg)));
                assert_eq!(p.accent, gpui::Hsla::from(gpui::rgb(accent)));
                assert!((0.5..1.).contains(&p.card.a));
                assert_ne!(p.card_hover, p.card_2);
                assert_ne!(p.accent_dim, p.card_hover);
            });
            cx.simulate_keystrokes("t");
        }
    }

    #[gpui::test]
    async fn e2e_tab_switching_theme_toggle_and_layout_bounds(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let app = test_app(cx);
            window.focus(&app.focus_handle);
            app
        });
        let cx: &mut VisualTestContext = cx;
        cx.simulate_resize(size(px(1018.), px(820.)));
        cx.run_until_parked();

        // Verify keyboard navigation across all 4 tabs
        cx.simulate_keystrokes("2");
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::Live));

        cx.simulate_keystrokes("3");
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::History));

        cx.simulate_keystrokes("4");
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::Settings));

        cx.simulate_keystrokes("1");
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::Overview));

        // Verify theme toggle via keyboard shortcut
        cx.simulate_keystrokes("t");
        view.read_with(cx, |app, _| assert_eq!(app.theme, ThemeMode::Light));
        cx.simulate_keystrokes("t");
        view.read_with(cx, |app, _| assert_eq!(app.theme, ThemeMode::Dark));

        // Verify real pointer click on sidebar Live nav item
        cx.simulate_click(gpui::point(px(52.), px(180.)), Modifiers::none());
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::Live));

        // Click History nav item
        cx.simulate_click(gpui::point(px(52.), px(244.)), Modifiers::none());
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::History));

        // Click Settings nav item
        cx.simulate_click(gpui::point(px(52.), px(308.)), Modifiers::none());
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::Settings));
    }

    #[gpui::test]
    async fn overview_kpi_footers_stay_inside_their_cards_with_manual_stats(
        cx: &mut TestAppContext,
    ) {
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = test_app(cx);
            window.focus(&app.focus_handle);
            app
        });
        let cx: &mut VisualTestContext = cx;
        // A tiled column about three per screen: the KPI cards sit just above
        // their 140 px minimum, where long footers used to run over the edge.
        cx.simulate_resize(size(px(860.), px(820.)));
        cx.run_until_parked();

        let inset = px(16.); // card padding (15) + border (1)
        for (card_key, foot_key) in [
            ("kpi-today", "kpi-today-foot-right"),
            ("kpi-week", "kpi-week-foot-right"),
            ("kpi-streak", "kpi-streak-foot-right"),
            ("kpi-total", "kpi-total-foot-right"),
        ] {
            let card = cx
                .debug_bounds(card_key)
                .unwrap_or_else(|| panic!("no bounds for {card_key}"));
            let foot = cx
                .debug_bounds(foot_key)
                .unwrap_or_else(|| panic!("no bounds for {foot_key}"));
            assert!(
                foot.left() >= card.left() + inset && foot.right() <= card.right() - inset,
                "{foot_key} {foot:?} runs outside the content box of {card_key} {card:?}"
            );
        }
    }

    /// The texts of the manual KPI card: the value, its IME and direct badge,
    /// and the optional paste footer, as the render composes them.
    fn manual_kpi_texts(app: &VoicelessApp) -> (String, Option<String>) {
        (
            format!("{} · {}", app.manual_kpi_ime_label(), app.manual_kpi_direct_label()),
            app.manual_kpi_paste_label(),
        )
    }

    #[gpui::test]
    async fn overview_manual_card_lists_paste_apart_from_typing(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut app = test_app(cx);
            app.stats.paste_today_chars = 2_530;
            window.focus(&app.focus_handle);
            app
        });
        let cx: &mut VisualTestContext = cx;
        cx.simulate_resize(size(px(860.), px(820.)));
        cx.run_until_parked();

        // The number stays `manual_today_ime + manual_today_direct`; paste is its own footer line.
        view.read_with(cx, |app, _| {
            assert_eq!(
                (app.manual_kpi_value(), app.manual_kpi_paste_label()),
                ("1,240".to_owned(), Some("粘贴 2,530 字".to_owned()))
            );
            assert_eq!(
                manual_kpi_texts(app),
                ("输入法 890 · 直出 350".to_owned(), Some("粘贴 2,530 字".to_owned()))
            );
        });
        let card = cx.debug_bounds("kpi-week").expect("manual KPI card");
        let paste = cx.debug_bounds("kpi-week-paste").expect("paste footer");
        assert!(
            paste.top() >= card.top() && paste.bottom() <= card.bottom(),
            "{paste:?} outside {card:?}"
        );
    }

    #[gpui::test]
    async fn overview_manual_card_hides_paste_footer_when_nothing_was_pasted(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut app = test_app(cx);
            app.stats.paste_today_chars = 0;
            window.focus(&app.focus_handle);
            app
        });
        let cx: &mut VisualTestContext = cx;
        cx.simulate_resize(size(px(860.), px(820.)));
        cx.run_until_parked();

        view.read_with(cx, |app, _| assert_eq!(app.manual_kpi_paste_label(), None));
        assert!(cx.debug_bounds("kpi-week-paste").is_none());
        assert!(cx.debug_bounds("kpi-week").is_some());
    }

    #[gpui::test]
    async fn overview_manual_card_translates_the_paste_footer_in_english(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut app = test_app(cx);
            app.stats.paste_today_chars = 12;
            app.language = Language::English;
            window.focus(&app.focus_handle);
            app
        });
        let cx: &mut VisualTestContext = cx;
        cx.simulate_resize(size(px(860.), px(820.)));
        cx.run_until_parked();

        view.read_with(cx, |app, _| {
            assert_eq!(app.manual_kpi_paste_label(), Some("Pasted 12 chars".to_owned()))
        });
        assert!(cx.debug_bounds("kpi-week-paste").is_some());
    }

    /// The nesting a recent row uses: a `flex_1` + `min_w_0` column next to a
    /// fixed-size button, with the truncating label inside the column.
    struct TruncationProbe(gpui::TextLayout);

    impl Render for TruncationProbe {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let palette = Palette::for_mode(ThemeMode::Dark);
            let text = gpui::StyledText::new("如果只写整数，整体的进程数就可能会大一些；如果填小数，用外层包不就解决了？ A LONG ENGLISH TRANSCRIPT ".repeat(5));
            self.0 = text.layout().clone();
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .items_start()
                        .child(
                            truncated_line(text, palette.text)
                                .debug_selector(|| "truncated-probe".into()),
                        ),
                )
                .child(div().flex_shrink_0().size(px(30.)))
        }
    }

    #[gpui::test]
    async fn truncated_line_lays_out_again_once_the_flex_column_gets_width(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = cx.add_window_view(|_, _| TruncationProbe(Default::default()));
        let cx: &mut VisualTestContext = cx;
        cx.simulate_resize(size(px(600.), px(40.)));
        cx.run_until_parked();

        let probe = cx
            .debug_bounds("truncated-probe")
            .expect("the probe was rendered");
        assert!(
            probe.size.width > px(200.),
            "the label is only {probe:?}: it shows nothing but the ellipsis"
        );
        let text = view.read_with(cx, |view, _| {
            let line = view.0.line_layout_for_index(0).unwrap();
            assert!(line.unwrapped_layout.width <= probe.size.width);
            view.0.text()
        });
        assert!(text.starts_with("如果") && text.ends_with('…'), "{text}");
        cx.simulate_resize(size(px(310.), px(40.)));
        cx.run_until_parked();
        let narrow = view.read_with(cx, |view, _| view.0.text());
        assert!(
            narrow.ends_with('…') && narrow.len() < text.len(),
            "{narrow}"
        );
    }

    #[test]
    fn recent_lines_skip_leading_breaks_and_keep_complete_graphemes() {
        let prefix = format!("{}a\u{301}", "文".repeat(239));
        assert_eq!(
            recent_line(&"\r\n\nFirst\r\nSecond".into()).as_ref(),
            "First…"
        );
        assert_eq!(recent_line(&"\nFirst".into()).as_ref(), "First");
        assert_eq!(recent_line(&"\r\n".into()).as_ref(), "…");
        assert_eq!(recent_line(&"".into()).as_ref(), "");
        assert_eq!(recent_line(&prefix.clone().into()).as_ref(), prefix);
        for tail in ["next", "\r\nnext"] {
            let text = format!("{prefix}{tail}").into();
            assert_eq!(recent_line(&text).as_ref(), format!("{prefix}…"));
        }
    }

    #[gpui::test]
    async fn copying_a_recent_preview_preserves_the_entire_transcript(cx: &mut TestAppContext) {
        let original = "\r\n".to_owned() + &"LONG TRANSCRIPT 听写内容 ".repeat(40) + "\n最后一行";
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut app = test_app(cx);
            app.stats.recent[0].final_text = original.clone().into();
            app
        });
        cx.simulate_resize(size(px(940.), px(1700.)));
        cx.run_until_parked();
        let copy = cx.debug_bounds("recent-copy").unwrap();
        cx.simulate_click(copy.center(), Modifiers::none());
        cx.run_until_parked();
        assert_eq!(cx.read_from_clipboard().unwrap().text(), Some(original));
        let line = cx.debug_bounds("recent-preview").unwrap();
        assert!(line.right() < copy.left());
        view.update(cx, |app, cx| {
            app.stats.recent[0].final_text = "第一行\r\n第二行".into();
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(
            cx.debug_bounds("recent-preview").unwrap().size.height,
            line.size.height
        );
    }

    #[test]
    fn hotkey_label_names_keys_the_way_the_docs_do() {
        assert_eq!(hotkey_label("Ctrl+KEY_RIGHTMETA"), "Ctrl+右Win");
        assert_eq!(hotkey_label("KEY_SCROLLLOCK"), "ScrollLock");
        assert_eq!(hotkey_label("Shift+KEY_F13"), "Shift+F13");
        assert_eq!(hotkey_label(""), "");
    }

    #[gpui::test]
    async fn live_stage_fills_a_full_height_window(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let app = test_app(cx);
            window.focus(&app.focus_handle);
            app
        });
        let cx: &mut VisualTestContext = cx;
        cx.simulate_resize(size(px(1018.), px(1107.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("2");
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |app, _| app.tab), Tab::Live);

        // A tiled column is always this tall: the stage must reach the bottom
        // instead of leaving the lower half of the page empty.
        let stage = cx.debug_bounds("live-stage").expect("live stage bounds");
        let transcript = cx
            .debug_bounds("live-transcript")
            .expect("live transcript bounds");
        assert!(
            stage.bottom() > px(1077.),
            "the stage ends at {:?} in a 1107 px tall window",
            stage.bottom()
        );
        assert!(
            transcript.size.height > px(500.),
            "the transcript is only {:?} tall",
            transcript.size.height
        );
    }

    #[gpui::test]
    async fn a_page_taller_than_the_window_scrolls_to_its_end(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| {
            let app = test_app(cx);
            window.focus(&app.focus_handle);
            app
        });
        let cx: &mut VisualTestContext = cx;
        cx.simulate_resize(size(px(1018.), px(320.)));
        cx.run_until_parked();
        cx.simulate_keystrokes("4");
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |app, _| app.tab), Tab::Settings);

        // The page column grows with its content instead of being squeezed
        // into the viewport, so the scroll container can reach all of it.
        let page = cx.debug_bounds("page-column").expect("page column bounds");
        assert!(
            page.size.height > px(276.),
            "the page column is only {:?} tall",
            page.size.height
        );

        cx.simulate_event(ScrollWheelEvent {
            position: point(px(600.), px(160.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-2000.))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
        });
        cx.run_until_parked();

        let page = cx.debug_bounds("page-column").expect("page column bounds");
        assert!(
            page.bottom() <= px(299.),
            "after scrolling the page still ends at {:?}",
            page.bottom()
        );
    }

    #[test]
    fn donut_png_renders_valid_2x_hidpi_rgba_image_with_center_text() {
        let png_bytes = crate::chart::render_donut_png(
            &[(72.0, [0x5E, 0xC6, 0xA8]), (28.0, [0x7A, 0xB3, 0xF0])],
            "71%",
            "本地离线",
            136,
        );
        assert_eq!(&png_bytes[0..8], b"\x89PNG\r\n\x1a\n");
        let w = u32::from_be_bytes(png_bytes[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(png_bytes[20..24].try_into().unwrap());
        assert_eq!((w, h), (272, 272));

        // Decode PNG and verify non-transparent text pixels exist inside the center hole.
        let decoder = png::Decoder::new(std::io::Cursor::new(&png_bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut buf).unwrap();
        let mut center_opaque = 0usize;
        for y in 100..172 {
            for x in 100..172 {
                let a = buf[((y * 272 + x) * 4 + 3) as usize];
                if a > 80 {
                    center_opaque += 1;
                }
            }
        }
        assert!(
            center_opaque > 50,
            "expected rendered text pixels in donut center, got {center_opaque}"
        );

        let empty_png = crate::chart::render_donut_png(&[], "0", "今日字数", 136);
        assert_eq!(&empty_png[0..8], b"\x89PNG\r\n\x1a\n");
    }
    #[test]
    fn summary_json_contains_spark7_providers_and_recent() {
        let stats = StatsSnapshot {
            total_records: 42,
            total_chars: 12_345,
            total_duration: 600.0,
            today_chars: 621,
            today_records: 2,
            today_duration: 156.0,
            week_chars: 3_633,
            week_records: 34,
            prev_week_chars: 2_800,
            streak_current: 4,
            streak_longest: 10,
            active_days: 36,
            daily: vec![DailyBucket {
                date: format_ymd(
                    OffsetDateTime::now_utc()
                        .to_offset(local_utc_offset())
                        .date(),
                ),
                records: 2,
                characters: 621,
                duration_seconds: 156.0,
                manual_chars: 0,
                manual_ime_chars: 0,
                manual_direct_chars: 0,
                manual_paste_chars: 0,
            }],
            ..Default::default()
        };
        let mut stats = stats;
        stats.providers = vec![
            ("local-offline".to_owned(), 72),
            ("cloud-realtime".to_owned(), 28),
        ];
        stats.recent = vec![data::HistoryRow {
            id: "rec-1".to_owned(),
            created_at: "2026-12-08T01:00:00Z".to_owned(),
            duration_seconds: 10.0,
            final_text: "测试语音输入".into(),
            character_count: 6,
            processing_mode: "quick".to_owned(),
            asr_provider: "local-offline".to_owned(),
        }];
        let cfg = ConfigSnapshot {
            streaming_backend: "local-offline".to_owned(),
            ..Default::default()
        };
        let val = data::build_summary_json("idle", &stats, &cfg);
        assert_eq!(val["state"], "idle");
        assert_eq!(val["today_chars"], 621);
        assert_eq!(val["spark7"].as_array().unwrap().len(), 7);
        assert_eq!(val["providers"][0]["pct"], 72);
        assert_eq!(val["providers"][1]["pct"], 28);
        assert_eq!(val["recent"][0]["text"], "测试语音输入");
    }
    #[test]
    fn typing_stats_json_parses_and_merges_into_summary_json() {
        let today_str = format_ymd(
            OffsetDateTime::now_utc()
                .to_offset(local_utc_offset())
                .date(),
        );
        let raw = format!(
            r#"{{"version":1,"days":{{"{today_str}":{{"ime_chars":800,"direct_chars":200,"commits":120,"paste_chars":5000}}}}}}"#
        );
        let parsed = data::parse_typing_stats_json(&raw);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[&today_str].ime_chars, 800);
        assert_eq!(parsed[&today_str].direct_chars, 200);
        assert_eq!(parsed[&today_str].total_chars(), 1000);
        assert_eq!(parsed[&today_str].paste_chars, 5000);

        // Malformed JSON falls back cleanly to empty map.
        assert!(data::parse_typing_stats_json("not json").is_empty());

        let mut stats = StatsSnapshot {
            today_chars: 1000,
            week_chars: 2500,
            total_chars: 10_000,
            daily: vec![DailyBucket {
                date: today_str.clone(),
                records: 5,
                characters: 1000,
                duration_seconds: 120.0,
                manual_chars: 0,
                manual_ime_chars: 0,
                manual_direct_chars: 0,
                manual_paste_chars: 0,
            }],
            ..Default::default()
        };
        let today = data::parse_ymd(&today_str).unwrap();
        data::merge_typing_stats(&mut stats, parsed, today, today);
        assert_eq!(stats.manual_today_chars, 1000);
        assert_eq!(stats.manual_today_ime, 800);
        assert_eq!(stats.manual_today_direct, 200);
        assert_eq!(stats.manual_week_chars, 1000);
        assert_eq!(stats.manual_total_chars, 1000);
        assert_eq!(
            (
                stats.paste_today_chars,
                stats.paste_week_chars,
                stats.paste_total_chars
            ),
            (5000, 5000, 5000)
        );
        assert_eq!(stats.daily[0].manual_chars, 1000);
        assert_eq!(stats.daily[0].manual_paste_chars, 5000);

        let cfg = ConfigSnapshot::default();
        let val = data::build_summary_json("idle", &stats, &cfg);
        assert_eq!(val["manual_today_chars"], 1000);
        assert_eq!(val["manual_today_ime"], 800);
        assert_eq!(val["manual_today_direct"], 200);
        assert_eq!(val["manual_week_chars"], 1000);
        assert_eq!(val["manual_total_chars"], 1000);
        assert_eq!(val["voice_share_pct"], 50);
        assert_eq!(val["spark7_manual"].as_array().unwrap().len(), 7);
        assert_eq!(val["spark7_manual"][6], 1000);
        assert_eq!(val["paste_today_chars"], 5000);
        assert_eq!(val["paste_week_chars"], 5000);
        assert_eq!(val["paste_total_chars"], 5000);
        assert_eq!(val["spark7_paste"].as_array().unwrap().len(), 7);
        assert_eq!(val["spark7_paste"][6], 5000);
    }

    #[test]
    fn summary_json_reports_zero_paste_for_stats_without_the_counter() {
        let today_str = format_ymd(
            OffsetDateTime::now_utc()
                .to_offset(local_utc_offset())
                .date(),
        );
        // A bridge or a file written before `paste_chars` existed.
        let raw = format!(
            r#"{{"version":1,"days":{{"{today_str}":{{"ime_chars":800,"direct_chars":200,"commits":120}}}}}}"#
        );
        let mut stats = StatsSnapshot {
            today_chars: 1000,
            daily: vec![DailyBucket {
                date: today_str.clone(),
                records: 5,
                characters: 1000,
                duration_seconds: 120.0,
                manual_chars: 0,
                manual_ime_chars: 0,
                manual_direct_chars: 0,
                manual_paste_chars: 0,
            }],
            ..Default::default()
        };
        let today = data::parse_ymd(&today_str).unwrap();
        data::merge_typing_stats(&mut stats, data::parse_typing_stats_json(&raw), today, today);
        assert_eq!(
            (
                stats.paste_today_chars,
                stats.paste_week_chars,
                stats.paste_total_chars
            ),
            (0, 0, 0)
        );
        assert_eq!(stats.daily[0].manual_paste_chars, 0);

        let val = data::build_summary_json("idle", &stats, &ConfigSnapshot::default());
        assert_eq!(val["paste_today_chars"], 0);
        assert_eq!(val["paste_week_chars"], 0);
        assert_eq!(val["paste_total_chars"], 0);
        assert_eq!(val["spark7_paste"], serde_json::json!([0, 0, 0, 0, 0, 0, 0]));
        assert_eq!(val["manual_today_chars"], 1000);
        assert_eq!(val["voice_share_pct"], 50);
        assert_eq!(val["spark7_manual"][6], 1000);
    }
}
