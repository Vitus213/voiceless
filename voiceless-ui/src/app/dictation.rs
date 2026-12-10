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

impl VoicelessApp {
    pub(super) fn refresh_modes(&self, cx: &mut Context<Self>) {
        let Some(client) = self.console.clone() else {
            return;
        };
        let load = cx.background_executor().spawn(async move {
            client
                .get("/api/modes")
                .ok()
                .and_then(|value| serde_json::from_value::<Vec<Mode>>(value).ok())
        });
        cx.spawn(async move |this, cx| {
            if let Some(mut modes) = load.await {
                modes.sort_by_key(|mode| mode.sort_order);
                let _ = this.update(cx, |app, cx| {
                    if app
                        .dictation
                        .selected_mode
                        .as_ref()
                        .is_some_and(|id| !modes.iter().any(|mode| &mode.id == id))
                    {
                        app.dictation.selected_mode = None;
                    }
                    app.dictation.modes = modes;
                    cx.notify();
                });
            }
        })
        .detach();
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
            .status
            .as_ref()
            .map(|status| status.runtime_id.clone());
        let session_id = if matches!(action, Action::Stop | Action::Cancel) {
            self.runtime
                .status
                .as_ref()
                .and_then(|status| status.session_id)
        } else {
            None
        };
        let work = cx.background_executor().spawn(async move {
            control::execute(
                client.as_ref(),
                action,
                Scope {
                    runtime_id: runtime_id.as_deref(),
                    session_id,
                },
            )
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |app, cx| {
                app.dictation.busy = false;
                if let Err(error) = result {
                    app.set_toast(error.to_string(), cx);
                }
                cx.notify();
            });
        })
        .detach();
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
        let phase_color = if self.daemon_state == "recording" {
            p.rec
        } else {
            p.accent
        };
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
        if (!self.confirmed_text.is_empty() || !self.partial_text.is_empty())
            && self.tab != super::Tab::Live
        {
            bar = bar.child(
                div()
                    .id("dictation-preview")
                    .text_size(px(13.))
                    .max_h(px(56.))
                    .overflow_y_scroll()
                    .child(self.confirmed_text.clone())
                    .child(div().text_color(p.muted).child(self.partial_text.clone())),
            );
        }
        if let Some(status) = &self.runtime.status {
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
