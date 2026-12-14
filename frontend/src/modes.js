import { t } from './i18n';
import { h, icon, toast } from './dom.js';
import { fillDeckModes, loadModes, modeName } from './console.js';
import { busy, chip, clone, confirmDialog, emptyState, group, ibtn, note, numberInput, openDialog, pageHead, row, same, secretInput, textInput, tiles } from './controls.js';
import { api } from './api.js';
import { loadFailed, saveSections, secretFlag, settingsBar } from './settings.js';

/** Glyph of the built-in modes; custom ones get the sparkles. */
const MODE_ICONS = { quick: "zap", "voice-polish": "wand-sparkles", "prompt-optimize": "square-pen", "translate-en": "languages" };
const PROCESSING_PROVIDERS = [
  { value: "none", icon: "minus", title: t("不用") },
  { value: "openai-compatible", icon: "cloud", title: t("OpenAI 兼容") },
  { value: "ollama", icon: "server", title: "Ollama", tip: t("本地") },
];

const OUTPUT_STEPS = [
  ["fillers", () => t("清理语气词")], ["hotwords", () => t("纠正热词")], ["replace", () => t("替换词语")],
  ["regex", () => t("应用正则")], ["ending", () => t("清理句末标点")], ["trim", () => t("去掉首尾空白")], ["model", () => t("模型处理")],
  ["script", () => t("本地脚本")],
];

function outputTrace(trace, preview = false) {
  const { mode, source, app_id: appId, app_source: appSource, site, site_source: siteSource, project } = trace.selection;
  const reasons = { manual: t("手动选择"), "application-rule": t("应用规则"), "site-rule": t("网站规则"), default: t("默认模式") };
  const sources = { preview: t("预览输入"), "local-client": t("本机调用") };
  const annotated = (value, origin) => value && (origin ? `${value} (${sources[origin] || origin})` : value);
  return h("div", { class: "stack" },
    h("p", { text: [modeName(mode), reasons[source], annotated(appId, appSource), annotated(site, siteSource), project].filter(Boolean).join(" · ") }),
    trace.steps.length ? h("ol", {}, trace.steps.map((step) => h("li", {},
      h("b", { text: OUTPUT_STEPS.find(([key]) => key === step.step)?.[1]() || step.step }),
      h("span", { text: ` · ${step.elapsed_ms} ms` }),
      step.error ? note("circle-x", step.error, "err") : null,
      preview && step.before !== step.after ? h("dl", { class: "kv" },
        h("dt", { text: t("处理前") }), h("dd", {}, h("pre", { text: step.before, style: { whiteSpace: "pre-wrap", overflowWrap: "anywhere" } })),
        h("dt", { text: t("处理后") }), h("dd", {}, h("pre", { text: step.after, style: { whiteSpace: "pre-wrap", overflowWrap: "anywhere" } })),
      ) : null,
    ))) : null,
  );
}

