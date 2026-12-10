use gpui::{
    AppContext, Context, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use serde_json::{Value, json};

use super::{
    VoicelessApp,
    config::{ApplyState, ConfigDraft, ConflictResolution, SaveOutcome},
};
use crate::api::client::{self, ApiError, ConsoleClient};
use crate::theme::Palette;
use crate::ui::button;

#[derive(Default)]
pub(super) struct Settings {
    pub(super) draft: Option<ConfigDraft>,
    pub(super) loading: bool,
    pub(super) disabled: bool,
    pub(super) applying: bool,
    pub(super) error: Option<String>,
}

fn with_console<T>(
    request: impl FnOnce(&ConsoleClient) -> Result<T, ApiError>,
) -> Result<Option<T>, ApiError> {
    client::connect()
        .map_err(|error| ApiError::not_connected(error.to_string()))?
        .map(|client| request(&client))
        .transpose()
}

impl VoicelessApp {
    pub(super) fn load_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.loading
            || self
                .settings
                .draft
                .as_ref()
                .is_some_and(|draft| draft.is_dirty() || draft.is_saving())
        {
            return;
        }
        self.settings.loading = true;
        self.settings.error = None;
        cx.notify();
        let load = cx.background_spawn(async { with_console(|client| client.get("/api/config")) });
        cx.spawn(async move |this, cx| {
            let result = load.await;
            let _ = this.update(cx, |app, cx| {
                app.settings.loading = false;
                app.settings.disabled = matches!(result, Ok(None));
                match result {
                    Ok(Some(value)) => {
                        if let Some(mut draft) = ConfigDraft::from_config(value) {
                            if let Some(status) = &app.runtime.status {
                                draft.update_apply(&status.config_apply);
                            }
                            app.settings.draft = Some(draft);
                        } else {
                            app.settings.error = Some("守护进程返回的配置缺少修订标识".into());
                        }
                    }
                    Ok(None) => app.settings.draft = None,
                    Err(error) => app.settings.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn edit_setting(
        &mut self,
        path: &str,
        value: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.loading {
            return;
        }
        if let Some(draft) = &mut self.settings.draft {
            draft.edit(path, value);
            window.refresh();
            cx.notify();
        }
    }

    pub(super) fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self
            .settings
            .draft
            .as_mut()
            .and_then(ConfigDraft::begin_save)
        else {
            return;
        };
        self.settings.error = None;
        cx.notify();
        let id = request.id;
        let save = cx.background_spawn(async move {
            with_console(|client| client.put_config_fields(&request.revision, request.fields))
                .and_then(|response| {
                    response.ok_or_else(|| ApiError::not_connected("控制台未启用"))
                })
        });
        cx.spawn(async move |this, cx| {
            let result = save.await;
            let _ = this.update(cx, |app, cx| {
                if let Some(draft) = &mut app.settings.draft {
                    match draft.finish_save(id, result) {
                        SaveOutcome::Saved => app.set_toast("已保存", cx),
                        SaveOutcome::InvalidResponse => {
                            app.settings.error = Some("守护进程返回的保存结果无效".into())
                        }
                        _ => {}
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let Some(revision) = self
            .settings
            .draft
            .as_ref()
            .and_then(ConfigDraft::apply_revision)
        else {
            return;
        };
        if self.settings.applying {
            return;
        }
        let revision = revision.to_owned();
        self.settings.applying = true;
        self.settings.error = None;
        cx.notify();
        let apply = cx.background_spawn(async move {
            with_console(|client| {
                client.post("/api/engine/reload", Some(&json!({ "revision": revision })))
            })
        });
        cx.spawn(async move |this, cx| {
            let result = apply.await;
            let _ = this.update(cx, |app, cx| {
                app.settings.applying = false;
                match result {
                    Ok(Some(_)) => {}
                    Ok(None) => app.settings.error = Some("控制台未启用".into()),
                    Err(error) => app.settings.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl VoicelessApp {
    pub(super) fn render_settings_unavailable(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let l = self.language;
        let message = if self.settings.loading {
            l.text("正在读取设置…", "Loading settings…")
        } else if self.settings.disabled {
            l.text("控制台未启用。请在 config.toml 中设置 [console] enabled = true，再重启守护进程。", "The console is disabled. Set [console] enabled = true in config.toml and restart the daemon.")
        } else {
            self.settings
                .error
                .as_deref()
                .unwrap_or(l.text("无法读取守护进程设置", "Could not read daemon settings"))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_color(p.text)
            .child(div().text_size(px(22.)).child(l.text("设置", "Settings")))
            .child(message.to_owned())
            .child(
                button("settings-retry", l.text("重新读取", "Retry"), p)
                    .on_click(cx.listener(|app, _, _, cx| app.load_settings(cx))),
            )
    }

    pub(super) fn render_settings_status(
        &self,
        draft: &ConfigDraft,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let l = self.language;
        let apply = match draft.apply_state() {
            ApplyState::Unknown => l
                .text("等待运行时状态", "Waiting for runtime status")
                .to_owned(),
            ApplyState::Pending => l.text("已保存，待生效", "Saved, pending apply").to_owned(),
            ApplyState::Queued => l
                .text(
                    "等待当前会话结束后生效",
                    "Will apply after the current session",
                )
                .to_owned(),
            ApplyState::Loading => l.text("正在应用设置…", "Applying settings…").to_owned(),
            ApplyState::Applied => l.text("已生效", "Applied").to_owned(),
            ApplyState::Failed(detail) => {
                let message = l.text("生效失败", "Could not apply settings");
                match detail {
                    Some(detail) => format!("{message} · {detail}"),
                    None => message.to_owned(),
                }
            }
        };
        let can_save = draft.is_dirty() && !draft.is_saving() && draft.conflict().is_none();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(13.))
            .text_color(p.text)
            .child(apply)
            .children(
                draft
                    .save_error()
                    .or(self.settings.error.as_deref())
                    .map(|error| div().text_color(p.err).child(error.to_owned())),
            );
        if let Some(conflict) = draft.conflict() {
            panel = panel
                .child(l.text(
                    "设置已在其他入口修改。请比较当前值与草稿。",
                    "Settings changed elsewhere. Compare the current values with your draft.",
                ))
                .children(conflict.fields.iter().map(|path| {
                    let format_value = |value: Option<&Value>, present: Option<bool>| match present
                    {
                        Some(true) => l.text("已设置", "Set").to_owned(),
                        Some(false) => l.text("未设置", "Unset").to_owned(),
                        None => value
                            .map(Value::to_string)
                            .unwrap_or_else(|| l.text("默认", "Default").to_owned()),
                    };
                    let current = format_value(conflict.value(path), conflict.secret_is_set(path));
                    let edited = format_value(draft.value(path), draft.secret_is_set(path));
                    div().text_color(p.muted).child(format!(
                        "{path} · {} {current} · {} {edited}",
                        l.text("当前", "Current"),
                        l.text("草稿", "Draft")
                    ))
                }))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            button(
                                "settings-use-current",
                                l.text("采用当前值", "Use current values"),
                                p,
                            )
                            .on_click(cx.listener(|app, _, _, cx| {
                                if let Some(draft) = &mut app.settings.draft {
                                    draft.resolve_conflict(ConflictResolution::UseCurrent);
                                    cx.notify();
                                }
                            })),
                        )
                        .child(
                            button(
                                "settings-overwrite",
                                l.text("确认覆盖", "Overwrite conflicts"),
                                p,
                            )
                            .on_click(cx.listener(|app, _, _, cx| {
                                if app.settings.draft.as_mut().is_some_and(|draft| {
                                    draft.resolve_conflict(ConflictResolution::Overwrite)
                                }) {
                                    app.save_settings(cx);
                                }
                            })),
                        ),
                );
        }
        let mut actions = div().flex().flex_wrap().gap(px(8.));
        if can_save {
            actions = actions.child(
                button("settings-save", l.text("保存设置", "Save settings"), p)
                    .on_click(cx.listener(|app, _, _, cx| app.save_settings(cx))),
            );
        } else if draft.is_saving() {
            actions = actions.child(l.text("正在保存…", "Saving…"));
        }
        if draft.apply_revision().is_some() && !self.settings.applying {
            actions = actions.child(
                button(
                    "settings-apply",
                    l.text("应用已保存设置", "Apply saved settings"),
                    p,
                )
                .on_click(cx.listener(|app, _, _, cx| app.apply_settings(cx))),
            );
        }
        panel.child(actions)
    }
}
