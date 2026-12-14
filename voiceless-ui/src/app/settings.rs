use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use serde_json::Value;

use super::{
    VoicelessApp,
    config::{ApplyState, ConfigDraft, ConflictResolution, SaveOutcome, SaveRequest},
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
    console: Option<ConsoleClient>,
    request: impl FnOnce(&ConsoleClient) -> Result<T, ApiError>,
) -> Result<Option<T>, ApiError> {
    if let Some(client) = console {
        return request(&client).map(Some);
    }
    client::connect()
        .map_err(|error| ApiError::not_connected(error.to_string()))?
        .map(|client| request(&client))
        .transpose()
}

pub(crate) trait ConfigEditor {
    fn config_mut(&mut self) -> Option<&mut ConfigDraft>;
}

impl ConfigEditor for VoicelessApp {
    fn config_mut(&mut self) -> Option<&mut ConfigDraft> {
        self.settings.draft.as_mut()
    }
}

impl SaveRequest {
    pub(crate) fn submit<T: ConfigEditor + 'static>(
        self,
        console: impl Into<Option<ConsoleClient>>,
        language: crate::ui::Language,
        cx: &mut Context<T>,
        done: impl FnOnce(&mut T, bool, &mut Context<T>) + 'static,
    ) {
        let id = self.id;
        let console = console.into();
        cx.notify();
        crate::ui::request(
            cx,
            move || {
                with_console(console, |client| {
                    client.put_config_fields(&self.revision, &self.fields)
                })?
                .ok_or_else(|| {
                    ApiError::not_connected(language.text("控制台未启用", "Console disabled"))
                })
            },
            move |page, result, cx| {
                let Some(draft) = page.config_mut() else {
                    return;
                };
                let outcome = draft.finish_save(id, result);
                if outcome == SaveOutcome::InvalidResponse {
                    draft.save_error = Some(
                        language
                            .text("保存响应无效", "Invalid save response")
                            .into(),
                    );
                }
                if outcome != SaveOutcome::Ignored {
                    done(page, outcome == SaveOutcome::Saved, cx);
                }
            },
        );
    }
}

impl VoicelessApp {
    pub(super) fn load_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.loading
            || self
                .settings
                .draft
                .as_ref()
                .is_some_and(ConfigDraft::is_dirty)
        {
            return;
        }
        self.settings.loading = true;
        self.settings.error = None;
        cx.notify();
        let console = self.console.clone();
        crate::ui::request(
            cx,
            move || with_console(console, ConfigDraft::load),
            move |app, result, _| {
                app.settings.loading = false;
                app.settings.disabled = matches!(result, Ok(None));
                match result {
                    Ok(Some(mut draft)) => {
                        if let Some(status) = &app.runtime.borrow().status {
                            draft.update_apply(&status.config_apply);
                        }
                        app.settings.draft = Some(draft);
                    }
                    Ok(None) => app.settings.draft = None,
                    Err(error) => app.settings.error = Some(error.to_string()),
                }
            },
        );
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
        let Some(request) = self.config_mut().and_then(ConfigDraft::begin_save) else {
            return;
        };
        self.settings.error = None;
        request.submit(self.console.clone(), self.language, cx, |app, saved, cx| {
            if saved {
                app.set_toast("已保存", cx);
            }
        });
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
        let console = self.console.clone();
        crate::ui::request(
            cx,
            move || with_console(console, |client| client.apply_config(&revision)),
            move |app, result, _| {
                app.settings.applying = false;
                match result {
                    Ok(Some(_)) => {}
                    Ok(None) => app.settings.error = Some("控制台未启用".into()),
                    Err(error) => app.settings.error = Some(error.to_string()),
                }
            },
        );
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
        panel = panel.children(crate::ui::config_conflict(
            draft,
            l,
            p,
            ["settings-use-current", "settings-overwrite"],
            true,
            cx,
            |app, resolution, cx| {
                if app
                    .settings
                    .draft
                    .as_mut()
                    .is_some_and(|draft| draft.resolve_conflict(resolution))
                {
                    match resolution {
                        ConflictResolution::UseCurrent => cx.notify(),
                        ConflictResolution::Overwrite => app.save_settings(cx),
                    }
                }
            },
        ));
        let mut actions = div().flex().flex_wrap().gap(px(8.));
        if can_save {
            actions = actions.child(
                button("settings-save", l.text("保存设置", "Save settings"), p)
                    .debug_selector(|| "settings-save".into())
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