function outputControls(output, modes, changed) {
  const ruleList = h("ol", { class: "stack" });
  const stepList = h("ol", { class: "stack" });
  const previewResult = h("div", { class: "stack", "aria-live": "polite" });
  function modePicker(label, value, onChange, automatic = false) {
    const select = h("select", { class: "inpt", "aria-label": label, onchange: onChange },
      automatic ? h("option", { value: "" }, t("按应用自动选择")) : null,
      ...modes.map((mode) => h("option", { value: mode.id }, mode.name || mode.id)),
      value && !modes.some((mode) => mode.id === value) ? h("option", { value }, value) : null,
    );
    select.value = value;
    return select;
  }
  const command = (label, onclick, disabled = false) => h("button", { type: "button", class: "btn sm", onclick, disabled, text: label });
  const move = (entries, index, amount) => {
    const other = index + amount;
    [entries[index], entries[other]] = [entries[other], entries[index]];
    changed();
  };

  function renderRules() {
    ruleList.replaceChildren(...output.rules.map((rule, index) => h("li", { class: "stack" },
      row(t("应用 ID"), h("input", { class: "inpt", "aria-label": t("应用 ID"), value: rule.app_id, placeholder: "kitty", oninput: (event) => { rule.app_id = event.target.value; changed(); } })),
      row(t("网站主机名"), h("input", { class: "inpt", "aria-label": t("网站主机名"), value: rule.site || "", placeholder: "example.com", oninput: (event) => { rule.site = event.target.value.trim() || undefined; changed(); } })),
      row(t("项目"), h("input", { class: "inpt", "aria-label": t("项目"), value: rule.project || "", oninput: (event) => { rule.project = event.target.value.trim() || undefined; changed(); } })),
      row(t("规则模式"), modePicker(t("规则模式"), rule.mode, (event) => { rule.mode = event.target.value; changed(); })),
      h("div", { class: "inline" },
        h("label", {}, h("input", { type: "checkbox", checked: rule.enabled, onchange: (event) => { rule.enabled = event.target.checked; changed(); } }), t("启用规则")),
        command(t("上移"), () => { move(output.rules, index, -1); renderRules(); }, index === 0),
        command(t("下移"), () => { move(output.rules, index, 1); renderRules(); }, index === output.rules.length - 1),
        command(t("删除"), () => { output.rules.splice(index, 1); changed(); renderRules(); }),
      ),
    )));
  }

  const editor = modePicker(t("编辑步骤的模式"), modes[0]?.id || "", () => renderSteps());
  function renderSteps() {
    const id = editor.value;
    if (!id) return;
    const saved = output.pipelines.find((item) => item.mode === id);
    const catalog = OUTPUT_STEPS.filter(([step]) => id !== "quick" || step !== "model");
    const order = saved?.steps.slice() || catalog.map(([step]) => step).filter((step) => step !== "script");
    const enabled = new Set(order);
    const steps = [...order, ...catalog.map(([step]) => step).filter((step) => !enabled.has(step))];
    const plan = saved || { mode: id, steps: order, allow_model: false };
    const persist = () => {
      if (!output.pipelines.includes(plan)) output.pipelines.push(plan);
      changed();
    };
    const update = () => {
      plan.steps = steps.filter((step) => enabled.has(step));
      persist();
      renderSteps();
    };
    stepList.replaceChildren(...steps.map((step, index) => {
      const label = OUTPUT_STEPS.find(([key]) => key === step)[1]();
      return h("li", { class: "inline" },
        h("label", {}, h("input", { type: "checkbox", checked: enabled.has(step), onchange: (event) => {
          if (event.target.checked) enabled.add(step); else enabled.delete(step);
          update();
        } }), label),
        h("button", { type: "button", class: "btn sm", disabled: index === 0 || !enabled.has(step), "aria-label": `${t("上移")} ${label}`, text: t("上移"), onclick: () => { move(steps, index, -1); update(); } }),
        h("button", { type: "button", class: "btn sm", disabled: index >= order.length - 1 || !enabled.has(step), "aria-label": `${t("下移")} ${label}`, text: t("下移"), onclick: () => { move(steps, index, 1); update(); } }),
      );
    }));
    if (enabled.has("model")) stepList.append(h("li", {}, h("label", {},
      h("input", { type: "checkbox", checked: plan.allow_model, onchange: (event) => { plan.allow_model = event.target.checked; persist(); } }),
      t("允许该模式将文字发送给已配置的模型"),
    )));
    if (enabled.has("script")) {
      const script = plan.script ?? { source: "", timeout_ms: 500, allowed: false };
      const allow = h("input", { type: "checkbox", checked: script.allowed, onchange: (event) => {
        script.allowed = event.target.checked;
        plan.script = script;
        persist();
      } });
      const setSource = (source) => {
        script.source = source;
        script.allowed = false;
        allow.checked = false;
        plan.script = script;
        persist();
      };
      const source = h("textarea", { class: "inpt", rows: 4, "aria-label": t("脚本代码"), value: script.source,
        placeholder: 'text.trim()', oninput: (event) => setSource(event.target.value) });
      const file = h("input", { type: "file", accept: ".rhai,.txt", "aria-label": t("导入脚本"), onchange: async (event) => {
        const selected = event.target.files?.[0];
        if (!selected) return;
        if (selected.size > 16 * 1024) { toast(t("脚本不得超过 16 KiB"), "err"); return; }
        source.value = await selected.text();
        setSource(source.value);
      } });
      stepList.append(h("li", { class: "stack" },
        row(t("脚本代码"), source), row(t("导入脚本"), file),
        row(t("脚本时限（毫秒）"), h("input", { type: "number", min: 1, max: 5000, class: "inpt", "aria-label": t("脚本时限（毫秒）"), value: script.timeout_ms,
          onchange: (event) => { script.timeout_ms = event.target.valueAsNumber; plan.script = script; persist(); } })),
        h("label", {}, allow, t("允许脚本读取并改写文字")),
        note("lock", t("脚本无法访问文件、网络或系统命令")),
      ));
    }
  }

  const previewMode = modePicker(t("预览模式"), "", null, true);
  const previewApp = h("input", { class: "inpt", "aria-label": t("预览应用 ID"), placeholder: "kitty" });
  const previewSite = h("input", { class: "inpt", "aria-label": t("预览网站"), placeholder: "example.com" });
  const previewProject = h("input", { class: "inpt", "aria-label": t("预览项目") });
  const sample = h("textarea", { class: "inpt", rows: 4, "aria-label": t("示例文本") });
  const send = h("input", { type: "checkbox" });
  const preview = h("button", { type: "button", class: "btn", text: t("预览输出"), onclick: (event) => busy(event.currentTarget, async () => {
    try {
      const result = await api("/api/modes/preview", { method: "POST", body: {
        text: sample.value, mode: previewMode.value, app_id: previewApp.value, site: previewSite.value,
        project: previewProject.value, output, send_model: send.checked,
      } });
      previewResult.replaceChildren(outputTrace(result.trace, true),
        h("pre", { "aria-label": t("预览结果"), style: { whiteSpace: "pre-wrap", overflowWrap: "anywhere" }, text: result.text }));
    } catch { previewResult.replaceChildren(); }
  }) });
  renderRules();
  renderSteps();
  return h("div", { class: "stack" },
    group("sparkles", t("应用规则"), null, ruleList, command(t("添加应用规则"), () => {
      output.rules.push({ app_id: "", mode: "quick", enabled: true }); changed(); renderRules();
      // Rules are evaluated in the order shown.
    }), h("label", {},
      h("input", { type: "checkbox", checked: output.allow_site_context, onchange: (event) => { output.allow_site_context = event.target.checked; changed(); } }),
      t("允许本机调用提供网站主机名"),
    )),
    group("terminal", "OpenCode", null, h("label", {},
      h("input", { type: "checkbox", checked: output.allow_opencode, onchange: (event) => { output.allow_opencode = event.target.checked; changed(); } }),
      t("允许 OpenCode 使用本机输出预览"),
    )),
    group("sparkles", t("输出步骤"), null, row(t("编辑步骤的模式"), editor), stepList),
    group("sparkles", t("输出预览"), null, row(t("预览模式"), previewMode), row(t("预览应用 ID"), previewApp),
      row(t("预览网站"), previewSite), row(t("预览项目"), previewProject),
      row(t("示例文本"), sample), h("label", {}, send, t("允许本次预览将示例发送给已配置的模型")), preview, previewResult),
  );
}

