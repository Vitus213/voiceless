import { h, icon, setChildren, toast } from './dom.js';
import { t } from './i18n';
import { deliveryText, fmtDuration, group, ibtn, note, pageHead } from './controls.js';
import { app, live, pollStatus, renderTranscript } from './console.js';
import { outputTrace } from './modes.js';
import { configApplyDetails, gpuBar, recognitionChanged, recognitionDetails, reloadEngine } from './settings.js';
import { api, isDaemonDown } from './api.js';

/**
 * Live page: the session transcript as a sheet under a state bar with a
 * recording clock, the result note, the engine strip and the daemon log.
 * Subscribes to the SSE stream; polls /api/status every 5 s for engine and GPU.
 */
function LivePage() {
  const stateLabel = h("span", { text: t("待命") });
  const clock = h("span", { class: "mono" });
  const body = h("div", { class: "sheet-body" });
  const els = {
    sheet: h("div", { class: "sheet", "aria-label": t("识别文字") }),
    note: h("div", { class: "note" }),
    engine: h("div"),
    output: h("div", { class: "stack" }),
    log: h("pre", { class: "logbox", tabindex: "0", "aria-label": t("实时日志") }),
  };
  let unsubscribe = null;
  let clockTimer = null;
  let startedAt = 0; // recording start, for the clock in the sheet bar
  let logLines = [];
  const fold = h("details", { class: "fold", ontoggle: renderLogs }, h("summary", {}, icon("chevron-down"), t("日志")), h("div", { class: "fold-body" }, els.log));
  let shownState; // the last state showState() rendered

  function setNote(iconName, text, cls = "") {
    els.note.className = `note ${cls}`;
    setChildren(els.note, iconName ? icon(iconName) : null, h("span", { text }));
  }

  /** Render a transcript snapshot: confirmed segments + underlined partial until is_final. */
  function showTranscript(snapshot) {
    els.sheet.classList.toggle("final", Boolean(snapshot.is_final));
    renderTranscript(body, snapshot);
    els.sheet.scrollTop = els.sheet.scrollHeight;
  }

  function resetTranscript() {
    els.sheet.classList.remove("final");
    body.replaceChildren();
    showPlaceholder();
    setNote("", "");
    els.output.replaceChildren();
  }

  function showPlaceholder() {
    if (body.firstChild && !body.querySelector('.placeholder')) return;
    const text = shownState === 'recording' ? t('正在聆听…')
      : shownState === 'idle' ? t('按下快捷键，说的话会出现在这里') : '';
    setChildren(body, text ? h('span', { class: 'placeholder', text }) : null);
  }

  /** Session state on the sheet bar; the clock runs from the recording start until the next state. */
  function showState(state) {
    if (state === shownState) return;
    shownState = state;
    showPlaceholder();
    const recording = state === "recording";
    els.sheet.classList.toggle("rec", recording);
    stateLabel.textContent = { idle: t("待命"), recording: t("正在聆听"), stopping: t("识别中"), down: t("后台未运行") }[state] || t("连接中…");
    clearInterval(clockTimer);
    startedAt = recording ? Date.now() : 0;
    const tick = () => { clock.textContent = recording ? fmtDuration((Date.now() - startedAt) / 1000) : ""; };
    clockTimer = recording ? setInterval(tick, 1000) : null;
    tick();
  }

  /** Append a log line (keep 300); auto-scroll only when the view was already at the bottom. */
  function appendLog(line) {
    logLines.push(line);
    if (logLines.length > 300) logLines = logLines.slice(-300);
    renderLogs();
  }

  function renderLogs() {
    if (!fold.open) return;
    const atBottom = els.log.scrollHeight - els.log.scrollTop - els.log.clientHeight < 30;
    els.log.textContent = logLines.join("\n");
    if (atBottom) els.log.scrollTop = els.log.scrollHeight;
  }

  function showPhase(phase, injection, error) {
    if (phase === "processing") setNote("sparkles", t("正在处理文字"));
    else if (phase === "delivering") setNote("corner-down-left", t("正在上屏"));
    else if (phase === "no-speech") setNote("mic-off", t("没有识别到语音"), "warn");
    else if (phase === "cancelled") setNote("x", t("已取消，没有上屏"), "warn");
    else if (phase === "failed") setNote("circle-x", error || t("识别失败"), "err");
    else if (phase === "completed") {
      if (injection == null) setNote("check", t("完成，未上屏"));
      else if (injection.ok) setNote(injection.delivery === "committed" ? "check" : "corner-down-left", deliveryText(injection), "ok");
      else setNote("circle-x", deliveryText(injection), "err");
    }
  }

  function showSnapshot(status) {
    const session = status.session;
    showState(app.state);
    if (session?.transcript) showTranscript(session.transcript);
    else resetTranscript();
    showPhase(session?.phase, session?.injection, session?.error);
    els.output.replaceChildren(...(session?.output ? [outputTrace(session.output)] : []));
  }

  /** SSE dispatcher for this page: one case per event type in docs/console-api.md. */
  function onEvent(event) {
    if (recognitionChanged(event) && app.status) renderEngine(app.status);
    switch (event.type) {
      case "snapshot":
        showSnapshot(event.status);
        break;
      case "connection":
        showState(event.state);
        break;
      case "state":
        showState(event.state);
        if (event.state === "recording") resetTranscript();
        if (event.phase === "failed") showPhase(event.phase, null, event.error);
        break;
      case "ready":
        if (app.state === "recording") setNote("mic", t("麦克风已就绪"));
        break;
      case "transcript":
        if (event.transcript) showTranscript(event.transcript);
        break;
      case "output":
        els.output.replaceChildren(outputTrace(event.output));
        break;
      case "phase":
        showPhase(event.phase);
        break;
      case "finalized":
        showPhase("completed", event.injection);
        break;
      case "warning":
        setNote("triangle-alert", event.message === "no speech text was recognized" ? t("没有识别到语音") : event.message, "warn");
        break;
      case "error":
        setNote("circle-x", event.message, "err");
        toast(t(`识别出错：${event.message}`), "err");
        break;
      case "cancelled":
        setNote("x", t("已取消，没有上屏"), "warn");
        break;
      case "log":
        appendLog(event.line);
        break;
      default:
        break;
    }
  }

  function renderEngine(status) {
    const gpu = status.gpu || [];
    setChildren(els.engine, recognitionDetails(status), configApplyDetails(status),
      gpu.length ? h("div", { class: "stack" }, ...gpu.map(gpuBar)) : null);
  }

  /** Poll /api/status; a 503 flips the page into its "daemon down" presentation. */
  async function refresh() {
    try {
      const status = await pollStatus();
      if (!unsubscribe) return;
      renderEngine(status);
      showState(app.state);
    } catch (error) {
      if (isDaemonDown(error)) els.engine.replaceChildren(note("circle-alert", t("运行 voiceless daemon 开启实时听写")));
    }
  }
  return {
    refresh,
    mount(view) {
      showState(app.state);
      els.sheet.append(h("div", { class: "sheet-bar" }, h("i", { class: "rec-dot" }), stateLabel, h("span", { class: "spacer" }), clock), body);
      view.append(
        pageHead(t("实时"),
          ibtn("terminal", { label: t("日志"), cls: "ghost", onclick: () => { fold.open = !fold.open; } }),
          ibtn("refresh-cw", { label: t("重新加载引擎"), cls: "ghost", onclick: (event) => reloadEngine(event.currentTarget).then(refresh) })),
        els.sheet,
        els.note,
        els.output,
        group("cpu", t("引擎"), null, els.engine),
        fold,
      );
      unsubscribe = live.subscribe(onEvent);
      if (app.status) showSnapshot(app.status);
      live.connect();
      void refresh();
      void api("/api/logs", { quiet: true }).then(({ lines }) => {
        logLines = [...(lines || []), ...logLines].slice(-300);
        renderLogs();
      }).catch(() => {});
    },
    unmount() {
      unsubscribe?.();
      clearInterval(clockTimer);
      unsubscribe = null;
    },
  };
}

export { LivePage };
