pub(crate) mod files;
mod i18n;
pub mod input;
pub use i18n::{DisplayPreferences, Language};
pub use input::{TextChanged, TextInput};

use gpui::{
    Context, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::theme::Palette;

/// Borrow only the visible prefix, keeping combining marks with their base.
pub(crate) fn grapheme_prefix(text: &str, limit: usize) -> &str {
    use unicode_segmentation::UnicodeSegmentation;
    if text.len() <= limit {
        return text;
    }
    text.grapheme_indices(true)
        .nth(limit)
        .map_or(text, |(end, _)| &text[..end])
}

/// Run blocking work away from the window. A closed page drops the reply.
pub(super) fn request<P: 'static, R: Send + 'static>(
    cx: &mut Context<P>,
    work: impl FnOnce() -> R + Send + 'static,
    done: impl FnOnce(&mut P, R, &mut Context<P>) + 'static,
) {
    let task = cx.background_executor().spawn(async move { work() });
    cx.spawn(async move |page, cx| {
        let result = task.await;
        let _ = page.update(cx, |page, cx| {
            done(page, result, cx);
            cx.notify();
        });
    })
    .detach();
}

pub fn button(id: impl Into<ElementId>, label: impl IntoElement, p: Palette) -> Stateful<Div> {
    action(id, label, true, p)
}

fn action(
    id: impl Into<ElementId>,
    label: impl IntoElement,
    enabled: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .min_w_0()
        .max_w(gpui::relative(1.))
        .px(px(12.))
        .py(px(6.))
        .rounded_full()
        .text_size(px(13.))
        .text_color(if enabled { p.text } else { p.muted })
        .bg(p.card_2)
        .when(enabled, |button| {
            button
                .tab_index(0)
                .cursor_pointer()
                .hover(move |style| style.bg(p.card_hover))
                .focus(move |style| style.bg(p.accent_dim).shadow_sm())
        })
        .child(label)
}

pub(super) fn page_heading(title: &'static str, palette: Palette) -> Div {
    div()
        .text_size(px(22.))
        .font_weight(FontWeight::BOLD)
        .text_color(palette.text)
        .child(title)
}

/// A percentage width can give GPUI a zero-width first pass inside a scroll
/// view. It then reuses wrapped label sizes when measuring flex children.
pub(super) fn page_column(available: gpui::Pixels) -> Div {
    div()
        .debug_selector(|| "page-column".into())
        .w(available.clamp(px(0.), px(1080.)))
        .flex_1()
        .flex()
        .flex_col()
        .mx_auto()
}

pub(super) fn column() -> Div {
    div().flex().flex_col().min_w_0().gap(px(8.))
}

pub(super) fn actions() -> Div {
    div()
        .min_w_0()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(8.))
}

pub(super) fn card(p: Palette) -> Div {
    column()
        .p(px(14.))
        .rounded(px(14.))
        .bg(p.card)
        .border_1()
        .border_color(p.edge)
}

pub(super) fn section_title(label: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text)
        .child(label.into())
}

pub(super) fn section(label: impl Into<SharedString>, p: Palette) -> Div {
    card(p).child(section_title(label, p))
}

pub(super) fn field(label: impl Into<SharedString>, control: impl IntoElement, p: Palette) -> Div {
    column()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(13.))
                .text_color(p.muted)
                .child(label.into()),
        )
        .child(control)
}

pub(super) fn page_action<T: 'static>(
    p: Palette,
    id: impl Into<ElementId>,
    label: impl IntoElement,
    enabled: bool,
    cx: &Context<T>,
    run: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> Stateful<Div> {
    action(id, label, enabled, p).when(enabled, |button| {
        button.on_click(cx.listener(move |page, _, window, cx| run(page, window, cx)))
    })
}

pub(super) struct PageActions<'a, 'b, T: 'static> {
    pub palette: Palette,
    pub cx: &'a Context<'b, T>,
}

impl<T: 'static> PageActions<'_, '_, T> {
    pub fn button(
        &self,
        id: impl Into<SharedString>,
        label: impl IntoElement,
        enabled: bool,
        run: impl Fn(&mut T, &mut Context<T>) + 'static,
    ) -> Stateful<Div> {
        let id = id.into();
        page_action(
            self.palette,
            id.clone(),
            label,
            enabled,
            self.cx,
            move |page, _, cx| run(page, cx),
        )
        .debug_selector(move || id.to_string())
    }

    pub fn choice(
        &self,
        id: impl Into<SharedString>,
        label: &str,
        selected: bool,
        editable: bool,
        run: impl Fn(&mut T, &mut Context<T>) + 'static,
    ) -> Stateful<Div> {
        let label = if selected {
            format!("✓ {label}")
        } else {
            label.to_owned()
        };
        self.button(id, label, editable && !selected, run)
    }
}

