import { t } from './i18n';
import { h, icon, setChildren, tip, toast } from './dom.js';
import { BACKENDS, BUILD_LIMITS, LANGUAGE_LABELS, MODEL_KIND, btn, busy, chip, clone, confirmDialog, emptyState, fader, fmtBytes, group, ibtn, languageText, note, numberInput, pageHead, rocker, row, same, secretInput, selectInput, tagInput, textInput, tiles } from './controls.js';
import { configApplyDetails, exportSettings, loadFailed, recognitionChanged, recognitionDetails, saveSections, secretFlag, segmentRange, settingsBar } from './settings.js';
import { api, humanError, uploadFile } from './api.js';
import { app, live, pollStatus } from './console.js';
import { isLocalModel } from './models';

/** Known Doubao resource ids offered as datalist suggestions. */
const DOUBAO_RESOURCES = [
  ["volc.seedasr.sauc.duration", t("Seed ASR 2.0 · 按时长")],
  ["volc.seedasr.sauc.concurrent", t("Seed ASR 2.0 · 按并发")],
  ["volc.bigasr.sauc.duration", t("ASR 1.0 · 按时长")],
  ["volc.bigasr.sauc.concurrent", t("ASR 1.0 · 按并发")],
];

/**
 * Engine page: [asr], [local], [doubao], [cloud] as one draft saved through
 * saveSections(), plus the model catalog and the models imported from local
 * GGUF files. Installs run on the server; the list polls /api/models every
 * 1.5 s while any model is installing and toasts completion or failure.
 * Picking a model only edits the draft: the save bar saves it and the apply
 * (POST /api/engine/reload) switches to it once the runtime has verified
 * it, so the running engine stays until then.
 */
