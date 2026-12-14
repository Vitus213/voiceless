use gpui::AppContext as _;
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
        let palette = Palette::for_mode(self.theme);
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
            language: self.language,
            reduced_motion: self.reduced_motion,
        };
        if let Err(error) = prefs.save() {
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
            .bg(p.sidebar)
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
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let search = self.navigation.search.as_ref();
        if search.is_none() && !self.navigation.menu_open && !self.navigation.display_open {
            return None;
        }
        let mut panel = div()
            .id("navigation-dialog")
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(16.))
            .max_w(px(480.))
            .w_full()
            .max_h(px(420.))
            .overflow_y_scroll()
            .bg(p.card)
            .border_1()
            .border_color(p.edge)
            .rounded(px(20.))
            .child(div().flex().justify_end().child(
                button("navigation-close", self.language.text("关闭", "Close"), p).on_click(
                    cx.listener(|app, _, window, cx| {
                        app.dismiss_navigation(window, cx);
                    }),
                ),
            ));
        if self.navigation.display_open {
            let language = self.language;
            panel = panel
                .child(
                    div()
                        .text_size(px(16.))
                        .child(self.language.text("外观", "Display")),
                )
                .child(
                    button(
                        "display-theme",
                        self.language.text("切换明暗主题", "Switch theme"),
                        p,
                    )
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
                panel = panel.child(input.clone());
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
                panel = panel.child(button(tab.id_slug(), tab.label(self.language), p).on_click(
                    cx.listener(move |app, _, window, cx| {
                        app.dismiss_navigation(window, cx);
                        app.switch_tab(tab, window, cx);
                    }),
                ));
            }
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000066))
                .flex()
                .justify_center()
                .items_start()
                .p(px(16.))
                .child(panel),
        )
    }
}

fn matches_pause_media(query: &str) -> bool {
    !query.is_empty()
        && ("录音时暂停播放".contains(query) || "pause playback while recording".contains(query))
}
