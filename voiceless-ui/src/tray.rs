//! System tray integration via KDE/freedesktop StatusNotifierItem (`ksni`).
//!
//! Registers a rounded waveform icon in the desktop top bar (Noctalia / Waybar
//! / Plasma / GNOME AppIndicator):
//! - **Hover**: shows live daemon status, today's character count & session
//!   count, active streak, and active backend.
//! - **Left-click (`activate`)**: toggles or opens the GPUI detailed dashboard
//!   window (close window = hide back to tray; zero idle GPU cost).
//! - **Right-click (`menu`)**: open the window, control dictation, or quit.

use std::sync::mpsc;

use ksni::menu::{StandardItem, SubMenu};
use ksni::{Category, Icon, MenuItem, Status, ToolTip, Tray, TrayMethods};

use crate::data::{StatsSnapshot, backend_label, fmt_duration, fmt_num};

#[derive(Debug, Clone)]
pub enum TrayAction {
    ToggleWindow,
    OpenOverview,
    OpenLive,
    OpenHistory,
    ToggleDictation,
    SetPaused(bool),
    Repaste,
    Quit,
    CancelAndQuit,
}

#[derive(Debug, Clone)]
pub struct TrayState {
    pub daemon_state: String,
    /// Pause state reported by the connected daemon.
    pub paused: Option<bool>,
    pub backend: String,
    pub today_chars: i64,
    pub today_records: i64,
    pub today_duration: f64,
    pub streak_current: i64,
    pub total_chars: i64,
}

impl TrayState {
    pub fn from_snapshot(
        daemon_state: String,
        backend: String,
        paused: Option<bool>,
        stats: &StatsSnapshot,
    ) -> Self {
        Self {
            daemon_state,
            paused,
            backend,
            today_chars: stats.today_chars,
            today_records: stats.today_records,
            today_duration: stats.today_duration,
            streak_current: stats.streak_current,
            total_chars: stats.total_chars,
        }
    }
}

struct VoicelessTray {
    state: TrayState,
    action_tx: mpsc::Sender<TrayAction>,
    icon_idle: Icon,
    icon_recording: Icon,
    icon_down: Icon,
}

impl VoicelessTray {
    fn action_item(label: &str, enabled: bool, action: TrayAction) -> MenuItem<Self> {
        StandardItem {
            label: label.to_owned(),
            enabled,
            activate: Box::new(move |tray: &mut Self| {
                if enabled {
                    let _ = tray.action_tx.send(action.clone());
                }
            }),
            ..Default::default()
        }
        .into()
    }
}

impl Tray for VoicelessTray {
    fn id(&self) -> String {
        "voiceless".to_owned()
    }

    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    fn status(&self) -> Status {
        if self.state.daemon_state == "recording" {
            Status::NeedsAttention
        } else {
            Status::Active
        }
    }

    fn title(&self) -> String {
        "Voiceless".to_owned()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let icon = match self.state.daemon_state.as_str() {
            "recording" => self.icon_recording.clone(),
            "down" => self.icon_down.clone(),
            _ => self.icon_idle.clone(),
        };
        vec![icon]
    }

