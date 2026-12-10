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
mod tray_action;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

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
    ConfigSnapshot, DaemonEvent, DailyBucket, StatsSnapshot, backend_label, fmt_duration, fmt_num,
    fmt_short_time, format_ymd, load_config, load_stats, local_utc_offset, spawn_daemon_bridge,
};
use crate::theme::{Palette, ThemeMode};
use crate::tray::{TrayAction, TrayBridge, TrayState, spawn_tray};
use crate::ui::{DisplayPreferences, Language, button};
use crate::{api, data};
use nav::Tab;

/// Preferred UI font on this machine (matches Noctalia's Maple Mono NF CN +
/// Noto Sans CJK SC crisp sans-serif hierarchy).
const UI_FONT: &str = "Noto Sans CJK SC";
const MONO_FONT: &str = "Maple Mono NF CN";

/// One line of text that ends in an ellipsis once it overflows.
///
/// This is `line_clamp(1)`, not `whitespace_nowrap()` + `text_ellipsis()`.
/// GPUI keys a text layout's cache on its wrap width alone, and for the nowrap
/// form that width is always `None`, so the first measurement is kept for good.
/// A `flex_1` + `min_w_0` column is first laid out at zero width, which left
/// every recent row showing nothing but "…".
fn truncated_line(text: String, color: gpui::Hsla) -> gpui::Div {
    div()
        .min_w_0()
        .text_size(px(13.5))
        .text_color(color)
        .line_clamp(1)
        .child(text)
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

struct VoicelessApp {
    focus_handle: FocusHandle,
    tab: Tab,
    theme: ThemeMode,
    language: Language,
    reduced_motion: bool,
    dictation: dictation::Dictation,
    navigation: navigation::Navigation,
    pages: page_views::PageViews,
    hotkeys: hotkey::HotkeyPage,
    stats: StatsSnapshot,
    config: ConfigSnapshot,
    stats_source: StatsSource,
    stats_requested: u64,
    refresh_stats: bool,
    console: Option<ConsoleClient>,
    window_days: i64,
    selected_date: Option<String>,
    daemon_state: String,
    daemon_mode: String,
    runtime: runtime::RuntimeState,
    bus_paused: Option<bool>,
    settings: settings::Settings,
    live_details: live::LiveDetails,
    level: f32,
    level_bars: [f32; 16],
    confirmed_text: String,
    partial_text: String,
    live_note: String,
    copied_id: Option<String>,
    toast: Option<String>,
    anim_epoch: u64,
    tray: TrayBridge,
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
        daemon_state: String,
        tray: TrayBridge,
        cx: &mut Context<Self>,
    ) -> Self {
        let (ev_tx, ev_rx) = mpsc::channel::<DaemonEvent>();
        let watcher = spawn_daemon_bridge(ev_tx);

        cx.spawn(async move |this, cx| {
            let _watcher = watcher;
            let (discovered_tx, discovered_rx) = mpsc::channel();
            let mut next_probe = std::time::Instant::now();
            let mut discovering = false;
            let mut known_console: Option<ConsoleClient> = None;
            let mut feed: Option<(mpsc::Receiver<FeedMsg>, api::events::FeedStop)> = None;
            let mut connected = false;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(45))
                    .await;
                if !connected && !discovering && std::time::Instant::now() >= next_probe {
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
                    next_probe = std::time::Instant::now() + Duration::from_secs(3);
                }
                let alive = this.update(cx, |app, cx| {
                    let mut changed = false;
                    if let Some((events, _stop)) = &feed {
                        for message in events.try_iter() {
                            let snapshot = matches!(&message, FeedMsg::Line(event) if event["type"] == "snapshot");
                            let disconnected = matches!(&message, FeedMsg::Disconnected { .. });
                            let forwarded = match &message {
                                FeedMsg::Line(event) if app.uses_page_event(event["type"].as_str()) => Some(event.clone()),
                                FeedMsg::Disconnected { .. } => Some(serde_json::Value::Null),
                                _ => None,
                            };
                            let before = app.runtime.status.as_ref().map(|status| status.event_sequence);
                            let applied = app.handle_runtime_message(message);
                            let after = app.runtime.status.as_ref().map(|status| status.event_sequence);
                            if (applied || before != after) && let Some(event) = forwarded {
                                app.forward_page_event(&event, cx);
                            }
                            if snapshot && applied {
                                if !connected { app.refresh_modes(cx); }
                                connected = true;
                                app.refresh_stats = true;
                                app.route_enter(cx);
                                if app.tab == Tab::Live { app.refresh_live_details(cx); }
                            } else if disconnected {
                                connected = false;
                            }
                            changed |= applied;
                        }
                    }
                    if let Some((Ok(discovered), bus_state)) = discovery {
                        let previous = known_console.as_ref().and_then(ConsoleClient::endpoint);
                        let endpoint = discovered.as_ref().and_then(ConsoleClient::endpoint);
                        if previous.as_ref().map(|value| &value.base) != endpoint.as_ref().map(|value| &value.base) {
                            if let Some(client) = &known_console {
                                client.set_endpoint(endpoint);
                            } else {
                                known_console = discovered;
                            }
                            app.console = known_console.as_ref().filter(|client| client.endpoint().is_some()).cloned();
                            feed = app.console.clone().map(spawn_feed);
                            connected = false;
                            app.refresh_stats = true;
                            if app.tab == Tab::Hotkeys { app.load_hotkey_page(cx); }
                            if app.tab == Tab::Settings { app.load_settings(cx); }
                            changed = true;
                        }
                        if let Some(state) = bus_state {
                            app.handle_daemon_event(DaemonEvent::Connected(state));
                            changed = true;
                        }
                    }
                    for event in ev_rx.try_iter() {
                        if feed.is_none() || matches!(event, DaemonEvent::Message(_)) {
                            app.handle_daemon_event(event);
                            changed = true;
                        }
                    }
                    if std::mem::take(&mut app.refresh_stats) {
                        app.fetch_stats(cx);
                    }
                    if app.daemon_state != "recording" && app.level > 0.005 {
                        app.level *= 0.80;
                        for bar in &mut app.level_bars {
                            *bar *= 0.80;
                        }
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }).is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();

        let window_days = 182;
        let stats = load_stats(window_days, 60);
        let config = load_config();
        tray.update(TrayState::from_snapshot(
            daemon_state.clone(),
            config.streaming_backend.clone(),
            None,
            &stats,
        ));
        let prefs = DisplayPreferences::load();
        Self {
            focus_handle: cx.focus_handle(),
            tab: initial_tab,
            theme: initial_theme,
            language: prefs.language,
            reduced_motion: prefs.reduced_motion,
            dictation: dictation::Dictation::default(),
            navigation: navigation::Navigation::default(),
            pages: page_views::PageViews::default(),
            hotkeys: hotkey::HotkeyPage::new(cx),
            stats,
            stats_source: StatsSource::History,
            stats_requested: 0,
            refresh_stats: false,
            console: None,
            config,
            window_days,
            selected_date: None,
            daemon_state,
            daemon_mode: "quick".to_owned(),
            runtime: runtime::RuntimeState::default(),
            bus_paused: None,
            settings: settings::Settings::default(),
            live_details: live::LiveDetails::default(),
            level: 0.0,
            level_bars: [0.0; 16],
            confirmed_text: String::new(),
            partial_text: String::new(),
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

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme = match self.theme {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        };
        self.update_page_style(cx);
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
        self.tray.update(TrayState::from_snapshot(
            self.daemon_state.clone(),
            self.runtime
                .status
                .as_ref()
                .map(|status| status.backend.clone())
                .unwrap_or_else(|| self.config.streaming_backend.clone()),
            self.runtime
                .status
                .as_ref()
                .map(|status| status.paused)
                .or(self.bus_paused),
            &self.stats,
        ));
    }

    fn handle_runtime_message(&mut self, message: FeedMsg) -> bool {
        let mut value = match message {
            FeedMsg::Line(value) => value,
            FeedMsg::Disconnected { error } => {
                let changed = self.daemon_state != "down" || self.live_note != error;
                if self.runtime.status.is_some() {
                    self.reset_live_details();
                    self.refresh_stats = true;
                }
                self.runtime.disconnect();
                if let Some(draft) = &mut self.settings.draft {
                    draft.update_apply(&serde_json::Value::Null);
                }
                self.daemon_state = "down".to_owned();
                self.level = 0.0;
                self.level_bars.fill(0.0);
                self.confirmed_text.clear();
                self.partial_text.clear();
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
            .status
            .as_ref()
            .map(|status| status.event_sequence);
        let level = value["type"] == "level";
        let refresh = value["type"] == "session";
        let update_tray = matches!(
            value["type"].as_str(),
            Some("snapshot" | "state" | "paused" | "engine")
        );
        let update_settings = matches!(
            value["type"].as_str(),
            Some("snapshot" | "engine" | "config-apply")
        );
        if !self.runtime.apply(value) {
            return self
                .runtime
                .status
                .as_ref()
                .map(|status| status.event_sequence)
                != previous_sequence
                && self.receive_live_log(log);
        }
        if replaced {
            self.reset_live_details();
            self.level = 0.0;
            self.level_bars.fill(0.0);
        }
        if level {
            self.handle_daemon_event(DaemonEvent::Level(self.runtime.level));
            return true;
        }
        if let Some(status) = &self.runtime.status {
            if update_settings && let Some(draft) = &mut self.settings.draft {
                draft.update_apply(&status.config_apply);
            }
            self.daemon_state.clone_from(&status.state);
            self.daemon_mode.clone_from(&status.mode);
            match status
                .session
                .as_ref()
                .and_then(|session| session.transcript.as_ref())
            {
                Some(transcript) => {
                    let (confirmed, partial) = transcript.display();
                    self.confirmed_text = confirmed;
                    self.partial_text.clear();
                    self.partial_text.push_str(partial);
                }
                None => {
                    self.confirmed_text.clear();
                    self.partial_text.clear();
                }
            }
            let session = status.session.as_ref();
            self.live_note = session
                .and_then(|session| {
                    session
                        .error
                        .as_deref()
                        .or_else(|| session.injection["message"].as_str())
                })
                .or_else(|| {
                    session.map(|session| {
                        self.language.t(match session.phase.as_str() {
                            "preparing" => "正在准备…",
                            "recording" => "正在聆听…",
                            "recognizing" => "正在识别…",
                            "processing" => "正在处理…",
                            "delivering" => "正在上屏…",
                            "completed" => "识别完成",
                            "cancelled" => "已取消",
                            "no-speech" => "没有检测到语音",
                            _ => "",
                        })
                    })
                })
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
                self.daemon_state = state;
                self.sync_tray();
            }
            DaemonEvent::Disconnected => {
                self.daemon_state = "down".to_owned();
                self.bus_paused = None;
                self.sync_tray();
            }
            DaemonEvent::State { state, mode } => {
                if state == "recording" {
                    self.confirmed_text.clear();
                    self.partial_text.clear();
                    self.live_note = "正在聆听…".to_owned();
                } else {
                    self.level = 0.0;
                }
                self.daemon_state = state;
                if !mode.is_empty() {
                    self.daemon_mode = mode;
                }
                self.sync_tray();
            }
            DaemonEvent::Paused(paused) => {
                self.bus_paused = Some(paused);
                self.sync_tray();
            }
            DaemonEvent::Level(rms) => {
                let scaled = (rms.max(0.0) * 3.2).powf(0.6).min(1.0);
                self.level = self.level * 0.4 + scaled * 0.6;
                for i in (1..self.level_bars.len()).rev() {
                    self.level_bars[i] = self.level_bars[i - 1] * 0.94;
                }
                self.level_bars[0] = self.level;
            }
            DaemonEvent::Transcript {
                confirmed,
                partial,
                is_final,
            } => {
                self.confirmed_text = confirmed;
                self.partial_text = partial;
                if is_final {
                    self.live_note = "识别完成".to_owned();
                }
            }
            DaemonEvent::Finalized { ok, method } => {
                self.live_note = if ok {
                    format!("已上屏 · {method}")
                } else {
                    format!("上屏失败 · {method}")
                };
            }
            DaemonEvent::SessionDone => {
                self.reload_data();
                self.sync_tray();
            }
            DaemonEvent::Message(msg) => {
                self.live_note = msg;
            }
        }
    }

    fn reload_data(&mut self) {
        self.refresh_stats = true;
        self.config = load_config();
        self.anim_epoch = self.anim_epoch.wrapping_add(1);
    }

    fn fetch_stats(&mut self, cx: &mut Context<Self>) {
        let client = self.console.clone();
        let days = self.window_days;
        self.stats_requested = self.stats_requested.wrapping_add(1);
        let request = self.stats_requested;
        let fetch = cx
            .background_executor()
            .spawn(async move { stats::load_stats(client.as_ref(), days, 60) });
        cx.spawn(async move |this, cx| {
            let (stats, source) = fetch.await;
            let _ = this.update(cx, |app, cx| {
                if app.stats_requested == request && app.window_days == days {
                    app.stats = stats;
                    app.stats_source = source;
                    app.sync_tray();
                    cx.notify();
                }
            });
        })
        .detach();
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
            .status
            .as_ref()
            .map(|status| status.paused)
            .or(self.bus_paused)
            .unwrap_or(false)
    }

    fn render_icon(path: &'static str, sz: Pixels, color: gpui::Hsla) -> impl IntoElement {
        svg().path(path).size(sz).text_color(color).flex_shrink_0()
    }

    fn render_sidebar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (state_text, _) = self.state_display();
        let dot_color = match self.daemon_state.as_str() {
            "idle" => p.accent,
            "recording" => p.rec,
            "stopping" => p.amber,
            "down" => p.err,
            _ => p.muted,
        };

        let tabs = Tab::ALL;

        div()
            .w(px(200.))
            .h_full()
            .flex_shrink_0()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.edge_soft)
            .px(px(12.))
            .py(px(18.))
            .flex()
            .flex_col()
            .gap(px(14.))
            // Brand + Status Pill
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .px(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .size(px(32.))
                                    .rounded(px(11.))
                                    .bg(p.accent_dim)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Self::render_icon(Assets::WAVE, px(18.), p.accent)),
                            )
                            .child(
                                div()
                                    .font_family(MONO_FONT)
                                    .text_size(px(15.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(p.text)
                                    .child("Voiceless"),
                            ),
                    )
                    .child(
                        div()
                            .id("status-pill")
                            .cursor_pointer()
                            .w_full()
                            .px(px(12.))
                            .py(px(8.))
                            .rounded_full()
                            .bg(p.card)
                            .border_1()
                            .border_color(if self.daemon_state == "recording" {
                                p.rec
                            } else {
                                p.edge
                            })
                            .hover(|s| s.bg(p.card_hover))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.switch_tab(Tab::Live, window, cx);
                                }),
                            )
                            .child(div().size(px(8.)).rounded_full().bg(dot_color))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_2)
                                    .child(state_text),
                            ),
                    ),
            )
            // Navigation
            .child(
                div()
                    .id("sidebar-pages")
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(tabs.into_iter().map(|t| {
                        let active = self.tab == t;
                        let label = t.label(self.language);
                        div()
                            .id(SharedString::from(format!("nav-{}", t.id_slug())))
                            .debug_selector(move || format!("nav-label-{label}"))
                            .tab_index(0)
                            .cursor_pointer()
                            .w_full()
                            .px(px(12.))
                            .py(px(11.))
                            .rounded(px(14.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .when(active, |d| d.bg(p.card).border_1().border_color(p.edge))
                            .when(!active, |d| d.hover(|s| s.bg(p.card)))
                            .on_click(
                                cx.listener(move |app, _, window, cx| {
                                    app.switch_tab(t, window, cx)
                                }),
                            )
                            .child(Self::render_icon(
                                t.icon(),
                                px(16.),
                                if active { p.accent } else { p.muted },
                            ))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if active { p.text } else { p.muted })
                                    .child(label),
                            )
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .child(
                        button("find-page", self.language.text("搜索", "Search"), p).on_click(
                            cx.listener(|app, _, window, cx| app.toggle_search(window, cx)),
                        ),
                    )
                    .child(
                        button("display-options", self.language.text("外观", "Display"), p)
                            .on_click(cx.listener(|app, _, _, cx| app.toggle_display(cx))),
                    )
                    .child(
                        button("open-console", self.language.text("控制台", "Console"), p)
                            .on_click(cx.listener(|app, _, _, cx| app.open_console(cx))),
                    ),
            )
            // Footer controls: Refresh + Theme toggle
            .child(
                div()
                    .pt(px(10.))
                    .border_t_1()
                    .border_color(p.edge_soft)
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_size(px(11.5))
                            .text_color(p.muted)
                            .child("v0.1 · GPUI"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .id("btn-refresh")
                                    .cursor_pointer()
                                    .size(px(30.))
                                    .rounded_full()
                                    .hover(|s| s.bg(p.card))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|app, _, window, cx| {
                                            cx.stop_propagation();
                                            app.reload_data();
                                            window.refresh();
                                            app.set_toast("已刷新", cx);
                                        }),
                                    )
                                    .child(Self::render_icon(Assets::REFRESH, px(14.), p.muted)),
                            )
                            .child(
                                div()
                                    .id("btn-theme")
                                    .cursor_pointer()
                                    .size(px(30.))
                                    .rounded_full()
                                    .hover(|s| s.bg(p.card))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|app, _, window, cx| {
                                            cx.stop_propagation();
                                            app.toggle_theme(window, cx);
                                        }),
                                    )
                                    .child(Self::render_icon(
                                        match self.theme {
                                            ThemeMode::Dark => Assets::SUN,
                                            ThemeMode::Light => Assets::MOON,
                                        },
                                        px(15.),
                                        p.muted,
                                    )),
                            ),
                    ),
            )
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
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .flex_1()
            .min_w(px(140.))
            .bg(p.card)
            .border_1()
            .border_color(p.edge)
            .rounded(px(20.))
            .p(px(15.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .hover(|s| s.bg(p.card_hover))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        div()
                            .size(px(32.))
                            .rounded(px(11.))
                            .bg(ic_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Self::render_icon(icon, px(15.), ic_fg)),
                    )
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(2.5))
                            .rounded_full()
                            .bg(if badge_ok { p.accent_dim } else { p.card_2 })
                            .font_family(MONO_FONT)
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if badge_ok { p.accent } else { p.text_2 })
                            .child(badge),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(4.))
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_size(px(24.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text)
                            .child(value),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.muted)
                            .child(self.language.t(unit)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(4.))
                    .text_size(px(11.5))
                    .text_color(p.muted)
                    .child(self.language.t(foot_left))
                    .child(
                        div()
                            .debug_selector(move || foot_right_key.to_owned())
                            .font_family(MONO_FONT)
                            .child(foot_right),
                    ),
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
        let (state_text, _) = self.state_display();
        let is_rec = self.daemon_state == "recording";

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

        // Build heatmap data
        let offset = local_utc_offset();
        let today = OffsetDateTime::now_utc().to_offset(offset).date();
        let by_date: BTreeMap<&str, &DailyBucket> =
            s.daily.iter().map(|d| (d.date.as_str(), d)).collect();
        let start = today - TimeDuration::days(self.window_days - 1);
        let pad_days = start.weekday().number_days_from_sunday() as usize;
        let max_chars = s
            .daily
            .iter()
            .map(|d| d.characters)
            .max()
            .unwrap_or(0)
            .max(1);
        let total_cells = pad_days + self.window_days as usize;
        let num_cols = total_cells.div_ceil(7);

        let gap = if compact { 2. } else { 3. };
        let target_cell = if self.window_days > 200 { 10.5 } else { 12.5 };
        let cell_sz = if compact {
            let width = f32::from(width);
            ((width - 84. + gap) / num_cols as f32 - gap).clamp(2., target_cell)
        } else {
            target_cell
        };

        let mut month_labels: BTreeMap<usize, String> = BTreeMap::new();
        let mut last_m_col: Option<usize> = None;
        for i in 0..self.window_days {
            let dt = start + TimeDuration::days(i);
            let col = (pad_days + i as usize) / 7;
            let label_gap = if compact {
                (24. / (cell_sz + gap)).ceil() as usize
            } else {
                3
            };
            if (dt.day() == 1 || i == 0) && last_m_col.is_none_or(|prev| col >= prev + label_gap) {
                let label = match l {
                    Language::Chinese => format!("{}月", u8::from(dt.month())),
                    Language::English => dt.month().to_string().chars().take(3).collect(),
                };
                month_labels.insert(col, label);
                last_m_col = Some(col);
            }
        }

        let window_chars: i64 = s.daily.iter().map(|d| d.characters).sum();
        let window_recs: i64 = s.daily.iter().map(|d| d.records).sum();
        let detail_text = if let Some(sel) = &self.selected_date {
            if let Some(d) = by_date.get(sel.as_str()) {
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
                fmt_num(window_chars),
                sessions(window_recs)
            )
        };

        // 14-day bars
        let mut trend_items = Vec::with_capacity(14);
        for i in (0..14_i64).rev() {
            let dt = today - TimeDuration::days(i);
            let ymd = format_ymd(dt);
            let chars = by_date.get(ymd.as_str()).map_or(0, |d| d.characters);
            trend_items.push((dt.day(), chars));
        }
        let trend_max = trend_items.iter().map(|x| x.1).max().unwrap_or(0).max(1);

        let prov_total: i64 = s.providers.iter().map(|(_, n)| *n).sum::<i64>().max(1);

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            // Header
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(crate::ui::page_heading(l.text("总览", "Overview"), p))
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(4.))
                                    .rounded_full()
                                    .bg(p.card)
                                    .border_1()
                                    .border_color(p.edge)
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(div().size(px(7.)).rounded_full().bg(
                                        if self.daemon_state == "idle" {
                                            p.accent
                                        } else if is_rec {
                                            p.rec
                                        } else {
                                            p.err
                                        },
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(p.text_2)
                                            .child(state_text),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("cta-dictate")
                            .cursor_pointer()
                            .px(px(15.))
                            .py(px(8.))
                            .rounded_full()
                            .bg(if is_rec { p.rec } else { p.accent })
                            .text_color(if is_rec { p.text } else { p.accent_ink })
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.switch_tab(Tab::Live, window, cx);
                                    if app.daemon_state == "idle" {
                                        app.begin_dictation(cx);
                                    }
                                }),
                            )
                            .child(Self::render_icon(
                                Assets::MIC,
                                px(14.),
                                if is_rec { p.text } else { p.accent_ink },
                            ))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(if is_rec { l.text("聆听中", "Listening") } else { l.text("开始听写", "Start dictation") }),
                            ),
                    ),
            )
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
                    .child(self.render_kpi_card(
                        "kpi-week",
                        "kpi-week-foot-right",
                        Assets::TREND,
                        p.blue_dim,
                        p.blue,
                        if s.manual_today_chars > 0 {
                            format!("{} {}", l.text("输入法", "IME"), fmt_num(s.manual_today_ime))
                        } else {
                            week_badge
                        },
                        if s.manual_today_chars > 0 {
                            false
                        } else {
                            week_ok
                        },
                        if s.manual_today_chars > 0 {
                            fmt_num(s.manual_today_chars)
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
                            format!("{} {}", l.text("直出", "Direct"), fmt_num(s.manual_today_direct))
                        } else {
                            sessions(s.week_records)
                        },
                        p,
                    ))
                    .child(self.render_kpi_card(
                        "kpi-streak",
                        "kpi-streak-foot-right",
                        Assets::FLAME,
                        p.amber_dim,
                        p.amber,
                        format!("{}{}", s.active_days, l.text("天", " days")),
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
            // Row 2: GitHub-style rounded heatmap card
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.edge)
                    .rounded(px(20.))
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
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
                                            .child(Self::render_icon(
                                                Assets::CALENDAR,
                                                px(14.),
                                                p.muted,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child(l.text("活跃度", "Activity")),
                                    ),
                            )
                            .child(
                                div()
                                    .p(px(3.))
                                    .rounded_full()
                                    .bg(p.sidebar)
                                    .border_1()
                                    .border_color(p.edge)
                                    .flex()
                                    .gap(px(2.))
                                    .children(
                                        [(90_i64, l.text("90天", "90 days")), (182, l.text("半年", "6 months")), (365, l.text("全年", "1 year"))]
                                            .into_iter()
                                            .map(|(days, lbl)| {
                                                let active = self.window_days == days;
                                                div()
                                                    .id(SharedString::from(format!("range-{days}")))
                                                    .cursor_pointer()
                                                    .px(px(11.))
                                                    .py(px(4.))
                                                    .rounded_full()
                                                    .when(active, |d| d.bg(p.card))
                                                    .text_size(px(12.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if active {
                                                        p.text
                                                    } else {
                                                        p.muted
                                                    })
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |app, _, window, cx| {
                                                            cx.stop_propagation();
                                                            if app.window_days != days {
                                                                app.window_days = days;
                                                                app.selected_date = None;
                                                                app.reload_data();
                                                                window.refresh();
                                                                cx.notify();
                                                            }
                                                        }),
                                                    )
                                                    .child(lbl)
                                            }),
                                    ),
                            ),
                    )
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
                                        (0..num_cols).map(|col| {
                                            let lbl =
                                                month_labels.get(&col).cloned().unwrap_or_default();
                                            div()
                                                .w(px(cell_sz))
                                                .h(px(14.))
                                                .text_size(px(10.5))
                                                .text_color(p.muted)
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
                                                                    .text_size(px(10.5))
                                                                    .text_color(p.muted)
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
                                                            let day_idx = (idx - pad_days) as i64;
                                                            let dt =
                                                                start + TimeDuration::days(day_idx);
                                                            let ymd = format_ymd(dt);
                                                            let chars = by_date
                                                                .get(ymd.as_str())
                                                                .map_or(0, |d| d.characters);
                                                            let lvl = if chars <= 0 {
                                                                0
                                                            } else {
                                                                let r =
                                                                    chars as f64 / max_chars as f64;
                                                                if r <= 0.25 {
                                                                    1
                                                                } else if r <= 0.52 {
                                                                    2
                                                                } else if r <= 0.78 {
                                                                    3
                                                                } else {
                                                                    4
                                                                }
                                                            };
                                                            let selected =
                                                                self.selected_date.as_deref()
                                                                    == Some(&ymd);
                                                            let ymd_click = ymd.clone();
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "hm-{ymd}"
                                                                )))
                                                                .cursor_pointer()
                                                                .size(px(cell_sz))
                                                                .rounded(px(3.5))
                                                                .bg(p.heat[lvl])
                                                                .when(selected, |d| {
                                                                    d.border_1()
                                                                        .border_color(p.text)
                                                                })
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    cx.listener(
                                                                        move |app, _, window, cx| {
                                                                            cx.stop_propagation();
                                                                            if app
                                                                                .selected_date
                                                                                .as_deref()
                                                                                == Some(&ymd_click)
                                                                            {
                                                                                app.selected_date =
                                                                                    None;
                                                                            } else {
                                                                                app.selected_date =
                                                                                    Some(
                                                                                        ymd_click
                                                                                            .clone(
                                                                                            ),
                                                                                    );
                                                                            }
                                                                            window.refresh();
                                                                            cx.notify();
                                                                        },
                                                                    ),
                                                                )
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
            // Row 3: 14-day bars + Engine breakdown (responsive flex-wrap)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(14.))
                    // 14-day bars
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(if compact { 0. } else { 360. }))
                            .bg(p.card)
                            .border_1()
                            .border_color(p.edge)
                            .rounded(px(20.))
                            .p(px(18.))
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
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
                                                    .child(Self::render_icon(
                                                        Assets::BAR_CHART,
                                                        px(14.),
                                                        p.muted,
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(14.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text)
                                                    .child(l.text("近 14 天", "Last 14 days")),
                                            ),
                                    )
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
                                div().h(px(126.)).flex().items_end().gap(px(6.)).children(
                                    trend_items.into_iter().enumerate().map(
                                        |(idx, (day, chars))| {
                                            let target_h = if chars > 0 {
                                                ((chars as f32 / trend_max as f32) * 94.0).max(8.0)
                                            } else {
                                                0.0
                                            };
                                            let anim_id = ElementId::Name(SharedString::from(
                                                format!("bar-{}-{idx}", self.anim_epoch),
                                            ));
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
                                                        .h(px(98.))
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
                                                        .text_size(px(10.5))
                                                        .text_color(p.muted)
                                                        .child(day.to_string()),
                                                )
                                        },
                                    ),
                                ),
                            ),
                    )
                    // Engine breakdown + quick runtime pills
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(250.))
                            .bg(p.card)
                            .border_1()
                            .border_color(p.edge)
                            .rounded(px(20.))
                            .p(px(18.))
                            .flex()
                            .flex_col()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(12.))
                                    .child(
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
                                                    .child(Self::render_icon(
                                                        Assets::CPU,
                                                        px(14.),
                                                        p.muted,
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(14.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(p.text)
                                                    .child(l.text("引擎", "Engines")),
                                            ),
                                    )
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
                                            .child(donut_chart(slices, p.card_2, 88.0, 14.0))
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
                                                                                        backend_label(
                                                                                            k,
                                                                                        )
                                                                                        .to_owned(),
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
                                        backend_label(&self.config.streaming_backend).to_owned(),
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
            // Row 4: Recent dictations (bounded truncation so text never overflows)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.edge)
                    .rounded(px(20.))
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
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
                                            .child(Self::render_icon(
                                                Assets::CLOCK,
                                                px(14.),
                                                p.muted,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child(l.text("最近", "Recent")),
                                    ),
                            )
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
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .children(s.recent.iter().take(6).map(|rec| {
                                let rec_id = rec.id.clone();
                                let rec_text = rec.final_text.clone();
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
                                            .child(truncated_line(
                                                rec.final_text.clone(),
                                                p.text,
                                            ))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.))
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
                                                            .child(
                                                                backend_label(&rec.asr_provider)
                                                                    .to_owned(),
                                                            ),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("cp-{}", rec.id)))
                                            .cursor_pointer()
                                            .flex_shrink_0()
                                            .size(px(30.))
                                            .rounded_full()
                                            .hover(|s| s.bg(p.card_hover))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |app, _, _, cx| {
                                                    cx.stop_propagation();
                                                    app.copy_text(
                                                        rec_id.clone(),
                                                        rec_text.clone(),
                                                        cx,
                                                    );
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
            )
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

    #[allow(clippy::too_many_arguments)]
    fn render_toggle_row(
        &self,
        id: &'static str,
        label: &'static str,
        section: &'static str,
        key: &'static str,
        checked: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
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
                app.edit_setting(&format!("{section}.{key}"), (!checked).into(), window, cx);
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

        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(crate::ui::page_heading(l.text("设置", "Settings"), p))
            // Engine & Inject pill selectors
            .child(
                div()
                    .w_full()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.edge)
                    .rounded(px(20.))
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(Self::render_icon(Assets::CPU, px(15.), p.muted))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child(l.text("识别引擎", "Recognition engine")),
                                    ),
                            )
                            .child(
                                div()
                                    .p(px(3.))
                                    .rounded_full()
                                    .bg(p.sidebar)
                                    .border_1()
                                    .border_color(p.edge)
                                    .flex()
                                    .gap(px(2.))
                                    .children(backends.into_iter().map(|(val, lbl)| {
                                        let active = field("asr.streaming_backend") == val;
                                        div()
                                            .id(SharedString::from(format!("be-{val}")))
                                            .cursor_pointer()
                                            .px(px(11.))
                                            .py(px(5.))
                                            .rounded_full()
                                            .when(active, |d| d.bg(p.card))
                                            .text_size(px(12.))
                                            .text_color(if active { p.text } else { p.muted })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |app, _, window, cx| {
                                                    cx.stop_propagation();
                                                    app.edit_setting(
                                                        "asr.streaming_backend",
                                                        val.into(),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child(lbl)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(Self::render_icon(Assets::KEYBOARD, px(15.), p.muted))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child(l.text("上屏方式", "Text delivery")),
                                    ),
                            )
                            .child(
                                div()
                                    .p(px(3.))
                                    .rounded_full()
                                    .bg(p.sidebar)
                                    .border_1()
                                    .border_color(p.edge)
                                    .flex()
                                    .gap(px(2.))
                                    .children(injects.into_iter().map(|(val, lbl)| {
                                        let active = field("inject.prefer") == val;
                                        div()
                                            .id(SharedString::from(format!("inj-{val}")))
                                            .cursor_pointer()
                                            .px(px(11.))
                                            .py(px(5.))
                                            .rounded_full()
                                            .when(active, |d| d.bg(p.card))
                                            .text_size(px(12.))
                                            .text_color(if active { p.text } else { p.muted })
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |app, _, window, cx| {
                                                    cx.stop_propagation();
                                                    app.edit_setting(
                                                        "inject.prefer",
                                                        val.into(),
                                                        window,
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child(lbl)
                                    })),
                            ),
                    ),
            )
            // Bento toggles
            .child(
                div()
                    .w_full()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.edge)
                    .rounded(px(20.))
                    .p(px(18.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(self.render_toggle_row(
                        "tg-hist",
                        l.text("保存识别记录", "Save dictation history"),
                        "history",
                        "enabled",
                        field("history.enabled").as_bool().unwrap_or_default(),
                        p,
                        cx,
                    ))
                    .child(self.render_toggle_row(
                        "tg-audio",
                        l.text("保留录音文件", "Keep recordings"),
                        "history",
                        "save_audio",
                        field("history.save_audio").as_bool().unwrap_or_default(),
                        p,
                        cx,
                    ))
                    .child(self.render_toggle_row(
                        "tg-fillers",
                        l.text("清理语气词", "Remove filler words"),
                        "text",
                        "remove_fillers",
                        field("text.remove_fillers").as_bool().unwrap_or_default(),
                        p,
                        cx,
                    ))
                    .child(
                        self.render_toggle_row(
                            "tg-period",
                            l.text("去掉句末句号", "Remove trailing periods"),
                            "text",
                            "strip_trailing_period",
                            field("text.strip_trailing_period")
                                .as_bool()
                                .unwrap_or_default(),
                            p,
                            cx,
                        ),
                    )
                    .child(self.render_toggle_row(
                        "tg-media",
                        l.text("录音时暂停播放", "Pause playback while recording"),
                        "audio",
                        "pause_media",
                        field("audio.pause_media").as_bool().unwrap_or_default(),
                        p,
                        cx,
                    ))
                    .child(self.render_toggle_row(
                        "tg-cues",
                        l.text("开始/结束提示音", "Start and stop sounds"),
                        "audio",
                        "cues",
                        field("audio.cues").as_bool().unwrap_or_default(),
                        p,
                        cx,
                    )),
            )
            .child(self.render_settings_status(draft, p, cx))
            .into_any_element()
    }
}

impl Render for VoicelessApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_mode(self.theme);
        let compact = window.viewport_size().width < px(680.);

        let content = match self.tab {
            Tab::Overview => self
                .render_overview(p, window.viewport_size().width, compact, cx)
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
            .bg(p.bg)
            .text_color(p.text)
            .flex()
            .relative()
            .when(compact, |d| {
                d.flex_col().child(self.render_compact_navigation(p, cx))
            })
            .when(!compact, |d| d.child(self.render_sidebar(p, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.render_dictation_bar(p, cx))
                    .child(
                        div()
                            .id("main-scroll")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(if compact { 10. } else { 26. }))
                            .py(px(22.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .debug_selector(|| "page-column".into())
                                    .w_full()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .max_w(px(1080.))
                                    .mx_auto()
                                    .child(content),
                            ),
                    ),
            )
            .children(self.render_navigation_overlay(p, cx))
            .when_some(self.toast.clone(), |d, msg| {
                d.child(
                    div()
                        .absolute()
                        .right(px(22.))
                        .bottom(px(22.))
                        .px(px(16.))
                        .py(px(9.))
                        .rounded_full()
                        .bg(p.card)
                        .border_1()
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
    daemon_state: String,
    tray: TrayBridge,
) -> Option<gpui::WindowHandle<VoicelessApp>> {
    let bounds = Bounds::centered(None, size(px(1180.), px(780.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some("dev.voiceless.ui".to_owned()),
            titlebar: Some(TitlebarOptions {
                title: Some("Voiceless".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |window, cx| {
            let entity =
                cx.new(|cx| VoicelessApp::new(initial_tab, initial_theme, daemon_state, tray, cx));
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
        let client = api::client::connect().ok().flatten();
        let (stats, source) = stats::load_stats(client.as_ref(), 182, 15);
        let cfg = load_config();
        let status = client
            .as_ref()
            .and_then(|client| client.get("/api/status").ok());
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
        let palette: [[u8; 3]; 4] = [
            [0x5E, 0xC6, 0xA8],
            [0x7A, 0xB3, 0xF0],
            [0xE8, 0xB9, 0x68],
            [0xB3, 0x9C, 0xF0],
        ];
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
    let init_stats = load_stats(182, 6);
    let init_cfg = load_config();
    let init_state = data::query_initial_daemon_state();
    let (tray_bridge, tray_rx) = spawn_tray(TrayState::from_snapshot(
        init_state.clone(),
        init_cfg.streaming_backend.clone(),
        None,
        &init_stats,
    ));

    let (bg_ev_tx, bg_ev_rx) = mpsc::channel::<DaemonEvent>();
    let watcher = spawn_daemon_bridge(bg_ev_tx);
    let shared_state = Rc::new(RefCell::new(init_state));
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
            let active_window: Rc<RefCell<Option<gpui::WindowHandle<VoicelessApp>>>> =
                Rc::new(RefCell::new(None));

            if !start_in_tray {
                let win = open_dashboard(
                    cx,
                    initial_tab,
                    initial_theme,
                    shared_state.borrow().clone(),
                    tray_bridge.clone(),
                );
                *active_window.borrow_mut() = win;
            }

            let win_ref = active_window.clone();
            let state_ref = shared_state.clone();
            let tray_ref = tray_bridge.clone();

            cx.spawn(async move |cx| {
                let _watcher = watcher;
                let mut paused = None;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;

                    let mut refresh_tray = false;
                    while let Ok(ev) = bg_ev_rx.try_recv() {
                        match ev {
                            DaemonEvent::Connected(s) | DaemonEvent::State { state: s, .. } => {
                                *state_ref.borrow_mut() = s;
                                refresh_tray = true;
                            }
                            DaemonEvent::Disconnected => {
                                *state_ref.borrow_mut() = "down".to_owned();
                                paused = None;
                                refresh_tray = true;
                            }
                            DaemonEvent::Paused(next) => {
                                paused = Some(next);
                                refresh_tray = true;
                            }
                            DaemonEvent::SessionDone => {
                                refresh_tray = true;
                            }
                            _ => {}
                        }
                    }
                    if refresh_tray {
                        let stats = load_stats(182, 6);
                        let cfg = load_config();
                        tray_ref.update(TrayState::from_snapshot(
                            state_ref.borrow().clone(),
                            cfg.streaming_backend,
                            paused,
                            &stats,
                        ));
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
                                let win = open_dashboard(
                                    cx,
                                    Tab::Overview,
                                    initial_theme,
                                    state_ref.borrow().clone(),
                                    tray_ref.clone(),
                                );
                                *win_ref.borrow_mut() = win;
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
                                let win = open_dashboard(
                                    cx,
                                    target,
                                    initial_theme,
                                    state_ref.borrow().clone(),
                                    tray_ref.clone(),
                                );
                                *win_ref.borrow_mut() = win;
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
    use gpui::{
        Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, VisualTestContext,
        point,
    };

    pub(super) fn test_app(cx: &mut Context<VoicelessApp>) -> VoicelessApp {
        let (tray_tx, _tray_rx) = mpsc::channel::<TrayState>();
        let tray = TrayBridge::for_test(tray_tx);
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
            }],
            providers: vec![
                ("cloud-realtime".to_owned(), 30),
                ("local-offline".to_owned(), 12),
            ],
            recent: vec![data::HistoryRow {
                id: "rec-1".to_owned(),
                created_at: "2026-12-06T00:15:00Z".to_owned(),
                duration_seconds: 12.0,
                final_text: "这是一条用于端到端回归测试的语音转写记录".to_owned(),
                character_count: 20,
                processing_mode: "quick".to_owned(),
                asr_provider: "cloud-realtime".to_owned(),
            }],
        };
        VoicelessApp {
            focus_handle: cx.focus_handle(),
            tab: Tab::Overview,
            theme: ThemeMode::Dark,
            stats,
            language: Language::Chinese,
            reduced_motion: false,
            dictation: dictation::Dictation::default(),
            navigation: navigation::Navigation::default(),
            pages: page_views::PageViews::default(),
            hotkeys: hotkey::HotkeyPage::new(cx),
            config: ConfigSnapshot {
                streaming_backend: "cloud-realtime".to_owned(),
                local_model: "qwen3-asr-1.7b-gguf".to_owned(),
                hotkey: "SCROLLLOCK".to_owned(),
                inject_prefer: "fcitx5".to_owned(),
                save_history: true,
                save_audio: false,
                remove_fillers: true,
                strip_trailing_period: false,
                pause_media: false,
                cues: true,
            },
            window_days: 182,
            stats_source: StatsSource::History,
            stats_requested: 0,
            refresh_stats: false,
            console: None,
            selected_date: None,
            daemon_state: "idle".to_owned(),
            daemon_mode: "quick".to_owned(),
            runtime: runtime::RuntimeState::default(),
            bus_paused: None,
            live_details: live::LiveDetails::default(),
            settings: settings::Settings {
                draft: config::ConfigDraft::from_config(serde_json::json!({"revision": "r1"})),
                ..Default::default()
            },
            level: 0.0,
            level_bars: [0.0; 16],
            confirmed_text: String::new(),
            partial_text: String::new(),
            live_note: String::new(),
            copied_id: None,
            toast: None,
            anim_epoch: 1,
            tray,
        }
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
            app.handle_runtime_message(snapshot("old", 70, "recording", false));
            assert_eq!(app.state_display(), ("聆听中", true));
            app.handle_runtime_message(api::events::FeedMsg::Disconnected {
                error: "closed".into(),
            });
            assert_eq!(app.state_display(), ("离线", false));
            app.handle_runtime_message(snapshot("new", 0, "idle", true));
            app.handle_runtime_message(api::events::FeedMsg::Line(json!({
                "type": "state", "runtime_id": "old", "event_sequence": 71,
                "state": "recording", "session_id": 4
            })));
            assert_eq!(app.state_display(), ("已暂停", true));
            cx.notify();
        });
    }

    #[gpui::test]
    async fn paused_and_stopping_present_the_right_controls(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut app = test_app(cx);
            app.tab = Tab::Live;
            app.runtime.status = Some(runtime::Status {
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
        cx.simulate_keystrokes("ctrl-k ctrl-v enter");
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
    async fn overview_fits_a_390_pixel_window_in_english(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|window, cx| {
            let mut app = test_app(cx);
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
        assert!(cx.debug_bounds("nav-label-Overview").is_none());
    }

    #[gpui::test]
    async fn live_page_uses_runtime_engine_and_output_trace(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| {
            let mut app = test_app(cx);
            app.tab = Tab::Live;
            app.runtime.status = Some(runtime::Status {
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

        // Verify real pointer click on sidebar Live nav item (x=100 falls inside 200px sidebar)
        cx.simulate_click(gpui::point(px(100.), px(168.)), Modifiers::none());
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::Live));

        // Click History nav item (~210px)
        cx.simulate_click(gpui::point(px(100.), px(210.)), Modifiers::none());
        view.read_with(cx, |app, _| assert_eq!(app.tab, Tab::History));

        // Click Settings nav item (~252px)
        cx.simulate_click(gpui::point(px(100.), px(252.)), Modifiers::none());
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

    /// The nesting a recent row uses: a `flex_1` + `min_w_0` column next to a
    /// fixed-size button, with the truncating label inside the column.
    struct TruncationProbe;

    impl Render for TruncationProbe {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let palette = Palette::for_mode(ThemeMode::Dark);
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
                            truncated_line(
                                "如果只写整数，整体的进程数就可能会大一些；如果填小数，用外层包不就解决了？".to_owned(),
                                palette.text,
                            )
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
        let (_, cx) = cx.add_window_view(|_, _| TruncationProbe);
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
            final_text: "测试语音输入".to_owned(),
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
            r#"{{"version":1,"days":{{"{today_str}":{{"ime_chars":800,"direct_chars":200,"commits":120}}}}}}"#
        );
        let parsed = data::parse_typing_stats_json(&raw);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[&today_str].ime_chars, 800);
        assert_eq!(parsed[&today_str].direct_chars, 200);
        assert_eq!(parsed[&today_str].total_chars(), 1000);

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
            }],
            ..Default::default()
        };
        data::merge_typing_stats(
            &mut stats,
            &parsed,
            OffsetDateTime::now_utc()
                .to_offset(local_utc_offset())
                .date(),
        );
        assert_eq!(stats.manual_today_chars, 1000);
        assert_eq!(stats.manual_today_ime, 800);
        assert_eq!(stats.manual_today_direct, 200);
        assert_eq!(stats.manual_week_chars, 1000);
        assert_eq!(stats.manual_total_chars, 1000);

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
    }
}
