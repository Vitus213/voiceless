use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _,
    Styled as _, Window, div, px,
};
use serde_json::{Value, json};

use super::{Tab, VoicelessApp};
use crate::{
    pages::{
        annotation::AnnotationPage,
        diagnostics::DiagnosticsPage,
        engine::EnginePage,
        history::HistoryPage,
        jobs::JobsPage,
        meetings::{MeetingsPage, ReviewRequested},
        modes::{ModesChanged, ModesPage},
        review::ReviewPage,
        setup::SetupPage,
        vocabulary::VocabularyPage,
    },
    theme::Palette,
};

#[derive(Default)]
pub(super) struct PageViews {
    annotation: Option<Entity<AnnotationPage>>,
    diagnostics: Option<Entity<DiagnosticsPage>>,
    engine: Option<Entity<EnginePage>>,
    history: Option<Entity<HistoryPage>>,
    jobs: Option<Entity<JobsPage>>,
    meetings: Option<Entity<MeetingsPage>>,
    modes: Option<Entity<ModesPage>>,
    review: Option<Entity<ReviewPage>>,
    setup: Option<Entity<SetupPage>>,
    vocabulary: Option<Entity<VocabularyPage>>,
}

impl VoicelessApp {
    pub(super) fn render_native_page(
        &mut self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.tab == Tab::Annotation {
            let view = self.pages.annotation.get_or_insert_with(|| {
                cx.new(|cx| {
                    let mut view = AnnotationPage::new(p, cx);
                    view.set_language(self.language, cx);
                    view
                })
            });
            return view.clone().into_any_element();
        }
        if self.tab == Tab::Hotkeys {
            return self.render_hotkeys(p, window, cx).into_any_element();
        }
        let Some(console) = self.console.clone() else {
            return div().flex().flex_col().gap(px(12.)).child(self.tab.label(self.language))
                .child(self.language.text("无法连接控制台。若控制台已关闭，请在 config.toml 中设置 [console] enabled = true。", "The console is unavailable. If it is disabled, set [console] enabled = true in config.toml."))
                .into_any_element();
        };
        // Mount each page on first visit. Its draft and selection live with
        // the window across navigation, including a daemon token rotation.
        let snapshot = || {
            self.runtime.status.as_ref().map(|status| {
            json!({"type": "snapshot", "status": status, "default_mode": self.runtime.default_mode})
        }).unwrap_or_default()
        };
        let language = self.language;
        macro_rules! page {
            ($slot:ident, $ty:ident $(, $configure:expr)?) => {{
                if let Some(view) = &self.pages.$slot {
                    view.clone().into_any_element()
                } else {
                    let view = cx.new(|cx| {
                        let view = $ty::new(console, p, cx);
                        $(let view = {
                            let mut view = view;
                            ($configure)(&mut view, &snapshot(), cx);
                            view
                        };)?
                        view
                    });
                    self.pages.$slot = Some(view.clone());
                    self.update_page_style(cx);
                    view.into_any_element()
                }
            }};
        }
        match self.tab {
            Tab::History => page!(history, HistoryPage),
            Tab::Setup => page!(setup, SetupPage, SetupPage::on_event),
            Tab::Engine => page!(engine, EnginePage, EnginePage::on_event),
            Tab::Vocabulary => page!(vocabulary, VocabularyPage),
            Tab::Jobs => page!(jobs, JobsPage, JobsPage::on_event),
            Tab::Review => page!(review, ReviewPage, ReviewPage::on_event),
            Tab::Diagnostics => page!(diagnostics, DiagnosticsPage),
            Tab::Meetings => {
                if let Some(view) = &self.pages.meetings {
                    return view.clone().into_any_element();
                }
                let view = cx.new(|cx| {
                    let mut view = MeetingsPage::new(console.clone(), p, cx);
                    view.set_language(language, cx);
                    view.on_event(&snapshot(), cx);
                    view
                });
                cx.subscribe_in(
                    &view,
                    window,
                    |app, meetings, _: &ReviewRequested, window, cx| {
                        let id = meetings.update(cx, |view, _| view.take_review_id());
                        if let Some(id) = id {
                            app.switch_tab(Tab::Review, window, cx);
                            // The review route also supports direct entry. Create
                            // its view now so it can open the selected meeting.
                            if app.pages.review.is_none()
                                && let Some(console) = app.console.clone()
                            {
                                let p = Palette::for_mode(app.theme);
                                app.pages.review =
                                    Some(cx.new(|cx| ReviewPage::new(console, p, cx)));
                                app.update_page_style(cx);
                            }
                            if let Some(review) = &app.pages.review {
                                review.update(cx, |view, cx| view.open_meeting(id, cx));
                            }
                        }
                    },
                )
                .detach();
                self.pages.meetings = Some(view.clone());
                view.into_any_element()
            }
            Tab::Modes => {
                if let Some(view) = &self.pages.modes {
                    return view.clone().into_any_element();
                }
                let view = cx.new(|cx| {
                    let mut view = ModesPage::new(console, p, cx);
                    view.set_language(language);
                    view
                });
                cx.subscribe(&view, |app, _, _: &ModesChanged, cx| {
                    app.refresh_modes(cx);
                    if let Some(view) = &app.pages.vocabulary {
                        view.update(cx, |view, cx| view.refresh_modes(cx));
                    }
                })
                .detach();
                self.pages.modes = Some(view.clone());
                view.into_any_element()
            }
            _ => unreachable!("route handled by desktop window"),
        }
    }

