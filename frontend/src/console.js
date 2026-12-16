import { api, isDaemonDown, refreshToken, withToken } from './api.js';
import { ANNOUNCED_STATE, STATE_LABELS, busy, chordName, cssColor, debounce, deliveryText, fmtSeconds, ibtn, storage } from './controls.js';
import { $, h, icon, setChildren, tip, waveformContext } from './dom.js';
import { t } from './i18n';

/**
 * @typedef {{id: number, practice?: boolean, purpose?: 'dictation' | 'practice' | 'narration', phase?: string, error?: string,
 * transcript?: {is_final: boolean, authoritative_text: string}}} SessionStatus
 * @typedef {{runtime_id: string, session_id: number | null, state: string, backend: string,
 * configured?: boolean, session?: SessionStatus, engine?: {loaded: boolean, error?: string},
 * config_apply?: {active_revision: string, state: string, error?: string},
 * hotkey?: {bindings?: Array<{field: string, chord: string, keyboards: number}>,
 * portal?: {trigger?: string}}}} RuntimeStatus
 */
/** @type {{state: string | null, mode: string, status: RuntimeStatus | null}} */
const app = {
  state: null,
  mode: "quick",
  status: null,
};

/** The shared event feed. Every connection begins with a snapshot. */
const live = {
  source: null,
  listeners: new Set(),
  retry: 1000,
  runtimeId: null,
  sequence: -1,
  sessionId: null,
  reconnectTimer: null,
  connected: false,
  connect() {
    if (this.source || this.reconnectTimer !== null) return;
    const source = new EventSource(withToken("/api/events"));
    this.source = source;
    source.onmessage = (message) => {
      if (source !== this.source) return;
      let event;
      try {
        event = JSON.parse(message.data);
      } catch {
        return;
      }
      if (event.type === "snapshot") {
        const status = event.status;
        if (status.runtime_id === this.runtimeId && status.event_sequence < this.sequence) return;
        this.adoptStatus({ ...status, default_mode: event.default_mode });
        this.connected = true;
        this.retry = 1000;
      } else {
        if (event.runtime_id !== this.runtimeId || event.event_sequence <= this.sequence) return;
        this.sequence = event.event_sequence;
        if (event.type === "state") {
          this.sessionId = event.state === "idle" ? null : event.session_id;
          app.state = event.state;
          if (event.mode) app.mode = event.mode;
        }
        applyRuntimeEvent(app.status, event);
      }
      if (event.type === "snapshot" || event.type === "state") renderLamp();
      this.publish(event);
    };
    source.onerror = () => {
      if (source !== this.source) return;
      source.close();
      this.source = null;
      this.connected = false;
      if (app.state !== "down") app.state = null;
      this.publish({ type: "connection", state: app.state });
      refreshStatus();
      this.reconnectTimer = setTimeout(async () => {
        await refreshToken().catch(() => {}); // The next connection reports availability.
        this.reconnectTimer = null;
        this.connect();
      }, this.retry);
      this.retry = Math.min(this.retry * 2, 10_000);
    };
  },
  adoptStatus(status) {
    this.runtimeId = status.runtime_id;
    this.sequence = status.event_sequence;
    this.sessionId = status.session_id;
    app.state = status.state;
    app.mode = status.mode || app.mode;
    app.status = status;
  },
  publish(event) {
    for (const listener of this.listeners) {
      try {
        listener(event);
      } catch (error) {
        console.error(error);
      }
    }
  },
  scope() {
    return { runtime_id: this.runtimeId, session_id: this.sessionId ?? undefined };
  },
  subscribe(listener) {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  },
};

