import { h, icon, toast } from './dom.js';
import { t } from './i18n';
import { getModes, modeName } from './console.js';
import { btn, clone, debounce, downloadText, emptyState, fader, group, note, openDialog, pageHead, renderDiff, rocker, row, same, storage, tableEditor, tagInput } from './controls.js';
import { api, humanError } from './api.js';
import { loadFailed, saveSections, settingsBar } from './settings.js';

function vocabularyTerms(terms = {}) {
  return { hotwords: terms.hotwords || [], replacements: terms.replacements || [], rules: terms.rules || [] };
}

function termsForScope(text, scope, create = false) {
  if (!scope.mode && !scope.project) return text;
  const match = (text.scopes || []).find((item) => item.mode === scope.mode && item.project === scope.project);
  if (match || !create) return match?.terms;
  const terms = vocabularyTerms();
  (text.scopes ||= []).push({ ...scope, terms });
  return terms;
}

function vocabularyScopeFields(modes, initial = {}) {
  const mode = h("select", { class: "inpt", "aria-label": t("词库模式") },
    h("option", { value: "" }, t("全部模式")),
    ...modes.map((item) => h("option", { value: item.id }, modeName(item.id))),
    initial.mode && !modes.some((item) => item.id === initial.mode) ? h("option", { value: initial.mode }, initial.mode) : null,
  );
  mode.value = initial.mode || "";
  const project = h("input", { class: "inpt", "aria-label": t("词库项目"), value: initial.project || "" });
  return {
    el: h("div", { class: "stack" }, row(t("词库模式"), mode), row(t("词库项目"), project)),
    value: () => ({ mode: mode.value || undefined, project: project.value.trim() || undefined }),
  };
}

async function mergeVocabulary(base, incoming) {
  return api("/api/text/vocabulary/merge", { method: "POST", body: { base: vocabularyTerms(base), incoming } });
}

async function confirmVocabularyImport(report) {
  return (await openDialog({
    title: t("导入预览"),
    body: h("div", { class: "stack" },
      h("p", { text: t(`新增 ${report.added} 条，重复 ${report.duplicates} 条，冲突 ${report.conflicts.length} 条`) }),
      report.conflicts.length ? note("circle-alert", t("冲突项保留现有词条"), "warn") : null,
      report.conflicts.length ? h("ul", {}, report.conflicts.map((item) => h("li", { text: item.key }))) : null,
    ),
    actions: [{ label: t("取消"), value: "" }, { label: t("导入无冲突词条"), value: "import", class: "primary" }],
  })) === "import";
}

/**
 * Lexicon page: the [text] section as a draft with a debounced live
 * preview (POST /api/text/preview with the unsaved config) shown as a
 * diff; a regex error highlights the offending rule row.
 */
