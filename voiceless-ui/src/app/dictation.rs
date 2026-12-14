use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use serde::Deserialize;

use super::VoicelessApp;
use crate::{
    api::control::{self, Action, Scope},
    theme::Palette,
    ui::button,
};

#[derive(Default)]
pub(super) struct Dictation {
    modes: Vec<Mode>,
    mode_generation: u64,
    selected_mode: Option<String>,
    selecting_mode: bool,
    busy: bool,
}

#[derive(Deserialize)]
struct Mode {
    id: String,
    name: String,
    #[serde(default)]
    sort_order: i64,
}

impl Dictation {
    fn accept_modes(&mut self, generation: u64, modes: Vec<Mode>) {
        if self.mode_generation != generation {
            return;
        }
        if self
            .selected_mode
            .as_ref()
            .is_some_and(|id| !modes.iter().any(|mode| &mode.id == id))
        {
            self.selected_mode = None;
        }
        self.modes = modes;
    }
}

impl VoicelessApp {
    pub(super) fn refresh_modes(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.console.clone() else {
            return;
        };
        self.dictation.mode_generation = self.dictation.mode_generation.wrapping_add(1);
        let generation = self.dictation.mode_generation;
        crate::ui::request(
            cx,
            move || {
                let mut modes = client.get::<Vec<Mode>>("/api/modes").ok()?;
                modes.sort_by_key(|mode| mode.sort_order);
                Some(modes)
            },
            move |app, modes, _| {
                if let Some(modes) = modes {
                    app.dictation.accept_modes(generation, modes);
                }
            },
        );
    }

    pub(super) fn begin_dictation(&mut self, cx: &mut Context<Self>) {
        if self.daemon_state != "idle" || self.paused() {
            return;
        }
        self.send_dictation(Action::Start(self.dictation.selected_mode.clone()), cx);
    }

    fn send_dictation(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.dictation.busy || self.daemon_state == "down" {
            return;
        }
        self.dictation.busy = true;
        let client = self.console.clone();
        let runtime_id = self
            .runtime
            .borrow()
            .status
            .as_ref()
            .map(|status| status.runtime_id.clone());
        let session_id = if matches!(action, Action::Stop | Action::Cancel) {
            self.runtime
                .borrow()
                .status
                .as_ref()
                .and_then(|status| status.session_id)
        } else {
            None
        };
        cx.notify();
        crate::ui::request(
            cx,
            move || {
                control::execute(
                    client.as_ref(),
                    action,
                    Scope {
                        runtime_id: runtime_id.as_deref(),
                        session_id,
                    },
                )
            },
            |app, result, cx| {
                app.dictation.busy = false;
                if let Err(error) = result {
                    app.set_toast(error.to_string(), cx);
                }
            },
        );
    }