pub(super) struct PageRange {
    pub indices: std::ops::Range<usize>,
    total: usize,
    size: usize,
}

impl PageRange {
    pub fn new(total: usize, offset: usize, size: usize) -> Self {
        let mut page = Self {
            indices: 0..0,
            total,
            size,
        };
        page.seek(offset);
        page
    }

    pub fn seek(&mut self, offset: usize) {
        let start = offset.min(self.total.saturating_sub(1)) / self.size * self.size;
        self.indices = start..(start + self.size).min(self.total);
    }

    pub fn controls<T: 'static>(
        &self,
        prefix: &'static str,
        l: Language,
        p: Palette,
        cx: &Context<T>,
        show: fn(&mut T, usize, &mut Context<T>),
    ) -> Option<Div> {
        if self.total <= self.size {
            return None;
        }
        let (start, end) = (self.indices.start, self.indices.end);
        let nav = |key, label: &'static str, offset, enabled| {
            let id = SharedString::from(format!("{prefix}-{key}"));
            page_action(p, id.clone(), label, enabled, cx, move |page, _, cx| {
                show(page, offset, cx);
            })
            .debug_selector(move || id.to_string())
        };
        Some(
            actions()
                .child(nav("first", l.text("首页", "First"), 0, start > 0))
                .child(nav(
                    "previous",
                    l.text("上一页", "Previous"),
                    start.saturating_sub(self.size),
                    start > 0,
                ))
                .child(format!("{}–{end} / {}", start + 1, self.total))
                .child(nav("next", l.text("下一页", "Next"), end, end < self.total))
                .child(nav(
                    "last",
                    l.text("末页", "Last"),
                    (self.total - 1) / self.size * self.size,
                    end < self.total,
                )),
        )
    }
}

/// Compare the masked values from one revision with the unsaved local draft.
pub(super) fn config_conflict<T: crate::app::ConfigEditor + 'static>(
    draft: &crate::app::config::ConfigDraft,
    l: Language,
    p: Palette,
    ids: [&'static str; 2],
    editable: bool,
    cx: &Context<T>,
    resolve: fn(&mut T, crate::app::config::ConflictResolution, &mut Context<T>),
) -> Option<Div> {
    use crate::app::config::ConflictResolution::{Overwrite, UseCurrent};
    use crate::app::config::ConflictReview;

    let conflict = draft.conflict()?;
    let review = conflict.review(draft);
    let range = PageRange::new(review.total, review.offset, ConflictReview::SIZE);
    let display = |value: &Option<String>, secret| match secret {
        Some(true) => l.text("已设置", "Set").to_owned(),
        Some(false) => l.text("未设置", "Unset").to_owned(),
        None => value
            .as_deref()
            .unwrap_or(l.text("无", "Absent"))
            .to_owned(),
    };
    let choice = |id: &'static str, label: &'static str, resolution| {
        page_action(p, id, label, editable, cx, move |page, _, cx| {
            resolve(page, resolution, cx)
        })
        .debug_selector(move || id.to_owned())
    };
    Some(
        column()
            .child(
                div()
                    .text_color(p.amber)
                    .child(l.text("设置已在其他入口修改", "Settings changed elsewhere")),
            )
            .children(range.controls("conflicts", l, p, cx, |page, offset, cx| {
                if let Some(draft) = page.config_mut() {
                    draft.show_conflicts(offset);
                    cx.notify();
                }
            }))
            .children(review.rows.iter().map(|(path, current, edited)| {
                let current = display(current, conflict.secret_is_set(path));
                let edited = display(edited, draft.secret_is_set(path));
                column().child(path.clone()).child(
                    actions()
                        .child(field(l.text("当前值", "Current value"), current, p))
                        .child(field(l.text("修改值", "Your edit"), edited, p)),
                )
            }))
            .child(
                actions()
                    .child(choice(
                        ids[0],
                        l.text("采用当前值", "Use current values"),
                        UseCurrent,
                    ))
                    .child(choice(
                        ids[1],
                        l.text("确认覆盖", "Confirm overwrite"),
                        Overwrite,
                    )),
            ),
    )
}