function applyRuntimeEvent(status, event) {
  status.event_sequence = event.event_sequence;
  if (event.type === "paused") status.paused = event.paused;
  if (event.config_apply) status.config_apply = event.config_apply;
  if (event.hotkey) status.hotkey = event.hotkey;
  if (event.type === "config-apply" || event.type === "hotkey") return;
  if (event.type === "engine") {
    if (event.configured != null) status.configured = event.configured;
    status.engine = event.engine;
    status.backend = event.backend;
    status.fallback_backend = event.fallback_backend;
    return;
  }
  if (event.type === "state") {
    status.state = event.state;
    status.mode = event.mode;
    status.session_id = event.state === "idle" ? null : event.session_id;
    if (event.state === "recording") status.session = { id: event.session_id, config_revision: event.config_revision, practice: event.practice, purpose: event.purpose };
  }
  const session = status.session;
  if (!session || session.id !== event.session_id) return;
  switch (event.type) {
    case "state":
      session.phase = event.phase;
      session.error = event.error;
      break;
    case "backend-selected": session.backend_selection = event.backend_selection; break;
    case "devices-loaded": session.devices = event.devices; break;
    case "output":
      session.output = event.output;
      status.mode = event.output.selection.mode;
      break;
    case "ready": if (status.state === "recording") session.phase = "recording"; break;
    case "transcript": session.transcript = event.transcript; break;
    case "phase":
      session.phase = event.phase;
      if (event.phase === "no-speech") session.transcript = null;
      break;
    case "finalized":
      session.phase = "completed";
      session.injection = event.injection;
      break;
    case "cancelled": session.phase = "cancelled"; break;
    case "error":
      session.phase = "failed";
      session.error = event.message;
      break;
  }
}

// Coalesce the shell and page's initial reads. Explicit post-write reads stay fresh.
let pendingStatus;
function pollStatus() {
  return pendingStatus ??= fetchStatus().finally(() => { pendingStatus = null; });
}

async function fetchStatus() {
  try {
    const status = await api("/api/status", { quiet: true });
    if (live.connected && status.runtime_id === live.runtimeId && status.event_sequence >= live.sequence) {
      if (status.event_sequence > live.sequence) {
        live.adoptStatus(status);
        live.publish({ type: "snapshot", status });
      } else {
        app.status = status;
        deck.renderStatus(status);
      }
    }
    return live.connected ? app.status : status;
  } catch (error) {
    if (isDaemonDown(error) && !live.connected) {
      app.status = null;
      app.state = "down";
      live.publish({ type: "connection", state: app.state });
    }
    throw error;
  } finally {
    renderLamp();
  }
}

/** Debounced status refresh, fired by SSE open/error and after engine reloads. */
const refreshStatus = debounce(() => fetchStatus().catch(() => {}), 300);

/** Rail lamp from app.state; with no known state it shows the SSE connection instead. */
function renderLamp() {
  const el = $("#lamp");
  const state = app.state || "unknown";
  const label = STATE_LABELS[state] || (live.connected ? t("已连接") : t("未连接"));
  if (el.dataset.state === state && el.dataset.tip === label) return;
  el.dataset.state = state;
  el.dataset.tip = label;
  el.setAttribute("aria-label", label);
}

/** Whether the user or the system asked for less motion: the waveform then stays still. */
const motionReduced = () => document.documentElement.dataset.motion === "reduced";

/**
 * Text for assistive technology. The page keeps one polite live region and
 * only session phases and results go through it: the live transcript and
 * the waveform are not announced.
 * @param {string} message
 */
function announce(message) {
  if (!message) return;
  const region = $("#announcer");
  // Emptied first, so that the same words are spoken again the next time.
  region.replaceChildren();
  requestAnimationFrame(() => region.append(message));
}

/** Suspend or resume dictation on the daemon; the paused event brings the new state back. */
async function setPaused(paused) {
  try {
    await api("/api/session/pause", { method: "POST", body: { paused }, quiet: true });
  } catch { /* toast shown */ }
  fetchStatus().catch(() => {});
}

/** Icon + big number + unit, used for the session readouts. */
function readout(iconName, label) {
  const value = h("b", { text: "–" });
  const unit = h("small");
  const el = tip(h("span", { class: "ro" }, icon(iconName), value, unit), label, "b");
  return {
    el,
    set(next, unitText = "") {
      if (value.textContent !== next) value.textContent = next ?? "–";
      if (unit.textContent !== unitText) unit.textContent = unitText;
    },
  };
}

/**
 * The deck: push-to-talk key, rolling waveform, latest transcript, mode
 * picker and session readouts. It lives above every page and follows the
 * shared event stream, so a session can be started and watched anywhere.
 */
