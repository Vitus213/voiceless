import { t } from './i18n';
import { $, h, icon, setChildren, tip, toast } from './dom.js';
import { INJECT_METHODS, META_KEYS, NATIVE, NATIVE_METHODS, busy, chip, clone, deliveryText, effectivePrefer, emptyState, fader, group, ibtn, keyName, linuxOnly, note, numberInput, pageHead, rocker, row, same, selectInput, sleep, storage, textInput, tiles } from './controls.js';
import { configApplyDetails, loadFailed, recognitionChanged, saveSections, settingsBar } from './settings.js';
import { api, humanError } from './api.js';
import { app, fetchStatus, getModes, live } from './console.js';

/** Keys that only modify the key still to be pressed while a shortcut is recorded; AltGraph is ignored altogether. */
const MODIFIER_KEYS = ["Control", "Shift", "Alt", "Meta", "AltGraph"];
/** The modifier each modifier key is, as a chord names it. */
const MODIFIER_CODES = { ControlLeft: "Ctrl", ControlRight: "Ctrl", ShiftLeft: "Shift", ShiftRight: "Shift", AltLeft: "Alt", AltRight: "Alt", MetaLeft: "Super", MetaRight: "Super" };
/**
 * A chord made of modifiers alone, such as Ctrl+Win, has the first of these
 * it contains as its key, named by the right-hand key: the evdev listener
 * takes either side and presses the chord whichever modifier went down last.
 */
const MODIFIER_CHORD_KEYS = { Super: "KEY_RIGHTMETA", Shift: "KEY_RIGHTSHIFT", Alt: "KEY_RIGHTALT" };
/**
 * Hotkey & injection page: [hotkey], [inject], [audio] as one draft. The
 * key-capture widget listens for one keydown and maps KeyboardEvent.code
 * to an evdev name via /api/hotkey/keys, or for modifiers released without
 * a key; the test button shows a 3 s countdown while the server's POST
 * /api/inject/test waits before typing.
 */
