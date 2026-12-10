use crate::app::*;
use serde_json::Value;

#[derive(Default)]
pub(super) struct LiveDetails {
    logs_open: bool,
    logs: Vec<String>,
    gpu: Value,
    error: Option<String>,
    request: u64,
}

impl VoicelessApp {
    pub(super) fn render_live(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let is_rec = self.daemon_state == "recording";
        let is_down = self.daemon_state == "down";
        let (state_text, _) = self.state_display();
        let transcript_empty = self.confirmed_text.is_empty() && self.partial_text.is_empty();

        div()
            .w_full()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(crate::ui::page_heading(self.language.text("实时", "Live"), p))
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(5.))
                            .rounded_full()
                            .bg(if is_rec { p.rec_dim } else { p.card })
                            .border_1()
                            .border_color(if is_rec { p.rec } else { p.edge })
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(div().size(px(8.)).rounded_full().bg(if is_rec {
                                p.rec
                            } else if is_down {
                                p.err
                            } else {
                                p.accent
                            }))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if is_rec { p.rec } else { p.text_2 })
                                    .child(state_text),
                            ),
                    ),
            )
            // Main recording stage card
            .child(
                div()
                    .debug_selector(|| "live-stage".into())
                    .w_full()
                    .flex_1()
                    .bg(p.card)
                    .border_1()
                    .border_color(if is_rec { p.rec } else { p.edge })
                    .rounded(px(24.))
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    // Transcript canvas
                    .child(
                        div()
                            .id("live-transcript-scroll")
                            .overflow_y_scroll()
                            .debug_selector(|| "live-transcript".into())
                            .flex_1()
                            .min_h(px(180.))
                            .rounded(px(16.))
                            .bg(p.sidebar)
                            .border_1()
                            .border_color(p.edge_soft)
                            .p(px(20.))
                            .flex()
                            .flex_col()
                            .when(transcript_empty, |d| d.items_center().justify_center())
                            .when(!transcript_empty, |d| d.justify_between())
                            .child(if transcript_empty {
                                div()
                                    .text_size(px(15.))
                                    .text_color(p.muted)
                                    .child(if is_down {
                                        self.language.text("后台服务未运行（systemctl --user start voiceless）", "The daemon is offline (systemctl --user start voiceless)")
                                    } else if is_rec {
                                        self.language.text("正在聆听，请说话…", "Listening. Start speaking…")
                                    } else if self.paused() {
                                        self.language.text("继续听写后即可开始录音", "Resume dictation before recording")
                                    } else {
                                        self.language.text("按下快捷键或点击开始录音", "Use your shortcut or start recording")
                                    })
                            } else {
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(32.))
                                    .text_color(p.text)
                                    .child(self.confirmed_text.clone())
                                    .child(div().text_color(p.muted).child(self.partial_text.clone()))
                            })
                            .when(!self.live_note.is_empty(), |d| {
                                d.child(
                                    div()
                                        .pt(px(10.))
                                        .text_size(px(12.))
                                        .text_color(p.accent)
                                        .child(self.live_note.clone()),
                                )
                            }),
                    )
                    // 16-bar fluid GPU voice visualizer
                    .child(
                        div()
                            .h(px(52.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(5.))
                            .children(self.level_bars.iter().enumerate().map(|(i, &lvl)| {
                                let center_dist = ((i as f32) - 7.5).abs() / 7.5;
                                let weight = 1.0 - center_dist * 0.45;
                                let h = (6.0 + lvl * weight * 42.0).clamp(6.0, 48.0);
                                div().w(px(6.)).h(px(h)).rounded_full().bg(if is_rec {
                                    p.rec
                                } else {
                                    p.accent
                                })
                            })),
                    )
                    .child(self.render_live_details(p, cx))
            )
    }

    pub(super) fn receive_live_log(&mut self, line: Value) -> bool {
        if self.tab == Tab::Live
            && self.live_details.logs_open
            && let Value::String(line) = line
        {
            if self.live_details.logs.len() >= 500 {
                self.live_details.logs.remove(0);
            }
            self.live_details.logs.push(line);
            return true;
        }
        false
    }

    pub(super) fn reset_live_details(&mut self) {
        self.live_details.request = self.live_details.request.wrapping_add(1);
        self.live_details.logs.clear();
        self.live_details.gpu = Value::Null;
        self.live_details.error = None;
    }

    pub(super) fn refresh_live_details(&mut self, cx: &mut Context<Self>) {
        let Some(console) = self.console.clone() else {
            return;
        };
        self.live_details.request = self.live_details.request.wrapping_add(1);
        let request = self.live_details.request;
        let logs_open = self.live_details.logs_open;
        let fetch = cx.background_executor().spawn(async move {
            let status = console.get("/api/status");
            let logs = logs_open.then(|| console.get("/api/logs"));
            (status, logs)
        });
        cx.spawn(async move |this, cx| {
            let (status, logs) = fetch.await;
            let _ = this.update(cx, |app, cx| {
                if app.live_details.request != request {
                    return;
                }
                app.live_details.error = None;
                match status {
                    Ok(mut status) => {
                        if app
                            .runtime
                            .status
                            .as_ref()
                            .is_some_and(|current| status["runtime_id"] == current.runtime_id)
                        {
                            app.live_details.gpu = status["gpu"].take();
                        }
                    }
                    Err(error) => app.live_details.error = Some(error.to_string()),
                }
                match logs {
                    Some(Ok(mut logs)) if app.live_details.logs_open => {
                        app.live_details.logs =
                            serde_json::from_value(logs["lines"].take()).unwrap_or_default();
                    }
                    Some(Err(error)) => app.live_details.error = Some(error.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_live_details(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.language;
        let mut details = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_size(px(12.));
        if let Some(status) = &self.runtime.status {
            let session = status.session.as_ref();
            let selection = session
                .map(|session| &session.backend_selection)
                .unwrap_or(&Value::Null);
            let devices = if selection.is_null() {
                &status.engine["devices"]
            } else {
                session
                    .map(|session| &session.devices)
                    .unwrap_or(&Value::Null)
            };
            let backend = selection["backend"].as_str().unwrap_or(&status.backend);
            let primary = &devices["primary"];
            let mut engine = format!(
                "{} · {backend}",
                lang.text("识别引擎", "Recognition engine")
            );
            if let Some(device) = primary["api"].as_str() {
                engine.push_str(" · ");
                engine.push_str(device);
            }
            if let Some(model) = selection["model"]
                .as_str()
                .or_else(|| status.engine["model"].as_str())
            {
                engine.push_str(" · ");
                engine.push_str(model);
            }
            details = details.child(
                div()
                    .debug_selector(|| "live-active-engine".into())
                    .child(engine),
            );
            if let Some(lines) = self.live_details.gpu.as_array() {
                details = details.children(lines.iter().filter_map(|gpu| {
                    Some(div().text_color(p.muted).child(format!(
                        "{} · {}/{} MiB",
                        gpu["name"].as_str()?,
                        gpu["memory_used_mib"].as_u64()?,
                        gpu["memory_total_mib"].as_u64()?
                    )))
                }));
            }
            if let Some(session) = session
                && let Some(steps) = session.output["steps"].as_array()
            {
                details = details.child(
                    div()
                        .debug_selector(|| "live-output-trace".into())
                        .child(lang.text("输出处理", "Output pipeline"))
                        .children(steps.iter().filter_map(|step| {
                            let label = step["step"].as_str()?;
                            let duration = step["elapsed_ms"].as_u64().unwrap_or_default();
                            let message = step["error"].as_str().unwrap_or_default();
                            Some(
                                div()
                                    .text_color(if message.is_empty() { p.muted } else { p.err })
                                    .child(format!("{label} · {duration} ms {message}")),
                            )
                        })),
                );
            }
        }
        if self.console.is_some() {
            details = details.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(
                        button("live-logs", lang.text("日志", "Logs"), p).on_click(cx.listener(
                            |app, _, _, cx| {
                                app.live_details.logs_open = !app.live_details.logs_open;
                                if app.live_details.logs_open {
                                    app.refresh_live_details(cx);
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("live-refresh", lang.text("刷新", "Refresh"), p)
                            .on_click(cx.listener(|app, _, _, cx| app.refresh_live_details(cx))),
                    ),
            );
        }
        if self.live_details.logs_open {
            details = details.child(
                div()
                    .id("live-log-lines")
                    .overflow_y_scroll()
                    .max_h(px(108.))
                    .font_family(MONO_FONT)
                    .children(
                        self.live_details
                            .logs
                            .iter()
                            .map(|line| div().child(line.clone())),
                    ),
            );
        }
        if let Some(error) = &self.live_details.error {
            details = details.child(div().text_color(p.err).child(error.clone()));
        }
        details
    }
}