const deck = {
  els: {},
  bars: new Float32Array(220),
  level: 0,
  target: 0,
  tick: 0, // frame parity: the history scrolls on every second frame
  frame: null,

  state: null,
  previous: null,
  /** Whether the daemon is paused, as last rendered. */
  paused: false,
  /** Confirmed text of the current session, announced with its outcome. */
  text: "",
  hotkey: null,
  unsubscribe: null,

  build() {
    const e = this.els;
    e.ptt = h("button", { type: "button", class: "ptt", onclick: () => this.toggle() });
    e.canvas = h("canvas", { class: "ribbon", "aria-hidden": "true" });
    e.ticker = h("div", { class: "ticker", "aria-label": t("识别文字") });
    e.cancel = ibtn("x", {
      label: t("取消"),
      cls: "danger lg",
      onclick: (event) => {
        if (!live.connected || live.sessionId === null) return;
        const body = live.scope();
        return busy(event.currentTarget, () => api("/api/session/cancel", { method: "POST", body }).catch(() => {}));
      },
    });
    /** Suspend every start until resumed (the hotkey included); what is in progress finishes. */
    e.pause = ibtn("pause", {
      label: t("暂停听写"),
      cls: "ghost",
      onclick: (event) => busy(event.currentTarget, () => setPaused(!app.status?.paused)),
    });
    e.repaste = ibtn("corner-down-left", {
      label: t("重贴上次结果"),
      cls: "ghost",
      onclick: (event) => busy(event.currentTarget, () => api("/api/session/repaste", { method: "POST", quiet: true }).catch(() => {})),
    });
    tip(e.cancel, t("取消"));
    tip(e.repaste, t("重贴上次结果"));
    e.mode = h("select", {
      class: "inpt",
      "aria-label": t("模式"),
      style: { width: "auto" },
      onchange: () => storage.set("liveMode", e.mode.value),
    });
    e.roFinal = readout("timer", t("松手到出字"));
    e.roAudio = readout("clock", t("语音时长"));
    e.roChars = readout("type", t("字数"));
    $("#deck").append(
      e.ptt,
      e.canvas,
      e.ticker,
      $("#menu"),
      h("div", { class: "deck-side" },
        h("div", { class: "deck-tools" }, e.mode, e.pause, e.repaste, e.cancel),
        h("div", { class: "readouts" }, e.roFinal.el, e.roAudio.el, e.roChars.el)),
    );
    this.setText();
    this.setState(null);
    this.showSession(null);
    this.unsubscribe = live.subscribe((event) => this.onEvent(event));
    const repaint = () => this.invalidate();
    new ResizeObserver(repaint).observe(e.canvas);
    new MutationObserver(repaint).observe(document.documentElement, { attributes: true, attributeFilter: ["data-motion", "data-theme", "data-scheme"] });
  },

  /** Start (with the picked mode) or stop, depending on the current state. */
  async toggle() {
    if (!live.connected) return;
    const mode = this.els.mode.value;
    storage.set("liveMode", mode);
    const recording = this.state === "recording";
    await busy(this.els.ptt, async () => {
      try {
        const body = recording ? live.scope() : { mode, runtime_id: live.runtimeId };
        await api(recording ? "/api/session/stop" : "/api/session/start", { method: "POST", body });
      } catch { /* toast already shown */ }
    });
    this.setState(this.state);
    fetchStatus().catch(() => {});
  },

  /** Reflect a session state in the key, the cancel button and the mode picker. */
  setState(next) {
    if (this.state !== next) this.invalidate();
    this.state = next;
    const e = this.els;
    const down = next === "down";
    const recording = next === "recording";
    const stopping = next === "stopping";
    e.ptt.setAttribute("aria-pressed", String(recording));
    e.ptt.classList.toggle("busy", stopping);
    this.paused = Boolean(app.status?.paused);
    e.ptt.disabled = down || stopping || next == null || this.paused;
    setChildren(e.ptt,
      icon(recording ? "square" : stopping ? "refresh-cw" : "mic"),
      h("span", { class: "action" }, recording ? t("停止并识别") : stopping ? t("识别中") : this.paused ? t("听写已暂停") : down ? t("后台未运行") : t("开始录音")),
      this.hotkey ? h("kbd", { class: "k", text: chordName(this.hotkey) }) : null,
    );
    tip(e.ptt, recording ? t("停止并识别") : this.paused ? t("听写已暂停") : down ? t("后台未运行") : t("开始录音"), "r");
    e.ptt.setAttribute("aria-label", recording ? t("停止并识别") : t("开始录音"));
    const pauseLabel = this.paused ? t("继续听写") : t("暂停听写");
    e.pause.replaceChildren(icon(this.paused ? "play" : "pause"));
    e.pause.setAttribute("aria-pressed", String(this.paused));
    e.pause.setAttribute("aria-label", pauseLabel);
    tip(e.pause, pauseLabel);
    e.cancel.hidden = !(recording || stopping);
    e.mode.disabled = next !== "idle";
    if (!recording) this.target = 0;
    if (recording && this.previous !== "recording") this.setText();
    // Losing the runtime is named once here: the lamp used to say it, and
    // was spoken over the phases.
    if (down && this.previous !== "down") announce(t("后台未运行"));
    this.previous = next;
    renderLamp();
  },

  /** Engine, hotkey and the session's mode from /api/status. */
  renderStatus(status) {
    if (status.state && status.state !== this.state) this.setState(status.state);
    else if (Boolean(status.paused) !== this.paused) this.setState(this.state);
    const shortcut = status.hotkey?.bindings?.find((binding) => binding.keyboards && ["hold_key", "toggle_key", "key"].includes(binding.field));
    const key = shortcut?.chord ?? status.hotkey?.key ?? null;
    if (key !== this.hotkey) {
      this.hotkey = key;
      this.setState(this.state);
    }
    this.showSession(status.last_session);
  },

  setText(snapshot) {
    this.text = renderTranscript(this.els.ticker, snapshot, t("按下快捷键，说的话会出现在这里"));
  },

  /** Last-session stats: stop-to-text ms, audio seconds, characters. */
  showSession(session) {
    const e = this.els;
    if (!session) {
      e.roFinal.set("–");
      e.roAudio.set("–");
      e.roChars.set("–");
      return;
    }
    e.roFinal.set(session.stop_to_final_ms != null ? String(Math.round(session.stop_to_final_ms)) : "–", "ms");
    e.roAudio.set(fmtSeconds(session.audio_seconds), "s");
    e.roChars.set(session.chars != null ? String(session.chars) : "–", t("字"));
  },

  /** SSE dispatcher: state, transcript, level and session events reach the deck. */
  onEvent(event) {
    switch (event.type) {
      case "snapshot": {
        this.renderStatus(app.status);
        this.setText(event.status.session?.transcript);
        break;
      }
      case "connection":
        this.setState(event.state);
        break;
      case "state":
        this.setState(event.state);
        announce(ANNOUNCED_STATE[event.state] ?? "");
        break;
      case "transcript": {
        this.setText(event.transcript);
        break;
      }
      case "phase":
        if (event.phase === "no-speech") {
          this.setText();
          announce(t("没有识别到语音"));
        }
        break;
      case "level":
        this.target = Math.min(1, Math.pow(Math.max(0, event.rms || 0) * 3, 0.6));
        break;
      case "session":
        this.showSession(event);
        break;
      case "paused":
        this.setState(this.state);
        announce(event.paused ? t("听写已暂停") : t("听写已继续"));
        break;
      case "finalized": {
        // The result, then what became of it: spoken once, after the final text.
        const injection = event.injection;
        // A practice never types: its outcome is that it is over.
        const outcome = app.status?.session?.practice ? t("试说完成") : injection == null ? t("未上屏") : deliveryText(injection);
        announce([this.text, outcome].filter(Boolean).join("，"));
        break;
      }
      case "cancelled":
        announce(t("已取消"));
        break;
      case "error":
        announce(t(`出错：${event.message}`));
        break;
      default:
        break;
    }
  },
  invalidate() {
    this.frame ??= requestAnimationFrame(() => {
      this.frame = null;
      if (!motionReduced()) this.advance();
      this.paint();
    });
  },

  // Stop scheduling frames when the last audible sample has scrolled out.
  advance() {
    const recording = this.state === "recording";
    this.level += (this.target - this.level) * (this.target > this.level ? 0.5 : 0.12);
    this.target *= 0.92;
    if (++this.tick % 2 === 0) {
      this.bars.copyWithin(0, 1);
      this.bars[this.bars.length - 1] = recording ? this.level : 0;
    }
    if (recording || this.level > 0.002 || this.bars.some(bar => bar > 0.002)) this.invalidate();
  },

  /** The history as mirrored strokes: newest in amber, older fading to the cool trace. */
  paint() {
    const canvas = this.els.canvas;
    const { clientWidth: width, clientHeight: height } = canvas;
    if (!width || !height) return;
    const ctx = waveformContext(canvas, width, height);
    const sig = cssColor("--sig");
    const cool = cssColor("--cool");
    const bars = this.bars;
    const n = bars.length;
    const step = width / n;
    const mid = height / 2;
    ctx.lineWidth = Math.max(1.5, step * 0.55);
    ctx.lineCap = "round";
    for (let i = 0; i < n; i++) {
      const x = i * step + step / 2;
      const age = (n - 1 - i) / n;
      const v = bars[i];
      ctx.beginPath();
      if (v < 0.012) {
        ctx.globalAlpha = 0.35;
        ctx.strokeStyle = cool;
        ctx.moveTo(x, mid - 0.75);
        ctx.lineTo(x, mid + 0.75);
      } else if (age < 0.3) {
        ctx.globalAlpha = 1 - age * 1.6;
        ctx.strokeStyle = sig;
        const hh = 2 + v * (mid - 3);
        ctx.moveTo(x, mid - hh);
        ctx.lineTo(x, mid + hh);
      } else {
        ctx.globalAlpha = (1 - age) * 0.9;
        ctx.strokeStyle = cool;
        const hh = 2 + v * (mid - 3);
        ctx.moveTo(x, mid - hh);
        ctx.lineTo(x, mid + hh);
      }
      ctx.stroke();
    }
    ctx.globalAlpha = 1;
  },
};

