use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _,
    Styled as _, Window, div, px,
};
use serde_json::Value;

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
    media_poll: Option<gpui::Task<()>>,
    jobs: Option<Entity<JobsPage>>,
    meetings: Option<Entity<MeetingsPage>>,
    modes: Option<Entity<ModesPage>>,
    review: Option<Entity<ReviewPage>>,
    setup: Option<Entity<SetupPage>>,
    vocabulary: Option<Entity<VocabularyPage>>,
}

#[cfg(test)]
#[gpui::test]
fn mounting_a_page_leaves_hidden_editors_idle(cx: &mut gpui::TestAppContext) {
    use super::{Language, e2e_tests::connected_page};
    use std::{cell::Cell, rc::Rc};

    let (app, cx) = cx.add_window_view(|window, cx| {
        let mut app = connected_page(Tab::Annotation, cx, Default::default());
        app.language = Language::English;
        window.focus(&app.focus_handle);
        app
    });
    cx.simulate_resize(gpui::size(px(1180.), px(980.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("1");
    cx.run_until_parked();
    assert_eq!(app.read_with(cx, |app, _| app.tab), Tab::Overview);
    let notifications = Rc::new(Cell::new(0));
    app.update(cx, |app, cx| {
        let count = notifications.clone();
        cx.observe(app.pages.annotation.as_ref().unwrap(), move |_, _, _| {
            count.set(count.get() + 1);
        })
        .detach();
    });
    cx.simulate_keystrokes("3");
    cx.run_until_parked();
    app.read_with(cx, |app, _| {
        assert_eq!(app.tab, Tab::History);
        assert!(app.pages.history.is_some());
    });
    assert_eq!(notifications.get(), 0, "unrelated page mount");
    cx.simulate_keystrokes("t");
    cx.run_until_parked();
    assert_eq!(
        app.read_with(cx, |app, _| app.theme),
        crate::theme::ThemeMode::Light
    );
    assert_eq!(notifications.get(), 1, "theme change");
}

impl VoicelessApp {
    pub(super) fn render_native_page(
        &mut self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Retained pages already have the window style. Mount only the new page.
        macro_rules! page {
            ($slot:ident, $ty:ident $(, $arg:expr)*) => {{
                let view = self.pages.$slot.get_or_insert_with(|| {
                    cx.new(|cx| {
                        let mut view = $ty::new($($arg,)* cx);
                        view.set_style(p, self.language, cx);
                        view
                    })
                });
                view.clone().into_any_element()
            }};
        }
        if self.tab == Tab::Annotation {
            return page!(annotation, AnnotationPage, p);
        }
        if self.tab == Tab::Hotkeys {
            return self.render_hotkeys(p, window, cx).into_any_element();
        }
        let Some(console) = self.console.clone() else {
            return div().flex().flex_col().gap(px(12.)).child(self.tab.label(self.language))
                .child(self.language.text("无法连接控制台。若控制台已关闭，请在 config.toml 中设置 [console] enabled = true。", "The console is unavailable. If it is disabled, set [console] enabled = true in config.toml."))
                .into_any_element();
        };
        if self.pages.media_poll.is_none()
            && matches!(self.tab, Tab::Jobs | Tab::Meetings | Tab::Review)
        {
            // Retained pages refresh on return. New pages load in their constructors.
            self.refresh_media(true, cx);
            let interval =
                std::time::Duration::from_millis(if self.tab == Tab::Review { 3000 } else { 1200 });
            self.pages.media_poll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(interval).await;
                    if this
                        .update(cx, |app, cx| app.refresh_media(false, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        match self.tab {
            Tab::History => page!(history, HistoryPage, console, p),
            Tab::Setup => page!(setup, SetupPage, console, p, self.runtime.clone()),
            Tab::Engine => page!(engine, EnginePage, console, p, self.runtime.clone()),
            Tab::Vocabulary => page!(vocabulary, VocabularyPage, console, p),
            Tab::Jobs => page!(jobs, JobsPage, console, p),
            Tab::Review => page!(review, ReviewPage, console, p),
            Tab::Diagnostics => page!(diagnostics, DiagnosticsPage, console, p),
            Tab::Meetings => {
                if let Some(view) = &self.pages.meetings {
                    return view.clone().into_any_element();
                }
                let view = cx.new(|cx| {
                    let runtime = self
                        .runtime
                        .borrow()
                        .status
                        .as_ref()
                        .map(|s| s.runtime_id.clone());
                    let mut view = MeetingsPage::new(console, p, runtime, cx);
                    view.set_style(p, self.language, cx);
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
                                app.pages.review = Some(cx.new(|cx| {
                                    let mut view = ReviewPage::new(console, p, cx);
                                    view.set_style(p, app.language, cx);
                                    view
                                }));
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
                    view.set_style(p, self.language, cx);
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
                    view.update(cx, |view, cx| view.set_style(p, language, cx));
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
            modes,
            review,
            setup,
            vocabulary
        );
    }

    fn refresh_media(&self, entering: bool, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Jobs => {
                if let Some(view) = &self.pages.jobs {
                    view.update(cx, JobsPage::poll);
                }
            }
            Tab::Meetings => {
                if let Some(view) = &self.pages.meetings {
                    view.update(cx, |page, cx| page.poll(entering, cx));
                }
            }
            Tab::Review => {
                if let Some(view) = &self.pages.review {
                    view.update(cx, |page, cx| page.poll(entering, cx));
                }
            }
            _ => {}
        }
    }

    pub(super) fn route_leave(&mut self, cx: &mut Context<Self>) {
        self.pages.media_poll = None;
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

    pub(super) fn forward_page_event(&self, event: &Value, replaced: bool, cx: &mut Context<Self>) {
        let kind = event["type"].as_str();
        let config = matches!(kind, None | Some("snapshot" | "engine" | "config-apply"));
        if let Some(view) = &self.pages.setup
            && (config
                || matches!(
                    kind,
                    Some(
                        "state"
                            | "ready"
                            | "paused"
                            | "hotkey"
                            | "phase"
                            | "transcript"
                            | "level"
                            | "finalized"
                            | "cancelled"
                            | "error"
                    )
                ))
        {
            view.update(cx, |page, cx| page.on_runtime(config, replaced, cx));
        }
        if config {
            if let Some(view) = &self.pages.engine {
                view.update(cx, |page, cx| page.on_runtime(kind, cx));
            }
            if let Some(view) = &self.pages.vocabulary {
                let runtime = self.runtime.borrow();
                let report = runtime
                    .status
                    .as_ref()
                    .map(|s| &s.config_apply)
                    .unwrap_or(&Value::Null);
                view.update(cx, |view, cx| view.update_apply(report, cx));
            }
        }
        if matches!(
            kind,
            Some("meeting" | "snapshot" | "config-apply" | "engine")
        ) {
            if let Some(view) = &self.pages.jobs {
                view.update(cx, |page, cx| page.on_event(event, cx));
            }
            if let Some(view) = &self.pages.review {
                view.update(cx, |page, cx| page.on_event(event, cx));
            }
        }
        if matches!(kind, None | Some("snapshot" | "meeting"))
            && let Some(view) = &self.pages.meetings
        {
            let runtime = self.runtime.borrow();
            view.update(cx, |page, cx| {
                page.on_event(
                    event,
                    runtime.status.as_ref().map(|s| s.runtime_id.as_str()),
                    cx,
                )
            });
        }
        if self.tab == Tab::Diagnostics
            && matches!(
                kind,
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