function EnginePage() {
  const SECTIONS = ["asr", "local", "doubao", "cloud"];
  let saved = null;
  let draft = null;
  let models = [];
  /** The last failed /api/models read, shown in place of the list until a retry succeeds. */
  let modelsError = null;
  /** Filters over the list: a language code and "cpu" | "gpu"; "" leaves everything in. */
  const filter = { language: "", device: "" };
  /** Language codes the filter last offered, so a poll does not rebuild unchanged tiles. */
  let filterLanguages = null;
  /** The import under way or waiting for a retry: { file, state, sent, error, request }. */
  let importJob = null;
  let filterSlot = null;
  let importSlot = null;
  let importButton = null;
  let mounted = false;
  let bar = null;
  let pollTimer = null;
  let catalogRead = 0;
  let view = null;
  let modelList = null;
  const runtimeSlot = h("div");
  let unsubscribeRuntime = null;

  const dirty = () => saved && !same(saved, draft);
  const changed = () => bar?.set(dirty());

  /** Devices this build can run `model` on, as /api/models reports them. */
  const devicesOf = (model) => model.devices || [];
  const modelDevices = (id, catalog = models) => catalog.find((model) => model.id === id)?.devices;
  /** Why this build cannot run `model` ("" when it can). */
  const unusableReason = (model) => (isLocalModel(model) && !devicesOf(model).length ? BUILD_LIMITS[model.kind] || t("当前构建不支持这个模型") : "");
  /** This build has no engine for GGUF models: the catalog lists them and none can run. */
  const lacksGgufEngine = () => models.some((model) => model.kind === "gguf") && !models.some((model) => model.kind === "gguf" && devicesOf(model).length);
  const hasGpu = (model) => devicesOf(model).some((device) => device !== "cpu" && device !== "auto");

  /** Installed offline models for the [local] select, the usable ones first; the current value stays listed even when it is neither. */
  function localModelOptions() {
    const device = (model) => (unusableReason(model) ? t("当前构建不可用") : hasGpu(model) ? "GPU" : "CPU");
    const installed = models.filter((model) => isLocalModel(model) && model.installed);
    const options = [...installed.filter((model) => !unusableReason(model)), ...installed.filter(unusableReason)]
      .map((model) => [model.id, `${model.id}（${device(model)}）`, Boolean(unusableReason(model))]);
    const current = draft.local?.model;
    if (current && !options.some(([id]) => id === current)) options.unshift([current, t(`${current}（未下载）`)]);
    if (!options.length) options.push(["", t("没有已下载的离线模型")]);
    return options;
  }

  const backendItems = BACKENDS.map(([value, title, iconName, sub]) => ({ value, icon: iconName, title, sub }));
  const fallbackItems = [{ value: null, icon: "minus", title: t("不用") }, ...backendItems];
  const providerItems = [
    { value: null, icon: "sliders-horizontal", title: t("默认"), tip: t("按模型默认") },
    { value: "auto", icon: "target", title: t("自动"), tip: t("可用的 GPU 后端，没有就用 CPU") },
    { value: "cuda", icon: "zap", title: "CUDA" },
    { value: "vulkan", icon: "layers", title: "Vulkan" },
    { value: "cpu", icon: "brain", title: "CPU" },
  ];
  const batchItems = [
    { value: "cloud", icon: "cloud", title: t("云端"), sub: "DashScope" },
    { value: "local", icon: "brain", title: t("本地"), sub: "SenseVoice" },
  ];

  function devicePicker(local) {
    const devices = modelDevices(local.model);
    const choices = [];
    for (const item of providerItems) {
      if (item.value === null || devices?.includes(item.value)) choices.push(item);
      else if (item.value === local.provider) {
        const reason = devices ? t("不可用") : t("未知");
        choices.push({ ...item, disabled: true, sub: reason, tip: reason });
      }
    }
    return tiles(choices, local.provider, (value) => { local.provider = value; changed(); }, { small: true, label: t("设备") }).el;
  }

  function modelChanged(local) {
    const devices = modelDevices(local.model);
    if (local.provider && devices && !devices.includes(local.provider)) local.provider = null;
    const { max } = segmentRange(local.model);
    if (local.max_segment_seconds > max) local.max_segment_seconds = max;
    changed();
  }

  /** (Re)build the whole page from `draft`: after load, discard, save, a picked model and a changed installation. */
  function build() {
    const a = draft.asr;
    const l = draft.local;
    const d = draft.doubao;
    const c = draft.cloud;
    const modelControl = selectInput(l, "model", localModelOptions(), () => {
      modelChanged(l);
      build().focus({ preventScroll: true });
    });

    const resourceList = h("datalist", { id: "doubaoResources" }, DOUBAO_RESOURCES.map(([value, label]) => h("option", { value, label })));
    const resourceInput = textInput(d, "resource_id", changed, { mono: true });
    resourceInput.setAttribute("list", "doubaoResources");
    modelList = h("div");
    filterSlot = h("div", { style: { marginBottom: "14px" } });
    filterLanguages = null;
    importSlot = h("div");
    const fileInput = h("input", {
      type: "file",
      accept: ".gguf",
      hidden: true,
      "aria-label": t("选择 GGUF 文件"),
      onchange: (event) => {
        const file = event.target.files?.[0];
        // Cleared first, so picking the same file again is another change.
        event.target.value = "";
        if (file) void startImport(file);
      },
    });
    // renderImport() keeps its state: off while an import runs or the build cannot run GGUF models.
    importButton = btn("plus", t("导入 GGUF"), { cls: "sm", onclick: () => fileInput.click() });

    view.replaceChildren(
      pageHead(t("识别引擎"), ibtn("download", { label: t("导出设置模板"), onclick: (event) => exportSettings(event.currentTarget) })),
      group("cpu", t("运行状态"), null, runtimeSlot),
      group(
        "audio-lines",
        t("识别方式"),
        null,
        tiles(backendItems, a.streaming_backend, (value) => { a.streaming_backend = value; changed(); }).el,
        h("div", { class: "inline", style: { marginTop: "18px", gap: "12px" } },
          h("span", { class: "lab", text: t("备用") }),
          tiles(fallbackItems, a.fallback_backend, (value) => { a.fallback_backend = value; changed(); }, { small: true }).el),
        h("details", { class: "fold", style: { marginTop: "18px" } },
          h("summary", {}, icon("chevron-down"), t("更多")),
          h("div", { class: "fold-body stack" },
            h("div", { class: "row" }, h("span", { class: "lab", text: t("整段转写") }),
              tiles(batchItems, a.batch_backend, (value) => { a.batch_backend = value; changed(); }, { small: true }).el),
            h("div", { class: "grid span" },
              row(t("流式模型目录"), textInput(a, "local_model_dir", changed, { mono: true, nullable: true, placeholder: t("模型目录") }), { cls: "s3" }),
              row(t("批量模型目录"), textInput(a, "batch_model_dir", changed, { mono: true, nullable: true, placeholder: t("模型目录") }), { cls: "s3" })))),
      ),
      group(
        "cpu",
        t("本地模型"),
        null,
        h(
          "div",
          { class: "grid span" },
          row(t("模型"), modelControl, { cls: "s2" }),
          row(t("设备"), devicePicker(l), { cls: "s4" }),
          row(t("线程"), numberInput(l, "num_threads", changed, { min: 1, max: 32 }), { cls: "s2", tip: t("仅 Sherpa 模型使用") }),
          row(t("出字间隔"), fader(l, "partial_interval_ms", changed, { min: 100, max: 5000, step: 50, format: (v) => `${v} ms`, label: t("出字间隔") }), { cls: "s2", tip: t("出字后的目标刷新间隔，耗时较长时会自动放缓") }),
          row(t("单句上限"), fader(l, "max_segment_seconds", changed, { min: 1, ...segmentRange(l.model), format: (v) => t(`${v} 秒`), label: t("单句上限") }), { cls: "s2", tip: t("GGUF 最多 60 秒，Sherpa 最多 25 秒") }),
        ),
        h("div", { class: "rockers", style: { marginTop: "18px" } },
          rocker(l, "denoise", changed, t("远讲降噪"), { tip: t("仅本地分段识别使用，需要 gtcrn 模型") }),
          rocker(l, "fast_preview", changed, t("快速预览"), { tip: t("先用小模型出临时文字") })),
        h("div", { class: "row", style: { marginTop: "16px" } },
          h("span", { class: "lab", text: t("热词") }),
          tagInput(l.hotwords, (values) => { l.hotwords = values; changed(); }, t("回车添加")).el),
      ),
      group(
        "cloud",
        t("云端账号"),
        null,
        h(
          "div",
          { class: "grid-2" },
          h(
            "div",
            { class: "inset stack" },
            h("div", { class: "inset-head" }, icon("cloud-cog"), h("b", { text: t("百炼") })),
            row("API Key", secretInput(c, "api_key", secretFlag(saved.cloud, "api_key"), changed)),
            row(t("实时模型"), textInput(c, "realtime_model", changed, { mono: true })),
            row(t("实时接口"), textInput(c, "realtime_endpoint", changed, { mono: true })),
            row(t("批量模型"), textInput(c, "model", changed, { mono: true })),
            row(t("批量接口"), textInput(c, "base_url", changed, { mono: true })),
            row(t("超时"), numberInput(c, "timeout_seconds", changed, { min: 1, max: 600 }), { tip: t("秒") }),
          ),
          h(
            "div",
            { class: "inset stack" },
            h("div", { class: "inset-head" }, icon("zap"), h("b", { text: t("豆包") })),
            resourceList,
            row("APP Key", secretInput(d, "api_key", secretFlag(saved.doubao, "api_key"), changed)),
            row("App ID", textInput(d, "app_key", changed, { mono: true })),
            row("Access Token", secretInput(d, "access_key", secretFlag(saved.doubao, "access_key"), changed)),
            row(t("资源 ID"), resourceInput, { tip: t("要与开通的服务一致") }),
            row(t("接口地址"), textInput(d, "endpoint", changed, { mono: true })),
            row(t("断句静音"), numberInput(d, "end_window_size", changed, { min: 200, max: 5000, step: 50, nullable: true, placeholder: "800" }), { tip: t("毫秒") }),
            h("div", { class: "rockers" },
              rocker(d, "enable_punc", changed, t("标点")),
              rocker(d, "enable_itn", changed, t("数字规整"), { tip: t("“二十三”写成 23") }),
              rocker(d, "enable_ddc", changed, t("语义顺滑"), { tip: t("去掉口头语和重复") }),
              rocker(d, "enable_nonstream", changed, t("二遍识别"), { tip: t("更准，略慢") })),
            h("div", { class: "row" }, h("span", { class: "lab", text: t("热词") }),
              tagInput(d.hotwords, (values) => { d.hotwords = values; changed(); }, t("回车添加")).el),
          ),
        ),
      ),
      group("package", t("模型"), [importButton], filterSlot, importSlot, modelList, fileInput),
    );
    renderFilters();
    renderModels();
    return modelControl;
  }

  /** Language and device filters over the list; a language is offered while any model has it. */
  function renderFilters() {
    if (!filterSlot) return;
    const languages = [...new Set(models.flatMap((model) => model.languages || []))];
    if (!languages.includes(filter.language)) filter.language = "";
    if (same(languages, filterLanguages)) return;
    filterLanguages = languages;
    filterSlot.replaceChildren(
      h("div", { class: "inline", style: { flexWrap: "wrap", gap: "16px 28px" } },
        row(t("语言"), selectInput(filter, "language",
          [["", t("全部")], ...languages.map((code) => [code, LANGUAGE_LABELS[code] || code])], renderModels)),
        h("div", { class: "row" },
          h("span", { class: "lab", text: t("设备") }),
          tiles([{ value: "", icon: "cpu", title: t("全部") }, { value: "cpu", icon: "brain", title: "CPU" }, { value: "gpu", icon: "cpu", title: "GPU" }],
            filter.device, (value) => { filter.device = value; renderModels(); }, { small: true, label: t("CPU 或 GPU") }).el)),
    );
  }

  /** The list under the filters: this build's limit when it has one, then the models that pass the filters. */
  function renderModels() {
    if (!modelList) return;
    renderImport();
    if (modelsError) {
      const failed = emptyState("package", t(`读取失败：${humanError(modelsError)}`));
      failed.append(ibtn("refresh-cw", { label: t("重试"), onclick: (event) => busy(event.currentTarget, loadModels) }));
      modelList.replaceChildren(failed);
      return;
    }
    const shown = models.filter((model) =>
      (!filter.language || (model.languages || []).includes(filter.language))
      && (!filter.device || (filter.device === "gpu" ? hasGpu(model) : devicesOf(model).includes("cpu"))));
    setChildren(modelList,
      lacksGgufEngine() ? h("div", { style: { marginBottom: "12px" } }, note("triangle-alert", t(`${BUILD_LIMITS.gguf}；标记为不可用的模型不能选用，也不能导入`), "warn")) : null,
      !models.length ? emptyState("package", t("没有可用的模型"))
        : !shown.length ? emptyState("package", t("没有符合筛选的模型"))
        : h("div", { class: "items" }, ...shown.map(modelItem)),
    );
    schedulePoll();
  }

  /** One model row: its name and state, the actions that state allows, and the limit that keeps a model out of use here. */
  function modelItem(model) {
    const [kindLabel, kindIcon] = MODEL_KIND[model.kind] || [model.kind || "—", "package"];
    const reason = unusableReason(model);
    const selected = draft.local?.model === model.id;
    let status;
    let progress = null;
    if (model.installing) {
      progress = model.progress;
      status = chip(progress == null ? t("校验中") : `${Math.round(progress * 100)}%`, "cool");
    } else if (model.error) {
      status = tip(chip(t("失败"), "err"), model.error, "t");
    } else if (model.in_use) {
      status = chip(t("使用中"), "warn");
    } else if (reason) {
      status = tip(chip(t("不可用"), "warn"), reason, "t");
    } else if (model.installed) {
      status = chip(model.imported ? t("已导入") : t("已下载"), "ok");
    } else {
      status = chip(t("未下载"), "dashed");
    }
    const actions = [];
    if (isLocalModel(model) && model.installed) {
      const pick = tip(ibtn("check", {
        label: t("选用"),
        cls: "ghost",
        disabled: Boolean(reason),
        onclick: () => pickModel(model),
      }), reason || t("设为本地模型，保存后生效"));
      if (selected) pick.setAttribute("aria-pressed", "true");
      actions.push(pick);
    }
    if (!model.installed && !model.installing && !model.imported) {
      actions.push(ibtn("download", {
        label: model.error ? t("重试") : t("下载"),
        tip: model.error ? t("重试") : t(`下载 ${fmtBytes(model.size_bytes)}`),
        onclick: (event) => installModel(model, event.currentTarget),
      }));
    } else if (model.installed) {
      actions.push(ibtn("trash-2", {
        label: t("删除"),
        cls: "danger",
        disabled: model.in_use,
        tip: model.in_use ? t("正在使用的模型不能删除") : t("删除"),
        onclick: (event) => deleteModel(model, event.currentTarget),
      }));
    }
    const languages = languageText(model.languages || []);
    return h(
      "div",
      { class: `item${model.in_use ? " on" : ""}` },
      tip(h("div", { class: "glyph" }, icon(kindIcon)), t(`${kindLabel} 模型`), "t"),
      h("div", { class: "title" },
        h("b", { class: model.name === model.id ? "mono" : "", text: model.name || model.id }),
        status),
      h("div", { class: "acts" }, actions),
      h("div", { class: "sub" },
        model.name && model.name !== model.id ? h("span", { class: "mono", text: model.id, style: { overflowWrap: "anywhere" } }) : null,
        model.version ? h("span", { class: "mono", text: model.version }) : null,
        h("span", { class: "mono", text: fmtBytes(model.size_bytes) }),
        languages ? h("span", { text: languages }) : null,
        progress == null ? null : h("div", { class: "bar sig", role: "progressbar", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(Math.round(progress * 100)) },
          h("i", { style: { width: `${(progress * 100).toFixed(1)}%` } })),
      ),
    );
  }

  /** The import's row, and the import button: disabled while an import runs or on a build that cannot run GGUF models. */
  function renderImport() {
    if (importSlot) setChildren(importSlot, importRow());
    if (!importButton) return;
    const ongoing = Boolean(importJob) && importJob.state !== "failed";
    importButton.disabled = ongoing || lacksGgufEngine();
    tip(importButton, lacksGgufEngine() ? BUILD_LIMITS.gguf : ongoing ? t("导入进行中") : t("从本机文件导入 GGUF 模型"));
  }

  /** The import's row: progress while the bytes travel, an indeterminate bar while the store verifies, the error with a retry after a failure. */
  function importRow() {
    if (!importJob) return null;
    const { file, state, sent, error } = importJob;
    const verifying = state === "verifying";
    const percent = Math.min(100, Math.floor((sent / file.size) * 100));
    const progress = state === "failed" ? null : h("div", {
      class: `bar sig${verifying ? " indeterminate" : ""}`,
      role: "progressbar",
      "aria-label": t("导入进度"),
      "aria-valuemin": "0",
      "aria-valuemax": "100",
      "aria-valuenow": verifying ? null : String(percent),
    }, h("i", verifying ? {} : { style: { width: `${percent}%` } }));
    return h(
      "div",
      { class: "item" },
      tip(h("div", { class: "glyph" }, icon("package")), t("导入的模型"), "t"),
      h("div", { class: "title" }, h("b", { text: file.name }),
        chip(state === "failed" ? t("失败") : verifying ? t("校验中") : `${percent}%`, state === "failed" ? "err" : "cool")),
      h("div", { class: "acts" },
        state === "sending" ? ibtn("x", { label: t("取消导入"), cls: "ghost", onclick: cancelImport }) : null,
        state === "failed" ? ibtn("refresh-cw", { label: t("重试导入"), onclick: () => startImport(file) }) : null,
        state === "failed" ? ibtn("x", { label: t("关闭"), cls: "ghost", onclick: clearImport }) : null),
      h("div", { class: "sub" }, progress,
        h("span", { style: { overflowWrap: "anywhere" }, text: state === "failed" ? error
          : verifying ? t(`已传输 ${fmtBytes(file.size)}，正在校验模型`)
          : t(`正在传输 · ${fmtBytes(sent)} / ${fmtBytes(file.size)}`) })),
    );
  }

  /** Upload `file` as a GGUF model, showing the transfer and then the store's verification; a failure keeps the file for a retry. */
  async function startImport(file) {
    const problem = !/\.gguf$/i.test(file.name) ? t("请选择 .gguf 文件") : file.size ? "" : t("文件是空的");
    if (problem) {
      toast(problem, "err");
      return;
    }
    const job = { file, state: "sending", sent: 0, error: "", request: null };
    importJob = job;
    renderImport();
    const upload = uploadFile("/api/models/import", file, (sent, total) => {
      if (importJob !== job || job.state !== "sending" || !mounted) return;
      job.sent = sent;
      if (sent >= total) job.state = "verifying";
      renderImport();
    });
    job.request = upload.request;
    let id;
    try {
      ({ id } = await upload.done);
    } catch (error) {
      if (importJob !== job) return;
      job.state = "failed";
      job.error = humanError(error);
      toast(job.error, "err");
      renderImport();
      return;
    }
    importJob = null;
    toast(t(`已导入 ${id}`), "ok");
    // The upload outlives the page when the user moves on; only the list needs the page.
    if (mounted) await loadModels();
  }

  /** Stop the transfer under way; the server drops the partial file once the request ends. */
  function cancelImport() {
    const job = importJob;
    importJob = null;
    job?.request.abort();
    renderImport();
  }

  /** Forget the failed import and its row. */
  function clearImport() {
    importJob = null;
    renderImport();
  }

  /** Read /api/models. A failure is kept and shown with a retry, not passed off as an empty catalog. */
  async function loadModels() {
    clearTimeout(pollTimer);
    const read = ++catalogRead;
    try {
      const next = await api("/api/models", { quiet: true });
      if (read !== catalogRead) return;
      for (const previous of models) {
        if (!previous.installing) continue;
        const model = next.find((m) => m.id === previous.id);
        if (!model) continue;
        if (model.installed) toast(t(`${model.id} 下载完成`), "ok");
        if (model.error) toast(t(`${model.id} 下载失败：${model.error}`), "err");
      }
      showModels(next);
    } catch (error) {
      if (read !== catalogRead) return;
      if (models.some((model) => model.installing)) return schedulePoll();
      modelsError = error;
      renderModels();
    }
  }

  /** Rebuild settings only when the model select or the selected model's device choices change. */
  function showModels(next) {
    const installed = (list) => list.filter((model) => model.installed).map((model) => model.id);
    const changedInstallation = !same(installed(models), installed(next));
    const modelId = draft?.local.model;
    const changedDevices = modelId && !same(modelDevices(modelId), modelDevices(modelId, next));
    models = next;
    modelsError = null;
    if (draft && (changedInstallation || changedDevices)) build();
    else {
      renderFilters();
      renderModels();
    }
  }

  /** While any install is running, refetch /api/models every 1.5 s and toast state changes. */
  function schedulePoll() {
    clearTimeout(pollTimer);
    if (models.some((model) => model.installing)) {
      pollTimer = setTimeout(loadModels, 1500);
    }
  }

  /** POST .../install, then refresh the list; the poll takes over from there. */
  async function installModel(model, button) {
    await busy(button, async () => {
      try {
        await api(`/api/models/${encodeURIComponent(model.id)}/install`, { method: "POST" });
        toast(t(`开始下载 ${model.id}（${fmtBytes(model.size_bytes)}）`));
      } catch { /* toast shown */ }
    });
    await loadModels();
  }

  /** Confirm, DELETE, refresh (a 409 for a model in use surfaces as a toast). */
  async function deleteModel(model, button) {
    const again = model.imported ? t("之后要用需要重新导入") : t(`之后要用需要重新下载 ${fmtBytes(model.size_bytes)}`);
    if (!(await confirmDialog(t(`删除模型 ${model.id}？${again}。`), { okText: t("删除"), danger: true }))) return;
    await busy(button, async () => {
      try {
        await api(`/api/models/${encodeURIComponent(model.id)}`, { method: "DELETE" });
        toast(t(`已删除 ${model.id}`), "ok");
      } catch { /* toast shown */ }
    });
    await loadModels();
  }

  /** Make `model` the draft's local model. Only the draft changes: the save bar saves it and the apply switches to it, so other unsaved edits stay. */
  function pickModel(model) {
    if (draft.local.model === model.id) return;
    draft.local.model = model.id;
    modelChanged(draft.local);
    build();
    toast(t(`已选为本地模型 ${model.id}，保存并应用后生效`));
  }

  /** The runtime status on the page. It is kept, so that reloading the settings re-renders it rather than an empty `app.status`. */
  let shownStatus = null;
  function renderRuntime(status = app.status ?? shownStatus) {
    shownStatus = status;
    setChildren(runtimeSlot, recognitionDetails(status), configApplyDetails(status, saved?.revision, reloadConfig));
  }

  /** Fetch /api/config into saved/draft; secrets start as "" (= keep) so the draft is clean. */
  async function reloadConfig() {
    const config = await api("/api/config");
    saved = Object.fromEntries(SECTIONS.map((name) => [name, clone(config[name] || {})]));
    saved.revision = config.revision;
    for (const name of ["doubao", "cloud"]) {
      // Secrets are write-only: the draft starts "unchanged".
      saved[name].api_key = "";
      if (name === "doubao") saved[name].access_key = "";
    }
    draft = clone(saved);
    // Keep presence markers in the draft to show which credentials are set.
    build();
    renderRuntime();
    changed();
  }

  return {
    async mount(target) {
      mounted = true;
      view = target;
      view.append(pageHead(t("识别引擎")), emptyState("package", t("读取中…")));
      bar = settingsBar(() => saveSections(saved, draft, SECTIONS), reloadConfig, () => {
        draft = clone(saved);
        build();
        changed();
      });
      renderRuntime(app.status);
      let active = app.status?.config_apply?.active_revision;
      unsubscribeRuntime = live.subscribe((event) => {
        const revision = app.status?.config_apply?.active_revision;
        if (event.type === "engine" || (event.type === "snapshot" && active !== revision)) {
          if (draft || event.type === "engine") void loadModels();
          active = revision;
        }
        if (recognitionChanged(event)) renderRuntime(app.status);
      });
      void pollStatus().then(renderRuntime).catch((error) => {
        runtimeSlot.replaceChildren(note("circle-alert", humanError(error)));
      });
      await loadModels();
      try {
        await reloadConfig();
      } catch (error) {
        view.replaceChildren(pageHead(t("识别引擎")), loadFailed(error));
      }
    },
    unmount() {
      mounted = false;
      catalogRead++;
      clearTimeout(pollTimer);
      unsubscribeRuntime?.();
      bar?.remove();
    },
    isDirty: dirty,
  };
}

export { EnginePage };
