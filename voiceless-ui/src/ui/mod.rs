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

pub fn button(
    id: impl Into<ElementId>,
    label: impl IntoElement,
    palette: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.))
        .tab_index(0)
        .py(px(6.))
        .rounded_full()
        .text_size(px(13.))
        .text_color(palette.text)
        .bg(palette.card_2)
        .hover(move |style| style.bg(palette.card_hover))
        .cursor_pointer()
        .child(label)
}

pub(super) fn page_heading(title: &'static str, palette: Palette) -> Div {
    div()
        .text_size(px(22.))
        .font_weight(FontWeight::BOLD)
        .text_color(palette.text)
        .child(title)
}

pub(super) fn column() -> Div {
    div().flex().flex_col().min_w_0().gap(px(8.))
}

pub(super) fn actions() -> Div {
    div().flex().items_center().flex_wrap().gap(px(6.))
}

pub(super) fn section(label: impl Into<SharedString>, p: Palette) -> Div {
    column()
        .p(px(12.))
        .rounded_lg()
        .bg(p.card)
        .child(div().text_size(px(16.)).child(label.into()))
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
    label: impl Into<SharedString>,
    enabled: bool,
    cx: &mut Context<T>,
    run: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> Stateful<Div> {
    button(id, label.into(), p)
        .min_w_0()
        .max_w(gpui::relative(1.))
        .border_1()
        .border_color(p.edge)
        .opacity(if enabled { 1. } else { 0.5 })
        .when(enabled, |button| {
            button
                .tab_index(0)
                .focus(move |style| style.border_color(p.accent))
                .on_click(cx.listener(move |page, _, window, cx| run(page, window, cx)))
        })
}