    pub(super) fn update_page_style(&self, cx: &mut Context<Self>) {
        let p = Palette::for_mode(self.theme);
        let language = self.language;
        macro_rules! theme {
            ($($slot:ident),*) => {$({
                if let Some(view) = &self.pages.$slot {
                    view.update(cx, |view, cx| {
                        view.set_palette(p, cx);
                        view.set_language(language, cx);
                    });
                }
            })*};
        }
        theme!(
            annotation,
            diagnostics,
            engine,
            history,
            jobs,
            meetings,
            review,
            setup
        );
        if let Some(view) = &self.pages.vocabulary {
            view.update(cx, |view, cx| {
                view.set_palette(p);
                view.set_language(language);
                cx.notify();
            });
        }
        if let Some(view) = &self.pages.modes {
            view.update(cx, |view, cx| {
                view.set_palette(p);
                view.set_language(language);
                cx.notify();
            });
        }
    }

    pub(super) fn route_leave(&mut self, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Hotkeys => self.deactivate_hotkey_page(cx),
            Tab::History => {
                if let Some(view) = &self.pages.history {
                    view.update(cx, |view, cx| view.stop_audio(cx));
                }
            }
            Tab::Review => {
                if let Some(view) = &self.pages.review {
                    view.update(cx, |view, cx| view.stop_audio(cx));
                }
            }
            Tab::Setup => {
                if let Some(view) = &self.pages.setup {
                    view.update(cx, |view, cx| view.on_leave(cx));
                }
            }
            _ => {}
        }
    }

    pub(super) fn route_enter(&self, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Setup => {
                if let Some(view) = &self.pages.setup {
                    view.update(cx, SetupPage::refresh);
                }
            }
            Tab::Engine => {
                if let Some(view) = &self.pages.engine {
                    view.update(cx, EnginePage::refresh);
                }
            }
            Tab::Vocabulary => {
                if let Some(view) = &self.pages.vocabulary {
                    view.update(cx, VocabularyPage::reload);
                }
            }
            Tab::Modes => {
                if let Some(view) = &self.pages.modes {
                    view.update(cx, ModesPage::reload);
                }
            }
            _ => {}
        }
    }

    pub(super) fn uses_page_event(&self, kind: Option<&str>) -> bool {
        match kind {
            Some("log" | "output") => false,
            None | Some("snapshot" | "engine" | "config-apply") => true,
            Some("meeting") => {
                self.pages.meetings.is_some()
                    || self.pages.review.is_some()
                    || self.pages.jobs.is_some()
            }
            Some("state" | "backend-selected" | "devices-loaded" | "error")
                if self.tab == Tab::Diagnostics =>
            {
                true
            }
            _ => self.pages.setup.is_some(),
        }
    }

    pub(super) fn forward_page_event(&self, event: &Value, cx: &mut Context<Self>) {
        macro_rules! stream {
            ($($slot:ident),*) => {$({
                if let Some(view) = &self.pages.$slot {
                    view.update(cx, |view, cx| view.on_event(event, cx));
                }
            })*};
        }
        stream!(jobs, meetings, review, setup, engine);
        if matches!(
            event["type"].as_str(),
            Some("snapshot" | "config-apply" | "engine")
        ) || event.is_null()
        {
            let report = self
                .runtime
                .status
                .as_ref()
                .map(|status| &status.config_apply)
                .unwrap_or(&Value::Null);
            if let Some(view) = &self.pages.vocabulary {
                view.update(cx, |view, cx| view.update_apply(report, cx));
            }
        }
        if self.tab == Tab::Diagnostics
            && matches!(
                event["type"].as_str(),
                Some(
                    "snapshot"
                        | "engine"
                        | "state"
                        | "backend-selected"
                        | "devices-loaded"
                        | "error"
                )
            )
            && let Some(view) = &self.pages.diagnostics
        {
            view.update(cx, |view, cx| view.refresh_status(cx));
        }
    }
}
