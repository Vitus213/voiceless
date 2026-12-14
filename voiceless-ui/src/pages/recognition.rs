use gpui::{
    Div, InteractiveElement as _, ParentElement as _, SharedString, Stateful, Styled as _, div, px,
    relative,
};
use serde_json::{Value, json};

use crate::api::models::Model;
use crate::app::config::{ApplyState, ConfigDraft};
use crate::theme::Palette;
use crate::ui::Language;

impl Model {
    pub(super) fn choose(&self, draft: &mut ConfigDraft, setup: bool) {
        if !setup && draft.text("local.model") == self.id {
            return;
        }
        draft.edit("local.model", json!(self.id));
        if self.kind == "sherpa"
            && draft
                .value("local.max_segment_seconds")
                .and_then(Value::as_f64)
                .is_some_and(|seconds| seconds > 25.)
        {
            draft.edit("local.max_segment_seconds", json!(25));
        }
        if let Some(device) = self.provider_edit(draft, setup) {
            draft.edit("local.provider", device);
        }
    }

    pub(super) fn provider_edit(&self, draft: &ConfigDraft, setup: bool) -> Option<Value> {
        let device = draft.text("local.provider");
        if setup && self.kind == "sherpa" && device != "cpu" {
            Some(json!("cpu"))
        } else if !device.is_empty() && !self.devices().iter().any(|supported| supported == device)
        {
            Some(Value::Null)
        } else {
            None
        }
    }

    pub(super) fn has_gpu(&self) -> bool {
        self.devices()
            .iter()
            .any(|device| !matches!(device.as_str(), "cpu" | "auto"))
    }

    pub(super) fn progress_percent(&self) -> Option<u8> {
        self.progress
            .map(|ratio| (ratio.clamp(0., 1.) * 100.).round() as u8)
    }

    pub(super) fn status(&self, language: Language) -> String {
        let t = |zh, en| language.text(zh, en);
        if self.installing {
            self.progress_percent().map_or_else(
                || t("校验中", "Verifying").to_owned(),
                |percent| format!("{percent}%"),
            )
        } else if let Some(error) = &self.error {
            format!("{} · {error}", t("下载失败", "Download failed"))
        } else if self.in_use {
            t("使用中", "In use").into()
        } else if self.offline() && self.devices().is_empty() {
            t("当前构建不可用", "Unavailable in this build").into()
        } else if self.imported && self.installed {
            t("已导入", "Imported").into()
        } else if self.installed {
            t("已下载", "Downloaded").into()
        } else {
            t("未下载", "Not downloaded").into()
        }
    }

    pub(super) fn installation_meter(
        &self,
        prefix: &str,
        palette: Palette,
    ) -> Option<Stateful<Div>> {
        self.progress_percent()
            .filter(|_| self.installing)
            .map(|percent| {
                meter(
                    format!("{prefix}-{}", self.id),
                    f32::from(percent) / 100.,
                    palette,
                )
            })
    }
}

pub(super) fn meter(id: impl Into<SharedString>, level: f32, palette: Palette) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .h(px(6.))
        .w_full()
        .rounded_full()
        .bg(palette.card_2)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .debug_selector(|| format!("{selector}-fill"))
                .w(relative(level.clamp(0., 1.)))
                .bg(palette.accent),
        )
        .debug_selector(move || selector.to_string())
}

pub(super) fn apply_message(state: ApplyState<'_>, language: Language) -> String {
    let t = |zh, en| language.text(zh, en);
    match state {
        ApplyState::Unknown => t("等待运行时状态", "Waiting for runtime status").into(),
        ApplyState::Pending => t("已保存，待生效", "Saved, waiting to apply").into(),
        ApplyState::Queued => t(
            "等待当前会话结束后生效",
            "Apply queued until the current session ends",
        )
        .into(),
        ApplyState::Loading => t("正在验证设置", "Validating settings").into(),
        ApplyState::Applied => t("已生效", "Settings applied").into(),
        ApplyState::Failed(error) => match error {
            Some(error) => format!("{} · {error}", t("应用失败", "Apply failed")),
            None => t("应用失败", "Apply failed").into(),
        },
    }
}
