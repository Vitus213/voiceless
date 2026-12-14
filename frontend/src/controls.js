import { t } from './i18n';
import { $, $$, h, icon, tip } from './dom.js';

/**
 * The system the serving CLI or daemon runs on ("linux", "macos" or
 * "windows"), which it names in <meta name="voiceless-platform">; "" when the
 * page did not come from it (a dev server), which then gets Linux's page.
 */
const PLATFORM = document.querySelector('meta[name="voiceless-platform"]')?.content || "";
/**
 * Windows and macOS paste through their own API and have none of the Linux
 * typing tools. Text is delivered on the runtime's system, which is why this
 * is never read off the browser.
 */
const NATIVE = PLATFORM === "windows" || PLATFORM === "macos";

/** localStorage under a "voiceless." prefix, JSON-encoded; silent when storage is blocked. */
const storage = {
  /** @param {string} key @param {unknown} [fallback] */
  get(key, fallback = null) {
    try {
      const value = localStorage.getItem(`voiceless.${key}`);
      return value == null ? fallback : JSON.parse(value);
    } catch {
      return fallback;
    }
  },
  set(key, value) {
    try {
      localStorage.setItem(`voiceless.${key}`, JSON.stringify(value));
    } catch { /* private mode or blocked storage: not essential */ }
  },
};