/** Modes sorted by sort_order; falls back to the built-in "快速" entry when the API fails. */
let modesCache = null;
let pendingModes;
async function loadModes(quiet = false) {
  const modes = await api("/api/modes", { quiet });
  return modesCache = modes.sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0));
}
function getModes() {
  if (modesCache) return Promise.resolve(modesCache);
  return pendingModes ??= loadModes(true).catch(() => modesCache = [{ id: "quick", name: t("快速"), builtin: true }])
    .finally(() => { pendingModes = null; });
}

/** Mode name for a history row ("quick" -> "快速输入"); the id itself for an unknown or deleted mode. */
function modeName(id) {
  return (modesCache || []).find((mode) => mode.id === id)?.name || id;
}

/** Fill the deck's mode picker once the modes are known. */
async function fillDeckModes() {
  const modes = await getModes();
  const select = deck.els.mode;
  select.replaceChildren(
    h("option", { value: "" }, t("按应用自动选择")),
    ...modes.map((mode) => h("option", { value: mode.id }, mode.name || mode.id)),
  );
  const remembered = storage.get("liveMode", null);
  if (remembered && modes.some((mode) => mode.id === remembered)) select.value = remembered;
}

/** One request at a time, paused while hidden and refreshed on return. */
function pollVisible(refresh, interval) {
  let timer, running = false, stopped = false;
  async function tick() {
    clearTimeout(timer);
    if (running || document.hidden || stopped) return;
    running = true;
    try { await refresh(); }
    finally {
      running = false;
      if (!stopped && !document.hidden) timer = setTimeout(tick, interval);
    }
  }
  document.addEventListener("visibilitychange", tick);
  if (!document.hidden) timer = setTimeout(tick, interval);
  return () => {
    stopped = true;
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", tick);
  };
}

function renderTranscript(container, snapshot, placeholder) {
  const segments = snapshot?.confirmed_segments?.join("") || "";
  const partial = snapshot?.partial_text || "";
  const final = snapshot?.is_final;
  const confirmed = final || (!segments && !partial) ? snapshot?.authoritative_text || segments + partial : segments;
  setChildren(container,
    placeholder && !confirmed && !partial ? h("span", { class: "placeholder", text: placeholder }) : null,
    h("span", { class: "confirmed", text: confirmed }),
    !final && partial ? h("span", { class: "partial", text: partial }) : null);
  return confirmed;
}

export { app, deck, fetchStatus, fillDeckModes, getModes, live, loadModes, modeName, pollStatus, pollVisible, readout, refreshStatus, renderLamp, renderTranscript };
