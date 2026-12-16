use crate::noctalia::{self, Surface};
use gpui::{AppContext as _, prelude::FluentBuilder as _};
use gpui::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use super::{Tab, VoicelessApp};
use crate::{
    theme::Palette,
    ui::{DisplayPreferences, Language, TextChanged, TextInput, button},
};

#[derive(Default)]
pub(super) struct Navigation {
    search: Option<Entity<TextInput>>,
    menu_open: bool,
    display_open: bool,
}

impl VoicelessApp {
    pub(super) fn dismiss_navigation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = self.navigation.search.take().is_some()
            | std::mem::take(&mut self.navigation.menu_open)
            | std::mem::take(&mut self.navigation.display_open);
        if changed {
            window.focus(&self.focus_handle);
            cx.notify();
        }
        changed
    }

    pub(super) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.navigation.search.is_some() {
            self.dismiss_navigation(window, cx);
            return;
        }
        self.navigation.menu_open = false;
        self.navigation.display_open = false;
        let palette = self.palette();
        let hint = self
            .language
            .text("搜索页面或设置", "Search pages and settings");
        let input = cx.new(|cx| TextInput::new("", hint, palette, cx));
        cx.subscribe(&input, |_, _, _: &TextChanged, cx| cx.notify())
            .detach();
        input.read(cx).focus(window);
        self.navigation.search = Some(input);
        cx.notify();
    }

    pub(super) fn search_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(input) = &self.navigation.search else {
            return false;
        };
        let query = input.read(cx).text().to_lowercase();
        if matches_pause_media(&query) {
            self.open_pause_media(window, cx);
        } else if let Some(tab) = Self::search_tabs(&query).next() {
            self.dismiss_navigation(window, cx);
            self.switch_tab(tab, window, cx);
        }
        true
    }

    fn open_pause_media(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_navigation(window, cx);
        self.switch_tab(Tab::Hotkeys, window, cx);
        self.focus_pause_media(window, cx);
    }

    fn search_tabs(query: &str) -> impl Iterator<Item = Tab> {
        Tab::ALL.into_iter().filter(move |tab| {
            query.is_empty()
                || tab.label(Language::Chinese).contains(query)
                || tab.label(Language::English).to_lowercase().contains(query)
                || tab.id_slug().contains(query)
        })
    }

    pub(super) fn remember_display(&mut self, cx: &mut Context<Self>) {
        let prefs = DisplayPreferences {
            light: self.theme == crate::theme::ThemeMode::Light,
            scheme: self.scheme.to_owned(),
            language: self.language,
            reduced_motion: self.reduced_motion,
        };
        if !cfg!(test)
            && let Err(error) = prefs.save()
        {
            self.set_toast(error.to_string(), cx);
        }
        cx.notify();
    }

    pub(super) fn render_compact_navigation(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.))
            .py(px(6.))
            .gap(px(6.))
            .bg(p.sheen(Surface::Rail))
            .child(
                button("compact-nav", self.tab.label(self.language), p).on_click(cx.listener(
                    |app, _, _, cx| {
                        app.navigation.menu_open = !app.navigation.menu_open;
                        app.navigation.display_open = false;
                        cx.notify();
                    },
                )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        button("compact-search", self.language.text("搜索", "Search"), p).on_click(
                            cx.listener(|app, _, window, cx| app.toggle_search(window, cx)),
                        ),
                    )
                    .child(
                        button("compact-display", self.language.text("外观", "Display"), p)
                            .on_click(cx.listener(|app, _, _, cx| app.toggle_display(cx))),
                    ),
            )
    }

    pub(super) fn toggle_display(&mut self, cx: &mut Context<Self>) {
        self.navigation.menu_open = false;
        self.navigation.search = None;
        self.navigation.display_open = !self.navigation.display_open;
        cx.notify();
    }

    pub(super) fn open_console(&mut self, cx: &mut Context<Self>) {
        if let Some(endpoint) = self.console.as_ref().and_then(|console| console.endpoint()) {
            cx.open_url(&endpoint.base);
        } else {
            self.set_toast(
                self.language.text(
                    "控制台不可用，请在 config.toml 中开启 [console] enabled",
                    "Console unavailable. Enable [console] enabled in config.toml.",
                ),
                cx,
            );
        }
    }

    pub(super) fn render_navigation_overlay(
        &self,
        p: Palette,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let search = self.navigation.search.as_ref();
        if search.is_none() && !self.navigation.menu_open && !self.navigation.display_open {
            return None;
        }
        let margin = px(noctalia::PAD);
        let width = px(noctalia::OVERLAY_W).min((viewport.width - margin * 2.).max(px(0.)));
        let top = px(18. + noctalia::CONTROL_H + noctalia::OVERLAY_GAP);
        let height = px(noctalia::OVERLAY_H).min((viewport.height - top - margin).max(px(0.)));
        // Match the centers of the fixed-size controls at the right of the toolbar.
        let center = if viewport.width < px(680.) {
            viewport.width / 2.
        } else {
            viewport.width
                - px(if self.navigation.display_open {
                    228.
                } else {
                    332.
                })
        };
        let left = (center - width / 2.)
            .min(viewport.width - width - margin)
            .max(margin);
        let title = if self.navigation.display_open {
            self.language.text("外观", "Display")
        } else if search.is_some() {
            self.language.text("搜索", "Search")
        } else {
            self.language.text("页面", "Pages")
        };
        let mut panel = div()
            .id("navigation-dialog")
            .debug_selector(|| "navigation-dialog".into())
            .absolute()
            .left(left)
            .top(top)
            .w(width)
            .h(height)
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(noctalia::OVERLAY_PAD_X))
            .py(px(noctalia::OVERLAY_PAD_Y))
            .overflow_y_scroll()
            .map(|d| p.panel(d, Surface::Overlay))
            .on_mouse_down_out(cx.listener(|app, _, window, cx| {
                cx.stop_propagation();
                app.dismiss_navigation(window, cx);
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(16.))
                    .child(title)
                    .child(
                        button("navigation-close", "×", p)
                            .size(px(noctalia::CONTROL_H))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.dismiss_navigation(window, cx);
                            })),
                    ),
            );
        if self.navigation.display_open {
            let language = self.language;
            let mut schemes = div().flex_none().flex().flex_wrap().gap(px(6.));
            for (id, zh) in noctalia::SCHEMES.into_iter().zip(noctalia::SCHEME_LABELS) {
                let selected = id == self.scheme;
                let accent = Palette::for_scheme(self.theme, id).accent;
                let label = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(10.)).rounded_full().bg(accent))
                    .child(language.text(zh, id))
                    .when(selected, |d| {
                        d.debug_selector(move || format!("selected-{id}"))
                    });
                schemes = schemes.child(
                    button(gpui::SharedString::from(format!("scheme-{id}")), label, p)
                        .debug_selector(move || format!("scheme-{id}"))
                        .w(px(148.))
                        .h(px(noctalia::CONTROL_H))
                        .when(selected, |d| d.bg(p.accent_dim).border_color(p.accent))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.scheme = id;
                            app.update_page_style(cx);
                            app.remember_display(cx);
                            window.refresh();
                        })),
                );
            }
            panel = panel
                .child(schemes)
                .child(
                    button(
                        "display-theme",
                        self.language.text("切换明暗主题", "Switch theme"),
                        p,
                    )
                    .debug_selector(|| "display-theme".into())
                    .on_click(cx.listener(|app, _, window, cx| app.toggle_theme(window, cx))),
                )
                .child(
                    button(
                        "display-language",
                        self.language.text("Switch to English", "切换到简体中文"),
                        p,
                    )
                    .debug_selector(move || format!("language-option-{language:?}"))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.language = match app.language {
                            Language::Chinese => Language::English,
                            Language::English => Language::Chinese,
                        };
                        app.update_page_style(cx);
                        app.remember_display(cx);
                    })),
                )
                .child(
                    button(
                        "display-motion",
                        if self.reduced_motion {
                            self.language.text("恢复动画", "Enable motion")
                        } else {
                            self.language.text("减少动画", "Reduce motion")
                        },
                        p,
                    )
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.reduced_motion = !app.reduced_motion;
                        app.remember_display(cx);
                    })),
                );
        } else {
            let query = search
                .map(|input| input.read(cx).text().to_lowercase())
                .unwrap_or_default();
            if let Some(input) = search {
                panel = panel.child(div().flex_none().child(input.clone()));
                if matches_pause_media(&query) {
                    panel = panel.child(
                        button(
                            "search-pause-media",
                            self.language
                                .text("录音时暂停播放", "Pause playback while recording"),
                            p,
                        )
                        .on_click(
                            cx.listener(|app, _, window, cx| app.open_pause_media(window, cx)),
                        ),
                    );
                }
            }
            for tab in Self::search_tabs(&query) {
                panel = panel.child(
                    button(tab.id_slug(), tab.label(self.language), p)
                        .flex_none()
                        .h(px(noctalia::CONTROL_H))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.dismiss_navigation(window, cx);
                            app.switch_tab(tab, window, cx);
                        })),
                );
            }
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::rgba(0x00000082))
                .child(panel),
        )
    }
}

fn matches_pause_media(query: &str) -> bool {
    !query.is_empty()
        && ("录音时暂停播放".contains(query) || "pause playback while recording".contains(query))
}