    fn tool_tip(&self) -> ToolTip {
        let status_label = match self.state.daemon_state.as_str() {
            "idle" if self.state.paused == Some(true) => "听写已暂停",
            "idle" => "就绪",
            "recording" => "正在聆听…",
            "stopping" => "识别中…",
            "down" => "后台未运行",
            _ => "连接中",
        };
        let title = format!("Voiceless · {status_label}");
        let desc = format!(
            "今日 {} 字（{} 次 · {}）\n连续 {} 天 · 累计 {} 字 · {}\n左键点击打开详情面板",
            fmt_num(self.state.today_chars),
            self.state.today_records,
            fmt_duration(self.state.today_duration),
            self.state.streak_current,
            fmt_num(self.state.total_chars),
            backend_label(&self.state.backend),
        );
        ToolTip {
            title,
            description: desc,
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.action_tx.send(TrayAction::ToggleWindow);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let daemon_state = self.state.daemon_state.as_str();
        let active = matches!(daemon_state, "recording" | "stopping");
        let idle = daemon_state == "idle";
        let paused = self.state.paused.unwrap_or(false);
        let pause_label = if paused {
            "继续听写"
        } else {
            "暂停听写"
        };
        let dictation_label = match daemon_state {
            "recording" => "停止并上屏",
            "stopping" => "正在识别…",
            _ => "开始实时听写",
        };
        let quit = if active {
            SubMenu {
                label: "退出托盘（听写进行中）".to_owned(),
                submenu: vec![
                    StandardItem {
                        label: "等待听写完成".to_owned(),
                        // Dismissing the menu lets the daemon finish the session.
                        ..Default::default()
                    }
                    .into(),
                    Self::action_item("取消听写并退出", true, TrayAction::CancelAndQuit),
                ],
                ..Default::default()
            }
            .into()
        } else {
            Self::action_item("退出托盘", true, TrayAction::Quit)
        };
        let summary = format!(
            "今日 {} 字 · {} 次 · 连续 {} 天",
            fmt_num(self.state.today_chars),
            self.state.today_records,
            self.state.streak_current,
        );
        vec![
            StandardItem {
                label: summary,
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            Self::action_item("打开详情面板", true, TrayAction::OpenOverview),
            Self::action_item(
                dictation_label,
                matches!(daemon_state, "idle" | "recording") && self.state.paused == Some(false),
                TrayAction::ToggleDictation,
            ),
            Self::action_item(
                pause_label,
                (idle || active) && self.state.paused.is_some(),
                TrayAction::SetPaused(!paused),
            ),
            Self::action_item("重贴上次听写", idle, TrayAction::Repaste),
            Self::action_item("实时字幕", true, TrayAction::OpenLive),
            Self::action_item("历史记录", true, TrayAction::OpenHistory),
            MenuItem::Separator,
            quit,
        ]
    }
}

/// Handle returned to GPUI so state/stats updates immediately refresh the
/// top-bar icon and hover tooltip.
#[derive(Clone)]
pub struct TrayBridge {
    update_tx: mpsc::Sender<TrayState>,
}

impl TrayBridge {
    pub fn update(&self, next: TrayState) {
        let _ = self.update_tx.send(next);
    }

    #[cfg(test)]
    pub fn for_test(update_tx: mpsc::Sender<TrayState>) -> Self {
        Self { update_tx }
    }
}

/// Spawn the StatusNotifierItem service on a dedicated lightweight Tokio
/// runtime. Returns `(TrayBridge, Receiver<TrayAction>)`.
pub fn spawn_tray(initial: TrayState) -> (TrayBridge, mpsc::Receiver<TrayAction>) {
    let (action_tx, action_rx) = mpsc::channel::<TrayAction>();
    let (update_tx, update_rx) = mpsc::channel::<TrayState>();

    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tray tokio rt");
        rt.block_on(async move {
            let tray = VoicelessTray {
                state: initial,
                action_tx,
                // Emerald (idle), Coral Red (recording), Muted Slate (offline)
                icon_idle: render_wave_icon((0x11, 0x18, 0x22), (0x34, 0xD3, 0x99)),
                icon_recording: render_wave_icon((0x26, 0x11, 0x14), (0xEF, 0x53, 0x50)),
                icon_down: render_wave_icon((0x16, 0x1A, 0x23), (0x84, 0x8E, 0x9F)),
            };

            let Ok(handle) = tray.spawn().await else {
                return;
            };

            // Bridge blocking mpsc updates into async ksni Handle::update calls.
            loop {
                match update_rx.try_recv() {
                    Ok(mut latest) => {
                        while let Ok(newer) = update_rx.try_recv() {
                            latest = newer;
                        }
                        let _ = handle
                            .update(move |t| {
                                t.state = latest;
                            })
                            .await;
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
        });
    });

    (TrayBridge { update_tx }, action_rx)
}

/// Render a crisp 32x32 ARGB32 rounded squircle with a 5-bar voice waveform
/// (anti-aliased SDF) for the StatusNotifierItem pixmap.
fn render_wave_icon(bg: (u8, u8, u8), fg: (u8, u8, u8)) -> Icon {
    const SIZE: i32 = 32;
    let mut data = vec![0_u8; (SIZE * SIZE * 4) as usize];

    // 5 vertical capsule bars: (center_x, half_height, half_width)
    let bars: [(f32, f32, f32); 5] = [
        (7.5, 3.2, 1.35),
        (11.75, 6.2, 1.35),
        (16.0, 9.0, 1.45),
        (20.25, 6.2, 1.35),
        (24.5, 3.2, 1.35),
    ];

    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            // Rounded-rect SDF centered at (16, 16), half-size 14.5, corner radius 8.0
            let dx = (px - 16.0).abs() - (14.5 - 8.0);
            let dy = (py - 16.0).abs() - (14.5 - 8.0);
            let outside = (dx.max(0.0).hypot(dy.max(0.0))) + dx.max(dy).min(0.0) - 8.0;
            let bg_alpha = (0.75 - outside).clamp(0.0, 1.0);
            if bg_alpha <= 0.0 {
                continue;
            }

            // Union of 5 rounded capsule bars
            let mut fg_alpha: f32 = 0.0;
            for (cx, hh, hw) in bars {
                let bdx = (px - cx).abs();
                let bdy = ((py - 16.0).abs() - (hh - hw)).max(0.0);
                let dist = bdx.hypot(bdy) - hw;
                let a = (0.7 - dist).clamp(0.0, 1.0);
                fg_alpha = fg_alpha.max(a);
            }

            let r = bg.0 as f32 * (1.0 - fg_alpha) + fg.0 as f32 * fg_alpha;
            let g = bg.1 as f32 * (1.0 - fg_alpha) + fg.1 as f32 * fg_alpha;
            let b = bg.2 as f32 * (1.0 - fg_alpha) + fg.2 as f32 * fg_alpha;

            // SNI IconPixmap uses network byte order: ARGB32
            let idx = ((y * SIZE + x) * 4) as usize;
            data[idx] = (bg_alpha * 255.0).round() as u8;
            data[idx + 1] = r.round() as u8;
            data[idx + 2] = g.round() as u8;
            data[idx + 3] = b.round() as u8;
        }
    }

    Icon {
        width: SIZE,
        height: SIZE,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tray(
        daemon_state: &str,
        paused: Option<bool>,
    ) -> (VoicelessTray, mpsc::Receiver<TrayAction>) {
        let (action_tx, action_rx) = mpsc::channel();
        let icon = render_wave_icon((0, 0, 0), (0, 0, 0));
        let tray = VoicelessTray {
            state: TrayState::from_snapshot(
                daemon_state.to_owned(),
                "local".to_owned(),
                paused,
                &StatsSnapshot::default(),
            ),
            action_tx,
            icon_idle: icon.clone(),
            icon_recording: icon.clone(),
            icon_down: icon,
        };
        (tray, action_rx)
    }

    fn item<'a>(
        menu: &'a [MenuItem<VoicelessTray>],
        label: &str,
    ) -> &'a StandardItem<VoicelessTray> {
        menu.iter()
            .find_map(|entry| match entry {
                MenuItem::Standard(item) if item.label == label => Some(item),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing menu item {label}"))
    }

    #[test]
    fn active_quit_offers_wait_or_explicit_cancel() {
        for state in ["recording", "stopping"] {
            let (mut tray, actions) = tray(state, Some(false));
            let menu = tray.menu();
            let Some(MenuItem::SubMenu(quit)) = menu.last() else {
                panic!("active {state} session should offer quit choices");
            };
            assert_eq!(quit.label, "退出托盘（听写进行中）");
            assert!(quit.enabled);

            let wait = item(&quit.submenu, "等待听写完成");
            assert!(wait.enabled);
            (wait.activate)(&mut tray);
            assert!(matches!(actions.try_recv(), Err(mpsc::TryRecvError::Empty)));

            let cancel = item(&quit.submenu, "取消听写并退出");
            assert!(cancel.enabled);
            (cancel.activate)(&mut tray);
            assert!(matches!(actions.try_recv(), Ok(TrayAction::CancelAndQuit)));
            assert!(matches!(actions.try_recv(), Err(mpsc::TryRecvError::Empty)));
            assert_eq!(tray.state.daemon_state, state);
            assert!(!item(&menu, "重贴上次听写").enabled);

            tray.state.daemon_state = "idle".to_owned();
            let menu = tray.menu();
            let quit = item(&menu, "退出托盘");
            assert!(quit.enabled);
            (quit.activate)(&mut tray);
            assert!(matches!(actions.try_recv(), Ok(TrayAction::Quit)));
        }
    }

    #[test]
    fn tray_controls_use_reported_pause_state() {
        let (mut tray, actions) = tray("idle", None);
        assert!(!item(&tray.menu(), "暂停听写").enabled);

        tray.state.daemon_state = "recording".to_owned();
        tray.state.paused = Some(false);
        let menu = tray.menu();
        let pause = item(&menu, "暂停听写");
        assert!(pause.enabled);
        (pause.activate)(&mut tray);
        assert!(matches!(
            actions.try_recv(),
            Ok(TrayAction::SetPaused(true))
        ));
        assert_eq!(tray.state.paused, Some(false));

        tray.state.paused = Some(true);
        let menu = tray.menu();
        let resume = item(&menu, "继续听写");
        assert!(resume.enabled);
        (resume.activate)(&mut tray);
        assert!(matches!(
            actions.try_recv(),
            Ok(TrayAction::SetPaused(false))
        ));
        assert_eq!(tray.state.paused, Some(true));

        tray.state.daemon_state = "idle".to_owned();
        let menu = tray.menu();
        let repaste = item(&menu, "重贴上次听写");
        assert!(repaste.enabled);
        (repaste.activate)(&mut tray);
        assert!(matches!(actions.try_recv(), Ok(TrayAction::Repaste)));

        let open = item(&menu, "打开详情面板");
        assert!(open.enabled);
        (open.activate)(&mut tray);
        assert!(matches!(actions.try_recv(), Ok(TrayAction::OpenOverview)));
    }
}
