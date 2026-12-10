use std::path::Path;

use gpui::{
    AppContext as _, Context, Div, Entity, ParentElement as _, Render, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::api::client::{ApiError, ConsoleClient};
use crate::app::config::{ApplyState, ConfigDraft, ConflictResolution, SaveOutcome, SaveRequest};
use crate::platform::{pick_files, save_file};
use crate::theme::Palette;
use crate::ui::input::{TextChanged, TextInput};
use crate::ui::{Language, actions, column, field, page_action, section};

use super::modes::{Mode, compare_setting, decode, load_modes, read_local_file};

const TEXT_KEYS: [&str; 7] = [
    "hotwords",
    "replacements",
    "rules",
    "scopes",
    "remove_fillers",
    "strip_trailing_period",
    "hotword_threshold",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Terms {
    hotwords: Vec<String>,
    replacements: Vec<Replacement>,
    rules: Vec<RegexRule>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Replacement {
    from: String,
    to: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct RegexRule {
    pattern: String,
    replace: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Scope {
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct ScopedTerms {
    #[serde(flatten)]
    scope: Scope,
    terms: Terms,
}

#[derive(Deserialize)]
struct Collision {
    kind: String,
    key: String,
}

#[derive(Deserialize)]
struct MergeReport {
    added: usize,
    duplicates: usize,
    conflicts: Vec<Collision>,
}

#[derive(Deserialize)]
struct MergePreview {
    terms: Terms,
    report: MergeReport,
}

#[derive(Deserialize)]
struct SamplePreview {
    text: String,
    recognition_bias: Option<bool>,
    backend: String,
    model: Option<String>,
}

struct MergeRequest {
    scope: Scope,
    base: Terms,
    incoming: Value,
}

impl MergeRequest {
    fn fetch(&self, console: &ConsoleClient) -> Result<MergePreview, ApiError> {
        decode(console.post(
            "/api/text/vocabulary/merge",
            Some(&json!({
                "base": self.base, "incoming": self.incoming
            })),
        )?)
    }
}

struct VocabularyDraft {
    config: ConfigDraft,
    selected: Scope,
    import: Option<MergePreview>,
}

impl VocabularyDraft {
    fn new(config: ConfigDraft) -> Self {
        Self {
            config,
            selected: Scope::default(),
            import: None,
        }
    }

    fn value(&self, path: &str) -> &Value {
        self.config.value(path).unwrap_or(&Value::Null)
    }

    fn section(&self, keys: &[&str]) -> Value {
        Value::Object(
            keys.iter()
                .filter_map(|&key| {
                    self.config
                        .value(&format!("text.{key}"))
                        .map(|value| (key.to_owned(), value.clone()))
                })
                .collect::<Map<_, _>>(),
        )
    }

    fn scopes(&self) -> Vec<ScopedTerms> {
        Vec::deserialize(self.value("text.scopes")).unwrap_or_default()
    }

    fn terms(&self) -> Terms {
        if self.selected == Scope::default() {
            return Terms {
                hotwords: Vec::deserialize(self.value("text.hotwords")).unwrap_or_default(),
                replacements: Vec::deserialize(self.value("text.replacements")).unwrap_or_default(),
                rules: Vec::deserialize(self.value("text.rules")).unwrap_or_default(),
            };
        }
        self.value("text.scopes")
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| {
                item["mode"].as_str() == self.selected.mode.as_deref()
                    && item["project"].as_str() == self.selected.project.as_deref()
            })
            .and_then(|item| Terms::deserialize(&item["terms"]).ok())
            .unwrap_or_default()
    }

    fn replace_terms(&mut self, terms: Terms) {
        self.import = None;
        if self.selected == Scope::default() {
            self.config.edit("text.hotwords", json!(terms.hotwords));
            self.config
                .edit("text.replacements", json!(terms.replacements));
            self.config.edit("text.rules", json!(terms.rules));
        } else {
            let mut scopes = self.scopes();
            if let Some(item) = scopes.iter_mut().find(|item| item.scope == self.selected) {
                item.terms = terms;
                self.config.edit("text.scopes", json!(scopes));
            }
        }
    }

    fn select(&mut self, scope: Scope) {
        self.import = None;
        self.selected = scope;
    }

    fn add_scope(&mut self, scope: Scope) {
        let mut scopes = self.scopes();
        if scope != Scope::default() && !scopes.iter().any(|item| item.scope == scope) {
            scopes.push(ScopedTerms {
                scope: scope.clone(),
                terms: Terms::default(),
            });
            self.config.edit("text.scopes", json!(scopes));
        }
        self.select(scope);
    }

    fn remove_scope(&mut self) {
        let mut scopes = self.scopes();
        scopes.retain(|item| item.scope != self.selected);
        self.config.edit("text.scopes", json!(scopes));
        self.select(Scope::default());
    }

    fn prepare_import(&self, incoming: Value) -> MergeRequest {
        MergeRequest {
            scope: self.selected.clone(),
            base: self.terms(),
            incoming,
        }
    }

    fn stage_import(&mut self, request: MergeRequest, preview: MergePreview) -> bool {
        if self.selected != request.scope || self.terms() != request.base {
            return false;
        }
        self.import = Some(preview);
        true
    }

    fn confirm_import(&mut self) -> bool {
        let Some(preview) = self.import.take() else {
            return false;
        };
        self.replace_terms(preview.terms);
        true
    }

    fn begin_save(&mut self) -> Option<SaveRequest> {
        if self.import.is_some() {
            return None;
        }
        self.config.begin_save()
    }
}

#[derive(Clone, Copy)]
enum TermField {
    Hotword,
    From,
    To,
    Pattern,
    Replace,
}

impl TermField {
    fn change(self, terms: &mut Terms, index: usize, text: String) {
        let value = match self {
            Self::Hotword => terms.hotwords.get_mut(index),
            Self::From => terms.replacements.get_mut(index).map(|item| &mut item.from),
            Self::To => terms.replacements.get_mut(index).map(|item| &mut item.to),
            Self::Pattern => terms.rules.get_mut(index).map(|item| &mut item.pattern),
            Self::Replace => terms.rules.get_mut(index).map(|item| &mut item.replace),
        };
        if let Some(value) = value {
            *value = text;
        }
    }
}

#[derive(Clone, Copy)]
enum TermList {
    Hotwords,
    Replacements,
    Rules,
}

impl TermList {
    fn change(self, terms: &mut Terms, removal: Option<usize>) {
        fn modify<T: Default>(items: &mut Vec<T>, removal: Option<usize>) {
            match removal {
                Some(index) if index < items.len() => {
                    items.remove(index);
                }
                Some(_) => {}
                None => items.push(T::default()),
            }
        }
        match self {
            Self::Hotwords => modify(&mut terms.hotwords, removal),
            Self::Replacements => modify(&mut terms.replacements, removal),
            Self::Rules => modify(&mut terms.rules, removal),
        }
    }
}

#[derive(Default)]
struct TermInputs {
    hotwords: Vec<Entity<TextInput>>,
    replacements: Vec<[Entity<TextInput>; 2]>,
    rules: Vec<[Entity<TextInput>; 2]>,
}

impl TermInputs {
    fn iter(&self) -> impl Iterator<Item = &Entity<TextInput>> {
        self.hotwords
            .iter()
            .chain(self.replacements.iter().flatten())
            .chain(self.rules.iter().flatten())
    }
}

pub struct VocabularyPage {
    console: ConsoleClient,
    palette: Palette,
    language: Language,
    mode_list: Vec<Mode>,
    loading: bool,
    loading_modes: bool,
    error: Option<String>,
    mode_error: Option<String>,
    saved: bool,
    exported: bool,
    draft: Option<VocabularyDraft>,
    entries: TermInputs,
    threshold: Entity<TextInput>,
    threshold_invalid: bool,
    project: Entity<TextInput>,
    editing_scope: bool,
    scope_mode: Option<String>,
    sample: Entity<TextInput>,
    preview: Option<Result<SamplePreview, ApiError>>,
    preview_generation: u64,
    preview_pending: bool,
    importing: bool,
    applying: bool,
    apply_sent: bool,
    apply_report: Value,
    palette_changed: bool,
}

impl VocabularyPage {
    pub fn new(console: ConsoleClient, palette: Palette, cx: &mut Context<Self>) -> Self {
        let sample = cx.new(|cx| TextInput::new("", "", palette, cx).multiline(true));
        let project = cx.new(|cx| TextInput::new("", "", palette, cx));
        let threshold = cx.new(|cx| TextInput::new("", "0.5–1.0", palette, cx));
        cx.subscribe(&sample, |page, _, _: &TextChanged, cx| {
            page.invalidate_preview();
            cx.notify();
        })
        .detach();
        cx.subscribe(&threshold, |page, input, _: &TextChanged, cx| {
            let value = input
                .read(cx)
                .text()
                .parse::<f32>()
                .ok()
                .filter(|n| (0.5..=1.0).contains(n));
            page.threshold_invalid = value.is_none();
            if let (Some(draft), Some(value)) = (page.draft.as_mut(), value) {
                draft.config.edit("text.hotword_threshold", json!(value));
            }
            page.invalidate_preview();
            cx.notify();
        })
        .detach();
        cx.subscribe(&project, |_, _, _: &TextChanged, cx| cx.notify())
            .detach();
        let mut page = Self {
            console,
            palette,
            language: Language::Chinese,
            mode_list: Vec::new(),
            loading: false,
            loading_modes: false,
            error: None,
            mode_error: None,
            saved: false,
            exported: false,
            draft: None,
            entries: TermInputs::default(),
            threshold,
            threshold_invalid: false,
            project,
            editing_scope: false,
            scope_mode: None,
            sample,
            preview: None,
            preview_generation: 0,
            preview_pending: false,
            importing: false,
            applying: false,
            apply_sent: false,
            apply_report: Value::Null,
            palette_changed: false,
        };
        page.reload(cx);
        page
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        self.palette_changed = true;
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.editing_scope
            || self.threshold_invalid
            || self.importing
            || self.draft.as_ref().is_some_and(|draft| {
                draft.config.is_dirty() || draft.config.is_saving() || draft.import.is_some()
            })
    }

    pub fn update_apply(&mut self, report: &Value, cx: &mut Context<Self>) {
        if self.apply_report == *report {
            return;
        }
        self.apply_report = report.clone();
        if let Some(draft) = &mut self.draft {
            draft.config.update_apply(report);
        }
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.refresh_modes(cx);
        if !self.has_unsaved_changes() {
            self.load_config(cx);
        }
    }

    pub fn refresh_modes(&mut self, cx: &mut Context<Self>) {
        if self.loading_modes {
            return;
        }
        self.loading_modes = true;
        let console = self.console.clone();
        let fetch = cx.background_spawn(async move { load_modes(&console) });
        cx.spawn(async move |this, cx| {
            let answer = fetch.await;
            let _ = this.update(cx, |page, cx| {
                page.loading_modes = false;
                match answer {
                    Ok(modes) => {
                        page.mode_list = modes;
                        page.mode_error = None;
                    }
                    Err(error) => page.mode_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_config(&mut self, cx: &mut Context<Self>) {
        if self.loading
            || self.importing
            || self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.config.is_saving())
        {
            return;
        }
        self.loading = true;
        self.error = None;
        let console = self.console.clone();
        let fetch = cx.background_spawn(async move { console.get("/api/config") });
        cx.spawn(async move |this, cx| {
            let answer = fetch.await;
            let _ = this.update(cx, |page, cx| {
                page.loading = false;
                match answer {
                    Ok(response) => {
                        if let Some(mut config) = ConfigDraft::from_config(response) {
                            config.update_apply(&page.apply_report);
                            let mut draft = VocabularyDraft::new(config);
                            if let Some(previous) = &page.draft {
                                draft.selected.clone_from(&previous.selected);
                            }
                            page.draft = Some(draft);
                            page.saved = false;
                            page.rebuild(cx);
                        } else {
                            page.error = Some(page.invalid_response().to_owned());
                        }
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn invalid_response(&self) -> &'static str {
        self.language
            .text("设置接口返回无效数据", "Invalid settings response")
    }

    fn invalidate_preview(&mut self) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.preview_pending = false;
        self.preview = None;
    }

    fn term_input(
        &self,
        label: TermField,
        index: usize,
        value: String,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let input = cx.new(|cx| TextInput::new(value, "", self.palette, cx));
        cx.subscribe(&input, move |page, input, _: &TextChanged, cx| {
            if let Some(draft) = &mut page.draft {
                let mut terms = draft.terms();
                label.change(&mut terms, index, input.read(cx).text().to_owned());
                draft.replace_terms(terms);
                page.saved = false;
                page.invalidate_preview();
                cx.notify();
            }
        })
        .detach();
        input
    }

    fn rebuild_entries(&mut self, cx: &mut Context<Self>) {
        let terms = self
            .draft
            .as_ref()
            .map(VocabularyDraft::terms)
            .unwrap_or_default();
        self.entries = TermInputs {
            hotwords: terms
                .hotwords
                .into_iter()
                .enumerate()
                .map(|(i, text)| self.term_input(TermField::Hotword, i, text, cx))
                .collect(),
            replacements: terms
                .replacements
                .into_iter()
                .enumerate()
                .map(|(i, item)| {
                    [
                        self.term_input(TermField::From, i, item.from, cx),
                        self.term_input(TermField::To, i, item.to, cx),
                    ]
                })
                .collect(),
            rules: terms
                .rules
                .into_iter()
                .enumerate()
                .map(|(i, item)| {
                    [
                        self.term_input(TermField::Pattern, i, item.pattern, cx),
                        self.term_input(TermField::Replace, i, item.replace, cx),
                    ]
                })
                .collect(),
        };
        self.invalidate_preview();
        cx.notify();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            if draft.selected != Scope::default()
                && !draft
                    .scopes()
                    .iter()
                    .any(|item| item.scope == draft.selected)
            {
                draft.select(Scope::default());
            }
            let threshold = draft
                .value("text.hotword_threshold")
                .as_f64()
                .unwrap_or(0.9) as f32;
            self.threshold
                .update(cx, |input, cx| input.set_text(threshold.to_string(), cx));
            self.threshold_invalid = false;
        }
        self.rebuild_entries(cx);
    }

    fn modify_terms(
        &mut self,
        list: TermList,
        removal: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = &mut self.draft else { return };
        let mut terms = draft.terms();
        list.change(&mut terms, removal);
        draft.replace_terms(terms);
        self.saved = false;
        self.rebuild_entries(cx);
        if removal.is_none() {
            let new = match list {
                TermList::Hotwords => self.entries.hotwords.last(),
                TermList::Replacements => self.entries.replacements.last().map(|pair| &pair[0]),
                TermList::Rules => self.entries.rules.last().map(|pair| &pair[0]),
            };
            if let Some(input) = new {
                input.read(cx).focus(window);
            }
        }
    }

    fn do_preview(&mut self, use_example: bool, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let sample = if use_example {
            let example = self.language.text(
                "呃，我去找张三峰聊聊，然后给你发一份 receive test。",
                "Um, I’ll send you a receive test.",
            );
            self.sample
                .update(cx, |input, cx| input.set_text(example, cx));
            example.to_owned()
        } else {
            self.sample.read(cx).text().to_owned()
        };
        let wire = json!({
            "text": sample, "config": draft.section(&TEXT_KEYS),
            "mode": draft.selected.mode, "project": draft.selected.project,
        });
        self.invalidate_preview();
        let generation = self.preview_generation;
        self.preview_pending = true;
        let console = self.console.clone();
        let fetch =
            cx.background_spawn(
                async move { decode(console.post("/api/text/preview", Some(&wire))?) },
            );
        cx.spawn(async move |this, cx| {
            let answer = fetch.await;
            let _ = this.update(cx, |page, cx| {
                if page.preview_generation == generation {
                    page.preview_pending = false;
                    page.preview = Some(answer);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        if self.importing || draft.import.is_some() || draft.config.is_saving() {
            return;
        }
        self.importing = true;
        self.error = None;
        let initial = draft.prepare_import(Value::Null);
        let picker = pick_files(cx, false);
        let executor = cx.background_executor().clone();
        let console = self.console.clone();
        let l = self.language;
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Some(paths)) => {
                    executor
                        .spawn(async move {
                            let path = paths.first().ok_or_else(|| {
                                l.text("未选择词库文件", "No vocabulary file selected")
                                    .to_owned()
                            })?;
                            let incoming = read_vocabulary(path, l)?;
                            let request = MergeRequest {
                                incoming,
                                ..initial
                            };
                            let preview =
                                request.fetch(&console).map_err(|error| error.to_string())?;
                            Ok(Some((request, preview)))
                        })
                        .await
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error.to_string()),
            };
            let _ = this.update(cx, |page, cx| {
                page.importing = false;
                match result {
                    Ok(Some((request, preview))) => {
                        if let Some(draft) = &mut page.draft
                            && !draft.stage_import(request, preview)
                        {
                            page.error = Some(
                                page.language
                                    .text(
                                        "词库在预览期间已修改，请重新导入。",
                                        "Vocabulary changed during preview. Import again.",
                                    )
                                    .to_owned(),
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(error) => page.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        self.exported = false;
        self.error = None;
        let bytes =
            serde_json::to_vec_pretty(&draft.terms()).expect("vocabulary is JSON serializable");
        let export = save_file(cx, "voiceless-vocabulary.json", bytes);
        cx.spawn(async move |this, cx| {
            let result = export.await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(path) => page.exported = path.is_some(),
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.importing || self.loading || self.threshold_invalid || self.applying {
            return;
        }
        let Some(request) = self.draft.as_mut().and_then(VocabularyDraft::begin_save) else {
            return;
        };
        self.error = None;
        self.saved = false;
        let id = request.id;
        let console = self.console.clone();
        let save = cx.background_spawn(async move {
            console.put_config_fields(&request.revision, request.fields)
        });
        cx.spawn(async move |this, cx| {
            let result = save.await;
            let _ = this.update(cx, |page, cx| {
                if let Some(draft) = &mut page.draft {
                    match draft.config.finish_save(id, result) {
                        SaveOutcome::Saved => {
                            page.saved = true;
                            page.apply_sent = false;
                            if !draft.config.is_dirty() && !page.threshold_invalid {
                                page.rebuild(cx);
                            }
                        }
                        SaveOutcome::InvalidResponse => {
                            page.error = Some(page.invalid_response().to_owned())
                        }
                        _ => {}
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn resolve_conflict(&mut self, resolution: ConflictResolution, cx: &mut Context<Self>) {
        if self
            .draft
            .as_mut()
            .is_some_and(|draft| draft.config.resolve_conflict(resolution))
        {
            self.rebuild(cx);
            if matches!(resolution, ConflictResolution::Overwrite) {
                self.save(cx);
            }
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(revision) = self
            .draft
            .as_ref()
            .and_then(|draft| draft.config.apply_revision())
            .map(str::to_owned)
        else {
            return;
        };
        if self.applying {
            return;
        }
        self.applying = true;
        self.error = None;
        let console = self.console.clone();
        let request = cx.background_spawn(async move {
            console.post("/api/engine/reload", Some(&json!({"revision": revision})))
        });
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            let _ = this.update(cx, |page, cx| {
                page.applying = false;
                match answer {
                    Ok(body) => {
                        if let Some(report) = body.get("config_apply") {
                            page.update_apply(report, cx);
                        }
                        page.apply_sent = true;
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn read_vocabulary(path: &Path, language: Language) -> Result<Value, String> {
    const MAX_BYTES: u64 = 1024 * 1024;
    let limit = language.text(
        "词库文件不得超过 1 MiB",
        "Vocabulary files must be at most 1 MiB",
    );
    let bytes =
        read_local_file(path, MAX_BYTES, limit, language).map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

impl VocabularyPage {
    fn render_scope(&self, draft: &VocabularyDraft, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let selected = &draft.selected;
        let global = l.text("全局词库", "Global vocabulary");
        let mut choices = actions().child(
            page_action(p, "vocabulary-global", global, true, cx, |page, _, cx| {
                if let Some(draft) = &mut page.draft {
                    draft.select(Scope::default());
                }
                page.rebuild_entries(cx);
            })
            .when(*selected == Scope::default(), |button| {
                button.bg(p.accent_dim)
            }),
        );
        for (index, item) in draft.scopes().into_iter().enumerate() {
            let scope = item.scope;
            let name = scope.mode.as_deref().map(|id| {
                self.mode_list
                    .iter()
                    .find(|mode| mode.id == id)
                    .map_or(id, |mode| mode.name(l))
            });
            let label = [name, scope.project.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            let is_selected = *selected == scope;
            choices = choices.child(
                page_action(
                    p,
                    ("vocabulary-scope", index),
                    label,
                    true,
                    cx,
                    move |page, _, cx| {
                        if let Some(draft) = &mut page.draft {
                            draft.select(scope.clone());
                        }
                        page.rebuild_entries(cx);
                    },
                )
                .when(is_selected, |button| button.bg(p.accent_dim)),
            );
        }
        let commands = actions()
            .child(page_action(
                p,
                "vocabulary-add-scope",
                l.text("添加范围", "Add scope"),
                !self.editing_scope,
                cx,
                |page, window, cx| {
                    page.editing_scope = true;
                    page.scope_mode = None;
                    page.project.update(cx, |input, cx| input.set_text("", cx));
                    page.project.read(cx).focus(window);
                    cx.notify();
                },
            ))
            .when(*selected != Scope::default(), |commands| {
                commands.child(page_action(
                    p,
                    "vocabulary-remove-scope",
                    l.text("移除当前范围", "Remove selected scope"),
                    true,
                    cx,
                    |page, _, cx| {
                        if let Some(draft) = &mut page.draft {
                            draft.remove_scope();
                        }
                        page.saved = false;
                        page.rebuild_entries(cx);
                    },
                ))
            });
        let mut group = section(l.text("词库范围", "Vocabulary scope"), p)
            .child(choices)
            .child(commands);
        if self.editing_scope {
            let mut modes = actions().child(
                page_action(
                    p,
                    "vocabulary-any-mode",
                    l.text("全部模式", "All modes"),
                    true,
                    cx,
                    |page, _, cx| {
                        page.scope_mode = None;
                        cx.notify();
                    },
                )
                .when(self.scope_mode.is_none(), |button| button.bg(p.accent_dim)),
            );
            for (index, mode) in self.mode_list.iter().enumerate() {
                let id = mode.id.clone();
                let picked = self.scope_mode.as_ref() == Some(&id);
                modes = modes.child(
                    page_action(
                        p,
                        ("vocabulary-scope-mode", index),
                        mode.name(l).to_owned(),
                        true,
                        cx,
                        move |page, _, cx| {
                            page.scope_mode = Some(id.clone());
                            cx.notify();
                        },
                    )
                    .when(picked, |button| button.bg(p.accent_dim)),
                );
            }
            let can_add =
                self.scope_mode.is_some() || !self.project.read(cx).text().trim().is_empty();
            let mut form = column()
                .child(field(l.text("模式", "Mode"), modes, p))
                .child(field(l.text("项目", "Project"), self.project.clone(), p));
            if let Some(error) = &self.mode_error {
                form = form.child(div().text_color(p.err).child(error.clone()));
            }
            group = group.child(
                form.child(
                    actions()
                        .child(page_action(
                            p,
                            "vocabulary-create-scope",
                            l.text("添加", "Add"),
                            can_add,
                            cx,
                            |page, _, cx| {
                                let project = page.project.read(cx).text().trim();
                                let scope = Scope {
                                    mode: page.scope_mode.clone(),
                                    project: (!project.is_empty()).then(|| project.to_owned()),
                                };
                                if let Some(draft) = &mut page.draft {
                                    draft.add_scope(scope);
                                }
                                page.editing_scope = false;
                                page.saved = false;
                                page.rebuild_entries(cx);
                            },
                        ))
                        .child(page_action(
                            p,
                            "vocabulary-cancel-scope",
                            l.text("取消", "Cancel"),
                            true,
                            cx,
                            |page, _, cx| {
                                page.editing_scope = false;
                                cx.notify();
                            },
                        )),
                ),
            );
        }
        group
    }

    fn render_terms(&self, draft: &VocabularyDraft, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let l = self.language;
        let remove = |list, id, index, cx: &mut Context<Self>| {
            page_action(
                p,
                (id, index),
                l.text("移除", "Remove"),
                true,
                cx,
                move |page, window, cx| page.modify_terms(list, Some(index), window, cx),
            )
        };
        let add = |list, id, label, cx: &mut Context<Self>| {
            page_action(p, id, label, true, cx, move |page, window, cx| {
                page.modify_terms(list, None, window, cx)
            })
        };
        let hotwords = section(l.text("热词", "Hotwords"), p)
            .child(div().text_color(p.muted).child(l.text(
                "至少两个汉字的热词可用于谐音纠正。",
                "Chinese hotwords with at least two characters can correct sound-alikes.",
            )))
            .children(
                self.entries
                    .hotwords
                    .iter()
                    .enumerate()
                    .map(|(index, input)| {
                        column()
                            .child(field(l.text("热词", "Hotword"), input.clone(), p))
                            .child(actions().child(remove(
                                TermList::Hotwords,
                                "vocabulary-remove-hotword",
                                index,
                                cx,
                            )))
                    }),
            );
        let hotwords = hotwords
            .child(actions().child(add(
                TermList::Hotwords,
                "vocabulary-add-hotword",
                l.text("添加热词", "Add hotword"),
                cx,
            )))
            .child(field(
                l.text("读音相似度阈值", "Pronunciation similarity threshold"),
                self.threshold.clone(),
                p,
            ))
            .when(self.threshold_invalid, |group| {
                group.child(div().text_color(p.err).child(l.text(
                    "请输入 0.5 到 1.0 之间的值。",
                    "Enter a value between 0.5 and 1.0.",
                )))
            });
        let replacements = section(l.text("替换", "Replacements"), p).children(
            self.entries
                .replacements
                .iter()
                .enumerate()
                .map(|(index, [from, to])| {
                    column()
                        .child(field(l.text("查找文字", "Find text"), from.clone(), p))
                        .child(field(l.text("替换为", "Replace with"), to.clone(), p))
                        .child(actions().child(remove(
                            TermList::Replacements,
                            "vocabulary-remove-replacement",
                            index,
                            cx,
                        )))
                }),
        );
        let replacements = replacements.child(actions().child(add(
            TermList::Replacements,
            "vocabulary-add-replacement",
            l.text("添加替换", "Add replacement"),
            cx,
        )));
        let pattern_error = self
            .preview
            .as_ref()
            .and_then(|result| result.as_ref().err());
        let rules = section(l.text("正则", "Regular expressions"), p).children(
            self.entries
                .rules
                .iter()
                .enumerate()
                .map(|(index, [pattern, replacement])| {
                    let value = pattern.read(cx).text();
                    let invalid = !value.is_empty()
                        && pattern_error
                            .is_some_and(|error| error.message.contains(&format!("{value:?}")));
                    column()
                        .when(invalid, |rule| {
                            rule.border_l_2().border_color(p.err).pl(px(8.))
                        })
                        .child(field(l.text("正则表达式", "Pattern"), pattern.clone(), p))
                        .child(field(
                            l.text(
                                "替换为（支持 $1 等捕获组）",
                                "Replace with (supports capture groups such as $1)",
                            ),
                            replacement.clone(),
                            p,
                        ))
                        .child(actions().child(remove(
                            TermList::Rules,
                            "vocabulary-remove-regex",
                            index,
                            cx,
                        )))
                }),
        );
        let rules = rules.child(actions().child(add(
            TermList::Rules,
            "vocabulary-add-regex",
            l.text("添加正则", "Add regular expression"),
            cx,
        )));
        let mut cleanups = actions();
        for (key, title, default) in [
            (
                "text.remove_fillers",
                l.text("去语气词", "Remove filler words"),
                true,
            ),
            (
                "text.strip_trailing_period",
                l.text("去句末句号", "Remove trailing period"),
                false,
            ),
        ] {
            let enabled = draft.value(key).as_bool().unwrap_or(default);
            let label = format!("{} {title}", if enabled { "✓" } else { "○" });
            cleanups = cleanups.child(
                page_action(p, key, label, true, cx, move |page, _, cx| {
                    if let Some(draft) = &mut page.draft {
                        draft.config.edit(key, json!(!enabled));
                    }
                    page.saved = false;
                    page.invalidate_preview();
                    cx.notify();
                })
                .when(enabled, |button| button.bg(p.accent_dim)),
            );
        }
        column()
            .child(hotwords)
            .child(section(l.text("清理", "Cleanup"), p).child(cleanups))
            .child(replacements)
            .child(rules)
    }

    fn render_import(&self, draft: &VocabularyDraft, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let l = self.language;
        let mut group = section(l.text("导入与导出", "Import and export"), p).child(
            actions()
                .child(page_action(
                    p,
                    "vocabulary-import",
                    l.text("导入词库 JSON", "Import vocabulary JSON"),
                    !self.importing && draft.import.is_none() && !draft.config.is_saving(),
                    cx,
                    |page, _, cx| page.import(cx),
                ))
                .child(page_action(
                    p,
                    "vocabulary-export",
                    l.text("导出当前范围", "Export selected scope"),
                    true,
                    cx,
                    |page, _, cx| page.export(cx),
                )),
        );
        if self.importing {
            group = group.child(l.text("正在生成合并预览…", "Preparing merge preview…"));
        }
        if self.exported {
            group = group.child(l.text("词库已导出", "Vocabulary exported"));
        }
        if let Some(preview) = &draft.import {
            let report = &preview.report;
            let added = report.added;
            let duplicates = report.duplicates;
            let conflicts = report.conflicts.len();
            let summary = match l {
                Language::Chinese => {
                    format!("新增 {added} 条，重复 {duplicates} 条，冲突 {conflicts} 条")
                }
                Language::English => {
                    format!("{added} new, {duplicates} duplicates, {conflicts} conflicts")
                }
            };
            let confirmation = section(l.text("合并预览", "Merge preview"), p)
                .child(summary)
                .when(conflicts != 0, |panel| {
                    panel.child(l.text(
                        "冲突项保留现有词条。",
                        "Existing entries are kept for conflicts.",
                    ))
                })
                .children(report.conflicts.iter().map(|collision| {
                    let kind = match collision.kind.as_str() {
                        "hotword" => l.text("热词", "Hotword"),
                        "replacement" => l.text("替换", "Replacement"),
                        "regex" => l.text("正则", "Regular expression"),
                        other => other,
                    };
                    div()
                        .text_color(p.muted)
                        .child(format!("{kind} · {}", collision.key))
                }))
                .child(
                    actions()
                        .child(page_action(
                            p,
                            "vocabulary-import-confirm",
                            l.text("导入无冲突词条", "Import non-conflicting terms"),
                            true,
                            cx,
                            |page, _, cx| {
                                if page
                                    .draft
                                    .as_mut()
                                    .is_some_and(VocabularyDraft::confirm_import)
                                {
                                    page.saved = false;
                                    page.rebuild_entries(cx);
                                }
                            },
                        ))
                        .child(page_action(
                            p,
                            "vocabulary-import-cancel",
                            l.text("取消导入", "Cancel import"),
                            true,
                            cx,
                            |page, _, cx| {
                                if let Some(draft) = &mut page.draft {
                                    draft.import = None;
                                }
                                cx.notify();
                            },
                        )),
                );
            group = group.child(confirmation);
        }
        group
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let mut group = section(l.text("样例预览", "Sample preview"), p)
            .child(field(
                l.text("样例文字", "Sample text"),
                self.sample.clone(),
                p,
            ))
            .child(
                actions()
                    .child(page_action(
                        p,
                        "vocabulary-preview",
                        l.text("预览清理结果", "Preview cleanup"),
                        !self.preview_pending && !self.threshold_invalid,
                        cx,
                        |page, _, cx| page.do_preview(false, cx),
                    ))
                    .child(page_action(
                        p,
                        "vocabulary-example",
                        l.text("试用示例", "Try an example"),
                        !self.preview_pending && !self.threshold_invalid,
                        cx,
                        |page, _, cx| page.do_preview(true, cx),
                    )),
            );
        if self.preview_pending {
            group = group.child(l.text("预览中…", "Previewing…"));
        }
        match &self.preview {
            Some(Ok(result)) => {
                let bias = match result.recognition_bias {
                    Some(true) => l.text("支持热词识别偏置", "Supports hotword recognition bias"),
                    Some(false) => l.text(
                        "当前识别后端不使用热词",
                        "Current recognizer does not use hotwords",
                    ),
                    None => l.text(
                        "热词识别取决于模型",
                        "Hotword recognition depends on the model",
                    ),
                };
                group = group
                    .child(field(
                        l.text("处理结果", "Result"),
                        div().child(result.text.clone()),
                        p,
                    ))
                    .child(div().text_color(p.muted).child(format!(
                        "{} · {bias}",
                        result.model.as_deref().unwrap_or(&result.backend)
                    )));
            }
            Some(Err(error)) => {
                group = group.child(div().text_color(p.err).child(error.to_string()))
            }
            None => {}
        }
        group
    }

    fn render_save(&self, draft: &VocabularyDraft, cx: &mut Context<Self>) -> Div {
        let l = self.language;
        let p = self.palette;
        let config = &draft.config;
        let mut group = column().child(div().text_color(p.muted).child(format!(
            "{} · {}",
            l.text("配置修订", "Config revision"),
            config.revision()
        )));
        if let Some(error) = config.save_error() {
            group = group.child(div().text_color(p.err).child(error.to_owned()));
        }
        if let Some(conflict) = config.conflict() {
            group = group
                .child(div().text_color(p.err).child(l.text(
                    "这些设置已被其他入口修改。",
                    "These settings were changed elsewhere.",
                )))
                .children(
                    conflict
                        .fields
                        .iter()
                        .map(|path| compare_setting(config, path, l, p)),
                )
                .child(
                    actions()
                        .child(page_action(
                            p,
                            "vocabulary-use-current",
                            l.text("采用当前值", "Use current values"),
                            true,
                            cx,
                            |page, _, cx| page.resolve_conflict(ConflictResolution::UseCurrent, cx),
                        ))
                        .child(page_action(
                            p,
                            "vocabulary-overwrite",
                            l.text("确认覆盖", "Confirm overwrite"),
                            true,
                            cx,
                            |page, _, cx| page.resolve_conflict(ConflictResolution::Overwrite, cx),
                        )),
                );
        }
        let dirty = config.is_dirty() || self.threshold_invalid;
        group = group.child(
            actions()
                .child(page_action(
                    p,
                    "vocabulary-save",
                    l.text("保存词库", "Save vocabulary"),
                    dirty
                        && !self.threshold_invalid
                        && !config.is_saving()
                        && config.conflict().is_none()
                        && !self.importing
                        && !self.applying
                        && draft.import.is_none(),
                    cx,
                    |page, _, cx| page.save(cx),
                ))
                .child(page_action(
                    p,
                    "vocabulary-discard",
                    l.text("放弃更改", "Discard changes"),
                    (dirty || config.conflict().is_some())
                        && !config.is_saving()
                        && !self.importing,
                    cx,
                    |page, _, cx| page.load_config(cx),
                )),
        );
        if config.is_saving() {
            group = group.child(l.text("正在保存…", "Saving…"));
        } else if self.saved {
            group = group.child(l.text("词库已保存", "Vocabulary saved"));
        }
        let state = config.apply_state();
        let status = match state {
            ApplyState::Pending if self.apply_sent => {
                Some(l.text("已提交生效请求", "Apply requested"))
            }
            ApplyState::Pending => Some(l.text("已保存，待生效", "Saved, pending apply")),
            ApplyState::Queued => Some(l.text(
                "等待当前会话结束",
                "Waiting for the current session to finish",
            )),
            ApplyState::Loading => Some(l.text("正在应用词库…", "Applying vocabulary…")),
            ApplyState::Applied if self.saved || self.apply_sent => {
                Some(l.text("已生效", "Applied"))
            }
            ApplyState::Failed(_) => Some(l.text("应用失败", "Apply failed")),
            _ => None,
        };
        let enable_apply = config.apply_revision().is_some()
            && !self.applying
            && (!self.apply_sent || matches!(state, ApplyState::Failed(_)));
        if let Some(status) = status {
            group = group.child(status);
        }
        if let ApplyState::Failed(Some(error)) = state {
            group = group.child(div().text_color(p.err).child(error.to_owned()));
        }
        if enable_apply || self.applying {
            group = group.child(actions().child(page_action(
                p,
                "vocabulary-apply",
                l.text("应用已保存设置", "Apply saved settings"),
                enable_apply,
                cx,
                |page, _, cx| page.apply(cx),
            )));
        }
        group
    }
}

impl Render for VocabularyPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let p = self.palette;
        let l = self.language;
        if std::mem::take(&mut self.palette_changed) {
            for input in self
                .entries
                .iter()
                .chain([&self.project, &self.sample, &self.threshold])
            {
                input.update(cx, |input, cx| input.set_palette(p, cx));
            }
        }
        let mut page = column()
            .w_full()
            .text_color(p.text)
            .child(div().text_size(px(22.)).child(l.text("词库", "Vocabulary")));
        if let Some(error) = &self.error {
            page = page.child(div().text_color(p.err).child(error.clone()));
        }
        if self.loading {
            return page.child(l.text("读取词库…", "Loading vocabulary…"));
        }
        let Some(draft) = &self.draft else {
            return page.child(actions().child(page_action(
                p,
                "vocabulary-retry",
                l.text("重新读取", "Retry"),
                true,
                cx,
                |page, _, cx| page.reload(cx),
            )));
        };
        if draft.config.is_saving() || draft.config.conflict().is_some() {
            return page.child(self.render_save(draft, cx));
        }
        page.child(self.render_scope(draft, cx))
            .child(self.render_import(draft, cx))
            .child(self.render_preview(cx))
            .child(self.render_terms(draft, cx))
            .child(self.render_save(draft, cx))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::api::client::{Endpoint, Method};
    use crate::api::fake::{Answer, FakeConsole};

    use super::*;

    #[test]
    fn import_previews_before_confirmation_and_only_save_persists_the_merge() {
        let fake = Arc::new(FakeConsole::new(
            [
                (
                    "POST http://127.0.0.1:8790/api/text/vocabulary/merge",
                    Answer::Json(
                        200,
                        json!({
                            "terms": {"hotwords": ["已有", "新增"]},
                            "report": {"added": 1, "duplicates": 1, "conflicts": []}
                        }),
                    ),
                ),
                (
                    "PUT http://127.0.0.1:8790/api/config",
                    Answer::Json(200, json!({"ok": true})),
                ),
            ],
            [],
        ));
        let client = ConsoleClient::new(
            Endpoint {
                base: "http://127.0.0.1:8790".into(),
                token: "test-token".into(),
            },
            fake.clone(),
        );
        let mut draft = VocabularyDraft::new(
            ConfigDraft::from_config(json!({
                "revision": "original",
                "text": {"hotwords": ["已有"], "rules": [], "replacements": [], "scopes": []}
            }))
            .unwrap(),
        );
        assert!(!draft.confirm_import());
        assert!(draft.begin_save().is_none());

        let request = draft.prepare_import(json!({"hotwords": ["已有", "新增"]}));
        let preview = request.fetch(&client).unwrap();
        assert!(draft.stage_import(request, preview));
        assert_eq!(draft.import.as_ref().unwrap().report.added, 1);
        assert_eq!(draft.terms().hotwords, ["已有"]);
        assert!(draft.begin_save().is_none());
        assert_eq!(fake.seen().len(), 1);
        assert_eq!(fake.seen()[0].method, Method::Post);

        assert!(draft.confirm_import());
        assert!(!draft.confirm_import());
        assert_eq!(draft.terms().hotwords, ["已有", "新增"]);
        assert_eq!(fake.seen().len(), 1);
        let save = draft.begin_save().unwrap();
        client
            .put_config_fields(&save.revision, save.fields)
            .unwrap();
        let requests = fake.seen();
        assert_eq!(requests[1].method, Method::Put);
        let body: Value = serde_json::from_str(requests[1].body.as_deref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"revision": "original", "fields": {"text.hotwords": ["已有", "新增"]}})
        );
    }

    #[test]
    fn a_merge_cannot_replace_terms_edited_while_its_preview_was_pending() {
        let mut draft = VocabularyDraft::new(
            ConfigDraft::from_config(json!({
                "revision": "original", "text": {"hotwords": ["已有"]}
            }))
            .unwrap(),
        );
        let request = draft.prepare_import(json!({"hotwords": ["新增"]}));
        let preview = serde_json::from_value(json!({
            "terms": {"hotwords": ["已有", "新增"]},
            "report": {"added": 1, "duplicates": 0, "conflicts": []}
        }))
        .unwrap();
        draft.replace_terms(Terms {
            hotwords: vec!["后来编辑".into()],
            ..Terms::default()
        });
        assert!(!draft.stage_import(request, preview));
        assert!(!draft.confirm_import());
        assert_eq!(draft.terms().hotwords, ["后来编辑"]);
    }
}
