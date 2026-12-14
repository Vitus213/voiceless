import { backendLabel, busy, confirmDialog, downloadText, emptyState, ibtn, note, openDialog, same, saveBar } from './controls.js';
import { t } from './i18n';
import { h, icon, toast } from './dom.js';
import { ApiError, api, humanError } from './api.js';
import { app, refreshStatus } from './console.js';

export function segmentRange(model) {
  return model.endsWith("-gguf") ? { max: 60, fallback: 30 } : { max: 25, fallback: 15 };
}

function configFields(saved, draft, sections) {
  const fields = {};
  for (const section of sections) {
    for (const [key, value] of Object.entries(draft[section] || {})) {
      if (!key.startsWith("has_") && !same(saved[section]?.[key], value)) {
        fields[`${section}.${key}`] = value ?? null;
      }
    }
  }
  return fields;
}

function compareConfigConflicts(config, fields, conflicts) {
  const text = (value) => value == null ? t("默认") : typeof value === "string" ? value : JSON.stringify(value);
  return h("div", { class: "stack" }, conflicts.map((path) => {
    const [section, key] = path.split(".");
    const current = config[section] || {};
    const presence = current[`has_${key}`];
    const isSecret = typeof presence === "boolean";
    const savedValue = isSecret ? (presence ? t("已保存凭据") : t("未设置")) : text(current[key]);
    const draftValue = isSecret ? (fields[path] === null ? t("清除凭据") : t("替换凭据")) : text(fields[path]);
    return h("div", {}, h("code", { text: path }), h("dl", { class: "kv" },
      h("dt", { text: t("当前值") }), h("dd", { text: savedValue }),
      h("dt", { text: t("我的更改") }), h("dd", { text: draftValue }),
    ));
  }));
}

async function saveSections(saved, draft, sections) {
  const fields = configFields(saved, draft, sections);
  let revision = saved.revision;
  while (Object.keys(fields).length) {
    try {
      return await api("/api/config", { method: "PUT", body: { revision, fields }, quiet: true });
    } catch (error) {
      const conflict = error.data;
      if (!(error instanceof ApiError && error.status === 409 && conflict?.conflicts?.length)) {
        toast(humanError(error), "err");
        throw error;
      }
      const choice = await openDialog({
        title: t("设置已被修改"),
        body: compareConfigConflicts(conflict.config, fields, conflict.conflicts),
        actions: [
          { label: t("保留草稿"), value: "" },
          { label: t("采用当前值"), value: "current" },
          { label: t("用我的值覆盖"), value: "overwrite", class: "primary" },
        ],
      });
      if (!choice) return null;
      if (choice === "current") {
        for (const path of conflict.conflicts) delete fields[path];
      }
      revision = conflict.revision;
    }
  }
  return { restart_engine: false };
}

async function exportSettings(button) {
  await busy(button, async () => {
    try {
      const { toml } = await api("/api/config/template");
      downloadText("voiceless-config.toml", toml, "application/toml");
    } catch { /* toast already shown */ }
  });
}

async function offerEngineReload(revision) {
  if (app.state === "down") return;
  const choice = await openDialog({
    title: t("应用设置"),
    body: h("p", { text: t("应用已保存的设置。录音进行中时，会等它结束。") }),
    actions: [
      { label: t("稍后"), value: "" },
      { label: t("应用"), icon: "refresh-cw", value: "apply", class: "primary" },
    ],
  });
  if (choice === "apply") await reloadEngine(null, revision);
}

async function reloadEngine(button, revision) {
  return busy(button, async () => {
    try {
      const body = revision ? { revision } : undefined;
      await api("/api/engine/reload", { method: "POST", body });
      toast(t("已提交应用请求"), "ok");
      refreshStatus();
    } catch { /* toast shown */ }
  });
}

async function restoreSettings(button, revision, onRestore) {
  if (!(await confirmDialog(t("用正在运行的配置替换已保存的设置？此页面的草稿也会丢弃。"), { okText: t("恢复") }))) return;
  await busy(button, async () => {
    try {
      await api("/api/config/restore", { method: "POST", body: { revision } });
      await onRestore?.();
      toast(t("已恢复正在运行的设置"), "ok");
      refreshStatus();
    } catch { /* toast shown */ }
  });
}

function configApplyDetails(status, savedRevision, onRestore) {
  const apply = status?.config_apply;
  if (!apply) return null;
  const revision = savedRevision ?? apply.target_revision;
  const pending = apply.state === "queued" || apply.state === "loading";
  const failed = apply.state === "failed";
  const changed = revision && revision !== apply.active_revision;
  const message = pending ? (apply.state === "queued" ? t("等待空闲后应用设置") : t("正在验证设置"))
    : failed ? t(`应用失败 · ${apply.error}`)
    : changed ? t("设置已保存，等待应用")
    : t("设置已生效");
  return h("div", { class: "stack" },
    h("div", { role: "status" }, note(failed ? "circle-x" : changed || pending ? "clock" : "circle-check", message, failed ? "err" : "")),
    !pending && (changed || failed) ? h("div", { class: "inline" },
      ibtn("refresh-cw", { label: failed ? t("重试应用") : t("应用设置"), onclick: (event) => reloadEngine(event.currentTarget, revision) }),
      changed ? ibtn("undo-2", { label: t("恢复运行中的设置"), onclick: (event) => restoreSettings(event.currentTarget, revision, onRestore) }) : null,
    ) : null,
  );
}

