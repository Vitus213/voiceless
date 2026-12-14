import { $, $$, h, icon, tip, toast, waveformContext } from './dom.js';
import { backendIcon, backendLabel, btn, busy, chip, clone, confirmDialog, cssColor, debounce, downloadText, emptyState, fmtDuration, ibtn, note, openDialog, pageHead, renderDiff, same, selectInput } from './controls.js';
import { TOKEN, api, humanError, withToken } from './api.js';
import { t } from './i18n';
import { getModes, modeName, readout } from './console.js';
import { historyRevisions } from './history-revisions';
import { installedModels } from './models';
import { confirmVocabularyImport, mergeVocabulary, termsForScope, vocabularyScopeFields, vocabularyTerms } from './words.js';
import { offerEngineReload, saveSections } from './settings.js';
import { exportHistory, recoveryList, retentionSettings } from './retention';

/**
 * History page: records newest-first in day groups, loaded 100 at a time
 * with the server's cursor. A search box and filters select rows from the
 * whole library on the server, page by page and for the CSV export. One
 * <audio> plays at a time; visible rows request small waveform summaries. Rows expand to the player, raw/final text
 * and the re-transcribe / correct / delete actions.
 */
function HistoryPage() {
  let view = null;
  let feed = null;
  let feedStatus = null;
  let searchSlot = null;
  let cursor = null;
  /** The search the rows on screen belong to; counted up whenever the filter changes, so a page of the previous one still on its way is dropped. */
  let run = 0;
  /** The search whose page request is in flight; 0 when none (runs start at 1). */
  let pending = 0;
  let exhausted = false;
  let activeAudio = null;
  const waveformCache = new WeakMap();
  const previews = new Map();
  const visible = new IntersectionObserver(entries => {
    for (const { target, isIntersecting } of entries) {
      if (isIntersecting && target.isConnected) void preview(target);
      else previews.get(target)?.abort();
    }
  });

  function stopPreviews() {
    visible.disconnect();
    for (const controller of previews.values()) controller.abort();
    previews.clear();
  }
  const totalsEl = h("div", { class: "totals" });
  /** The search as the server takes it: a blank field selects anything; `from` and `to` are local days (YYYY-MM-DD), both inclusive. */
  const filter = { text: "", from: null, to: null, mode: null, app: null, model: null, audio: null };
  /** What the menus offer, read from /api/records/facets. */
  let facets = { modes: [], apps: [], models: [] };
  let clearButton = null;
  const rerunSoon = debounce(() => search(), 250);

  // The year is part of a day's label: the same month and day in another year is another day.
  const dateFmt = new Intl.DateTimeFormat("zh-CN", { year: "numeric", month: "long", day: "numeric" });
  const weekdayFmt = new Intl.DateTimeFormat("zh-CN", { weekday: "short" });
  const timeFmt = new Intl.DateTimeFormat("zh-CN", { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
  const audioUrl = (record) => withToken(`/api/audio/${encodeURIComponent(record.id)}.wav`);
  const hasAudio = (record) => record.has_audio ?? Boolean(record.audio_path);

  /** Header totals: records, characters, speech duration. */
  async function loadTotals() {
    try {
      const totals = await api("/api/totals", { quiet: true });
      const items = [
        ["layers", t("记录"), String(totals.records), t("条")],
        ["type", t("字数"), Number(totals.characters).toLocaleString("zh-CN"), ""],
        ["clock", t("语音时长"), fmtDuration(totals.duration_seconds), ""],
      ];
      totalsEl.replaceChildren(...items.map(([iconName, label, value, unit]) => {
        const ro = readout(iconName, label);
        ro.set(value, unit);
        return ro.el;
      }));
    } catch { /* decorative */ }
  }

  /** Find or create the day section a record belongs to (grouped by local date). */
  function dayGroup(record) {
    const label = dateFmt.format(new Date(record.created_at));
    let group = $$(".day", feed).find((el) => el.dataset.day === label);
    if (group) return group;
    group = h("section", { class: "day", dataset: { day: label } }, h("div", { class: "day-head" }, label, h("span", { text: weekdayFmt.format(new Date(record.created_at)) })));
    feed.append(group);
    return group;
  }

  /** Build one record: collapsed row (play, text, mini waveform, meta) + expandable detail. */
  function recordRow(record) {
    const audio = hasAudio(record);
    const time = timeFmt.format(new Date(record.created_at));
    let provider = chip(backendLabel(record.asr_provider), "", backendIcon(record.asr_provider));
    const summary = h("div", { class: "txt" });
    const article = h("article", { class: `rec${audio ? " wave" : ""}`, dataset: { id: record.id } });
    const play = ibtn("play", { label: t("播放"), cls: "round ghost play", disabled: !audio });
    const row = h(
      "div",
      { class: "r", tabindex: "0", role: "button", "aria-expanded": "false" },
      play,
      h("div", { class: "main" }, summary, audio ? h("canvas", { class: "wave" }) : null),
      h("div", { class: "meta" },
        h("span", { text: time }),
        h("span", { text: fmtDuration(record.duration_seconds) }),
        // A row from before an attribute was recorded says so rather than guessing.
        record.processing_mode ? chip(modeName(record.processing_mode), "", "sparkles") : chip(t("模式未记录"), "dashed"),
        provider,
        record.app_id ? tip(chip(record.app_id, "mono", "target"), t("听写时所在的应用"), "t") : chip(t("应用未记录"), "dashed"),
        audio ? null : chip(t("无录音"), "dashed")),
    );
    function updateSummary(text, source) {
      // Slice before iterating so opening a long transcript never expands it into an array.
      const chars = Array.from(text.slice(0, 482));
      summary.textContent = chars.length > 240 ? chars.slice(0, 240).join("") + "…" : text;
      row.setAttribute("aria-label", t(`展开记录：${chars.slice(0, 30).join("")}`));
      if (source !== record.asr_provider) {
        const next = chip(backendLabel(source), "", backendIcon(source));
        provider.replaceWith(next);
        provider = next;
        record.asr_provider = source;
      }
    }
    updateSummary(record.preview ?? record.final_text, record.asr_provider);
    article.append(row);
    dayGroup(record).append(article);
    let detail;
    function changed(next) {
      // A save can finish after collapse or after a different reader has opened.
      if (next) updateSummary(next.final_text, next.asr_provider);
      return detail?.showVersions();
    }
    const toggle = () => {
      if (detail) {
        detail.expand.remove();
        detail = null;
      } else {
        detail = recordDetail(article, record, updateSummary, changed);
        if (activeAudio?.article === article) updateProgress();
        else if (audio) drawWaveforms(article);
      }
      row.setAttribute("aria-expanded", String(Boolean(detail)));
    };
    // composedPath(), not target.closest(): the play handler swaps its icon, which detaches the target.
    row.addEventListener("click", (event) => {
      if (event.composedPath().some((node) => node.classList?.contains("ibtn"))) return;
      toggle();
    });
    row.addEventListener("keydown", (event) => {
      if (event.target !== row) return;
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        toggle();
      }
    });
    if (audio) {
      play.addEventListener("click", () => {
        if (!detail) toggle();
        togglePlay(article, record);
      });
      visible.observe(article);
    }
  }

  function recordDetail(article, summary, updateSummary, changed) {
    const audio = hasAudio(summary);
    const versions = historyRevisions(api, summary.id);
    const compareSlot = h("div");
    const retranscribe = ibtn("refresh-cw", { label: t("重新识别"), cls: "ghost", disabled: !audio });
    const copy = ibtn("copy", { label: t("复制"), cls: "ghost" });
    const raw = h("div", { class: "raw", hidden: true });
    const final = h("div", { class: "final" });
    const status = h("div", { role: "status" });
    const correct = ibtn("pencil", { label: t("纠错"), cls: "ghost" });
    const remove = ibtn("trash-2", { label: t("删除"), cls: "ghost danger" });
    const expand = h(
      "div",
      { class: "x" },
      audio ? [
        h("canvas", { class: "wave-big" }),
        h("div", { class: "scrub" }, h("span", { class: "t-cur", text: "0:00" }), h("input", { type: "range", min: "0", max: "1000", value: "0", "aria-label": t("播放进度") }), h("span", { class: "t-dur", text: fmtDuration(summary.duration_seconds) })),
      ] : null,
      h("div", { class: "acts" }, retranscribe, copy, correct, remove),
      status, final, raw, compareSlot,
    );
    article.append(expand);
    if (audio) {
      const slider = $('input[type="range"]', expand);
      slider.oninput = () => {
        if (activeAudio?.article !== article) return;
        const player = activeAudio.audio;
        if (Number.isFinite(player.duration)) player.currentTime = slider.value * player.duration / 1000;
      };
    }

    let generation = 0;
    async function showVersions() {
      if (!expand.isConnected) return;
      const request = ++generation;
      copy.disabled = correct.disabled = retranscribe.disabled = true;
      status.textContent = t("读取中…");
      compareSlot.replaceChildren();
      try {
        const { record: full, revisions: all } = await versions.detail();
        if (request !== generation || !expand.isConnected) return;
        // Older consoles return the complete row in the list and only versions here.
        const next = full ?? (summary.preview == null && { ...summary, ...all.find(v => v.state === "current"), id: summary.id });
        if (!next || next.id !== summary.id || typeof next.final_text !== "string" || typeof next.raw_text !== "string") {
          throw new Error(t("加载失败"));
        }
        const expected = next.final_text;
        updateSummary(expected, next.asr_provider);
        final.textContent = expected;
        raw.textContent = next.raw_text;
        raw.hidden = next.raw_text === expected;
        status.textContent = "";
        copy.disabled = correct.disabled = false;
        retranscribe.disabled = !audio;
        const kind = { original: t("原文"), correction: t("纠错"), retranscription: t("重新识别") };
        compareSlot.replaceChildren(...all.map(v => {
          const source = [kind[v.kind], v.asr_provider, v.asr_model, v.device].filter(Boolean).join(" · ");
          const panel = h("div", { class: "compare" }, h("div", { class: "c-head", text: source }));
          if (v.state === "current") {
            panel.append(h("span", { text: t("当前版本") }));
          } else {
            const confirm = h("button", { type: "button", class: "btn", text: v.state === "pending" ? t("确认替换") : t("恢复此版本") });
            confirm.onclick = () => busy(confirm, async () => {
              try {
                const adopted = await versions.adopt(v.id, expected);
                void loadTotals();
                void loadFacets();
                await changed(adopted.record);
              } catch (error) {
                await changed();
                if (!status.hasChildNodes()) status.textContent = humanError(error);
              }
            });
            panel.append(renderDiff(expected, v.final_text), confirm);
          }
          return panel;
        }));
      } catch (error) {
        if (request !== generation || !expand.isConnected) return;
        status.replaceChildren(humanError(error), btn("refresh-cw", t("重试"), { onclick: showVersions }));
      }
    }

    retranscribe.addEventListener("click", () => busy(retranscribe, async () => {
      try {
        const models = await installedModels();
        if (!models.length) { status.textContent = t("没有已安装的本地识别模型"); return; }
        const select = h("select", { class: "inpt", "aria-label": t("识别模型") },
          models.map(m => h("option", { value: m.id, text: m.name || m.id })));
        select.value = (models.find(m => m.in_use) || models[0]).id;
        const action = await openDialog({ title: t("重新识别"), body: select, actions: [
          { label: t("取消"), value: "" }, { label: t("重新识别"), value: "recognize", class: "primary" },
        ] });
        if (action !== "recognize") return;
        status.textContent = t("正在识别");
        await versions.recognize(select.value);
        await changed();
      } catch (error) { status.textContent = error.message; }
    }));
    copy.addEventListener("click", async () => {
      try { await navigator.clipboard.writeText(final.textContent); status.textContent = t("已复制"); }
      catch (error) { status.textContent = error.message; }
    });
    correct.addEventListener("click", async () => {
      const expected = final.textContent;
      try {
        await correctRecord(expected, async text => {
          await versions.correct(text, expected);
          await changed();
        });
      } catch (error) { status.textContent = error.message; }
    });
    remove.addEventListener("click", () => deleteRecord(summary, article, remove));
    void showVersions();
    return { expand, showVersions };
  }

  /**
   * Correction dialog: the user edits the text, "生成建议" asks
   * POST /api/corrections for replacement pairs, and the chosen ones are
   * merged into the selected vocabulary through the same rules as imports.
   */
  async function correctRecord(original, propose) {
    let corrected = original;
    let suggestions = [];
    const fields = vocabularyScopeFields(await getModes());
    const textarea = h("textarea", { class: "inpt", rows: 5, value: corrected, "aria-label": t("正确的文字"), oninput: (e) => { corrected = e.target.value; } });
    const list = h("div", { class: "sugg" });
    const hint = h("p", {});
    const save = { label: t("加入词库"), icon: "book-open", value: "save", class: "primary" };

    function renderSuggestions() {
      if (!suggestions.length) {
        list.replaceChildren();
        hint.textContent = t("没有找到可以加入词库的差异。");
        return;
      }
      hint.textContent = t("勾选要加入的条目：");
      list.replaceChildren(
        ...suggestions.map((item) => {
          const target = h("select", { class: "inpt", style: { width: "auto" }, "aria-label": t("加入到"), onchange: (e) => { item.target = e.target.value; } },
            h("option", { value: "replacement" }, t("替换规则")), h("option", { value: "hotword" }, t("热词")));
          target.value = item.target;
          return h(
            "label",
            {},
            h("input", { type: "checkbox", class: "inpt", checked: item.checked, onchange: (e) => { item.checked = e.target.checked; } }),
            h("span", { class: "pair diff" }, h("del", { text: item.from || t("（空）") }), icon("arrow-right", 14), h("ins", { text: item.to })),
            target,
          );
        }),
      );
    }

    const result = await openDialog({
      title: t("纠错"),
      body: h("div", { class: "stack" }, h("div", { class: "diff", style: { color: "var(--ink-2)" }, text: t(`原结果：${original}`) }), textarea, hint, list, fields.el),
      actions: [
        { label: t("取消"), value: "" },
        {
          label: t("生成建议"),
          icon: "sparkles",
          close: false,
          onClick: async (event) => {
            await busy(event.currentTarget, async () => {
              try {
                const response = await api("/api/corrections", { method: "POST", body: { original, corrected } });
                suggestions = (response.suggestions || []).map((item) => ({
                  ...item,
                  checked: true,
                  target: "replacement",
                }));
                renderSuggestions();
              } catch { /* toast shown */ }
            });
          },
        },
        save,
        { label: t("对比"), value: "compare", icon: "pencil" },
      ],
      onOpen: () => textarea.focus(),
    });
    if (result === "compare") return propose(corrected);
    if (result !== "save") return;
    const chosen = suggestions.filter((item) => item.checked && item.to);
    if (!chosen.length) {
      toast(t("没有选中任何条目"), "warn");
      return;
    }
    try {
      const config = await api("/api/config");
      const text = clone(config.text || {});
      const destination = termsForScope(text, fields.value(), true);
      const incoming = vocabularyTerms();
      for (const item of chosen) {
        if (item.target === "hotword") incoming.hotwords.push(item.to);
        else if (item.from) incoming.replacements.push({ from: item.from, to: item.to });
      }
      const { terms, report } = await mergeVocabulary(destination, incoming);
      if (report.conflicts.length && !await confirmVocabularyImport(report)) return;
      Object.assign(destination, terms);
      const response = await saveSections(config, { text }, ["text"]);
      if (!response) return;
      toast(t(`已加入词库（${report.added} 条）`), "ok");
      if (response.restart_engine) await offerEngineReload(response.revision);
    } catch { /* toast shown */ }
  }

  /** Confirm, DELETE the record (the server removes its WAV too), drop the row and empty day. */
  async function deleteRecord(record, article, button) {
    if (!(await confirmDialog(t("删除这条记录和它的录音？此操作不能撤销。"), { okText: t("删除"), danger: true }))) return;
    await busy(button, async () => {
      try {
        await api(`/api/records/${encodeURIComponent(record.id)}`, { method: "DELETE" });
        if (activeAudio?.article === article) stopActive();
        const group = article.parentElement;
        visible.unobserve(article);
        previews.get(article)?.abort();
        article.remove();
        if (group && !$(".rec", group)) group.remove();
        toast(t("已删除"), "ok");
        loadTotals();
        loadFacets();
      } catch { /* toast shown */ }
    });
  }

  /* ---- playback & waveform ---- */

  /** Play/pause this record; starting one stops whichever record was playing. */
  function togglePlay(article, record) {
    if (activeAudio && activeAudio.article === article) {
      if (activeAudio.audio.paused) {
        const { audio } = activeAudio;
        audio.play().catch(error => { if (activeAudio?.audio === audio && error.name !== "AbortError") stopActive(); });
        setPlaying(article, true);
      } else {
        activeAudio.audio.pause();
        setPlaying(article, false);
      }
      return;
    }
    stopActive();
    const audio = new Audio(audioUrl(record));
    activeAudio = { article, audio };
    setPlaying(article, true);
    audio.addEventListener("ended", () => { if (activeAudio?.audio === audio) stopActive(); });
    audio.addEventListener("timeupdate", updateProgress);
    audio.play().catch(error => {
      if (activeAudio?.audio !== audio || error.name === "AbortError") return;
      toast(t("无法播放这段录音"), "err");
      stopActive();
    });
    drawWaveforms(article);
  }

  function setPlaying(article, playing) {
    const button = $(".play", article);
    if (button) {
      button.replaceChildren(icon(playing ? "pause" : "play"));
      button.setAttribute("aria-label", playing ? t("暂停") : t("播放"));
    }
  }

  /** Stop and release the active <audio> (src removed so the browser drops the stream). */
  function stopActive() {
    if (!activeAudio) return;
    const { article, audio } = activeAudio;
    audio.pause();
    audio.removeAttribute("src");
    setPlaying(article, false);
    activeAudio = null;
    drawWaveforms(article);
  }

  /** timeupdate: slider position, time labels and waveform progress. */
  function updateProgress() {
    if (!activeAudio) return;
    const { article, audio } = activeAudio;
    const slider = $('input[type="range"]', article);
    if (!slider) return drawWaveforms(article);
    if (audio.duration && Number.isFinite(audio.duration)) {
      slider.value = Math.round((audio.currentTime / audio.duration) * 1000);
      $(".t-dur", article).textContent = fmtDuration(audio.duration);
    }
    $(".t-cur", article).textContent = fmtDuration(audio.currentTime);
    drawWaveforms(article);
  }

  async function preview(article) {
    const controller = new AbortController();
    previews.set(article, controller);
    try {
      const url = '/api/records/' + encodeURIComponent(article.dataset.id) + '/waveform';
      const response = await fetch(url, { signal: controller.signal, headers: { "X-Voiceless-Token": TOKEN } });
      if (!response.ok) return;
      const peaks = await response.json();
      if (peaks.length && !controller.signal.aborted) {
        waveformCache.set(article, new Float32Array(peaks.flat()));
        drawWaveforms(article);
      }
    } catch { /* A preview is optional, including after a search change. */ }
    finally {
      if (!controller.signal.aborted) visible.unobserve(article);
      if (previews.get(article) === controller) previews.delete(article);
    }
  }

  /**
   * Draw peaks as 3 px-pitch bars on a canvas sized to its CSS box x DPR.
   * Each bar spans the peak buckets it covers, so the same 900 buckets fit
   * any width; in the active record, the bars up to `progress` take the
   * signal colour.
   */
  function paintWave(canvas, peaks, progress, active) {
    const { clientWidth: width, clientHeight: height } = canvas;
    if (!width || !height) return;
    const ctx = waveformContext(canvas, width, height);
    const mid = height / 2;
    const source = peaks.length / 2;
    const bars = Math.max(1, Math.floor(width / 3));
    const span = source / bars;
    const played = new Path2D();
    const rest = new Path2D();
    for (let i = 0; i < bars; i++) {
      let low = 0;
      let high = 0;
      // At least one bucket per bar, so narrow canvases keep every syllable.
      for (let bucket = Math.floor(i * span); bucket < Math.max(Math.floor((i + 1) * span), Math.floor(i * span) + 1) && bucket < source; bucket++) {
        low = Math.min(low, peaks[bucket * 2]);
        high = Math.max(high, peaks[bucket * 2 + 1]);
      }
      const x = i * 3 + 1.5;
      const path = active && i / bars <= progress ? played : rest;
      path.moveTo(x, mid + Math.min(-0.6, low * (mid - 1)));
      path.lineTo(x, mid + Math.max(0.6, high * (mid - 1)));
    }
    ctx.lineWidth = 1.6;
    ctx.lineCap = "round";
    ctx.strokeStyle = cssColor("--ink-3");
    ctx.globalAlpha = active ? 0.45 : 0.6;
    ctx.stroke(rest);
    ctx.strokeStyle = cssColor("--sig");
    ctx.globalAlpha = 1;
    ctx.stroke(played);
  }

  function drawWaveforms(article) {
    const peaks = waveformCache.get(article);
    if (!peaks) return;
    const active = activeAudio?.article === article;
    const { duration, currentTime } = active ? activeAudio.audio : {};
    const progress = duration > 0 ? currentTime / duration : 0;
    for (const canvas of $$("canvas", article)) {
      if (canvas.clientWidth) paintWave(canvas, peaks, progress, active);
    }
  }

  /* ---- search and filters ---- */

  /** Whether any filter is set. */
  const active = () => Object.values(filter).some(Boolean);

  /** The search as query parameters: each filter that is set, the days as the UTC instants of their bounds. */
  function searchParams() {
    const params = new URLSearchParams();
    if (filter.text.trim()) params.set("q", filter.text.trim());
    // The server compares UTC instants; a day is the user's own, from its first second to the next day's.
    if (filter.from) params.set("from", dayStartUtc(filter.from));
    if (filter.to) params.set("to", dayStartUtc(filter.to, 1));
    if (filter.mode) params.set("mode", filter.mode);
    if (filter.app) params.set("app", filter.app);
    if (filter.model) params.set("model", filter.model);
    if (filter.audio) params.set("audio", filter.audio);
    return params;
  }

  /** Run the search from its first page: the rows of the previous one are dropped. */
  function search() {
    if (filter.from && filter.to && filter.to < filter.from) {
      toast(t("结束日期不能早于开始日期"), "warn");
      return;
    }
    for (const key of ["mode", "app", "model", "audio"]) filter[key] = filter[key] || null;
    run += 1;
    cursor = null;
    exhausted = false;
    clearButton.disabled = !active();
    stopActive();
    stopPreviews();
    feed.replaceChildren();
    loadPage();
  }

  /** The search box and the filters over the whole library; each change runs the search again from its first page. */
  function searchBar() {
    const labeled = (label, control) => h("label", { class: "hist-filter" }, h("span", { text: label }), control);
    const day = (key, label) => labeled(label, h("input", {
      type: "date", class: "inpt", value: filter[key] || "",
      onchange: (event) => { filter[key] = event.target.value || null; search(); },
    }));
    const menu = (key, label, values, name = (value) => value) => labeled(label, selectInput(filter, key,
      [["", t("全部")], ...values.map((facet) => [facet.value, name(facet.value)])], search));
    clearButton = btn("x", t("清除筛选"), { cls: "ghost", onclick: clearFilters, disabled: !active() });
    return h(
      "div",
      { class: "hist-search", role: "search", "aria-label": t("筛选记录") },
      h("div", { class: "inline" },
        icon("search"),
        h("input", {
          type: "search", class: "inpt", value: filter.text, placeholder: t("搜索原文和最终文字"), "aria-label": t("搜索记录"),
          oninput: (event) => { filter.text = event.target.value; rerunSoon(); },
          // Enter looks at once instead of after the pause the typing gets.
          onkeydown: (event) => {
            if (event.key !== "Enter") return;
            event.preventDefault();
            rerunSoon.cancel();
            search();
          },
        })),
      h("div", { class: "hist-filters" },
        day("from", t("开始日期")),
        day("to", t("结束日期")),
        menu("mode", t("模式"), facets.modes, modeName),
        menu("app", t("应用程序"), facets.apps),
        menu("model", t("模型"), facets.models),
        labeled(t("录音"), selectInput(filter, "audio", [["", t("全部")], ["with", t("有录音")], ["without", t("无录音")]], search)),
        h("div", { class: "head-actions" },
          clearButton,
          btn("download", t("导出 CSV"), { cls: "ghost", onclick: (event) => exportCsv(event.currentTarget) }))),
    );
  }

  /** Read what the menus offer and rebuild the bar when they changed; a selected value no row carries any more is dropped and the search runs again. */
  async function loadFacets() {
    let next;
    try {
      const loaded = await api("/api/records/facets", { quiet: true });
      next = { modes: loaded.modes || [], apps: loaded.apps || [], models: loaded.models || [] };
    } catch {
      return; // the search box and the days work without the menus
    }
    if (same(next, facets)) return;
    facets = next;
    let dropped = false;
    for (const key of ["mode", "app", "model"]) {
      if (filter[key] && !facets[`${key}s`].some((facet) => facet.value === filter[key])) {
        filter[key] = null;
        dropped = true;
      }
    }
    searchSlot.replaceChildren(searchBar());
    if (dropped) search();
  }

  /** Back to the whole library: the filters are emptied and the search runs from its first page. */
  function clearFilters() {
    Object.assign(filter, { text: "", from: null, to: null, mode: null, app: null, model: null, audio: null });
    searchSlot.replaceChildren(searchBar());
    search();
  }

  /** Download every row of the current search as CSV: the server selects them with the parameters the list uses. */
  async function exportCsv(button) {
    await busy(button, async () => {
      try {
        const { csv, exported } = await api(`/api/records/export?${searchParams()}`, { quiet: true });
        downloadText("voiceless-history.csv", csv, "text/csv");
        toast(t(`已导出 ${exported} 条记录`), "ok");
      } catch (error) {
        toast(t(`导出失败：${humanError(error)}`), "err");
      }
    });
  }

  /** Fetch the next page of the current search with the cursor; appends its rows and updates the footer status/button. */
  async function loadPage() {
    if (pending === run || exhausted) return;
    pending = run;
    const mine = run;
    feedStatus.replaceChildren(emptyState("history", t("读取中…")));
    try {
      const params = searchParams();
      params.set("limit", "100");
      params.set("preview", "true");
      if (cursor) params.set("cursor", cursor);
      const body = await api(`/api/records?${params}`, { quiet: true });
      if (mine !== run) return; // the filter changed while this page was on its way
      const filtered = active();
      if (!body.records.length && !cursor) {
        feed.replaceChildren(emptyState(filtered ? "search" : "mic", filtered ? t("没有符合筛选的记录") : t("说一句话，记录就会出现在这里")));
        feedStatus.replaceChildren();
        exhausted = true;
        return;
      }
      body.records.forEach(recordRow);
      cursor = body.next_cursor;
      exhausted = !cursor;
      const end = filtered ? t("没有更多符合条件的记录") : t("已经到最早的一条");
      feedStatus.replaceChildren(h("div", { class: "empty", style: { padding: "18px 0" } }, exhausted ? end : btn("chevron-down", t("更早的记录"), { cls: "ghost" })));
      if (!exhausted) $(".btn", feedStatus).addEventListener("click", loadPage);
    } catch (error) {
      if (mine === run) feedStatus.replaceChildren(note("circle-x", t(`读取失败：${humanError(error)}`), "err"));
    } finally {
      if (pending === mine) pending = 0;
    }
  }

  /** [history] enabled / save_audio as two icon toggles in the title row, saved on change. */
  async function settingsToggles() {
    let config;
    try {
      config = await api("/api/config", { quiet: true });
    } catch {
      return [];
    }
    const historyConfig = clone(config.history || {});
    const make = (key, iconName, label) => {
      const button = ibtn(iconName, { label });
      const render = () => button.setAttribute("aria-pressed", String(Boolean(historyConfig[key])));
      button.addEventListener("click", () => busy(button, async () => {
        const value = !historyConfig[key];
        try {
          const saved = await api("/api/config", { method: "PUT", body: { revision: config.revision, fields: { [`history.${key}`]: value } } });
          config.revision = saved.revision;
          historyConfig[key] = value;
          toast(t("记录设置已保存"), "ok");
        } catch { /* toast shown */ }
        render();
      }));
      render();
      return button;
    };
    return [make("enabled", "bookmark", t("保存识别记录")), make("save_audio", "mic", t("保存录音"))];
  }

  return {
    async mount(target) {
      view = target;
      feed = h("div", {});
      searchSlot = h("div", {});
      feedStatus = h("div", { class: "feed-status" });
      const refreshHistory = () => { search(); loadTotals(); loadFacets(); };
      view.append(pageHead(t("历史"), totalsEl, ...(await settingsToggles())), searchSlot,
        h("div", { class: "head-actions" },
          btn("download", t("导出记录"), { cls: "ghost", onclick: () => exportHistory(searchParams(), $$("article.rec", feed)) }),
          btn("clock", t("保留策略"), { cls: "ghost", onclick: () => retentionSettings(refreshHistory) }),
          btn("mic", t("失败录音"), { cls: "ghost", onclick: recoveryList })),
        feed, feedStatus);
      loadTotals();
      await getModes(); // the rows show mode names
      searchSlot.append(searchBar());
      loadFacets();
      search();
    },
    unmount() {
      run += 1;
      stopPreviews();
      rerunSoon.cancel();
      stopActive();
    },

    // Waveforms are drawn on demand with the colours of their time.
    themeChanged() {
      for (const article of $$("article.rec.wave", feed)) drawWaveforms(article);
    },
  };
}

/**
 * The first second of the local day `YYYY-MM-DD` as RFC 3339 UTC on a whole
 * second, the form the history search takes its time bounds in; `later`
 * counts days on from it, for the exclusive end of a range.
 */
function dayStartUtc(day, later = 0) {
  const [year, month, date] = day.split("-").map(Number);
  return new Date(year, month - 1, date + later).toISOString().replace(".000Z", "Z");
}

export { HistoryPage };
