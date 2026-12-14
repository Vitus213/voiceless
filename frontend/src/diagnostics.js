import { h, icon, setChildren, tip, toast } from './dom.js';
import { busy, downloadText, emptyState, fmtSeconds, group, ibtn, note, pageHead, renderDiff, storage } from './controls.js';
import { t } from './i18n';
import { api, humanError, isDaemonDown } from './api.js';
import { effectiveRecognition, gpuBar, recognitionChanged, recognitionDetails } from './settings.js';
import { app, fetchStatus, live, readout } from './console.js';

/**
 * Diagnostics page: doctor checks (/api/doctor), engine + GPU (from
 * /api/status), the daemon log (/api/logs, copyable) and the replay
 * benchmark (/api/benchmark) rendered as RTF / CER with reference diffs.
 */
function DiagnosticsPage() {
  let view = null;
  const doctorSlot = h("div", {}, emptyState("circle-check", t("检查中…")));
  const gpuSlot = h("div", {}, emptyState("cpu", t("读取中…")));
  const logPre = h("pre", { class: "logbox", tabindex: "0", "aria-label": t("后台日志") });
  const benchSlot = h("div");
  let lastStatus = null;
  let unsubscribeRuntime = null;
  const exportButton = ibtn("download", { label: t("导出诊断"), disabled: true, onclick: exportDiagnostics });

  /** Doctor list: pass / required-fail / optional-missing per check. */
  async function loadDoctor(button) {
    await busy(button, async () => {
      try {
        const checks = await api("/api/doctor", { quiet: true });
        doctorSlot.replaceChildren(
          h("div", { class: "checks" }, ...checks.map((check) => {
            const ok = check.present;
            const [iconName, cls] = ok ? ["circle-check", "ok"] : check.required ? ["circle-x", "fail"] : ["minus", "opt"];
            return h(
              "div",
              { class: "check" },
              tip(h("span", { class: cls }, icon(iconName)), ok ? t("已就绪") : check.required ? t("缺少，必需") : t("未安装，可选"), "t"),
              h("span", { text: check.name }),
              check.detail ? h("span", { class: "detail", text: check.detail }) : null,
            );
          })),
        );
      } catch (error) {
        doctorSlot.replaceChildren(note("circle-x", humanError(error), "err"));
      }
    });
  }

  function renderDiagnostics(status) {
    if (!status) return;
    lastStatus = status;
    exportButton.disabled = false;
    const gpus = status.gpu || [];
    setChildren(gpuSlot, recognitionDetails(status),
      status.version ? h("p", { class: "mono", text: `Voiceless ${status.version}` }) : null,
      gpus.length ? h("div", { class: "stack" }, ...gpus.map(gpuBar)) : null,
    );
  }

  async function loadGpu() {
    try {
      renderDiagnostics(await fetchStatus());
    } catch (error) {
      gpuSlot.replaceChildren(note("circle-x", humanError(error), "err"));
    }
  }

  function exportDiagnostics() {
    if (!lastStatus) return;
    const recognition = effectiveRecognition(lastStatus);
    const device = (value) => value ? {
      engine: value.engine,
      requested: value.requested,
      api: value.api,
      cpu_fallback: value.cpu_fallback,
    } : null;
    const report = {
      version: lastStatus.version,
      configured_backend: lastStatus.backend,
      effective_backend: recognition.backend,
      requested_device: recognition.requested,
      primary_device: device(recognition.devices?.primary),
      preview_device: device(recognition.devices?.preview),
      fallback_from: recognition.fallback?.primary ?? null,
      engine_error: Boolean(recognition.error),
    };
    downloadText("voiceless-diagnostics.json", JSON.stringify(report, null, 2), "application/json");
  }

  /** Last 500 daemon log lines, scrolled to the end. */
  async function loadLogs(button) {
    await busy(button, async () => {
      try {
        const logs = await api("/api/logs", { quiet: true });
        logPre.textContent = (logs.lines || []).join("\n") || t("（暂无日志）");
        logPre.scrollTop = logPre.scrollHeight;
      } catch (error) {
        logPre.textContent = isDaemonDown(error) ? t("后台进程未运行。可以用 journalctl --user -u voiceless 查看系统日志。") : humanError(error);
      }
    });
  }

  /** Clipboard copy with a select-all fallback when the clipboard API is unavailable. */
  async function copyLogs() {
    try {
      await navigator.clipboard.writeText(logPre.textContent);
      toast(t("日志已复制"), "ok");
    } catch {
      const range = document.createRange();
      range.selectNodeContents(logPre);
      const selection = getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      toast(t("已选中日志，按 Ctrl+C 复制"));
    }
  }

  /** POST /api/benchmark over the last N recordings (1..50, remembered); blocks for the run. */
  async function runBenchmark(button, limitInput) {
    const limit = Math.max(1, Math.min(50, Number(limitInput.value) || 10));
    storage.set("benchLimit", limit);
    benchSlot.replaceChildren(emptyState("gauge", t(`正在识别最近 ${limit} 条录音…`)));
    await busy(button, async () => {
      try {
        renderBenchmark(await api("/api/benchmark", { method: "POST", body: { limit } }));
      } catch (error) {
        benchSlot.replaceChildren(note("circle-x", isDaemonDown(error) ? t("需要后台进程加载本地模型后才能运行") : humanError(error), "err"));
      }
    });
  }

  /** Summary readouts plus a per-record table; CER chips go ok / warn / err at 5% and 15%. */
  function renderBenchmark(result) {
    const rows = result.results || [];
    if (!rows.length) {
      benchSlot.replaceChildren(emptyState("mic", t("历史记录中需要有保存了录音的条目")));
      return;
    }
    const cerClass = (cer) => (cer == null ? "" : cer <= 0.05 ? "ok" : cer <= 0.15 ? "warn" : "err");
    const stats = [
      ["gauge", t("平均实时率（识别耗时 ÷ 语音时长，越小越快）"), fmtSeconds(result.mean_rtf, 3), ""],
      ["target", t("平均字错率（以当时的识别原文为参考）"), result.mean_cer != null ? (result.mean_cer * 100).toFixed(1) : "–", "%"],
      ["layers", t("条数"), String(rows.length), ""],
    ];
    const readouts = h("div", { class: "readouts", style: { marginBottom: "18px" } });
    stats.forEach(([iconName, label, value, unit]) => {
      const ro = readout(iconName, label);
      ro.set(value, unit);
      readouts.append(ro.el);
    });
    benchSlot.replaceChildren(
      readouts,
      h("div", { class: "inline", style: { marginBottom: "12px" } }, icon("cpu", 15), h("span", { class: "mono", style: { fontSize: "13px" }, text: result.engine || "–" })),
      h("div", { class: "tbl-wrap" }, h(
        "table",
        { class: "tbl" },
        h("thead", {}, h("tr", {}, h("th", { class: "num", text: t("时长") }), h("th", { class: "num", text: t("耗时") }), h("th", { class: "num", text: t("实时率") }), h("th", { class: "num", text: t("字错率") }), tip(h("th", { text: t("对比") }), t("红色：参考，绿色：本次"), "t"))),
        h("tbody", {}, rows.map((row) =>
          h(
            "tr",
            {},
            h("td", { class: "num" }, `${fmtSeconds(row.audio_seconds)}s`),
            h("td", { class: "num" }, `${fmtSeconds(row.decode_seconds, 2)}s`),
            h("td", { class: "num" }, fmtSeconds(row.rtf, 3)),
            h("td", { class: "num" }, h("span", { class: `chip ${cerClass(row.cer)}` }, row.cer != null ? `${(row.cer * 100).toFixed(1)}%` : "–")),
            h("td", { style: { minWidth: "240px", fontSize: "13.5px" } }, renderDiff(row.reference || "", row.text || "")),
          ))),
      )),
    );
  }

  return {
    async mount(target) {
      view = target;
      const doctorButton = ibtn("refresh-cw", { label: t("重新检查"), cls: "ghost" });
      const logButton = ibtn("refresh-cw", { label: t("刷新日志"), cls: "ghost" });
      const copyButton = ibtn("copy", { label: t("复制日志"), cls: "ghost" });
      doctorButton.onclick = () => loadDoctor(doctorButton);
      logButton.onclick = () => loadLogs(logButton);
      copyButton.onclick = copyLogs;
      const limitInput = h("input", { type: "number", class: "inpt", min: "1", max: "50", value: String(storage.get("benchLimit", 10)), style: { width: "84px", flex: "none" }, "aria-label": t("录音条数") });
      const benchButton = ibtn("play", { label: t("运行回放基准"), cls: "primary lg" });
      benchButton.addEventListener("click", () => runBenchmark(benchButton, limitInput));
      view.append(
        pageHead(t("诊断"), exportButton),
        group("circle-check", t("环境检查"), [doctorButton], doctorSlot),
        h("div", { class: "grid-2" }, group("cpu", t("引擎与 GPU"), null, gpuSlot), group("terminal", t("日志"), [copyButton, logButton], logPre)),
        group("gauge", t("回放基准"), null,
          h("div", { class: "inline", style: { marginBottom: "16px" } }, icon("layers", 16), limitInput, h("span", { class: "lab", text: t("条最近的录音") }), benchButton),
          benchSlot),
      );
      unsubscribeRuntime = live.subscribe((event) => {
        if (recognitionChanged(event)) renderDiagnostics(app.status);
      });
      await Promise.all([loadDoctor(doctorButton), loadGpu(), loadLogs(logButton)]);
    },
    unmount() {
      unsubscribeRuntime?.();
    },
  };
}

export { DiagnosticsPage };
