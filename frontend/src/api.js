import { t } from './i18n';
import { toast } from './dom.js';

/** Session token the server substituted into the page; "" if absent (API calls then 403). */
let TOKEN = document.querySelector('meta[name="voiceless-token"]')?.content || "";

/** Error from api(): status 0 = network failure, else the HTTP status; message from {"error"}. */
class ApiError extends Error {
  constructor(status, message, data = null) {
    super(message);
    this.status = status;
    this.data = data;
  }
}

/** 503 = no daemon (history serve). withToken() appends ?token= for browser-loaded URLs. */
const isDaemonDown = (error) => error instanceof ApiError && error.status === 503 && error.message === "daemon not running";
const withToken = (path) => `${path}${path.includes("?") ? "&" : "?"}token=${encodeURIComponent(TOKEN)}`;

/** User-facing text for an ApiError: daemon down, stale token, else the server's message. */
function humanError(error) {
  if (isDaemonDown(error)) return t("后台进程未运行（voiceless daemon）");
  if (error instanceof ApiError && error.status === 403) return t("令牌无效，请刷新页面");
  return error.message || String(error);
}

/**
 * Every /api call: token header, JSON in and out, `{"error"}` on non-2xx
 * becomes an ApiError (and a toast unless `quiet`). A network failure is an
 * ApiError with status 0. Resolves with the parsed body (null when empty).
 * @param {string} path
 * @param {{method?: string, body?: unknown, quiet?: boolean, keepalive?: boolean}} [options]
 */
async function api(path, { method = "GET", body, quiet = false, keepalive = false } = {}) {
  const init = { method, keepalive, headers: { "X-Voiceless-Token": TOKEN } };
  if (body !== undefined) {
    init.headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(body);
  }
  try {
    const response = await fetch(path, init);
    return decode(response.status, await response.text());
  } catch (cause) {
    const error = cause instanceof ApiError ? cause : new ApiError(0, t("无法连接控制台服务"));
    if (!quiet) toast(humanError(error), "err");
    throw error;
  }
}

function decode(status, text) {
  let data = null;
  try { if (text) data = JSON.parse(text); } catch { /* non-JSON error page */ }
  if (status < 200 || status >= 300) throw new ApiError(status, data?.error || `HTTP ${status}`, data);
  return data;
}

/**
 * POST `file`'s raw bytes to `path`, outside api() because fetch reports no
 * upload progress: onProgress(loaded, total) follows the transfer. Resolves
 * like api() (the parsed body, an ApiError on failure); `request` lets the
 * caller abort it.
 */
function uploadFile(path, file, onProgress) {
  const request = new XMLHttpRequest();
  const done = new Promise((resolve, reject) => {
    request.open("POST", path);
    request.setRequestHeader("X-Voiceless-Token", TOKEN);
    request.setRequestHeader("Content-Type", "application/octet-stream");
    // Header values are ASCII: the name travels as encodeURIComponent leaves it.
    request.setRequestHeader("X-Voiceless-Filename", encodeURIComponent(file.name));
    request.upload.onprogress = (event) => {
      if (event.lengthComputable) onProgress(event.loaded, event.total);
    };
    request.onerror = () => reject(new ApiError(0, t("无法连接控制台服务")));
    request.onabort = () => reject(new ApiError(0, t("导入已取消")));
    request.onload = () => {
      try { resolve(decode(request.status, request.response)); }
      catch (error) { reject(error); }
    };
    request.send(file);
  });
  return { request, done };
}

// A restarted daemon mints a new token. Keep unsaved drafts intact.
async function refreshToken() {
  const response = await fetch("/index.html", { cache: "no-store", signal: AbortSignal.timeout(4000) });
  if (!response.ok) return;
  const shell = new DOMParser().parseFromString(await response.text(), "text/html");
  TOKEN = shell.querySelector('meta[name="voiceless-token"]')?.content || TOKEN;
}

export { ApiError, TOKEN, api, humanError, isDaemonDown, refreshToken, uploadFile, withToken };