function TextPage() {
  let saved = null;
  let draft = null;
  let bar = null;
  let view = null;
  let rulesTable = null;
  let modes = [];
  let scope = {};
  let previewGeneration = 0;
  let sample = storage.get("previewSample", t("呃，我去找张三峰聊聊，然后现在，呃，我会给你发一份 receive test。"));
  const output = h("div", { class: "preview-out", "aria-live": "polite" });
  const outputMeta = h("span", { class: "lab" });
  const bias = h("p", { class: "lab" });

  const dirty = () => saved && !same(saved, draft);
  const changed = () => {
    bar?.set(dirty());
    schedulePreview();
  };

  const schedulePreview = debounce(runPreview, 300);

  /** Preview the sample through the unsaved rules; on error, point at the bad regex row. */
  async function runPreview() {
    if (!draft) return;
    const generation = ++previewGeneration;
    const started = performance.now();
    try {
      const result = await api("/api/text/preview", {
        method: "POST", body: { text: sample, config: draft.text, ...scope }, quiet: true,
      });
      if (generation !== previewGeneration) return;
      const status = result.recognition_bias === true ? t("支持热词识别偏置") : result.recognition_bias === false
        ? t("当前识别后端不使用热词") : t("取决于当前模型的词表支持");
      bias.textContent = [result.model || result.backend, status].filter(Boolean).join(" · ");
      output.className = "preview-out";
      output.replaceChildren(sample.trim() ? renderDiff(sample, result.text ?? "") : h("span", { style: { color: "var(--ink-3)" }, text: t("输入一句话试试") }));
      outputMeta.textContent = `${Math.round(performance.now() - started)} ms`;
      rulesTable?.clearInvalid();
    } catch (error) {
      if (generation !== previewGeneration) return;
      output.className = "preview-out err";
      output.textContent = humanError(error);
      outputMeta.textContent = "";
      // Point at the offending regex row when the server names its pattern.
      const index = (termsForScope(draft.text, scope)?.rules || []).findIndex((rule) => rule.pattern && error.message.includes(JSON.stringify(rule.pattern)));
      if (index >= 0) rulesTable?.markInvalid(index, error.message);
    }
  }

  async function addScope() {
    const fields = vocabularyScopeFields(modes);
    const choice = await openDialog({ title: t("添加词库范围"), body: fields.el,
      actions: [{ label: t("取消"), value: "" }, { label: t("添加"), value: "add", class: "primary" }] });
    if (choice !== "add") return;
    scope = fields.value();
    termsForScope(draft.text, scope, true);
    build();
    changed();
  }

  async function importTerms(file) {
    if (!file) return;
    try {
      if (file.size > 1024 * 1024) throw new Error(t("词库文件不得超过 1 MiB"));
      const incoming = JSON.parse(await file.text());
      const current = termsForScope(draft.text, scope);
      const { terms, report } = await mergeVocabulary(current, incoming);
      if (!await confirmVocabularyImport(report)) return;
      Object.assign(current, terms);
      build();
      changed();
    } catch (error) { toast(humanError(error), "err"); }
  }

  /** (Re)build the page from `draft` and run the preview once. */
  function build() {
    const text = draft.text;
    if (!termsForScope(text, scope)) scope = {};
    const terms = termsForScope(text, scope);
    const scopes = text.scopes || [];
    const index = scopes.findIndex((item) => item.mode === scope.mode && item.project === scope.project);
    const picker = h("select", { class: "inpt", "aria-label": t("词库范围"), onchange: (event) => {
      const selected = scopes[Number(event.target.value)];
      scope = { mode: selected?.mode, project: selected?.project };
      build();
    } }, h("option", { value: "-1" }, t("全局词库")), ...scopes.map((item, number) => h("option", {
      value: String(number), text: [item.mode && modeName(item.mode), item.project].filter(Boolean).join(" · "),
    })));
    picker.value = String(index);
    rulesTable = tableEditor({
      columns: [
        { key: "pattern", label: t("正则"), placeholder: t("(\\d+)点(\\d+)分"), mono: true, icon: "hash" },
        { key: "replace", label: t("替换为"), placeholder: "$1:$2", mono: true },
      ],
      rows: terms.rules,
      addLabel: t("规则"),
      onChange: (rows) => { terms.rules = rows; changed(); },
    });
    const replacements = tableEditor({
      columns: [
        { key: "from", label: t("识别成了"), placeholder: "receive test", icon: "replace" },
        { key: "to", label: t("改为"), placeholder: "resume text" },
      ],
      rows: terms.replacements,
      addLabel: t("替换"),
      onChange: (rows) => { terms.replacements = rows; changed(); },
    });
    const sampleInput = h("textarea", {
      class: "inpt",
      rows: 5,
      value: sample,
      placeholder: t("输入一句话"),
      "aria-label": t("试一试"),
      oninput: (event) => {
        sample = event.target.value;
        storage.set("previewSample", sample);
        schedulePreview();
      },
    });

    view.replaceChildren(
      pageHead(t("词库")),
      h("div", { class: "inline", style: { flexWrap: "wrap" } },
        picker,
        btn("plus", t("添加词库范围"), { onclick: () => void addScope() }),
        index >= 0 ? btn("trash-2", t("移除范围"), { onclick: () => { scopes.splice(index, 1); scope = {}; build(); changed(); } }) : null,
        btn("download", t("导出词库"), { onclick: () => downloadText("voiceless-vocabulary.json", JSON.stringify(vocabularyTerms(terms), null, 2), "application/json") }),
        h("label", { style: { maxWidth: "100%" } }, t("导入词库"), h("input", { type: "file", accept: ".json,application/json", "aria-label": t("导入词库"), style: { maxWidth: "100%" }, onchange: (event) => { void importTerms(event.target.files?.[0]); event.target.value = ""; } })),
      ),
      h(
        "div",
        { class: "grid-2" },
        h(
          "div",
          { class: "stack", style: { "--gap": "0" } },
          group(
            "book-open",
            t("热词"),
            null,
            tagInput(terms.hotwords, (values) => { terms.hotwords = values; changed(); }, t("回车添加")).el,
            bias,
            h("p", { class: "lab", text: t("至少两个汉字的热词可用于谐音纠正") }),
            h("div", { class: "row", style: { marginTop: "16px" } },
              h("span", { class: "lab" }, t("读音相似度")),
              fader(text, "hotword_threshold", changed, { min: 0.5, max: 1, step: 0.01, format: (v) => Number(v).toFixed(2), label: t("读音相似度阈值") })),
          ),
          group(
            // These preferences apply to the entire text section.
            "wand-sparkles",
            t("清理"),
            null,
            h("div", { class: "rockers" },
              rocker(text, "remove_fillers", changed, t("去语气词"), { tip: t("删除所有“呃”和单独的“嗯”") }),
              rocker(text, "strip_trailing_period", changed, t("去句末句号"), { tip: t("适合聊天框") })),
          ),
          group("replace", t("替换"), null, replacements.el),
          group("hash", t("正则"), null, rulesTable.el),
        ),
        h(
          "div",
          { class: "inset stack", style: { position: "sticky", top: "150px" } },
          h("div", { class: "inline" }, icon("scan-text"), h("b", { text: t("试一试") }), h("span", { style: { flex: 1 } }), outputMeta),
          sampleInput,
          output,
        ),
      ),
    );
    runPreview();
  }

  /** Fetch [text] into saved/draft, defaulting the list fields so the editors can bind. */
  async function reloadConfig() {
    const [config, availableModes] = await Promise.all([api("/api/config"), getModes()]);
    modes = availableModes;
    const text = config.text || {};
    saved = {
      revision: config.revision,
      text: {
        ...text,
        hotwords: text.hotwords || [],
        replacements: text.replacements || [],
        rules: text.rules || [],
        scopes: text.scopes || [],
      },
    };
    draft = clone(saved);
    build();
    changed();
  }

  return {
    async mount(target) {
      view = target;
      view.append(pageHead(t("词库")), emptyState("book-open", t("读取中…")));
      bar = settingsBar(() => saveSections(saved, draft, ["text"]), reloadConfig, () => {
        draft = clone(saved);
        build();
        changed();
      }, t("词库已保存"));
      try {
        await reloadConfig();
      } catch (error) {
        view.replaceChildren(pageHead(t("词库")), loadFailed(error));
      }
    },
    unmount() {
      schedulePreview.cancel();
      bar?.remove();
    },
    isDirty: dirty,
  };
}

export { TextPage, confirmVocabularyImport, mergeVocabulary, termsForScope, vocabularyScopeFields, vocabularyTerms };