    pub(super) fn render_dictation_bar(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let phase = self.state_display().0;
        let paused = self.paused();
        let busy = self.dictation.busy;
        let mut actions = div().flex().flex_wrap().items_center().gap(px(6.));
        let label = |text| match text {
            "重贴" => self.language.text("重贴", "Repaste"),
            "停止并上屏" => self.language.text("停止并上屏", "Stop and type"),
            _ => self.language.t(text),
        };
        let action_button = |id: &'static str, text, action: Action| {
            button(id, label(text), p)
                .debug_selector(move || id.into())
                .on_click(cx.listener(move |app, _, _, cx| app.send_dictation(action.clone(), cx)))
        };
        if self.daemon_state == "idle" {
            if !paused {
                actions = actions.child(action_button(
                    "dictation-start",
                    "开始录音",
                    Action::Start(self.dictation.selected_mode.clone()),
                ));
            }
            actions = actions.child(action_button("dictation-repaste", "重贴", Action::Repaste));
        }
        if self.daemon_state == "recording" {
            actions = actions.child(action_button("dictation-stop", "停止并上屏", Action::Stop));
        }
        if matches!(self.daemon_state.as_str(), "recording" | "stopping") {
            actions = actions.child(action_button("dictation-cancel", "取消", Action::Cancel));
        }
        if matches!(
            self.daemon_state.as_str(),
            "idle" | "recording" | "stopping"
        ) {
            let (id, text, action) = if paused {
                ("dictation-resume", "继续听写", Action::Resume)
            } else {
                ("dictation-pause", "暂停听写", Action::Pause)
            };
            actions = actions.child(action_button(id, text, action));
        }
        if !self.dictation.modes.is_empty() {
            let name = self
                .dictation
                .selected_mode
                .as_ref()
                .and_then(|id| self.dictation.modes.iter().find(|mode| &mode.id == id))
                .map(|mode| mode.name.as_str())
                .unwrap_or(self.language.text("默认模式", "Default mode"));
            actions = actions.child(
                button("dictation-modes", name.to_owned(), p)
                    .debug_selector(|| "dictation-modes".into())
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.dictation.selecting_mode = !app.dictation.selecting_mode;
                        cx.notify();
                    })),
            );
        }
        let phase_color = self.state_color(p);
        let mut bar = div()
            .id("dictation-bar")
            .w_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(6.))
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.edge_soft)
            .bg(p.card)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .child(div().size(px(7.)).rounded_full().bg(phase_color))
                    .child(phase)
                    .child(
                        div()
                            .flex_1()
                            .h(px(3.))
                            .rounded_full()
                            .bg(p.edge)
                            .overflow_hidden()
                            .child(
                                div()
                                    .w(relative(self.level.clamp(0., 1.)))
                                    .h_full()
                                    .bg(phase_color),
                            ),
                    ),
            )
            .child(actions);
        if busy {
            bar = bar.child(
                div().text_size(px(12.)).text_color(p.muted).child(
                    self.language
                        .text("等待守护进程…", "Waiting for the daemon…"),
                ),
            );
        }
        if self.dictation.selecting_mode {
            let mut choices = div().flex().flex_wrap().gap(px(4.)).child(
                button(
                    "mode-default",
                    self.language.text("默认模式", "Default mode"),
                    p,
                )
                .debug_selector(|| "mode-default".into())
                .on_click(cx.listener(|app, _, _, cx| {
                    app.dictation.selected_mode = None;
                    app.dictation.selecting_mode = false;
                    cx.notify();
                })),
            );
            for mode in &self.dictation.modes {
                let id = mode.id.clone();
                choices = choices.child(
                    button(
                        SharedString::from(format!("dictation-mode-{id}")),
                        mode.name.clone(),
                        p,
                    )
                    .debug_selector({
                        let id = id.clone();
                        move || format!("dictation-mode-{id}")
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.dictation.selected_mode = Some(id.clone());
                        app.dictation.selecting_mode = false;
                        cx.notify();
                    })),
                );
            }
            bar = bar.child(choices);
        }
        if (!self.transcript.confirmed.is_empty() || !self.transcript.partial.is_empty())
            && self.tab != super::Tab::Live
        {
            bar = bar.child(
                div()
                    .id("dictation-preview")
                    .text_size(px(13.))
                    .max_h(px(56.))
                    .overflow_y_scroll()
                    .child(self.transcript.confirmed.clone())
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(self.transcript.partial.clone()),
                    ),
            );
        }
        if let Some(status) = &self.runtime.borrow().status {
            let last = &status.last_session;
            if let (Some(chars), Some(seconds), Some(ms)) = (
                last["chars"].as_u64(),
                last["audio_seconds"].as_f64(),
                last["stop_to_final_ms"].as_u64(),
            ) {
                let label = self.language.text("上次听写", "Last dictation");
                let chars_label = self.language.text("字", "chars");
                bar = bar.child(div().text_size(px(11.)).text_color(p.muted).child(format!(
                    "{label} · {chars} {chars_label} · {seconds:.1}s · {ms}ms"
                )));
            }
        }
        bar
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext};

    use super::*;
    use crate::app::e2e_tests::test_app;

    #[test]
    fn outdated_mode_list_cannot_clear_a_new_selection() {
        let mut state = Dictation {
            selected_mode: Some("meeting".into()),
            mode_generation: 2,
            ..Default::default()
        };
        state.accept_modes(1, Vec::new());
        assert_eq!(state.selected_mode.as_deref(), Some("meeting"));
        state.accept_modes(2, Vec::new());
        assert!(state.selected_mode.is_none());
    }

    #[gpui::test]
    fn picks_a_dictation_mode_and_restores_the_default(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut app = test_app(cx);
            app.dictation.modes.push(Mode {
                id: "review".into(),
                name: "Dialogue review".into(),
                sort_order: 0,
            });
            app
        });
        for (choice, mode) in [
            ("dictation-mode-review", Some("review")),
            ("mode-default", None),
        ] {
            cx.run_until_parked();
            let opener = cx.debug_bounds("dictation-modes").unwrap().center();
            cx.simulate_click(opener, Modifiers::none());
            cx.run_until_parked();
            let option = cx.debug_bounds(choice).unwrap().center();
            cx.simulate_click(option, Modifiers::none());
            view.read_with(cx, |app, _| {
                assert_eq!(app.dictation.selected_mode.as_deref(), mode);
                assert!(!app.dictation.selecting_mode);
            });
        }
    }
}