/**
 * Modes page: custom modes are edited one at a time in dialogs and saved
 * immediately through /api/modes; the organize prompt (/api/prompt) and
 * the [processing] section form a draft saved by the save bar.
 */
function ModesPage() {
  let view = null;
  let modes = [];
  let bar = null;
  let saved = null;
  let draft = null;
  const list = h("div", { class: "items" });
  const controls = h("div");

  const dirty = () => saved && !same(saved, draft);
  const changed = () => bar?.set(dirty());

  /** Mode list; built-ins are read-only, custom ones get edit/delete. */
  function renderModes() {
    if (!modes.length) {
      list.replaceChildren(emptyState("sparkles", t("没有模式")));
      return;
    }

    list.replaceChildren(
      ...modes.map((mode) =>
        h(
          "div",
          { class: "item" },
          h("div", { class: "glyph" }, icon(MODE_ICONS[mode.id] || "sparkles")),
          h("div", { class: "title" },
            h("b", { text: mode.name || mode.id }),
            h("span", { class: "mono", style: { color: "var(--ink-3)", fontSize: "12.5px" }, text: mode.id }),
            mode.builtin ? chip(t("内置"), "", "lock") : chip(t("自定义"), "ok")),
          h("div", { class: "acts" },
            mode.builtin ? null : ibtn("pencil", { label: t("编辑"), cls: "ghost sm", onclick: () => editMode(mode) }),
            mode.builtin ? null : ibtn("trash-2", { label: t("删除"), cls: "ghost sm danger", onclick: (event) => deleteMode(mode, event.currentTarget) })),
          mode.prompt || mode.id === "quick"
            ? h("div", { class: "text" }, mode.prompt || t("直接输出识别结果，不调用大模型。"))
            : null,
        ),
      ),
    );
    if (draft) controls.replaceChildren(outputControls(draft.output, modes, changed));
  }

  async function refreshModes() {
    modes = await loadModes().catch(() => []);
    renderModes();
  }

  /** Create (mode null) or edit a mode in a dialog; warns when the prompt lacks {text}. */
  async function editMode(mode) {
    const form = { name: mode?.name || "", processing_label: mode?.processing_label || "", prompt: mode?.prompt || "" };
    const name = h("input", { class: "inpt", value: form.name, placeholder: t("例如：翻译成英文"), oninput: (e) => { form.name = e.target.value; } });
    const label = h("input", { class: "inpt", value: form.processing_label, placeholder: t("例如：翻译中"), oninput: (e) => { form.processing_label = e.target.value; } });
    const prompt = h("textarea", { class: "inpt", rows: 7, value: form.prompt, spellcheck: "false", placeholder: t("把下面的内容翻译成自然的英文，只输出译文：{text}"), oninput: (e) => { form.prompt = e.target.value; } });
    const body = h(
      "div",
      { class: "stack" },
      row(t("名称"), name),
      row(t("处理中提示"), label, { tip: t("浮层在等待大模型时显示的文字") }),
      row(t("提示词"), prompt, { tip: t("{text} 会被替换为识别结果") }),
    );
    const result = await openDialog({
      title: mode ? t(`编辑：${mode.name}`) : t("新建模式"),
      body,
      actions: [
        { label: t("取消"), value: "" },
        { label: mode ? t("保存") : t("创建"), icon: "check", value: "save", class: "primary" },
      ],
      onOpen: () => name.focus(),
    });
    if (result !== "save") return;
    if (!form.name.trim()) {
      toast(t("名称不能为空"), "warn");
      return;
    }
    if (!form.prompt.includes("{text}")) {
      toast(t("提示词里没有 {text}，识别结果不会被带进去"), "warn", 6000);
    }
    try {
      if (mode) await api(`/api/modes/${encodeURIComponent(mode.id)}`, { method: "PUT", body: form });
      else await api("/api/modes", { method: "POST", body: form });
      toast(mode ? t("模式已更新") : t("模式已创建"), "ok");
      await refreshModes();
      await fillDeckModes();
    } catch { /* toast shown */ }
  }

  /** Confirm and DELETE a custom mode (built-ins get 409 from the server). */
  async function deleteMode(mode, button) {
    if (!(await confirmDialog(t(`删除模式“${mode.name}”？`), { okText: t("删除"), danger: true }))) return;
    await busy(button, async () => {
      try {
        await api(`/api/modes/${encodeURIComponent(mode.id)}`, { method: "DELETE" });
        toast(t("已删除"), "ok");
      } catch { /* toast shown */ }
    });
    await refreshModes();
    await fillDeckModes();
  }

  function build() {
    const p = draft.processing;
    view.replaceChildren(
      pageHead(t("模式"), ibtn("plus", { label: t("新建模式"), cls: "primary", onclick: () => editMode(null) })),
      group("sparkles", t("模式"), null, list),
      controls,
      group(
        "message-square-quote",
        t("提示词优化"),
        null,
        h("textarea", {
          class: "inpt",
          rows: 8,
          value: p.prompt,
          spellcheck: "false",
          "aria-label": t("提示词"),
          placeholder: t("把下面的内容整理成清晰的提示词，只输出提示词：{text}"),
          oninput: (event) => { p.prompt = event.target.value; changed(); },
        }),
      ),
      group(
        "bot",
        t("大模型"),
        null,
        tiles(PROCESSING_PROVIDERS, p.provider, (value) => { p.provider = value; changed(); }).el,
        h("div", { class: "grid span", style: { marginTop: "18px" } },
          row(t("模型"), textInput(p, "model", changed, { mono: true }), { cls: "s2" }),
          row(t("接口"), textInput(p, "base_url", changed, { mono: true }), { cls: "s4" }),
          row("API Key", secretInput(p, "api_key", secretFlag(saved.processing, "api_key"), changed), { cls: "s2" }),
          row(t("环境变量"), textInput(p, "api_key_env", changed, { mono: true, placeholder: "DASHSCOPE_API_KEY" }), { cls: "s2", tip: t("或从环境变量读取") }),
          row(t("超时"), numberInput(p, "timeout_seconds", changed, { min: 1, max: 600 }), { cls: "s2", tip: t("秒") })),
      ),
    );
    renderModes();
  }

  /** Load the stored processing fields and display the effective prompt when unset. */
  async function reload() {
    const [config, prompt] = await Promise.all([api("/api/config"), api("/api/prompt")]);
    const processing = clone(config.processing || {});
    if (!processing.prompt?.trim()) processing.prompt = prompt.prompt || "";
    processing.api_key = "";
    saved = { processing, output: clone(config.output || { rules: [], pipelines: [] }), revision: config.revision };
    draft = clone(saved);
    build();
    changed();
  }

  return {
    async mount(target) {
      view = target;
      view.append(pageHead(t("模式")), emptyState("sparkles", t("读取中…")));
      bar = settingsBar(() => saveSections(saved, draft, ["processing", "output"]), reload, () => {
        draft = clone(saved);
        build();
        changed();
      });
      await refreshModes();
      try {
        await reload();
      } catch (error) {
        view.replaceChildren(pageHead(t("模式")), group("sparkles", t("模式"), null, list), loadFailed(error));
      }
    },
    unmount() {
      bar?.remove();
    },
    isDirty: dirty,
  };
}

export { ModesPage, outputTrace };