/** Computed value of a registered CSS colour token, already resolved for the active scheme. */
function cssColor(name) {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

/** Deep copy / structural equality via JSON (config sections are plain data); promise sleep. */
const clone = (value) => (value == null ? value : JSON.parse(JSON.stringify(value)));
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Trailing debounce with a cancel() for unmount. */
function debounce(fn, ms) {
  let timer = null;
  const wrapped = (...args) => {
    clearTimeout(timer);
    timer = setTimeout(() => fn(...args), ms);
  };
  wrapped.cancel = () => clearTimeout(timer);
  return wrapped;
}

/** Seconds -> "m:ss"; "–:––" when unknown. */
function fmtDuration(seconds) {
  if (seconds == null || Number.isNaN(seconds)) return "–:––";
  const s = Math.round(seconds);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

/** Seconds -> fixed decimals as a string; "–" when unknown. */
function fmtSeconds(seconds, digits = 1) {
  if (seconds == null || Number.isNaN(seconds)) return "–";
  return `${Number(seconds).toFixed(digits)}`;
}

/** Bytes -> "1.23 GB" / "456 MB" / "12 KB" (decimal units, matching the model catalog). */
function fmtBytes(bytes) {
  if (bytes == null) return "–";
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(2)} GB`;
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(0)} MB`;
  return `${(bytes / 1e3).toFixed(0)} KB`;
}

/** Either Meta key, named as the keyboard names it: Win, or Cmd on a Mac. */
const META_KEYS = new Set(["KEY_LEFTMETA", "KEY_RIGHTMETA"]);
const META_KEY_NAME = PLATFORM === "macos" ? "Cmd" : "Win";
/** A key of a chord as configured: the Win key, or the evdev name without `KEY_`. */
const keyName = (evdev) => META_KEYS.has(evdev) ? META_KEY_NAME : evdev ? evdev.replace(/^KEY_/, "").replace(/_/g, " ") : "—";
/** A configured shortcut with each of its keys named. */
const chordName = (shortcut) => shortcut.split("+").map(keyName).join("+");

/** Streaming backends in menu order: id, label, icon, one-word tag. */
const BACKENDS = [
  ["local-offline", t("本地离线"), "cpu", "GPU"],
  ["cloud-realtime", t("百炼实时"), "cloud", t("云端")],
  ["doubao-realtime", t("豆包流式"), "cloud", t("云端")],
  ["local-streaming", t("本地流式"), "activity", "CPU"],
];

/** Short label for a backend id (also used for history rows' asr_provider). */
function backendLabel(id) {
  switch (id) {
    case "local-offline": return t("本地离线");
    case "doubao-realtime": return t("豆包");
    case "cloud-realtime": return t("百炼");
    case "local-streaming": return t("本地流式");
    default: return id || t("未知");
  }
}

/** Icon for a backend id. */
const backendIcon = (id) => (id === "local-offline" ? "cpu" : id === "local-streaming" ? "activity" : "cloud");

/** Model `kind` -> [label, icon]. */
const MODEL_KIND = {
  gguf: ["GPU", "cpu"],
  sherpa: ["CPU", "brain"],
  vad: [t("断句"), "audio-lines"],
  denoiser: [t("降噪"), "sparkles"],
  streaming: [t("流式"), "activity"],
};

/** BCP-47 codes of a model's `languages` -> the name the page shows; other codes show as they are. */
const LANGUAGE_LABELS = {
  zh: t("中文"), en: t("英语"), yue: t("粤语"), ar: t("阿拉伯语"), de: t("德语"), fr: t("法语"), es: t("西班牙语"), pt: t("葡萄牙语"),
  id: t("印尼语"), it: t("意大利语"), ko: t("韩语"), ru: t("俄语"), th: t("泰语"), vi: t("越南语"), ja: t("日语"), tr: t("土耳其语"),
  hi: t("印地语"), ms: t("马来语"), nl: t("荷兰语"), sv: t("瑞典语"), da: t("丹麦语"), fi: t("芬兰语"), pl: t("波兰语"), cs: t("捷克语"),
  fil: t("菲律宾语"), fa: t("波斯语"), el: t("希腊语"), ro: t("罗马尼亚语"), hu: t("匈牙利语"), mk: t("马其顿语"),
};

/** A model's languages on its row: every name up to five, then the first three and the count. */
function languageText(codes) {
  const names = codes.map((code) => LANGUAGE_LABELS[code] || code);
  return names.length > 5 ? t(`${names.slice(0, 3).join("/")} 等 ${names.length} 种语言`) : names.join("/");
}

/** Why a `kind` of model cannot run on this build, for a model that lists no device. */
const BUILD_LIMITS = {
  gguf: t("当前构建未包含 GGUF 引擎，请改用支持 GGUF 的构建（如 voiceless-vulkan）"),
};

/** Daemon session states -> label; "down" is the page's own. */
const STATE_LABELS = { idle: t("待命"), recording: t("聆听中"), stopping: t("识别中"), down: t("后台未运行") };

/** What assistive technology hears when the session enters a state; nothing for `idle`. */
const ANNOUNCED_STATE = { recording: t("开始录音"), stopping: t("正在识别") };

/** Injection methods -> label. */
const INJECT_METHODS = [
  ["fcitx5", t("输入法"), "languages"],
  ["clipboard", t("剪贴板"), "copy"],
  ["wtype", t("模拟按键"), "keyboard"],
  ["copy", t("复制到剪贴板"), "copy"],
];

/** The methods a native platform has: its own paste, and the clipboard alone; the other two are Linux tools. */
const NATIVE_METHODS = ["clipboard", "copy"];

/** The method a saved preference comes to: a native runtime pastes for every preference but an explicit copy. */
const effectivePrefer = (prefer) => (NATIVE && prefer !== "copy" ? "clipboard" : prefer);

/** What is known of a delivery -> label; keystrokes and pastes are sent, their receipt is not confirmed. */
const DELIVERY_LABELS = { committed: t("已提交"), copied: t("已复制"), unconfirmed: t("上屏未确认，请检查目标输入框") };

/**
 * How an injection ended, as one phrase: the delivery and its method, or
 * the reason nothing reached the application.
 * @param {{ ok: boolean, method: string, message: string, delivery?: string }} injection
 */
function deliveryText(injection) {
  if (!injection.ok) return injection.message || t("上屏失败");
  const method = INJECT_METHODS.find(([id]) => id === injection.method)?.[1] || injection.method;
  return `${DELIVERY_LABELS[injection.delivery] || DELIVERY_LABELS.unconfirmed} · ${method}`;
}

/**
 * Modal dialog. `actions`: [{ label, icon, value, class, close, onClick }].
 * Resolves with the value of the closing action ("" on Escape). An action
 * with `close: false` keeps the dialog open (used for "generate suggestions").
 * @param {{ title: string, body: Node, actions?: { label: string, icon?: string, value?: string, class?: string, close?: boolean, onClick?: (event: MouseEvent) => void }[], onOpen?: (dialog: HTMLDialogElement) => void }} options
 * @returns {Promise<string>}
 */
function openDialog({ title, body, actions = [], onOpen }) {
  const dialog = $("#dialog");
  const buttons = actions.map((action) =>
    h(
      "button",
      {
        type: action.close === false ? "button" : "submit",
        value: action.value ?? "",
        class: `ibtn btn ${action.class || ""}`,
        onclick: action.onClick,
      },
      action.icon ? icon(action.icon) : null,
      action.label,
    ),
  );
  dialog.replaceChildren(
    h("form", { method: "dialog", class: "dlg" }, h("h3", { text: title }), body, h("div", { class: "dlg-a" }, buttons)),
  );
  dialog.setAttribute("aria-label", title);
  dialog.returnValue = "";
  // Under a modal dialog the rest of the page is inert and exposed again on
  // close; Chrome then reports the announcer's text as inserted once more,
  // and a screen reader says the last message a second time.
  $("#announcer").replaceChildren();
  dialog.showModal();
  onOpen?.(dialog);
  return new Promise((resolve) => {
    dialog.addEventListener("close", () => resolve(dialog.returnValue), { once: true });
  });
}

/** Yes/no dialog; resolves true only for the confirming button. */
async function confirmDialog(message, { title = t("请确认"), okText = t("确定"), danger = false } = {}) {
  const result = await openDialog({
    title,
    body: h("p", { text: message }),
    actions: [
      { label: t("取消"), value: "" },
      { label: okText, icon: "check", value: "ok", class: danger ? "danger" : "primary" },
    ],
  });
  return result === "ok";
}

/** Runs `fn` with `button` in its loading state (disabled, spinner, aria-busy), restored after. */
async function busy(button, fn) {
  if (!button) return fn();
  button.disabled = true;
  button.classList.add("loading");
  button.setAttribute("aria-busy", "true");
  try {
    return await fn();
  } finally {
    button.disabled = false;
    button.classList.remove("loading");
    button.removeAttribute("aria-busy");
  }
}

/** Square icon button. `label` is its accessible name; `tip` the hover text.
 * @param {string} name
 * @param {{label?: string, tip?: string, cls?: string, onclick?: (event: MouseEvent) => void, disabled?: boolean}} [options]
 */
function ibtn(name, { label, tip: text, cls = "", onclick, disabled = false } = {}) {
  const button = h("button", { type: "button", class: `ibtn ${cls}`, "aria-label": label, disabled, onclick }, icon(name));
  return tip(button, text);
}

/**
 * Icon button with a short text after the icon.
 * @param {string} name
 * @param {string} text
 * @param {{cls?: string, onclick?: (event: MouseEvent) => void, disabled?: boolean, label?: string}} [options]
 */
function btn(name, text, { cls = "", onclick, disabled = false, label } = {}) {
  return h("button", { type: "button", class: `ibtn btn ${cls}`, "aria-label": label || null, onclick, disabled }, icon(name), text);
}

/** Status chip with an optional icon. */
function chip(text, cls = "", iconName) {
  return h("span", { class: `chip ${cls}` }, iconName ? icon(iconName) : null, text);
}

/** One-line status with an icon; cls "ok" | "warn" | "err". */
function note(iconName, text, cls = "") {
  return h("div", { class: `note ${cls}` }, iconName ? icon(iconName) : null, h("span", { text }));
}

/** Page title row with right-aligned icon actions. */
function pageHead(title, ...actions) {
  return h("header", { class: "page-head" }, h("h1", { text: title }), actions.length ? h("div", { class: "head-actions" }, ...actions) : null);
}

/** Icon + title heading with optional actions, above a flat group of controls. */
function group(iconName, title, actions, ...children) {
  return h(
    "section",
    { class: "group" },
    h("div", { class: "group-head" }, icon(iconName), h("h2", { text: title }), h("span", { class: "spacer" }),
      actions && actions.length ? h("div", { class: "head-actions" }, ...actions) : null),
    ...children,
  );
}

/**
 * `children` where the Linux typing tools exist, null on the native
 * platforms, which deliver through their own paste. A settings row built in
 * here is Linux's alone in the settings index too (scripts/i18n.mjs).
 */
function linuxOnly(...children) {
  return NATIVE ? null : children;
}

/** Centred placeholder for empty lists and load failures. */
function emptyState(iconName, text) {
  return h("div", { class: "empty" }, icon(iconName), text ? h("div", { text }) : null);
}

/**
 * Label + control; the tooltip hangs off the label, `cls` widens the row in
 * a `.grid.span`. The label is tied to the control's first field, so a click
 * on it focuses that field and assistive technology announces the name.
 */
function row(label, control, { tip: text, cls = "" } = {}) {
  const lab = h("label", { class: "lab", text: label });
  const field = control.matches?.("input, select, textarea") ? control : control.querySelector?.("input:not([type=checkbox]), select, textarea");
  if (field) {
    lab.htmlFor = field.id ||= `f-${Math.random().toString(36).slice(2, 9)}`;
    field.setAttribute("aria-label", label);
    if (text) field.setAttribute("aria-description", text);
  }
  return h("div", { class: cls ? `row ${cls}` : "row", dataset: { setting: label } }, tip(lab, text, "t"), control);
}

function rocker(obj, key, changed, label, { tip: text } = {}) {
  const input = h("input", { type: "checkbox", checked: obj[key], onchange() {
    obj[key] = input.checked;
    changed();
  } });
  return tip(h("label", { class: "rocker" }, input,
    h("span", { class: "track", "aria-hidden": "true" }), h("span", { text: label })), text);
}

/** Ticked slider bound to a numeric obj[key] with a live formatted readout. */
function fader(obj, key, changed, { min, max, fallback = min, step = 1, format = (v) => v, tip: text, label } = {}) {
  const start = obj[key] ?? fallback;
  const output = h("output", { text: format(start) });
  // --p is the filled share of the track (the thumb's centre).
  const paint = () => input.style.setProperty("--p", `${((Number(input.value) - min) / (max - min)) * 100}%`);
  const input = h("input", {
    type: "range",
    min,
    max,
    step,
    value: start,
    "aria-label": label || null,
    "aria-valuetext": format(start),
    oninput: (event) => {
      obj[key] = Number(event.target.value);
      output.textContent = format(obj[key]);
      event.target.setAttribute("aria-valuetext", format(obj[key]));
      paint();
      changed();
    },
  });
  paint();
  const el = h("div", { class: "fader" }, input, output);
  if (text) tip(el, text);
  return el;
}

function textInput(obj, key, changed, { placeholder = "", mono = false, nullable = false, type = "text", min, max, step } = {}) {
  return h("input", {
    type, min, max, step, placeholder, class: mono ? "inpt mono" : "inpt", spellcheck: "false",
    value: obj[key] ?? "",
    oninput({ target: { value } }) {
      obj[key] = nullable && !value.trim() ? null : type === "number" ? Number(value) : value;
      changed();
    },
  });
}

function numberInput(obj, key, changed, options) {
  return textInput(obj, key, changed, { type: "number", step: 1, ...options });
}

/** Select bound to obj[key]. options: [[value, label, disabled]]; a null value maps to "" in the DOM. */
function selectInput(obj, key, options, changed) {
  const select = h(
    "select",
    {
      class: "inpt",
      onchange: (event) => {
        const option = options[event.target.selectedIndex];
        obj[key] = option ? option[0] : null;
        changed();
      },
    },
    options.map(([value, label, disabled]) => h("option", { value: value ?? "", disabled }, label)),
  );
  const index = options.findIndex(([value]) => (value ?? null) === (obj[key] ?? null));
  select.selectedIndex = index >= 0 ? index : 0;
  return select;
}

/**
 * Single-choice tiles. items: [{ value, icon, title, sub, tip }]. Returns
 * { el, set(value) }; onPick receives the picked value.
 * @template T
 * @param {{ value: T, icon: string, title: string, sub?: string, tip?: string, disabled?: boolean }[]} items
 * @param {T} value
 * @param {(value: T) => void} onPick
 * @param {{ small?: boolean, label?: string }} [options]
 */
function tiles(items, value, onPick, { small = false, label } = {}) {
  const el = h("div", { class: small ? "tiles sm" : "tiles", role: "group", "aria-label": label });
  const buttons = new Map();
  const render = (current) => {
    for (const [itemValue, button] of buttons) button.setAttribute("aria-pressed", String((itemValue ?? null) === (current ?? null)));
  };
  for (const item of items) {
    const button = h(
      "button",
      {
        type: "button",
        class: `tile${small ? " sm" : ""}`,
        disabled: item.disabled,
        "aria-label": item.title,
        "aria-description": item.sub || item.tip || null,
        onclick: (event) => {
          event.preventDefault();
          onPick(item.value);
          render(item.value);
        },
      },
      icon(item.icon),
      h("b", { text: item.title }),
      item.sub ? h("span", { text: item.sub }) : null,
    );
    tip(button, item.tip || item.title, "t");
    buttons.set(item.value, button);
    el.append(button);
  }
  render(value);
  return { el, set: render };
}

/**
 * Write-only secret: "" keeps the stored value, null clears it (the server's
 * PUT /api/config contract). `hasValue` is the server's has_<key> flag. The
 * lamp shows the pending outcome; the eye shows or hides what was typed;
 * the button toggles clear (null) / undo.
 */
function secretInput(obj, key, hasValue, changed) {
  if (obj[key] === undefined) obj[key] = "";
  let shown = false;
  const lamp = h("span", { class: "lampdot" });
  const input = h("input", {
    type: "password",
    class: "inpt mono",
    autocomplete: "new-password",
    placeholder: hasValue ? "••••••••" : "",
    oninput: (event) => {
      obj[key] = event.target.value;
      render();
      changed();
    },
  });
  const reveal = ibtn("eye", { label: t("显示"), cls: "ghost sm", onclick: () => { shown = !shown; render(); } });
  const clear = ibtn("x", {
    label: t("清除"),
    cls: "ghost sm",
    onclick: () => {
      input.value = "";
      obj[key] = obj[key] === null ? "" : null;
      render();
      changed();
    },
  });
  // Tooltip and accessible name carry the same words: the buttons are icon-only.
  const describe = (button, text) => {
    tip(button, text);
    button.setAttribute("aria-label", text);
  };
  function render() {
    if (obj[key] === null) {
      lamp.className = "lampdot";
      lamp.style.background = "var(--err)";
      tip(lamp, t("保存后清除"));
      describe(clear, t("撤销清除"));
    } else if (obj[key]) {
      lamp.className = "lampdot";
      lamp.style.background = "var(--sig)";
      tip(lamp, t("将更新"));
      describe(clear, t("清除"));
    } else {
      lamp.className = `lampdot ${hasValue ? "on" : "off"}`;
      lamp.style.background = "";
      tip(lamp, hasValue ? t("已设置") : t("未设置"));
      describe(clear, t("清除"));
    }
    clear.hidden = !hasValue && obj[key] !== null;
    reveal.hidden = !obj[key];
    reveal.replaceChildren(icon(shown ? "eye-off" : "eye"));
    describe(reveal, shown ? t("隐藏") : t("显示"));
    input.type = shown ? "text" : "password";
  }
  render();
  // A form keeps browsers' password heuristics quiet; it is never submitted.
  return h("form", { class: "secret", onsubmit: (event) => event.preventDefault() }, lamp, input, reveal, clear);
}

/**
 * Chip list editor for string arrays (hotwords). Enter, comma (ASCII or
 * full-width), blur and pastes containing separators add; Backspace on an
 * empty entry removes the last chip; duplicates are ignored. Returns
 * { el, set(values) }; `onChange` receives a copy of the list.
 */
function tagInput(values, onChange, placeholder = t("回车添加")) {
  let tags = [...(values || [])];
  const list = h("div", { class: "tags" });
  const entry = h("input", { class: "tag-entry", placeholder, "aria-label": placeholder });

  function emit() {
    onChange([...tags]);
  }
  function add(raw) {
    const items = raw.split(/[,，\n]/).map((item) => item.trim()).filter(Boolean);
    let added = false;
    for (const item of items) {
      if (!tags.includes(item)) {
        tags.push(item);
        added = true;
      }
    }
    entry.value = "";
    if (added) {
      render();
      emit();
      entry.focus();
    }
  }
  function render() {
    list.replaceChildren(
      ...tags.map((tag, index) =>
        h(
          "span",
          { class: "tag" },
          tag,
          h("button", {
            type: "button",
            "aria-label": t(`删除 ${tag}`),
            onclick: () => {
              tags.splice(index, 1);
              render();
              emit();
              entry.focus();
            },
          }, icon("x", 13)),
        ),
      ),
    );
  }
  entry.addEventListener("keydown", (event) => {
    if (event.key === "Enter" || event.key === "," || event.key === "，") {
      event.preventDefault();
      add(entry.value);
    } else if (event.key === "Backspace" && !entry.value && tags.length) {
      tags.pop();
      render();
      emit();
      entry.focus();
    }
  });
  entry.addEventListener("paste", (event) => {
    const text = event.clipboardData?.getData("text") || "";
    if (/[,，\n]/.test(text)) {
      event.preventDefault();
      add(text);
    }
  });
  entry.addEventListener("blur", () => {
    if (entry.value.trim()) add(entry.value);
  });
  render();
  return {
    el: h("div", {
      class: "tag-input",
      onclick: (event) => {
        if (event.target === event.currentTarget) entry.focus();
      },
    }, list, entry),
    set(next) {
      tags = [...(next || [])];
      render();
    },
  };
}

/**
 * Editable rows of text inputs (replacements, regex rules).
 * columns: [{ key, label, placeholder, mono }]. Rows are plain objects;
 * `onChange` gets a fresh copy. markInvalid/clearInvalid highlight the row
 * the server's preview error points at.
 */
function tableEditor({ columns, rows, onChange, addLabel = t("添加") }) {
  let data = (rows || []).map((row) => ({ ...row }));
  const tbody = h("tbody");
  const table = h(
    "table",
    { class: "tbl" },
    h("thead", {}, h("tr", {}, columns.map((column) => h("th", { text: column.label })), h("th", { "aria-label": t("操作") }))),
    tbody,
  );
  const empty = h("div", { class: "empty" }, icon(columns[0].icon || "list-plus"), t("空"));
  const snapshot = () => data.map((row) => ({ ...row }));

  function render() {
    tbody.replaceChildren(
      ...data.map((row, index) =>
        h(
          "tr",
          {},
          columns.map((column) =>
            h(
              "td",
              {},
              h("input", {
                class: `inpt${column.mono ? " mono" : ""}`,
                value: row[column.key] ?? "",
                placeholder: column.placeholder || "",
                spellcheck: "false",
                "aria-label": t(`${column.label}（第 ${index + 1} 行）`),
                oninput: (event) => {
                  row[column.key] = event.target.value;
                  onChange(snapshot());
                },
              }),
            ),
          ),
          h(
            "td",
            {},
            ibtn("trash-2", {
              label: t(`删除第 ${index + 1} 行`),
              cls: "ghost sm danger",
              onclick: () => {
                data.splice(index, 1);
                render();
                onChange(snapshot());
              },
            }),
          ),
        ),
      ),
    );
    table.hidden = data.length === 0;
    empty.hidden = data.length > 0;
  }

  const add = btn("plus", addLabel, { cls: "sm btn dashed" });

  add.addEventListener("click", () => {
    data.push(Object.fromEntries(columns.map((column) => [column.key, ""])));
    render();
    onChange(snapshot());
    tbody.lastElementChild?.querySelector("input")?.focus();
  });
  render();
  return {
    el: h("div", { class: "editor" }, table, empty, add),
    set(next) {
      data = (next || []).map((row) => ({ ...row }));
      render();
    },
    markInvalid(index, message) {
      $$("tr", tbody).forEach((tr, i) => {
        tr.classList.toggle("invalid", i === index);
        if (i === index) tip(tr, message, "t");
        else delete tr.dataset.tip;
      });
    },
    clearInvalid() {
      $$("tr", tbody).forEach((tr) => {
        tr.classList.remove("invalid");
        delete tr.dataset.tip;
      });
    },
  };
}

/** Floating unsaved-changes bar on <body>: set(dirty) shows/hides it; remove() on unmount. */
function saveBar({ onSave, onDiscard, message = t("未保存") }) {
  const save = ibtn("save", { label: t("保存"), cls: "primary" });
  const discard = ibtn("undo-2", { label: t("放弃更改") });
  const el = h("div", { class: "savebar", role: "region", "aria-label": t("保存更改") }, h("span", { class: "msg", text: message }), discard, save);
  save.addEventListener("click", () => busy(save, onSave));
  discard.addEventListener("click", async () => {
    if (await confirmDialog(t("放弃所有未保存的更改？"), { okText: t("放弃更改"), danger: true })) onDiscard();
  });
  document.body.append(el);
  return {
    el,
    set(dirty) {
      el.classList.toggle("show", dirty);
      el.setAttribute("aria-hidden", dirty ? "false" : "true");
    },
    remove() {
      el.remove();
    },
  };
}

// Each Unicode scalar occupies one or two UTF-16 units. Count scalars only
// when those bounds disagree, without allocating an array for the whole text.
function fitsDiff(a, b) {
  const limit = 4_000_000;
  const cells = a.length * b.length;
  if (cells <= limit) return true;
  if (cells > 4 * limit) return false;
  const count = text => {
    let size = 0;
    for (const _ of text) size++;
    return size;
  };
  return count(a) * count(b) <= limit;
}

function diffChars(a, b) {
  if (!a || !b) return a ? [["-", a]] : b ? [["+", b]] : [];
  if (a === b) return [["=", a]];
  let start = 0;
  while (start < a.length && a.charCodeAt(start) === b.charCodeAt(start)) start++;
  // Two different scalars can share the first or last half of a surrogate pair.
  if (start && /[\uD800-\uDBFF]/.test(a[start - 1])) start--;
  let end = a.length;
  // Only trim a suffix when the original comparison would have fallen back.
  // This preserves the server's tie break for repeated characters in short edits.
  const detailed = fitsDiff(a, b);
  if (!detailed) {
    let j = b.length;
    while (end > start && j > start && a.charCodeAt(end - 1) === b.charCodeAt(j - 1)) {
      end--;
      j--;
    }
    if (end < a.length && /[\uDC00-\uDFFF]/.test(a[end])) end++;
  }
  const parts = [];
  if (start) parts.push(["=", a.slice(0, start)]);
  const left = a.slice(start, end);
  const right = b.slice(start, b.length - (a.length - end));
  const trimmed = start > 0 || end < a.length;
  if (left && right && (detailed || (trimmed && fitsDiff(left, right)))) {
    diffMiddle(left, right, parts);
  } else {
    if (left) parts.push(["-", left]);
    if (right) parts.push(["+", right]);
  }
  if (end < a.length) parts.push(["=", a.slice(end)]);
  return parts;
}

function diffMiddle(a, b, parts) {
  const A = [...a];
  const B = [...b];
  const n = A.length;
  const width = B.length;
  const row = new Uint16Array(width + 1);
  const skip = new Uint8Array(Math.ceil(n * width / 8));
  for (let i = n - 1; i >= 0; i--) {
    let diagonal = 0;
    for (let j = width - 1; j >= 0; j--) {
      const below = row[j];
      if (A[i] === B[j]) row[j] = diagonal + 1;
      else if (below < row[j + 1]) row[j] = row[j + 1];
      else {
        const bit = i * width + j;
        skip[bit >> 3] |= 1 << (bit & 7);
      }
      diagonal = below;
    }
  }
  const push = (op, ch) => {
    const last = parts[parts.length - 1];
    if (last && last[0] === op) last[1] += ch;
    else parts.push([op, ch]);
  };
  let i = 0;
  let j = 0;
  while (i < n && j < width) {
    const bit = i * width + j;
    if (A[i] === B[j]) {
      push("=", A[i]);
      i++;
      j++;
    } else if (skip[bit >> 3] & (1 << (bit & 7))) {
      push("-", A[i++]);
    } else {
      push("+", B[j++]);
    }
  }
  while (i < n) push("-", A[i++]);
  while (j < width) push("+", B[j++]);
}

/** diffChars() rendered as <del>/<ins> spans inside a .diff block. */
function renderDiff(before, after) {
  return h(
    "div",
    { class: "diff" },
    diffChars(before, after).map(([op, text]) =>
      op === "=" ? text : h(op === "-" ? "del" : "ins", { text }),
    ),
  );
}

function downloadText(name, text, type) {
  const url = URL.createObjectURL(new Blob([text], { type }));
  h("a", { href: url, download: name }).click();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}

export { ANNOUNCED_STATE, BACKENDS, BUILD_LIMITS, INJECT_METHODS, LANGUAGE_LABELS, META_KEYS, MODEL_KIND, NATIVE, NATIVE_METHODS, STATE_LABELS, backendIcon, backendLabel, btn, busy, chip, chordName, clone, confirmDialog, cssColor, debounce, deliveryText, downloadText, effectivePrefer, emptyState, fader, fmtBytes, fmtDuration, fmtSeconds, group, ibtn, keyName, languageText, linuxOnly, note, numberInput, openDialog, pageHead, renderDiff, rocker, row, same, saveBar, secretInput, selectInput, sleep, storage, tableEditor, tagInput, textInput, tiles };