function HotkeyPage() {
  const SECTIONS = ["hotkey", "inject", "audio"];
  const KEYS = [
    ["key", t("按住或点按")], ["hold_key", t("按住说话")], ["toggle_key", t("点按切换")],
    ["cancel_key", t("取消录音")], ["raw_key", t("原文直出")], ["repaste_key", t("重贴上次结果")],
  ];
  let view = null;
  let saved = null;
  let draft = null;
  let bar = null;
  let keymap = [];
  let modes = [];
  let status = null;
  const listenerSlot = h("div", { role: "status" });
  const activeSlots = new Map();
  const applySlot = h("div");
  let unsubscribeRuntime = null;
  const inputStatus = h("div", { role: "status" });
  const sourceSelect = h("select", { class: "inpt", onchange: () => {
    draft.audio.source = sourceSelect.value || null;
    changed();
  } });
  let audioDevices = null;
  let audioTimer = null;
  let overlaySupport = null;
  let mounted = false;
  let capturing = null;

  const dirty = () => saved && !same(saved, draft);
  const changed = () => bar?.set(dirty());

  function keyLabel(chord) {
    if (!chord) return "—";
    return chord.split("+").map((part) => META_KEYS.has(part) ? keyName(part) : keymap.find((item) => item.evdev === part)?.code ?? keyName(part)).join("+");
  }

  function stopCapture() {
    capturing?.close();
    capturing = null;
  }

  function keyControl(field, title) {
    const keys = draft.hotkey;
    const display = h("kbd", { class: "keycap", text: keyLabel(keys[field]) });
    const active = h("span");
    activeSlots.set(field, active);
    const recordLabel = t(`录制${title}快捷键`);
    const record = ibtn("mic", { label: recordLabel, cls: "lg" });
    const setChord = (chord) => {
      keys[field] = chord;
      display.textContent = keyLabel(chord);
      clear.disabled = !chord;
      changed();
    };
    const clear = ibtn("x", { label: t(`清除${title}快捷键`), cls: "lg", disabled: !keys[field], onclick: () => setChord(null) });
    record.addEventListener("click", () => {
      const wasRecording = capturing?.field === field;
      stopCapture();
      if (wasRecording) return;
      display.classList.add("listening");
      display.textContent = t("按键…");
      record.replaceChildren(icon("x"));
      record.setAttribute("aria-label", t("取消录制快捷键"));
      /** The modifiers down at a key event, as a chord names them. */
      const modifiersOf = (event) => [[event.ctrlKey, "Ctrl"], [event.altKey, "Alt"], [event.shiftKey, "Shift"], [event.metaKey, "Super"]]
        .filter(([down]) => down).map(([, name]) => name);
      /** Saves the chord unless another shortcut is pressed by the same keys. */
      const commit = (key, modifiers) => {
        // The single key of 按住或点按 is pressed with any modifiers held, so it overlaps every shortcut on that key.
        const bare = (name, parts) => name === "key" && parts.length === 0;
        const conflict = KEYS.find(([other]) => {
          if (field === other || !keys[other]) return false;
          const parts = keys[other].split("+");
          if (parts.pop() !== key) return false;
          return bare(field, modifiers) || bare(other, parts) || same(parts.sort(), [...modifiers].sort());
        });
        const chord = [...modifiers, key].join("+");
        if (conflict) {
          toast(t(`${keyLabel(chord)} 已用于${conflict[1]}`), "warn");
          return;
        }
        setChord(chord);
      };
      // Modifiers are held while the key of the chord is awaited. A chord of
      // modifiers alone is complete once the first of them is released.
      let held = [];
      const onKeyUp = (event) => {
        if (held.length === 0 || !["Control", "Shift", "Alt", "Meta"].includes(event.key)) return;
        const pressed = held;
        held = [];
        // Ctrl on its own only modifies the key still to come.
        if (pressed.length === 1 && pressed[0] === "Ctrl") return;
        // One right Alt, Shift or Win key is a key of its own.
        const lone = pressed.length === 1 && !event.code.startsWith("Control") && keymap.find((item) => item.code === event.code);
        // A native listener presses a chord only once its own key went down,
        // so a chord of modifiers is not offered there.
        const chord = pressed.length > 1 && !NATIVE && Object.entries(MODIFIER_CHORD_KEYS)
          .find(([name, evdev]) => pressed.includes(name) && keymap.some((item) => item.evdev === evdev));
        const key = lone ? lone.evdev : chord?.[1];
        stopCapture();
        if (!key) {
          toast(t(`无法录制 ${event.code || event.key}`), "warn");
          return;
        }
        commit(key, lone ? [] : pressed.filter((name) => name !== chord[0]));
      };
      const onKey = (event) => {
        event.preventDefault();
        event.stopPropagation();
        if (event.repeat || event.key === "AltGraph") return;
        if (MODIFIER_KEYS.includes(event.key)) {
          held = [...new Set([...modifiersOf(event), MODIFIER_CODES[event.code]])].filter(Boolean);
          return;
        }
        stopCapture();
        const modifiers = modifiersOf(event);
        if (event.key === "Escape" && field !== "cancel_key" && !modifiers.length) return;
        const entry = keymap.find((item) => item.code === event.code);
        if (!entry) {
          toast(t(`无法录制 ${event.code || event.key}`), "warn");
          return;
        }
        commit(entry.evdev, modifiers);
      };
      capturing = {
        field,
        close() {
          window.removeEventListener("keydown", onKey, true);
          window.removeEventListener("keyup", onKeyUp, true);
          display.classList.remove("listening");
          display.textContent = keyLabel(keys[field]);
          record.replaceChildren(icon("mic"));
          record.setAttribute("aria-label", recordLabel);
        },
      };
      window.addEventListener("keydown", onKey, true);
      window.addEventListener("keyup", onKeyUp, true);
    });
    return row(title, h("div", { class: "inline" }, display, record, clear, active));
  }

  function keyCard() {
    const k = draft.hotkey;

    const ctrlOptions = [...modes.map((mode) => [mode.id, mode.name || mode.id]), ["raw", t("原文直出")]];
    const modeOptions = [["", t("默认")], ...ctrlOptions];
    if (k.ctrl_mode && !ctrlOptions.some(([id]) => id === k.ctrl_mode)) ctrlOptions.push([k.ctrl_mode, k.ctrl_mode]);

    return group(
      "key-round",
      t("按键"),
      null,
      h(
        "div",
        { class: "inset" },
        h("div", { class: "grid" },
          ...KEYS.map(([field, title]) => keyControl(field, title)),
          row(t("点按与按住模式"), selectInput(k, "mode", modeOptions, changed)),
          row(t("Ctrl 模式"), selectInput(k, "ctrl_mode", ctrlOptions, changed)),
          row(t("按住阈值"), fader(k, "hold_threshold_ms", changed, { min: 100, max: 1000, step: 10, format: (v) => `${v} ms`, label: t("按住阈值") })),
          listenerSlot),
        h("details", { class: "fold" }, h("summary", {}, icon("terminal"), t("快捷键的 CLI 命令")),
          h("div", { class: "fold-body" }, ...[
            [t("按住说话"), "voiceless ctl start / voiceless ctl stop"],
            [t("点按切换"), "voiceless ctl toggle"], [t("取消录音"), "voiceless ctl cancel"],
            [t("原文直出"), "voiceless ctl toggle --mode raw"], [t("重贴上次结果"), "voiceless ctl repaste"],
          ].map(([label, command]) => row(label, h("code", { text: command }))))),
      ),
    );
  }

  function listenerStatus() {
    if (!status?.hotkey) return chip(t("后台未运行"), "err");
    const { portal, error } = status.hotkey;
    return h("div", { class: "inline" },
      status.state !== "idle" ? chip(status.state === "recording" ? t("录音中") : t("识别中"), "ok") : null,
      error ? note("circle-alert", error) : null,
      portal?.trigger ? chip(t(`系统快捷键 ${portal.trigger}`), "ok") : null,
      portal?.error ? tip(chip(t("系统快捷键不可用"), "dashed"), portal.error, "b") : null);
  }

  function renderRuntime(nextStatus) {
    status = nextStatus;
    for (const [field, slot] of activeSlots) {
      const binding = status?.hotkey?.bindings?.find((value) => value.field === field);
      setChildren(slot, binding ? chip(`${keyLabel(binding.chord)}${t(binding.keyboards ? " 已生效" : " 不可用")}`, binding.keyboards ? "ok" : "err") : null);
    }
    listenerSlot.replaceChildren(listenerStatus());
    setChildren(applySlot, configApplyDetails(status, saved?.revision, reload));
  }

  /**
   * [inject] method as tiles; the preedit rocker only applies to fcitx5. A
   * native runtime has the paste and the copy alone: it pastes for every
   * saved preference but an explicit copy, which is shown as that paste
   * without writing anything over the saved preference.
   */
  function injectCard() {
    const i = draft.inject;
    const preedit = h("div", { hidden: i.prefer !== "fcitx5" }, rocker(i, "preedit", changed, t("输入框内实时预编辑"), { tip: t("识别中的文字以预编辑显示在光标处，说完正式上屏") }));
    const methodTiles = tiles(
      INJECT_METHODS.filter(([value]) => !NATIVE || NATIVE_METHODS.includes(value))
        .map(([value, title, iconName]) => ({ value, icon: iconName, title, tip: value === "fcitx5" ? t("经输入法提交，和打字同一条路，不占用剪贴板") : value === "clipboard" ? t("写入剪贴板后粘贴") : value === "copy" ? t("只放入剪贴板，由你自己粘贴") : t("模拟按键逐字输入") })),
      effectivePrefer(i.prefer),
      (value) => {
        // Picking the method already in effect keeps a Linux preference as saved.
        if (value === effectivePrefer(i.prefer)) return;
        i.prefer = value;
        preedit.hidden = value !== "fcitx5";
        changed();
      },
    );
    return group(
      "text-cursor-input",
      t("上屏"),
      null,
      methodTiles.el,
      linuxOnly(
        h("div", { class: "rockers", style: { marginTop: "18px" } }, preedit, rocker(i, "clipboard_fallback", changed, t("失败时回退剪贴板"))),
        h("details", { class: "fold", style: { marginTop: "18px" } },
          h("summary", {}, icon("terminal"), t("命令")),
          h("div", { class: "fold-body grid" },
            row(t("粘贴工具"), textInput(i, "paste_tool", changed, { mono: true })),
            row(t("粘贴参数"), textInput(i, "paste_command", changed, { mono: true })),
            row("wl-copy", textInput(i, "wl_copy_command", changed, { mono: true })),
            row("wtype", textInput(i, "wtype_command", changed, { mono: true })),
            row(t("X11 剪贴板"), textInput(i, "x11_clipboard_command", changed, { mono: true, placeholder: "xsel --clipboard --input" })),
            row(t("粘贴前聚焦"), textInput(i, "focus_command", changed, { mono: true })),
            row(t("超时"), numberInput(i, "timeout_seconds", changed, { min: 0.5, max: 60, step: 0.5 }), { tip: t("秒") }))),
      ),
    );
  }

  /** Test injection: send the request first, count down 3 s, then show the InjectionResult. */
  function testCard() {
    const text = h("input", { class: "inpt", value: storage.get("injectTest", t("Voiceless 上屏测试 ✓")), "aria-label": t("测试文字") });
    const result = h("div", { class: "note" });
    const run = ibtn("play", { label: t("测试上屏"), cls: "primary lg" });
    run.addEventListener("click", () =>
      busy(run, async () => {
        storage.set("injectTest", text.value);
        if (dirty()) toast(t("测试使用的是已保存的设置"), "warn");
        const overlay = h("div", { class: "countdown", role: "status" }, h("div", { class: "n" }, "3"));
        document.body.append(overlay);
        const request = api("/api/inject/test", { method: "POST", body: { text: text.value, delay_ms: 3000 } });
        for (const n of [3, 2, 1]) {
          $(".n", overlay).textContent = String(n);
          await sleep(1000);
        }
        overlay.remove();
        result.replaceChildren();
        try {
          const injection = (await request).injection || {};
          result.className = `note ${injection.ok ? "ok" : "err"}`;
          result.append(icon(injection.ok ? "check" : "circle-x"), h("span", { text: deliveryText(injection) }));
        } catch (error) {
          result.className = "note err";
          result.append(icon("circle-x"), h("span", { text: humanError(error) }));
        }
      }),
    );
    return group("play", t("测试"), null, h("div", { class: "inline" }, text, run), result);
  }

  function renderMicrophone() {
    if (!draft) return;
    const { microphones = [], effective, error } = audioDevices || {};
    const source = draft.audio.source || "";
    const options = microphones.map(({ id, label }) => h("option", { value: id, text: label }));
    if (source && !microphones.some(({ id }) => id === source)) {
      options.push(h("option", { value: source, text: t(`${source}（未连接）`) }));
    }
    sourceSelect.replaceChildren(h("option", { value: "", text: t("跟随系统默认") }), ...options);
    sourceSelect.value = source;
    setChildren(inputStatus,
      effective ? note("mic", t(`当前麦克风 · ${microphones.find(({ id }) => id === effective)?.label || effective}`)) : null,
      error ? note("circle-alert", error, "warn") : null,
    );
  }

  async function refreshMicrophone() {
    let next;
    try {
      next = await api("/api/desktop/audio", { quiet: true });
    } catch (error) {
      next = { error: humanError(error) };
    }
    if (!mounted) return;
    if (!same(next, audioDevices)) {
      audioDevices = next;
      renderMicrophone();
    }
    audioTimer = setTimeout(refreshMicrophone, 2000);
  }

  function microphoneCard() {
    return group("mic", t("麦克风"), null, row(t("输入设备"), sourceSelect), inputStatus);
  }

  /**
   * [audio]: media pause and start/stop cues, and the recording overlay
   * where the desktop has one. A native runtime names its window instead;
   * the probe's own reasons are the Linux tools' diagnostics.
   */
  function audioCard() {
    const a = draft.audio;
    return group(
      "volume-2",
      t("声音"),
      null,
      overlaySupport?.available ? linuxOnly(row(t("录音浮层"), selectInput(a, "overlay", [
        [null, t("跟随桌面设置")], [true, t("显示")], [false, t("关闭")],
      ], changed), { tip: t("由桌面已启用的 Eww 浮层显示") }))
        : NATIVE ? note("info", t("录音状态显示在 Voiceless 窗口中"))
        : overlaySupport?.reason ? note("circle-alert", overlaySupport.reason) : null,
      h("div", { class: "rockers" },
        rocker(a, "pause_media", changed, t("录音时暂停音乐"), { tip: t("结束后自动恢复播放") }),
        rocker(a, "cues", changed, t("开始与结束提示音"))),
    );
  }

  function build() {
    stopCapture();
    activeSlots.clear();
    view.replaceChildren(pageHead(t("快捷键与上屏")), applySlot, microphoneCard(), keyCard(), injectCard(), testCard(), audioCard());
    renderMicrophone();
    renderRuntime(status);
  }

  /** Fetch the sections into saved/draft (key normalised to null) and the listener status. */
  async function reload() {
    const config = await api("/api/config");
    saved = Object.fromEntries(SECTIONS.map((name) => [name, clone(config[name] || {})]));
    saved.revision = config.revision;
    for (const [field] of KEYS) saved.hotkey[field] ??= null;
    draft = clone(saved);
    try {
      status = await fetchStatus();
    } catch {
      status = null;
    }
    build();
    changed();
  }

  return {
    async mount(target) {
      view = target;
      mounted = true;
      view.append(pageHead(t("快捷键与上屏")), emptyState("key-round", t("读取中…")));
      bar = settingsBar(() => saveSections(saved, draft, SECTIONS), reload, () => {
        draft = clone(saved);
        build();
        changed();
      });
      unsubscribeRuntime = live.subscribe((event) => {
        if (recognitionChanged(event) || event.type === "hotkey") renderRuntime(app.status);
      });
      const [keys, modeList, overlay] = await Promise.all([
        api("/api/hotkey/keys", { quiet: true }).catch(() => []), getModes(),
        api("/api/desktop/overlay", { quiet: true }).catch(() => null),
      ]);
      overlaySupport = overlay;
      keymap = keys || [];
      modes = modeList;
      try {
        await reload();
        if (mounted) void refreshMicrophone();
      } catch (error) {
        view.replaceChildren(pageHead(t("快捷键与上屏")), loadFailed(error));
      }
    },
    unmount() {
      stopCapture();
      mounted = false;
      clearTimeout(audioTimer);
      unsubscribeRuntime?.();
      bar?.remove();
    },
    isDirty: dirty,
  };
}

export { HotkeyPage };