/** Secrets come back as "" plus has_<key>; keep "" in the draft (= unchanged). */
function secretFlag(section, key) {
  return Boolean(section?.[`has_${key}`]);
}

/** "Load failed" block for a page whose config could not be read. */
function loadFailed(error) {
  return emptyState("circle-alert", t(`读取失败：${humanError(error)}`));
}

const COMPUTE_DEVICES = { auto: t("自动"), cpu: "CPU", cuda: "CUDA", vulkan: "Vulkan" };
const CPU_FALLBACK = {
  build_without_gpu: t("当前构建未包含 CUDA 或 Vulkan"),
  no_gpu_device: t("未找到有可用驱动的 GPU"),
  gpu_initialization_failed: t("GPU 初始化失败"),
};

function recognitionChanged(event) {
  switch (event.type) {
    case "snapshot": case "state": case "backend-selected": case "devices-loaded": case "engine": case "config-apply": case "error":
      return true;
    default:
      return false;
  }
}

function effectiveRecognition(status) {
  const session = status.session;
  const selected = session?.backend_selection;
  const engine = status.engine || {};
  return {
    backend: selected?.backend ?? (engine.loaded ? status.backend : null),
    model: selected?.model ?? engine.model,
    requested: selected ? selected.requested_device : engine.requested_device,
    devices: selected ? session.devices : engine.devices,
    fallback: selected?.fallback,
    error: session?.error || engine.error,
  };
}

function deviceDescription(device) {
  const api = COMPUTE_DEVICES[device.api] ?? device.backend;
  return device.description && device.description !== api ? `${api} · ${device.description}` : api;
}

function recognitionDetails(status) {
  if (!status) return note("circle-alert", t("等待读取后台状态"));
  const recognition = effectiveRecognition(status);
  const { backend, model, requested, devices, fallback, error } = recognition;
  const rows = [[t("配置后端"), backendLabel(status.backend)]];
  if (backend) rows.push([status.session_id == null ? t("有效后端") : t("当前后端"), backendLabel(backend)]);
  if (model) rows.push([t("识别模型"), model]);
  if (requested) rows.push([t("请求设备"), COMPUTE_DEVICES[requested] ?? requested]);
  if (requested) rows.push([t("最终识别设备"), devices ? deviceDescription(devices.primary) : error ? t("加载失败") : t("等待加载")]);
  if (devices?.preview) rows.push([t("快速预览设备"), `SenseVoice · ${deviceDescription(devices.preview)}`]);
  const computeFallback = CPU_FALLBACK[devices?.primary?.cpu_fallback];
  return h("div", { class: "stack" },
    h("dl", { class: "kv" }, rows.map(([label, value]) => [h("dt", { text: label }), h("dd", { text: value })])),
    computeFallback ? note("triangle-alert", t(`计算设备回退到 CPU（${computeFallback}）`), "warn") : null,
    fallback ? note("triangle-alert", t(`${backendLabel(fallback.primary)} 启动失败（${fallback.reason}），已切换到 ${backendLabel(backend)}`), "warn") : null,
    error ? note("circle-x", error, "err") : null,
  );
}

/** One GPU row: name, used/total and a meter bar. */
function gpuBar(gpu) {
  const used = gpu.memory_used_mib ?? 0;
  const total = gpu.memory_total_mib || 1;
  return h(
    "div",
    { class: "inline" },
    icon("cpu", 16),
    h("span", { text: gpu.name || "GPU", style: { flex: 1, minWidth: 0, overflowWrap: "break-word" } }),
    h("div", { class: "bar", style: { flex: "1 1 120px" }, role: "meter", "aria-valuemin": "0", "aria-valuemax": String(total), "aria-valuenow": String(used), "aria-label": t("显存占用") },
      h("i", { style: { width: `${(Math.min(1, used / total) * 100).toFixed(1)}%` } })),
    h("span", { class: "mono", style: { fontSize: "12.5px", color: "var(--ink-2)", whiteSpace: "nowrap" }, text: `${(used / 1024).toFixed(1)} / ${(total / 1024).toFixed(1)} GB` }),
  );
}

function settingsBar(commit, reload, onDiscard, message = t("已保存")) {
  return saveBar({ onDiscard, async onSave() {
    try {
      const result = await commit();
      if (!result) return;
      await reload();
      toast(message, "ok");
      if (result.restart_engine) await offerEngineReload(result.revision);
    } catch { /* API reports errors and the draft remains editable. */ }
  } });
}

export { configApplyDetails, effectiveRecognition, exportSettings, gpuBar, loadFailed, offerEngineReload, recognitionChanged, recognitionDetails, reloadEngine, saveSections, secretFlag, settingsBar };
