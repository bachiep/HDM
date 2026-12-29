"use strict";

const LEGACY_DEFAULT_EXTENSIONS =
  ".zip,.rar,.7z,.tar,.gz,.exe,.msi,.dmg,.iso,.img,.mp4,.mkv,.webm,.avi,.mov,.mp3,.flac,.wav,.pdf,.docx,.xlsx,.pptx,.apk";

const LEGACY_DEFAULT_EXTENSIONS_V2 =
  ".zip,.rar,.7z,.tar,.gz,.bz2,.xz,.zst,.cab,.exe,.msi,.msix,.appx,.dmg,.pkg,.deb,.rpm,.iso,.img,.vhd,.vhdx,.ova,.bin,.torrent,.mp4,.mkv,.webm,.avi,.mov,.ts,.mp3,.m4a,.flac,.wav,.opus,.ogg,.pdf,.epub,.docx,.xlsx,.pptx,.apk";

const DEFAULT_EXTENSIONS =
  ".zip,.rar,.7z,.tar,.gz,.tgz,.bz2,.tbz2,.xz,.txz,.zst,.cab,.001,.r01,.exe,.msi,.msix,.appx,.dmg,.pkg,.deb,.rpm,.appimage,.iso,.img,.vhd,.vhdx,.ova,.bin,.hex,.rom,.torrent,.mp4,.m4v,.mkv,.webm,.avi,.mov,.flv,.wmv,.3gp,.mp3,.m4a,.m4b,.aac,.flac,.wav,.opus,.ogg,.wma,.aiff,.pdf,.epub,.mobi,.azw3,.djvu,.chm,.cbr,.cbz,.doc,.docx,.xls,.xlsx,.ppt,.pptx,.csv,.rtf,.odt,.ods,.odp,.apk,.xapk,.apks,.obb,.ipa,.jar,.war,.whl,.nupkg,.vsix,.crx,.xpi,.psd,.ai,.dwg,.blend,.ttf,.otf";

const DEFAULT_CONFIG = {
  configSchemaVersion: 3,
  wsPort: 45890,
  wsToken: "",
  autoIntercept: true,
  showVideoButton: true,
  interceptExtensions: DEFAULT_EXTENSIONS,
  excludedDomains: ["localhost", "127.0.0.1"],
  language:
    typeof chrome !== "undefined" &&
    chrome.i18n &&
    chrome.i18n.getUILanguage().toLowerCase().startsWith("vi")
      ? "vi"
      : "en",
};

const MEDIA_CONTENT_TYPES = [
  "application/vnd.apple.mpegurl",
  "application/x-mpegurl",
  "audio/mpegurl",
  "application/dash+xml",
  "video/",
  "audio/",
];

const MEDIA_URL_REGEX = /\.(m3u8|mpd|mp4|m4v|webm|mkv|flv|mov|mp3|m4a|aac|ogg|opus|flac|wav)(\?|#|$)/i;
const STREAM_MANIFEST_REGEX = /(\.(m3u8|mpd)(\?|#|$)|\/manifest\([^)]*format=(m3u8|mpd)|\/(master|playlist|index|chunklist)[^/?#]*\.m3u8)/i;
const MEDIA_SEGMENT_REGEX =
  /(\.(ts|m4s|cmfv|cmfa)(\?|#|$)|\/(seg|segment|chunk|frag|part)[-_]?\d+|[?&](sq|seg|segment|chunk)=\d+)/i;

let config = { ...DEFAULT_CONFIG };
let ws = null;
let connectionState = "disconnected"; // "disconnected" | "connecting" | "authenticating" | "connected" | "auth_failed"
let lastError = "";
let reconnectAttempts = 0;
let reconnectTimer = null;
let authFallbackTimer = null;
let heartbeatTimer = null;
let lastPingSentAt = 0;
let lastPingLatencyMs = null;
let authFailedNotified = false;
let autoPairAttempted = false;
let pendingQueue = [];

// Per-tab detected media streams: Map<tabId, Map<url, MediaItem>>
const tabMediaMap = new Map();

// Recent request headers cache for forwarding Referer / User-Agent / Cookie: Map<url, { headers, ts }>
const recentRequestHeaders = new Map();
const MAX_HEADER_CACHE = 500;
const HEADER_TTL_MS = 5 * 60 * 1000;

// Bounded LRU cache for onHeadersReceived metadata: Map<url, { contentLength, contentType, filename, isAttachment, statusCode, ts }>
const responseMetadataCache = new Map();
const MAX_METADATA_CACHE = 600;

// Bounded map for 302/303 redirect chains: Map<redirectUrl, originalUrl>
const redirectOriginMap = new Map();
const MAX_REDIRECT_MAP = 300;

// Pre-existing download ID filtering (cold-wake race-safe)
const swInitTimeMs = Date.now();
const preExistingDownloadIds = new Set();

function recordPreExistingDownloads(searchFn = chrome.downloads?.search) {
  if (typeof searchFn !== "function") return;
  try {
    searchFn({}, (items) => {
      if (chrome.runtime?.lastError || !Array.isArray(items)) return;
      for (const item of items) {
        if (!item || typeof item.id !== "number") continue;
        const startMs = item.startTime ? Date.parse(item.startTime) : NaN;
        const isOldInProgress =
          Number.isFinite(startMs) && startMs < swInitTimeMs - 2000;
        if (item.state !== "in_progress" || isOldInProgress) {
          preExistingDownloadIds.add(item.id);
        }
      }
    });
  } catch {
    // ignore
  }
}

recordPreExistingDownloads();

function isValidHttpUrl(rawUrl) {
  if (!rawUrl || typeof rawUrl !== "string") return false;
  try {
    const u = new URL(rawUrl);
    return u.protocol === "http:" || u.protocol === "https:";
  } catch {
    return false;
  }
}

function sanitizePort(port) {
  const num = Number(port);
  if (!Number.isInteger(num) || num < 1024 || num > 65535) {
    return DEFAULT_CONFIG.wsPort;
  }
  return num;
}

function extractFilenameFromQueryParams(rawUrl) {
  if (!rawUrl || typeof rawUrl !== "string") return "";
  try {
    const u = new URL(rawUrl);
    for (const key of ["response-content-disposition", "rscd"]) {
      const val = u.searchParams.get(key);
      if (val) {
        const disp = parseContentDisposition(val);
        if (disp.filename) return disp.filename;
      }
    }
    for (const key of ["filename", "file", "name"]) {
      const val = u.searchParams.get(key);
      if (val) {
        const clean = val.trim().split(/[\\/]/).pop().trim().slice(0, 180);
        if (clean && /\.[a-z0-9]{1,8}$/i.test(clean)) {
          return clean;
        }
      }
    }
  } catch {
    // ignore
  }
  return "";
}

function isPlaceholderFilename(name) {
  const n = String(name || "").trim().toLowerCase();
  return (
    !n ||
    n === "download" ||
    n === "download.bin" ||
    n === "uc" ||
    n === "file" ||
    n === "export"
  );
}

const SHARED_HOSTING_SUFFIXES = new Set([
  "github.io",
  "githubusercontent.com",
  "pages.dev",
  "workers.dev",
  "vercel.app",
  "netlify.app",
  "onrender.com",
  "web.app",
  "firebaseapp.com",
  "fly.dev",
  "railway.app",
  "r2.dev",
  "cloudfront.net",
  "amazonaws.com",
  "azurewebsites.net",
  "blogspot.com",
]);

const CCTLD_SECOND_LEVELS = new Set([
  "com",
  "co",
  "net",
  "org",
  "edu",
  "gov",
  "ac",
  "mil",
  "or",
  "ne",
  "go",
]);

function isIpLiteralHost(host) {
  if (!host) return false;
  if (host.startsWith("[") && host.endsWith("]")) return true;
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(host)) return true;
  return host.includes(":");
}

function getRegistrableDomain(rawHost) {
  const host = String(rawHost || "").toLowerCase().replace(/\.+$/, "");
  if (!host) return "";
  if (isIpLiteralHost(host)) return host;
  const parts = host.split(".").filter(Boolean);
  if (parts.length <= 2) return host;
  const lastTwo = `${parts[parts.length - 2]}.${parts[parts.length - 1]}`;
  if (SHARED_HOSTING_SUFFIXES.has(lastTwo)) {
    return `${parts[parts.length - 3]}.${lastTwo}`;
  }
  const tld = parts[parts.length - 1];
  const sld = parts[parts.length - 2];
  if (/^[a-z]{2}$/.test(tld) && CCTLD_SECOND_LEVELS.has(sld)) {
    return `${parts[parts.length - 3]}.${sld}.${tld}`;
  }
  return lastTwo;
}

function sharesSameRootDomain(urlA, urlB) {
  try {
    const hostA = new URL(urlA).hostname.toLowerCase().replace(/\.+$/, "");
    const hostB = new URL(urlB).hostname.toLowerCase().replace(/\.+$/, "");
    if (!hostA || !hostB) return false;
    if (hostA === hostB) return true;
    if (isIpLiteralHost(hostA) || isIpLiteralHost(hostB)) return false;
    const regA = getRegistrableDomain(hostA);
    const regB = getRegistrableDomain(hostB);
    return Boolean(regA && regB && regA === regB);
  } catch {
    return false;
  }
}

function extractFilenameFromUrl(rawUrl) {
  const fromQuery = extractFilenameFromQueryParams(rawUrl);
  if (fromQuery) return fromQuery;
  try {
    const u = new URL(rawUrl);
    const parts = u.pathname.split("/").filter(Boolean);
    if (parts.length > 0) {
      const base = decodeURIComponent(parts[parts.length - 1]).slice(0, 180).trim();
      if (!/\.[a-z0-9]{1,8}$/i.test(base) && isPlaceholderFilename(base)) {
        return "";
      }
      return base;
    }
    return "";
  } catch {
    return "";
  }
}

function parseExtensionList(extStr) {
  return String(extStr || "")
    .split(/[\s,;]+/)
    .map((s) => s.trim().toLowerCase())
    .filter(Boolean)
    .map((s) => (s.startsWith(".") ? s : `.${s}`));
}

function isDirectGDriveDownloadUrl(rawUrl) {
  if (!rawUrl || typeof rawUrl !== "string") return false;
  try {
    const u = new URL(rawUrl);
    return (
      u.hostname.toLowerCase() === "drive.usercontent.google.com" &&
      u.pathname.startsWith("/download")
    );
  } catch {
    return false;
  }
}

function parseContentDisposition(headerValue) {
  if (!headerValue || typeof headerValue !== "string") {
    return { isAttachment: false, filename: "" };
  }
  const lower = headerValue.trim().toLowerCase();
  const isAttachment = lower.startsWith("attachment");
  let filename = "";
  const extMatch = headerValue.match(
    /filename\*\s*=\s*["']?[^;'"\r\n]*'[^']*'([^;"'\r\n]+)["']?/i
  );
  if (extMatch && extMatch[1]) {
    const raw = extMatch[1].trim().replace(/^["']|["']$/g, "");
    let decoded = raw;
    try {
      decoded = decodeURIComponent(raw);
    } catch {
      decoded = raw;
    }
    filename = decoded.split(/[\\/]/).pop().trim().slice(0, 180);
  }
  if (!filename) {
    const stdMatch =
      headerValue.match(/filename\s*=\s*"([^"]+)"/i) ||
      headerValue.match(/filename\s*=\s*([^;\r\n]+)/i);
    if (stdMatch && stdMatch[1]) {
      filename = stdMatch[1]
        .trim()
        .replace(/^["']|["']$/g, "")
        .split(/[\\/]/)
        .pop()
        .trim()
        .slice(0, 180);
    }
  }
  return { isAttachment, filename };
}

function setCachedResponseMetadata(url, meta) {
  if (!url || !meta || typeof meta !== "object") return;
  if (responseMetadataCache.has(url)) {
    responseMetadataCache.delete(url);
  }
  while (responseMetadataCache.size >= MAX_METADATA_CACHE) {
    const oldestKey = responseMetadataCache.keys().next().value;
    if (oldestKey === undefined) break;
    responseMetadataCache.delete(oldestKey);
  }
  responseMetadataCache.set(url, {
    contentLength: typeof meta.contentLength === "number" ? meta.contentLength : 0,
    contentType: String(meta.contentType || "").toLowerCase(),
    filename: String(meta.filename || ""),
    isAttachment: Boolean(meta.isAttachment),
    statusCode: Number(meta.statusCode) || 200,
    ts: Date.now(),
  });
}

function getCachedResponseMetadata(url) {
  if (!url) return null;
  const entry = responseMetadataCache.get(url);
  if (!entry) return null;
  if (Date.now() - entry.ts >= HEADER_TTL_MS) {
    responseMetadataCache.delete(url);
    return null;
  }
  // Refresh LRU order
  responseMetadataCache.delete(url);
  responseMetadataCache.set(url, entry);
  return entry;
}

function isGoogleDriveUrl(rawUrl) {
  if (!rawUrl || typeof rawUrl !== "string") return false;
  try {
    const u = new URL(rawUrl);
    const h = u.hostname.toLowerCase();
    if (h === "drive.google.com") {
      return (
        /^\/file\/d\/[A-Za-z0-9_-]+/i.test(u.pathname) ||
        ((u.pathname === "/open" || u.pathname === "/uc") && Boolean(u.searchParams.get("id")))
      );
    }
    if (h === "drive.usercontent.google.com") {
      return u.pathname.startsWith("/download") && Boolean(u.searchParams.get("id"));
    }
    return false;
  } catch {
    return false;
  }
}

function matchesInterceptExtension(url, filename, originalUrl = "") {
  const exts = parseExtensionList(config.interceptExtensions);
  if (exts.length === 0) return false;

  const candidates = [];
  if (filename) candidates.push(filename.toLowerCase());
  const addUrlCandidates = (raw) => {
    if (!raw) return;
    try {
      const u = new URL(raw);
      candidates.push(u.pathname.toLowerCase());
    } catch {
      // ignore
    }
    const qName = extractFilenameFromQueryParams(raw);
    if (qName) candidates.push(qName.toLowerCase());
  };
  addUrlCandidates(url);
  if (originalUrl && originalUrl !== url) {
    addUrlCandidates(originalUrl);
  }

  return candidates.some((candidate) =>
    exts.some((ext) => candidate.endsWith(ext))
  );
}

function notify(titleKey, messageKey, substitutions) {
  try {
    const title = chrome.i18n.getMessage(titleKey) || titleKey;
    const message =
      chrome.i18n.getMessage(messageKey, substitutions) || messageKey;
    chrome.notifications.create({
      type: "basic",
      iconUrl: "icons/icon128.png",
      title,
      message,
    });
  } catch {
    // Notifications may be unavailable in restricted contexts
  }
}

function broadcastState() {
  chrome.runtime
    .sendMessage({
      type: "hdm_state_changed",
      connectionState,
      lastError,
      lastPingLatencyMs,
    })
    .catch(() => {
      // Popup is likely closed; ignore
    });
}

function setConnectionState(nextState, errMsg = "") {
  connectionState = nextState;
  lastError = errMsg;
  broadcastState();
}

function clearTimers() {
  if (reconnectTimer) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
  if (authFallbackTimer) {
    clearTimeout(authFallbackTimer);
    authFallbackTimer = null;
  }
  if (heartbeatTimer) {
    clearInterval(heartbeatTimer);
    heartbeatTimer = null;
  }
}

function sendPing() {
  if (!ws || ws.readyState !== WebSocket.OPEN || connectionState !== "connected") {
    return false;
  }
  try {
    lastPingSentAt = Date.now();
    ws.send(JSON.stringify({ type: "ping" }));
    return true;
  } catch {
    return false;
  }
}

function startHeartbeat() {
  if (heartbeatTimer) {
    clearInterval(heartbeatTimer);
  }
  heartbeatTimer = setInterval(() => {
    sendPing();
  }, 25000);
}

function scheduleNativePoll(delayMs = 10000) {
  if (reconnectTimer) return;
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    connectWebSocket();
  }, delayMs);
}

function scheduleReconnect() {
  if (reconnectTimer) return;
  const delayMs = Math.min(30000, 1000 * Math.pow(2, reconnectAttempts));
  reconnectAttempts = Math.min(reconnectAttempts + 1, 6);
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    connectWebSocket();
  }, delayMs);
}

async function pingNativeHostRunning() {
  if (
    typeof chrome === "undefined" ||
    !chrome.runtime ||
    typeof chrome.runtime.connectNative !== "function"
  ) {
    return true;
  }
  const resp = await sendViaNativeHost({ action: "ping" }, { reconnectWs: false });
  return Boolean(resp && resp.ok && resp.running === true);
}

async function isDesktopBridgeRunning() {
  if (
    !chrome.runtime ||
    (typeof chrome.runtime.connectNative !== "function" &&
      typeof chrome.runtime.sendNativeMessage !== "function")
  ) {
    return { status: "unavailable" };
  }
  const resp = await sendViaNativeHost({ action: "ping" }, { reconnectWs: false });
  if (!resp || !resp.ok) {
    return { status: "unavailable" };
  }
  if (resp.running === true) {
    return { status: "running" };
  }
  return { status: "stopped" };
}

function flushPendingQueue() {
  if (!ws || ws.readyState !== WebSocket.OPEN || connectionState !== "connected") {
    return;
  }
  const now = Date.now();
  while (pendingQueue.length > 0) {
    const item = pendingQueue.shift();
    if (!item || typeof item !== "object") continue;
    const queuedAt = typeof item._queuedAt === "number" ? item._queuedAt : now;
    if (now - queuedAt > 30000) {
      continue;
    }
    const { _queuedAt, ...wirePayload } = item;
    try {
      ws.send(JSON.stringify(wirePayload));
    } catch {
      pendingQueue.unshift({ ...wirePayload, _queuedAt: queuedAt });
      break;
    }
  }
}

let isConnectingWs = false;
let configLoadedPromise = Promise.resolve();

async function connectWebSocket({ skipPing = false } = {}) {
  if (isConnectingWs) return;
  isConnectingWs = true;
  try {
    await configLoadedPromise;
    clearTimers();

    if (ws) {
      try {
        ws.onopen = null;
        ws.onmessage = null;
        ws.onerror = null;
        ws.onclose = null;
        ws.close();
      } catch {
        // ignore
      }
      ws = null;
    }

    if (
      !skipPing &&
      typeof chrome !== "undefined" &&
      chrome.runtime &&
      typeof chrome.runtime.connectNative === "function"
    ) {
      const running = await pingNativeHostRunning();
      if (!running) {
        setConnectionState("disconnected", "");
        return;
      }
    }

    const port = sanitizePort(config.wsPort);
    const wsUrl = `ws://127.0.0.1:${port}`;
    setConnectionState("connecting", "");

    try {
      ws = new WebSocket(wsUrl);
    } catch (err) {
      setConnectionState("disconnected", String(err?.message || err));
      scheduleReconnect();
      return;
    }

  ws.onopen = () => {
    reconnectAttempts = 0;
    setConnectionState("authenticating", "");

    const token = String(config.wsToken || "").trim();
    const handshakePayload = token
      ? { type: "auth", token }
      : { type: "pair" };

    try {
      ws.send(JSON.stringify(handshakePayload));
    } catch (err) {
      setConnectionState("disconnected", String(err?.message || err));
      scheduleReconnect();
      return;
    }

    // Timeout if server does not acknowledge auth/pair within 3s (never fake "connected")
    authFallbackTimer = setTimeout(() => {
      if (ws && ws.readyState === WebSocket.OPEN && connectionState === "authenticating") {
        try {
          ws.close(4000, "Auth timeout");
        } catch {
          // ignore
        }
      }
    }, 3000);
  };

  ws.onmessage = (event) => {
    let msg = null;
    try {
      msg = JSON.parse(event.data);
    } catch {
      return;
    }
    if (!msg || typeof msg !== "object") return;

    const msgType = String(msg.type || "").toLowerCase();
    if (msgType === "pong") {
      if (lastPingSentAt > 0) {
        lastPingLatencyMs = Math.max(0, Date.now() - lastPingSentAt);
        lastPingSentAt = 0;
        broadcastState();
      }
      return;
    }
    if (msgType === "pair_ok" && typeof msg.token === "string" && msg.token.trim()) {
      if (authFallbackTimer) {
        clearTimeout(authFallbackTimer);
        authFallbackTimer = null;
      }
      config.wsToken = msg.token.trim();
      chrome.storage.local.set(config).catch(() => {});
      authFailedNotified = false;
      autoPairAttempted = false;
      setConnectionState("connected", "");
      startHeartbeat();
      sendPing();
      flushPendingQueue();
      return;
    }

    if (
      msgType === "auth_ok" ||
      msgType === "authenticated" ||
      (msgType === "auth" && (msg.ok === true || msg.status === "ok")) ||
      (connectionState === "authenticating" &&
        (msg.ok === true || msg.status === "ok"))
    ) {
      if (authFallbackTimer) {
        clearTimeout(authFallbackTimer);
        authFallbackTimer = null;
      }
      authFailedNotified = false;
      autoPairAttempted = false;
      setConnectionState("connected", "");
      startHeartbeat();
      sendPing();
      flushPendingQueue();
      return;
    }

    if (
      msgType === "auth_error" ||
      msgType === "unauthorized" ||
      (msgType === "error" && connectionState === "authenticating") ||
      (msgType === "auth" && msg.ok === false)
    ) {
      if (authFallbackTimer) {
        clearTimeout(authFallbackTimer);
        authFallbackTimer = null;
      }
      // If a stale token was rejected (e.g. HDM reinstalled), auto-pair once with fresh token
      if (!autoPairAttempted && String(config.wsToken || "").trim()) {
        autoPairAttempted = true;
        config.wsToken = "";
        chrome.storage.local.set(config).catch(() => {});
        setConnectionState("connecting", "");
        setTimeout(() => connectWebSocket(), 250);
        return;
      }
      setConnectionState(
        "auth_failed",
        msg.message || msg.error || "Invalid auth token"
      );
      if (!authFailedNotified) {
        authFailedNotified = true;
        notify("notifAuthFailedTitle", "notifAuthFailedBody");
      }
      try {
        ws?.close(1008, "Authentication failed");
      } catch {
        // ignore
      }
    }
  };

  ws.onerror = () => {
    if (connectionState !== "auth_failed") {
      setConnectionState("disconnected", "Unable to reach HDM desktop bridge");
    }
  };

  ws.onclose = (ev) => {
    clearTimers();
    lastPingLatencyMs = null;
    ws = null;
    if (
      connectionState === "auth_failed" ||
      (ev && (ev.code === 1008 || ev.code === 4001 || ev.code === 4003))
    ) {
      setConnectionState("auth_failed", ev?.reason || lastError || "Authentication rejected");
      return;
    }
    setConnectionState("disconnected", "");
    scheduleReconnect();
  };
  } finally {
    isConnectingWs = false;
  }
}

function getCachedHeadersForUrl(url, fallbackReferrer) {
  const out = {};
  const cached = recentRequestHeaders.get(url);
  if (cached && Date.now() - cached.ts < HEADER_TTL_MS) {
    for (const [k, v] of Object.entries(cached.headers)) {
      const lower = k.toLowerCase();
      if (lower === "referer") out["Referer"] = v;
      else if (lower === "user-agent") out["User-Agent"] = v;
      else if (lower === "cookie") out["Cookie"] = v;
      else out[k] = v;
    }
  }
  if (!out["Referer"] && fallbackReferrer && isValidHttpUrl(fallbackReferrer)) {
    out["Referer"] = fallbackReferrer;
  }
  if (!out["User-Agent"] && typeof navigator !== "undefined" && navigator.userAgent) {
    out["User-Agent"] = navigator.userAgent;
  }
  return out;
}

function buildHeadersWithCookies(
  url,
  fallbackReferrer,
  extraHeaders = null,
  originalUrl = ""
) {
  const headers = getCachedHeadersForUrl(url, fallbackReferrer);
  if (extraHeaders && typeof extraHeaders === "object") {
    for (const [k, v] of Object.entries(extraHeaders)) {
      if (v !== undefined && v !== null && String(v).length > 0) {
        headers[k] = String(v);
      }
    }
  }
  if (!chrome.cookies || typeof chrome.cookies.getAll !== "function") {
    return Promise.resolve(headers);
  }
  const getCookiesFor = (target) =>
    new Promise((resolve) => {
      let settled = false;
      const done = (list) => {
        if (settled) return;
        settled = true;
        resolve(Array.isArray(list) ? list : []);
      };
      const timer = setTimeout(() => done([]), 150);
      try {
        chrome.cookies.getAll({ url: target }, (list) => {
          clearTimeout(timer);
          if (chrome.runtime?.lastError) {
            done([]);
          } else {
            done(list);
          }
        });
      } catch {
        clearTimeout(timer);
        done([]);
      }
    });

  const needOriginCookies = Boolean(
    originalUrl &&
      originalUrl !== url &&
      isValidHttpUrl(originalUrl) &&
      sharesSameRootDomain(url, originalUrl)
  );

  return Promise.all([
    getCookiesFor(url),
    needOriginCookies ? getCookiesFor(originalUrl) : Promise.resolve([]),
  ])
    .then(([primary, originCookies]) => {
      const merged = new Map();
      for (const c of originCookies) {
        if (c && c.name) merged.set(c.name, c.value ?? "");
      }
      for (const c of primary) {
        if (c && c.name) merged.set(c.name, c.value ?? "");
      }
      if (merged.size > 0) {
        const cookieStr = Array.from(merged.entries())
          .map(([name, val]) => `${name}=${val}`)
          .join("; ");
        if (cookieStr) {
          headers["Cookie"] = cookieStr;
        }
      }
      return headers;
    })
    .catch(() => headers);
}

let nativePort = null;
let nativeReqSeq = 0;
const pendingNativeRequests = new Map();

function ensureNativePort() {
  if (nativePort) return nativePort;
  if (!chrome.runtime || typeof chrome.runtime.connectNative !== "function") {
    return null;
  }
  try {
    const port = chrome.runtime.connectNative("com.bachiep.hdm");
    port.onMessage.addListener((resp) => {
      if (!resp || typeof resp !== "object") return;
      const reqId = resp.requestId !== undefined ? String(resp.requestId) : "";
      let entry = reqId ? pendingNativeRequests.get(reqId) : null;
      let resolvedKey = reqId;
      if (!entry && pendingNativeRequests.size === 1) {
        const first = pendingNativeRequests.entries().next().value;
        if (first) {
          resolvedKey = first[0];
          entry = first[1];
        }
      }
      if (!entry) return;
      pendingNativeRequests.delete(resolvedKey);
      clearTimeout(entry.timer);
      if (resp.ok === false) {
        entry.resolve({
          ok: false,
          error: resp.error || "Native host failed",
          ...resp,
        });
      } else {
        entry.resolve({ ok: true, via: "native", ...resp });
      }
    });
    port.onDisconnect.addListener(() => {
      const errMsg = chrome.runtime?.lastError?.message || "Native host disconnected";
      if (nativePort === port) {
        nativePort = null;
      }
      for (const [key, entry] of pendingNativeRequests.entries()) {
        clearTimeout(entry.timer);
        pendingNativeRequests.delete(key);
        entry.resolve({ ok: false, error: errMsg });
      }
    });
    nativePort = port;
    return nativePort;
  } catch {
    nativePort = null;
    return null;
  }
}

function sendViaNativeHost(payload, { reconnectWs = true, timeoutMs = 8000 } = {}) {
  const handleSuccess = (resp) => {
    if (reconnectWs && payload?.action !== "ping") {
      reconnectAttempts = 0;
      // App is guaranteed awake now -> connect persistent WS quickly so next actions are <2ms
      setTimeout(() => {
        if (connectionState !== "connected") {
          connectWebSocket({ skipPing: true });
        }
      }, 150);
    }
    return { ok: true, via: "native", ...resp };
  };

  const port = ensureNativePort();
  if (port) {
    return new Promise((resolve) => {
      const requestId = `hdm_${++nativeReqSeq}_${Date.now()}`;
      const timer = setTimeout(() => {
        pendingNativeRequests.delete(requestId);
        resolve({ ok: false, error: "Native host timed out" });
      }, timeoutMs);

      pendingNativeRequests.set(requestId, {
        timer,
        resolve: (res) => {
          if (res && res.ok) {
            resolve(handleSuccess(res));
          } else {
            resolve({
              ok: false,
              error: res?.error || "Native host failed",
            });
          }
        },
      });

      try {
        port.postMessage({ ...payload, requestId });
      } catch (err) {
        clearTimeout(timer);
        pendingNativeRequests.delete(requestId);
        if (nativePort === port) {
          nativePort = null;
        }
        // Fallback to one-shot sendNativeMessage if port died synchronously
        sendOneShotNative(payload, handleSuccess).then(resolve);
      }
    });
  }

  return sendOneShotNative(payload, handleSuccess);
}

function sendOneShotNative(payload, onSuccess) {
  return new Promise((resolve) => {
    if (!chrome.runtime || typeof chrome.runtime.sendNativeMessage !== "function") {
      resolve({ ok: false, error: "nativeMessaging unavailable" });
      return;
    }
    try {
      chrome.runtime.sendNativeMessage("com.bachiep.hdm", payload, (resp) => {
        if (chrome.runtime.lastError || !resp || resp.ok === false) {
          resolve({
            ok: false,
            error:
              chrome.runtime.lastError?.message ||
              resp?.error ||
              "Native host failed",
          });
        } else {
          resolve(onSuccess(resp));
        }
      });
    } catch (err) {
      resolve({ ok: false, error: String(err?.message || err) });
    }
  });
}

function dispatchDownloadPayload(payload, { silent = false } = {}) {
  if (ws && ws.readyState === WebSocket.OPEN && connectionState === "connected") {
    try {
      ws.send(JSON.stringify(payload));
      if (!silent) {
        notify("notifSentTitle", "notifSentBody", [payload.filename || "download"]);
      }
      return Promise.resolve({ ok: true, via: "ws" });
    } catch {
      // Fall through to Native Messaging
    }
  }

  return sendViaNativeHost(payload).then((nativeRes) => {
    if (nativeRes.ok) {
      if (!silent) {
        notify("notifSentTitle", "notifSentBody", [payload.filename || "download"]);
      }
    } else if (!silent) {
      notify("notifDisconnectedTitle", "notifDisconnectedBody");
    }
    return nativeRes;
  });
}

function sendDownloadToHdm({
  url,
  filename = "",
  headers = {},
  isMedia = false,
  fileSize = null,
  contentType = null,
  referer = null,
  silent = false,
}) {
  if (!isValidHttpUrl(url)) {
    return { ok: false, error: "Only http:// and https:// URLs are supported" };
  }

  const meta = getCachedResponseMetadata(url);
  const finalFilename = filename || meta?.filename || extractFilenameFromUrl(url);
  const finalSize =
    typeof fileSize === "number" && fileSize > 0
      ? fileSize
      : meta && meta.contentLength > 0
        ? meta.contentLength
        : null;
  const finalMime = contentType || (meta?.contentType ? meta.contentType : null);
  const fallbackReferer = referer || headers?.Referer || headers?.referer || null;

  void buildHeadersWithCookies(url, fallbackReferer, headers).then((mergedHeaders) => {
    const payload = {
      type: "add_download",
      url,
      filename: finalFilename,
      headers: mergedHeaders,
      isMedia: Boolean(isMedia),
      fileSize: finalSize,
      contentType: finalMime,
      referer: fallbackReferer || mergedHeaders["Referer"] || null,
    };
    return dispatchDownloadPayload(payload, { silent });
  });

  return {
    ok: true,
    via:
      ws && ws.readyState === WebSocket.OPEN && connectionState === "connected"
        ? "ws"
        : "native_pending",
  };
}

function filterBatchHeadersForTarget(headers, pageUrl, targetUrl) {
  if (!headers || typeof headers !== "object") return {};
  const sameRoot = sharesSameRootDomain(targetUrl, pageUrl);
  const out = {};
  for (const [k, v] of Object.entries(headers)) {
    if (typeof v !== "string" || !v) continue;
    const lc = k.toLowerCase();
    if (
      !sameRoot &&
      (lc === "cookie" ||
        lc === "cookie2" ||
        lc === "authorization" ||
        lc === "proxy-authorization")
    ) {
      continue;
    }
    if (!sameRoot && lc === "referer") {
      try {
        out[k] = new URL(v).origin + "/";
      } catch {
        // omit malformed referer
      }
      continue;
    }
    out[k] = v;
  }
  return out;
}

async function dispatchBatchLinksToHdm({ pageUrl, pageTitle, links }) {
  const cleanLinks = (Array.isArray(links) ? links : [])
    .filter((l) => l && isValidHttpUrl(l.url))
    .slice(0, 500)
    .map((l) => ({
      url: l.url,
      filename: String(l.filename || extractFilenameFromUrl(l.url)).slice(0, 180),
      label: String(l.label || "").slice(0, 180),
    }));

  if (cleanLinks.length === 0) {
    return { ok: false, count: 0, error: "No valid HTTP(S) links found" };
  }

  const safePageUrl = isValidHttpUrl(pageUrl) ? pageUrl : cleanLinks[0].url;
  let headers = await buildHeadersWithCookies(safePageUrl, safePageUrl);
  // BH-15: if zero batch links share safePageUrl's registrable domain, never
  // even transmit the page's session Cookie/Authorization over the WS bridge.
  const anySameDomain = cleanLinks.some((l) =>
    sharesSameRootDomain(l.url, safePageUrl)
  );
  if (!anySameDomain) {
    headers = filterBatchHeadersForTarget(headers, safePageUrl, cleanLinks[0].url);
  }
  const cleanTitle = String(pageTitle || "").slice(0, 180);

  if (ws && ws.readyState === WebSocket.OPEN && connectionState === "connected") {
    try {
      ws.send(
        JSON.stringify({
          type: "add_batch_links",
          pageUrl: safePageUrl,
          pageTitle: cleanTitle,
          links: cleanLinks,
          headers,
        })
      );
      notify("notifBatchSentTitle", "notifBatchSentBody", [String(cleanLinks.length)]);
      return { ok: true, count: cleanLinks.length, via: "ws" };
    } catch {
      // Fall through to Native Messaging
    }
  }

  const nativeRes = await sendViaNativeHost({
    action: "add_batch_links",
    pageUrl: safePageUrl,
    pageTitle: cleanTitle,
    links: cleanLinks,
    headers,
  });
  if (nativeRes && nativeRes.ok) {
    notify("notifBatchSentTitle", "notifBatchSentBody", [String(cleanLinks.length)]);
    return { ok: true, count: cleanLinks.length, via: "native" };
  }
  notify("notifDisconnectedTitle", "notifDisconnectedBody");
  return {
    ok: false,
    count: 0,
    error: nativeRes?.error || "HDM desktop app is not connected",
  };
}

function sendAllTabMedia(tabId, referrer = "", pageTitle = "") {
  const mediaMap = typeof tabId === "number" && tabId >= 0 ? tabMediaMap.get(tabId) : null;
  const items = mediaMap ? Array.from(mediaMap.values()) : [];

  if (items.length === 0) {
    if (!isValidHttpUrl(referrer)) {
      return { ok: false, count: 0, error: "No media or HTTP(S) page URL found" };
    }
    const headers = getCachedHeadersForUrl(referrer, referrer);
    const res = sendDownloadToHdm({
      url: referrer,
      filename: (pageTitle || extractFilenameFromUrl(referrer)).slice(0, 140),
      headers,
      isMedia: true,
    });
    return { ...res, count: res.ok ? 1 : 0 };
  }

  let sentCount = 0;
  let lastErr = "";
  for (const item of items) {
    const headers = getCachedHeadersForUrl(item.url, referrer);
    const res = sendDownloadToHdm({
      url: item.url,
      filename: item.filename || extractFilenameFromUrl(item.url),
      headers,
      isMedia: true,
      silent: true,
    });
    if (res.ok) {
      sentCount += 1;
    } else if (res.error) {
      lastErr = res.error;
    }
  }

  if (sentCount > 0) {
    notify("notifBatchSentTitle", "notifBatchSentBody", [String(sentCount)]);
    return { ok: true, count: sentCount };
  }

  if (connectionState === "auth_failed") {
    notify("notifAuthFailedTitle", "notifAuthFailedBody");
  } else {
    notify("notifDisconnectedTitle", "notifDisconnectedBody");
  }
  return { ok: false, count: 0, error: lastErr || "HDM desktop app is not connected" };
}

function syncActionBadge() {
  if (typeof chrome === "undefined" || !chrome.action) return;
  if (config.autoIntercept === false) {
    try {
      chrome.action.setBadgeBackgroundColor?.({ color: "#dc2626" })?.catch?.(() => {});
      chrome.action.setBadgeText?.({ text: "OFF" })?.catch?.(() => {});
    } catch {
      // ignore
    }
  } else {
    try {
      chrome.action.setBadgeText?.({ text: "" })?.catch?.(() => {});
    } catch {
      // ignore
    }
  }
}

async function loadConfig() {
  const stored = await chrome.storage.local.get([
    ...Object.keys(DEFAULT_CONFIG),
    "configSchemaVersion",
  ]);
  const rawExts =
    !stored.interceptExtensions ||
    stored.interceptExtensions === LEGACY_DEFAULT_EXTENSIONS ||
    stored.interceptExtensions === LEGACY_DEFAULT_EXTENSIONS_V2
      ? DEFAULT_EXTENSIONS
      : stored.interceptExtensions;
  const schemaVer = Number(stored.configSchemaVersion) || 0;
  const needsMigration = schemaVer < 3;
  const autoIntercept = schemaVer < 2 ? true : stored.autoIntercept !== false;
  config = {
    ...DEFAULT_CONFIG,
    ...stored,
    configSchemaVersion: 3,
    interceptExtensions: rawExts,
    autoIntercept,
    showVideoButton: stored.showVideoButton !== false,
    wsPort: sanitizePort(stored.wsPort ?? DEFAULT_CONFIG.wsPort),
  };
  if (needsMigration && typeof chrome !== "undefined" && chrome.storage?.local?.set) {
    try {
      await chrome.storage.local.set({
        configSchemaVersion: 3,
        autoIntercept: config.autoIntercept,
        interceptExtensions: config.interceptExtensions,
      });
    } catch {
      // ignore
    }
  }
  syncActionBadge();
}

function setupContextMenus() {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({
      id: "hdm-download",
      title: chrome.i18n.getMessage("contextDownloadWithHdm") || "Download with HDM",
      contexts: ["link", "video", "audio", "image"],
    });
    chrome.contextMenus.create({
      id: "hdm-download-media",
      title:
        chrome.i18n.getMessage("contextDownloadMediaWithHdm") ||
        "Download Media with HDM (yt-dlp)",
      contexts: ["video", "audio", "page"],
    });
    chrome.contextMenus.create({
      id: "hdm-download-video-playlist",
      title:
        chrome.i18n.getMessage("contextDownloadVideoOrPlaylist") ||
        "Download video / playlist with HDM",
      contexts: ["link", "video"],
    });
    chrome.contextMenus.create({
      id: "hdm-send-all-media",
      title:
        chrome.i18n.getMessage("contextSendAllMediaWithHdm") ||
        "Send All Page Media to HDM",
      contexts: ["page", "video", "audio"],
    });
    chrome.contextMenus.create({
      id: "hdm-send-page-grabber",
      title:
        chrome.i18n.getMessage("contextSendPageGrabber") ||
        "Send Page to HDM (Site Grabber / Media)",
      contexts: ["page"],
    });
    chrome.contextMenus.create({
      id: "hdm-download-selected",
      title:
        chrome.i18n.getMessage("contextDownloadSelectedLinks") ||
        "Download selected links with HDM",
      contexts: ["selection"],
    });
    chrome.contextMenus.create({
      id: "hdm-download-all-links",
      title:
        chrome.i18n.getMessage("contextDownloadAllLinks") ||
        "Download all links with HDM",
      contexts: ["page", "frame"],
    });
  });
}

function updateTabBadge(tabId) {
  if (typeof tabId !== "number" || tabId < 0) return;
  const mediaMap = tabMediaMap.get(tabId);
  const count = mediaMap ? mediaMap.size : 0;
  chrome.action
    .setBadgeText({ tabId, text: count > 0 ? String(Math.min(count, 99)) : "" })
    .catch(() => {});
  if (count > 0) {
    chrome.action
      .setBadgeBackgroundColor({ tabId, color: "#0284C7" })
      .catch(() => {});
  }
}

const tabPushTimers = new Map();

function buildFormattedTabStreams(tabId) {
  const rawItems =
    typeof tabId === "number" && tabMediaMap.has(tabId)
      ? Array.from(tabMediaMap.get(tabId).values())
          .sort((a, b) => {
            const rankA = a.type === "HLS" || a.type === "DASH" ? 2 : a.type === "VIDEO" ? 1 : 0;
            const rankB = b.type === "HLS" || b.type === "DASH" ? 2 : b.type === "VIDEO" ? 1 : 0;
            if (rankB !== rankA) return rankB - rankA;
            if ((b.size || 0) !== (a.size || 0)) return (b.size || 0) - (a.size || 0);
            return (b.detectedAt || 0) - (a.detectedAt || 0);
          })
          .slice(0, 12)
      : [];
  return rawItems.map((m) => {
    const isManifest = m.type === "HLS" || m.type === "DASH" || STREAM_MANIFEST_REGEX.test(m.url);
    const resMatch = m.url.match(/(?:^|[^0-9])(2160p|1440p|1080p|720p|480p|360p)(?:[^0-9a-z]|$)/i);
    const resSuffix = resMatch ? ` ${resMatch[1].toLowerCase()}` : "";
    let label = m.type || "MEDIA";
    if (m.type === "HLS") label = `HLS Stream${resSuffix} (M3U8)`;
    else if (m.type === "DASH") label = `DASH Stream${resSuffix} (MPD)`;
    else if (m.mimeType && m.mimeType.startsWith("video/")) {
      label = `${m.mimeType.slice(6).toUpperCase()} Video${resSuffix}`;
    } else if (m.mimeType && m.mimeType.startsWith("audio/")) {
      label = `${m.mimeType.slice(6).toUpperCase()} Audio`;
    }
    return {
      url: m.url,
      contentType: m.mimeType || "",
      size: typeof m.size === "number" && m.size > 0 ? m.size : 0,
      isManifest,
      label,
    };
  });
}

function schedulePushTabMedia(tabId) {
  if (typeof tabId !== "number" || tabId < 0) return;
  if (!chrome.tabs || typeof chrome.tabs.sendMessage !== "function") return;
  if (tabPushTimers.has(tabId)) return;
  const timer = setTimeout(() => {
    tabPushTimers.delete(tabId);
    const streams = buildFormattedTabStreams(tabId);
    try {
      const p = chrome.tabs.sendMessage(tabId, {
        type: "tab_media_updated",
        streams,
        hasMedia: streams.length > 0,
      });
      if (p && typeof p.catch === "function") p.catch(() => {});
    } catch {
      // tab closed or content script not attached
    }
  }, 150);
  tabPushTimers.set(tabId, timer);
}

function normalizeMediaCacheKey(rawUrl) {
  try {
    const u = new URL(rawUrl);
    // Deduplicate repeated HTTP Range requests for the exact same video stream
    for (const p of ["range", "rn", "rbuf", "bytestart", "byteend"]) {
      u.searchParams.delete(p);
    }
    return u.toString();
  } catch {
    return rawUrl;
  }
}

function recordTabMedia(tabId, item) {
  if (typeof tabId !== "number" || tabId < 0) return;
  if (!isValidHttpUrl(item.url)) return;

  let mediaMap = tabMediaMap.get(tabId);
  if (!mediaMap) {
    mediaMap = new Map();
    tabMediaMap.set(tabId, mediaMap);
  }

  const key = normalizeMediaCacheKey(item.url);

  if (mediaMap.size >= 40 && !mediaMap.has(key)) {
    // Evict oldest non-manifest item first so HLS/DASH master playlists are never displaced
    let evictKey = null;
    for (const [k, v] of mediaMap.entries()) {
      if (v.type !== "HLS" && v.type !== "DASH") {
        evictKey = k;
        break;
      }
    }
    if (!evictKey) {
      evictKey = mediaMap.keys().next().value;
    }
    if (evictKey) mediaMap.delete(evictKey);
  }

  const existing = mediaMap.get(key);
  const nextSize = Math.max(Number(item.size) || 0, Number(existing?.size) || 0);
  mediaMap.set(key, {
    url: item.url,
    type: item.type || existing?.type || "media",
    mimeType: item.mimeType || existing?.mimeType || "",
    size: nextSize,
    filename: item.filename || existing?.filename || extractFilenameFromUrl(item.url),
    source: item.source || existing?.source || "network",
    detectedAt: existing?.detectedAt || Date.now(),
  });

  updateTabBadge(tabId);
  schedulePushTabMedia(tabId);
}

function parseContentRangeTotal(headerValue) {
  if (!headerValue || typeof headerValue !== "string") return 0;
  // e.g. "bytes 0-65535/125829120" -> 125829120
  const m = headerValue.match(/bytes\s+\d+-\d+\/(\d+)/i);
  if (!m || !m[1]) return 0;
  const total = parseInt(m[1], 10);
  return Number.isFinite(total) && total > 0 ? total : 0;
}

function isMediaSegmentNoise(rawUrl, contentType) {
  const lower = String(rawUrl || "").toLowerCase();
  const ct = String(contentType || "").toLowerCase();
  if (STREAM_MANIFEST_REGEX.test(lower) || ct.includes("mpegurl") || ct.includes("dash+xml")) {
    return false;
  }
  // Ignore YouTube/Googlevideo adaptive DASH range fragments in tab sniffer
  // (YouTube videos are resolved cleanly via Innertube 1080p/4K with full audio+video mux)
  if (lower.includes("googlevideo.com/videoplayback")) {
    return true;
  }
  if (ct === "video/mp2t" || ct === "application/mp2t") {
    return true;
  }
  return MEDIA_SEGMENT_REGEX.test(lower);
}

function registerWebRequestListener(eventObj, fn, filter, extraInfoSpec) {
  if (!eventObj || typeof eventObj.addListener !== "function") return;
  try {
    eventObj.addListener(fn, filter, extraInfoSpec);
  } catch {
    // Fallback for browsers that reject "extraHeaders"
    const fallback = extraInfoSpec.filter((s) => s !== "extraHeaders");
    eventObj.addListener(fn, filter, fallback);
  }
}

// Cache selected request headers so intercepted downloads & streams can forward Referer / Cookie / UA / Origin
registerWebRequestListener(
  chrome.webRequest?.onBeforeSendHeaders,
  (details) => {
    if (!isValidHttpUrl(details.url) || !Array.isArray(details.requestHeaders)) {
      return;
    }
    // Skip noisy static page assets so download & media headers never get evicted
    const reqType = String(details.type || "").toLowerCase();
    if (
      (reqType === "image" ||
        reqType === "stylesheet" ||
        reqType === "font" ||
        reqType === "ping" ||
        reqType === "csp_report") &&
      !MEDIA_URL_REGEX.test(details.url) &&
      !STREAM_MANIFEST_REGEX.test(details.url)
    ) {
      return;
    }
    const captured = {};
    for (const h of details.requestHeaders) {
      const lower = h.name.toLowerCase();
      if (lower === "referer" && h.value) {
        captured["Referer"] = h.value;
      } else if (lower === "user-agent" && h.value) {
        captured["User-Agent"] = h.value;
      } else if (lower === "cookie" && h.value) {
        captured["Cookie"] = h.value;
      } else if (lower === "origin" && h.value) {
        captured["Origin"] = h.value;
      }
    }
    if (Object.keys(captured).length > 0) {
      if (recentRequestHeaders.has(details.url)) {
        recentRequestHeaders.delete(details.url);
      }
      while (recentRequestHeaders.size >= MAX_HEADER_CACHE) {
        const firstKey = recentRequestHeaders.keys().next().value;
        if (!firstKey) break;
        recentRequestHeaders.delete(firstKey);
      }
      recentRequestHeaders.set(details.url, {
        headers: captured,
        ts: Date.now(),
      });
    }
  },
  { urls: ["<all_urls>"] },
  ["requestHeaders", "extraHeaders"]
);

function handleHeadersReceivedDetails(details) {
  if (!details || !isValidHttpUrl(details.url)) return;
  if (details.statusCode && details.statusCode >= 400) return;

  let contentType = "";
  let contentLength = 0;
  let contentRangeTotal = 0;
  let contentDispositionRaw = "";

  if (Array.isArray(details.responseHeaders)) {
    for (const h of details.responseHeaders) {
      const name = String(h.name || "").toLowerCase();
      if (name === "content-type" && h.value) {
        contentType = h.value.split(";")[0].trim().toLowerCase();
      } else if (name === "content-length" && h.value) {
        contentLength = parseInt(h.value, 10) || 0;
      } else if (name === "content-range" && h.value) {
        contentRangeTotal = parseContentRangeTotal(h.value);
      } else if (name === "content-disposition" && h.value) {
        contentDispositionRaw = h.value;
      }
    }
  }

  const effectiveLength = contentRangeTotal > 0 ? contentRangeTotal : contentLength;
  const disp = parseContentDisposition(contentDispositionRaw);
  const isStreamManifest = STREAM_MANIFEST_REGEX.test(details.url);
  const isHlsOrDashMime =
    contentType.includes("mpegurl") || contentType.includes("dash+xml");
  const isMediaMime = MEDIA_CONTENT_TYPES.some((prefix) =>
    contentType.startsWith(prefix)
  );
  const isMediaUrl = MEDIA_URL_REGEX.test(details.url);
  const isDownloadableMime =
    isBinaryArchiveOrMediaMime(contentType) || isOfficeOrDocMime(contentType);

  // Only cache metadata for download/media/document-transition responses — never let
  // 200+ static PNG/CSS/JS/font page subresources evict real download headers!
  const reqType = String(details.type || "").toLowerCase();
  const isStaticNoiseAsset =
    (reqType === "image" ||
      reqType === "stylesheet" ||
      reqType === "font" ||
      reqType === "script" ||
      reqType === "ping" ||
      contentType.startsWith("image/") ||
      contentType.startsWith("font/") ||
      contentType === "text/css" ||
      contentType === "text/javascript" ||
      contentType === "application/javascript") &&
    !disp.isAttachment;

  if (
    !isStaticNoiseAsset &&
    (disp.isAttachment ||
      Boolean(disp.filename) ||
      isDownloadableMime ||
      isMediaMime ||
      isStreamManifest ||
      effectiveLength >= 100 * 1024 ||
      reqType === "main_frame" ||
      reqType === "sub_frame")
  ) {
    setCachedResponseMetadata(details.url, {
      contentLength: effectiveLength,
      contentType,
      filename: disp.filename,
      isAttachment: disp.isAttachment,
      statusCode: details.statusCode || 200,
    });
  }

  if (details.tabId < 0) return;
  if (isBuiltInExcludedUrl(details.url)) return;

  if (!isStreamManifest && !isHlsOrDashMime && !isMediaMime && !isMediaUrl) return;

  // Never pollute the tab's media list with individual .ts / .m4s / videoplayback chunks
  if (isMediaSegmentNoise(details.url, contentType)) {
    return;
  }

  // Ignore tiny non-manifest media snippets (< 100 KB) such as UI sound effects,
  // using Content-Range total size so 206 Partial Content 64KB probes of 120MB videos pass!
  if (!isStreamManifest && !isHlsOrDashMime && effectiveLength > 0 && effectiveLength < 102400) {
    return;
  }

  let kind = "media";
  if (
    details.url.toLowerCase().includes(".m3u8") ||
    details.url.toLowerCase().includes("format=m3u8") ||
    contentType.includes("mpegurl")
  ) {
    kind = "HLS";
  } else if (
    details.url.toLowerCase().includes(".mpd") ||
    details.url.toLowerCase().includes("format=mpd") ||
    contentType.includes("dash+xml")
  ) {
    kind = "DASH";
  } else if (contentType.startsWith("video/")) {
    kind = "VIDEO";
  } else if (contentType.startsWith("audio/")) {
    kind = "AUDIO";
  }

  recordTabMedia(details.tabId, {
    url: details.url,
    type: kind,
    mimeType: contentType,
    size: effectiveLength,
    filename: disp.filename || extractFilenameFromUrl(details.url),
    source: "network",
  });
}

// Metadata cache + Media sniffer via webRequest.onHeadersReceived
registerWebRequestListener(
  chrome.webRequest?.onHeadersReceived,
  handleHeadersReceivedDetails,
  { urls: ["<all_urls>"] },
  ["responseHeaders", "extraHeaders"]
);

// Track 302/303 redirect chains so metadata & same-site cookies survive redirects
if (chrome.webRequest && chrome.webRequest.onBeforeRedirect) {
  chrome.webRequest.onBeforeRedirect.addListener(
    (details) => {
      if (!details || !isValidHttpUrl(details.url) || !isValidHttpUrl(details.redirectUrl)) {
        return;
      }
      const rootOrigin = redirectOriginMap.get(details.url) || details.url;
      if (redirectOriginMap.size >= MAX_REDIRECT_MAP) {
        const oldest = redirectOriginMap.keys().next().value;
        if (oldest !== undefined) redirectOriginMap.delete(oldest);
      }
      redirectOriginMap.set(details.redirectUrl, rootOrigin);
    },
    { urls: ["<all_urls>"] }
  );
}

// Clean up per-tab media list on tab close or main navigation
chrome.tabs.onRemoved.addListener((tabId) => {
  tabMediaMap.delete(tabId);
});

chrome.tabs.onUpdated.addListener((tabId, changeInfo) => {
  if (changeInfo.status === "loading" && changeInfo.url) {
    tabMediaMap.delete(tabId);
    updateTabBadge(tabId);
  }
});

function normalizeExcludedDomains(raw) {
  const list = Array.isArray(raw)
    ? raw
    : typeof raw === "string"
      ? raw.split(/[\s,;]+/)
      : [];
  const out = [];
  for (const item of list) {
    const clean = String(item || "")
      .trim()
      .toLowerCase()
      .replace(/^\.+/, "");
    if (clean && !out.includes(clean)) {
      out.push(clean);
    }
  }
  return out;
}

function isBuiltInExcludedUrl(rawUrl) {
  if (!rawUrl || typeof rawUrl !== "string") return false;
  try {
    const u = new URL(rawUrl);
    const host = u.hostname.toLowerCase();
    const path = u.pathname.toLowerCase();

    // Browser component & OS update URLs (IDM defexclist.txt parity)
    if (
      (host === "gvt1.com" || host.endsWith(".gvt1.com")) &&
      path.startsWith("/edgedl/widevine-cdm/")
    ) {
      return true;
    }
    if (host === "ciscobinary.openh264.org") return true;
    if (
      host === "msedge.b.tlu.dl.delivery.mp.microsoft.com" &&
      path.startsWith("/filestreamingservice/")
    ) {
      return true;
    }
    if (host.endsWith(".download.windowsupdate.com") || host === "download.windowsupdate.com") {
      return true;
    }

    // Web-app UI sounds & auto-play snippets
    if (
      (host === "gstatic.com" || host.endsWith(".gstatic.com")) &&
      /^\/[^/]+\/sounds\/.*\.mp3$/i.test(path)
    ) {
      return true;
    }
    if (host === "web.whatsapp.com" && /^\/res\/.*\.mp3$/i.test(path)) return true;
    if (host === "swx.cdn.skype.com" && /^\/assets\/[^/]+\/audio\//i.test(path)) {
      return true;
    }
    if (
      host === "www.youtube.com" &&
      /^\/s\/search\/audio\/.*\.mp3$/i.test(path)
    ) {
      return true;
    }
    if (
      host === "www.bing.com" &&
      /^\/api\/shopping\/[^/]+\/autoapply\/.*\.mp4$/i.test(path)
    ) {
      return true;
    }

    // Overleaf live preview PDFs
    if (
      host === "compiles.overleaf.com" &&
      /^\/project\/[^/]+\/output\/output\.pdf$/i.test(path)
    ) {
      return true;
    }

    return false;
  } catch {
    return false;
  }
}

function isExcludedDomain(rawUrl, excludedList = config.excludedDomains) {
  const domains = normalizeExcludedDomains(excludedList);
  if (domains.length === 0) return false;
  try {
    const host = new URL(rawUrl).hostname.toLowerCase();
    return domains.some((d) => host === d || host.endsWith(`.${d}`));
  } catch {
    return false;
  }
}

const interceptedDownloadIds = new Set();
const recentInterceptedUrls = new Map();
let startupIgnoreUntil = 0;
let altBypassUntil = 0;
let restoreUiTimer = null;

if (chrome.runtime && chrome.runtime.onStartup) {
  chrome.runtime.onStartup.addListener(() => {
    // Ignore history-replay and restored-tab downloads for 5s after browser startup
    startupIgnoreUntil = Date.now() + 5000;
  });
}

function isWebDocumentMime(mime) {
  const m = String(mime || "").toLowerCase();
  return (
    m === "text/html" ||
    m === "application/xhtml+xml" ||
    m === "text/css" ||
    m === "text/javascript" ||
    m === "application/javascript" ||
    m === "application/json" ||
    m === "image/svg+xml" ||
    m.startsWith("multipart/related")
  );
}

function isBinaryArchiveOrMediaMime(mime) {
  const m = String(mime || "").toLowerCase();
  if (!m) return false;
  return (
    m.startsWith("application/zip") ||
    m.startsWith("application/x-zip") ||
    m.startsWith("application/x-rar") ||
    m.startsWith("application/vnd.rar") ||
    m.startsWith("application/x-7z") ||
    m.startsWith("application/x-tar") ||
    m.startsWith("application/gzip") ||
    m.startsWith("application/x-gzip") ||
    m.startsWith("application/x-bzip2") ||
    m.startsWith("application/x-xz") ||
    m.startsWith("application/x-msdownload") ||
    m.startsWith("application/x-msi") ||
    m.startsWith("application/x-iso") ||
    m.startsWith("application/x-cd-image") ||
    m.startsWith("application/x-raw-disk-image") ||
    m.startsWith("application/x-apple-diskimage") ||
    m.startsWith("application/vnd.android.package-archive") ||
    m.startsWith("application/vnd.debian.binary-package") ||
    m.startsWith("application/x-rpm") ||
    m.startsWith("application/epub+zip") ||
    m.startsWith("application/vnd.microsoft") ||
    m.startsWith("application/octet-stream") ||
    m.startsWith("binary/octet-stream") ||
    m.startsWith("application/force-download") ||
    m.startsWith("application/x-download") ||
    m.startsWith("application/download") ||
    m.startsWith("application/x-bittorrent") ||
    m.startsWith("application/pdf") ||
    m.startsWith("video/") ||
    m.startsWith("audio/")
  );
}

function isOfficeOrDocMime(mime) {
  const m = String(mime || "").toLowerCase();
  if (!m) return false;
  return (
    m === "application/msword" ||
    m === "application/rtf" ||
    m === "text/csv" ||
    m.startsWith("application/vnd.ms-") ||
    m.startsWith("application/vnd.openxmlformats-") ||
    m.startsWith("application/vnd.oasis.opendocument.") ||
    m.startsWith("application/x-mobipocket") ||
    m.startsWith("image/vnd.djvu") ||
    m.startsWith("font/")
  );
}

function matchesCachedMetadata(meta) {
  if (!meta || typeof meta !== "object") return false;
  if (meta.isAttachment) return true;
  const mime = String(meta.contentType || "").toLowerCase();
  if (isWebDocumentMime(mime)) return false;
  if (isBinaryArchiveOrMediaMime(mime) || isOfficeOrDocMime(mime)) return true;
  if (typeof meta.contentLength === "number" && meta.contentLength >= 100 * 1024) {
    return true;
  }
  return false;
}

function suppressDownloadUiTemporarily() {
  if (chrome.downloads && typeof chrome.downloads.setUiOptions === "function") {
    try {
      chrome.downloads.setUiOptions({ enabled: false }, () => {
        void chrome.runtime?.lastError;
      });
    } catch {
      // ignore
    }
    if (restoreUiTimer) {
      clearTimeout(restoreUiTimer);
    }
    restoreUiTimer = setTimeout(() => {
      restoreUiTimer = null;
      try {
        chrome.downloads.setUiOptions({ enabled: true }, () => {
          void chrome.runtime?.lastError;
        });
      } catch {
        // ignore
      }
    }, 1500);
  }
}

async function dispatchInterceptedDownload({
  targetUrl,
  originalUrl = "",
  filename,
  referrer,
  fileSize,
  contentType,
}) {
  await configLoadedPromise;
  const headers = await buildHeadersWithCookies(targetUrl, referrer, null, originalUrl);
  const payload = {
    type: "add_download",
    url: targetUrl,
    filename,
    headers,
    isMedia: false,
    fileSize: typeof fileSize === "number" && fileSize > 0 ? fileSize : null,
    contentType: contentType || null,
    referer: referrer || headers["Referer"] || null,
  };
  const res = await dispatchDownloadPayload(payload, { silent: true });
  if (
    (!res || !res.ok) &&
    chrome.downloads &&
    typeof chrome.downloads.download === "function"
  ) {
    // Zero-loss fallback: if both WS and Native Host failed, let the browser download it cleanly
    try {
      chrome.downloads.download({ url: targetUrl }, (newId) => {
        void chrome.runtime?.lastError;
        if (typeof newId === "number") {
          preExistingDownloadIds.add(newId);
        }
      });
    } catch {
      // ignore
    }
  }
}

function tryInterceptBrowserDownload(downloadItem, resolvedFilename, options = {}) {
  const phase = options.phase || "determining";
  if (!config.autoIntercept) return false;
  if (!downloadItem || typeof downloadItem !== "object") return false;
  if (Date.now() < startupIgnoreUntil) return false;
  if (Date.now() < altBypassUntil) return false;
  if (preExistingDownloadIds.has(downloadItem.id)) return false;
  if (downloadItem.byExtensionId) return false;
  if (interceptedDownloadIds.has(downloadItem.id)) return true;

  // Never intercept historical completed/interrupted/paused downloads replayed by Chromium
  if (downloadItem.endTime || downloadItem.error || downloadItem.paused === true) {
    return false;
  }
  if (downloadItem.state && downloadItem.state !== "in_progress") {
    return false;
  }
  if (downloadItem.startTime) {
    const startMs = Date.parse(downloadItem.startTime);
    if (Number.isFinite(startMs) && Date.now() - startMs > 10000) {
      return false;
    }
  }

  const targetUrl = downloadItem.finalUrl || downloadItem.url;
  if (!isValidHttpUrl(targetUrl)) return false;
  if (
    isBuiltInExcludedUrl(targetUrl) ||
    isBuiltInExcludedUrl(downloadItem.url) ||
    isExcludedDomain(targetUrl, config.excludedDomains)
  ) {
    return false;
  }

  const redirectOrigin = redirectOriginMap.get(targetUrl) || "";
  const meta =
    getCachedResponseMetadata(targetUrl) ||
    (downloadItem.url && downloadItem.url !== targetUrl
      ? getCachedResponseMetadata(downloadItem.url)
      : null) ||
    (redirectOrigin ? getCachedResponseMetadata(redirectOrigin) : null);

  const rawFilename = (
    resolvedFilename ||
    meta?.filename ||
    (downloadItem.filename ? downloadItem.filename.split(/[\\/]/).pop() : "") ||
    extractFilenameFromUrl(targetUrl)
  ).trim();
  const filename =
    !/\.[a-z0-9]{1,8}$/i.test(rawFilename) && isPlaceholderFilename(rawFilename)
      ? ""
      : rawFilename;

  const itemSize =
    typeof downloadItem.totalBytes === "number" && downloadItem.totalBytes > 0
      ? downloadItem.totalBytes
      : typeof downloadItem.fileSize === "number" && downloadItem.fileSize > 0
        ? downloadItem.fileSize
        : -1;
  const effectiveSize =
    itemSize > 0
      ? itemSize
      : meta && typeof meta.contentLength === "number" && meta.contentLength > 0
        ? meta.contentLength
        : -1;
  const effectiveMime = String(downloadItem.mime || meta?.contentType || "").toLowerCase();

  const isGenericOctetOrForceMime =
    effectiveMime.startsWith("application/octet-stream") ||
    effectiveMime.startsWith("binary/octet-stream") ||
    effectiveMime.startsWith("application/force-download") ||
    effectiveMime.startsWith("application/x-download") ||
    effectiveMime.startsWith("application/download");

  const isSpecificArchiveOrAppMime =
    (isBinaryArchiveOrMediaMime(effectiveMime) || isOfficeOrDocMime(effectiveMime)) &&
    !isGenericOctetOrForceMime &&
    !effectiveMime.startsWith("application/pdf");

  if (phase === "created") {
    const hasUrlPathExt = matchesInterceptExtension(targetUrl, filename, downloadItem.url);
    const isDirectGDrive =
      isDirectGDriveDownloadUrl(targetUrl) ||
      isDirectGDriveDownloadUrl(downloadItem.url);
    const hasMetaMatch =
      matchesCachedMetadata(meta) ||
      Boolean(
        meta?.filename &&
          matchesInterceptExtension(targetUrl, meta.filename, downloadItem.url)
      );
    const isImmediateOctetBinary =
      isGenericOctetOrForceMime &&
      (effectiveSize >= 64 * 1024 ||
        Boolean(meta?.isAttachment) ||
        Boolean(filename && /\.[a-z0-9]{1,8}$/i.test(filename)));
    const isImmediateLargeBinary =
      !isWebDocumentMime(effectiveMime) &&
      ((effectiveMime !== "" && effectiveSize >= 512 * 1024) ||
        effectiveSize >= 2 * 1024 * 1024);

    if (
      !hasUrlPathExt &&
      !isDirectGDrive &&
      !hasMetaMatch &&
      !isSpecificArchiveOrAppMime &&
      !isImmediateOctetBinary &&
      !isImmediateLargeBinary
    ) {
      return false;
    }
  } else {
    // onDeterminingFilename: Chrome/Edge has already decided this response is a file download.
    // Match IDM behavior: capture all genuine downloads (even unknown size -1 or small binaries/docs),
    // while strictly skipping web pages (text/html, JS, CSS, JSON) and small inline web images.
    if (isWebDocumentMime(effectiveMime) && !meta?.isAttachment) {
      return false;
    }
    const isSmallNonAttachmentImage =
      effectiveMime.startsWith("image/") &&
      !meta?.isAttachment &&
      effectiveSize > 0 &&
      effectiveSize < 256 * 1024;
    if (isSmallNonAttachmentImage) {
      return false;
    }

    const hasKnownExt = matchesInterceptExtension(targetUrl, filename, downloadItem.url);
    const isBinaryOrDoc =
      isGenericOctetOrForceMime ||
      isSpecificArchiveOrAppMime ||
      effectiveMime.startsWith("application/pdf");
    const isNonEmptyDownload =
      !isWebDocumentMime(effectiveMime) &&
      (effectiveSize >= 100 * 1024 || effectiveSize === -1);
    const isGDrive =
      isGoogleDriveUrl(targetUrl) || isGoogleDriveUrl(downloadItem.url);
    const hasMetaMatch = matchesCachedMetadata(meta);

    if (
      !hasKnownExt &&
      !isBinaryOrDoc &&
      !isNonEmptyDownload &&
      !isGDrive &&
      !hasMetaMatch
    ) {
      return false;
    }
  }

  // Deduplicate rapid onCreated + onDeterminingFilename triggers for the same URL (800ms)
  const now = Date.now();
  const prevUrlTs = recentInterceptedUrls.get(targetUrl);
  if (typeof prevUrlTs === "number" && now - prevUrlTs < 800) {
    return false;
  }
  recentInterceptedUrls.set(targetUrl, now);
  if (recentInterceptedUrls.size > 100) {
    for (const [k, ts] of recentInterceptedUrls.entries()) {
      if (now - ts >= 800) recentInterceptedUrls.delete(k);
    }
  }

  // Synchronous First-Tick Takeover (0ms, BEFORE any await):
  // 1. Suppress download bubble temporarily
  suppressDownloadUiTemporarily();

  // 2. Cancel & erase browser download immediately before it finishes
  if (chrome.downloads && typeof chrome.downloads.cancel === "function") {
    chrome.downloads.cancel(downloadItem.id, () => {
      void chrome.runtime?.lastError;
    });
  }
  if (chrome.downloads && typeof chrome.downloads.erase === "function") {
    chrome.downloads.erase({ id: downloadItem.id }, () => {
      void chrome.runtime?.lastError;
    });
  }

  // 3. Track intercepted ID synchronously
  interceptedDownloadIds.add(downloadItem.id);
  if (interceptedDownloadIds.size > 200) {
    const first = interceptedDownloadIds.values().next().value;
    if (first !== undefined) interceptedDownloadIds.delete(first);
  }

  // 4. Asynchronously gather cookies & forward payload with pre-captured metadata
  void dispatchInterceptedDownload({
    targetUrl,
    originalUrl: downloadItem.url || redirectOrigin,
    filename,
    referrer: downloadItem.referrer || "",
    fileSize: effectiveSize > 0 ? effectiveSize : null,
    contentType: effectiveMime || null,
  });

  return true;
}

// Intercept browser downloads both onCreated (fast URL/metadata match) and onDeterminingFilename
// (after Chrome/Edge resolves Content-Disposition filename & MIME type, like GitHub/GDrive/CDNs)
chrome.downloads.onCreated.addListener((downloadItem) => {
  tryInterceptBrowserDownload(downloadItem, "", { phase: "created" });
});

if (chrome.downloads && chrome.downloads.onDeterminingFilename) {
  chrome.downloads.onDeterminingFilename.addListener((downloadItem, suggest) => {
    const intercepted = tryInterceptBrowserDownload(
      downloadItem,
      downloadItem.filename || "",
      { phase: "determining" }
    );
    if (!intercepted && typeof suggest === "function") {
      suggest();
    }
  });
}

// Context menu handler
chrome.contextMenus.onClicked.addListener((info, tab) => {
  const referrer = info.pageUrl || tab?.url || "";
  if (info.menuItemId === "hdm-download") {
    const targetUrl =
      info.linkUrl ||
      info.srcUrl ||
      (isGoogleDriveUrl(info.pageUrl) ? info.pageUrl : "");
    if (!targetUrl || !isValidHttpUrl(targetUrl)) return;
    const isMedia = info.mediaType === "video" || info.mediaType === "audio";
    const headers = getCachedHeadersForUrl(targetUrl, referrer);
    const filename = isGoogleDriveUrl(targetUrl) ? "" : extractFilenameFromUrl(targetUrl);
    sendDownloadToHdm({
      url: targetUrl,
      filename,
      headers,
      isMedia,
    });
  } else if (info.menuItemId === "hdm-download-media") {
    const targetUrl = info.srcUrl || info.pageUrl || tab?.url;
    if (!targetUrl || !isValidHttpUrl(targetUrl)) return;
    const headers = getCachedHeadersForUrl(targetUrl, referrer);
    sendDownloadToHdm({
      url: targetUrl,
      filename: (tab?.title || extractFilenameFromUrl(targetUrl)).slice(0, 140),
      headers,
      isMedia: true,
    });
  } else if (info.menuItemId === "hdm-download-video-playlist") {
    const targetUrl = info.linkUrl || info.srcUrl || info.pageUrl || tab?.url;
    if (!targetUrl || !isValidHttpUrl(targetUrl)) return;
    const headers = getCachedHeadersForUrl(targetUrl, referrer);
    sendDownloadToHdm({
      url: targetUrl,
      filename: extractFilenameFromUrl(targetUrl),
      headers,
      isMedia: true,
    });
  } else if (info.menuItemId === "hdm-send-all-media") {
    if (typeof tab?.id === "number") {
      sendAllTabMedia(tab.id, referrer || tab?.url || "", tab?.title || "");
    }
  } else if (info.menuItemId === "hdm-send-page-grabber") {
    const targetUrl = info.pageUrl || tab?.url;
    if (!targetUrl || !isValidHttpUrl(targetUrl)) return;
    const headers = getCachedHeadersForUrl(targetUrl, referrer);
    sendDownloadToHdm({
      url: targetUrl,
      filename: (tab?.title || extractFilenameFromUrl(targetUrl)).slice(0, 140),
      headers,
      isMedia: true,
    });
  } else if (
    info.menuItemId === "hdm-download-selected" ||
    info.menuItemId === "hdm-download-all-links"
  ) {
    if (typeof tab?.id !== "number" || tab.id < 0) return;
    const msgType =
      info.menuItemId === "hdm-download-selected"
        ? "extract_selected_links"
        : "extract_all_page_links";
    const opts =
      typeof info.frameId === "number" && info.frameId >= 0
        ? { frameId: info.frameId }
        : undefined;
    const sendPromise = opts
      ? chrome.tabs.sendMessage(tab.id, { type: msgType }, opts)
      : chrome.tabs.sendMessage(tab.id, { type: msgType });
    Promise.resolve(sendPromise)
      .then((resp) => {
        if (resp && resp.ok && Array.isArray(resp.links) && resp.links.length > 0) {
          return dispatchBatchLinksToHdm({
            pageUrl: resp.pageUrl || tab?.url || "",
            pageTitle: resp.pageTitle || tab?.title || "",
            links: resp.links,
          });
        }
        return null;
      })
      .catch(() => {});
  }
});

function isTrustedExtensionSender(sender) {
  if (
    typeof chrome !== "undefined" &&
    chrome.runtime &&
    chrome.runtime.id &&
    sender &&
    sender.id !== undefined
  ) {
    return sender.id === chrome.runtime.id;
  }
  return true;
}

function isExtensionUiSender(sender) {
  return isTrustedExtensionSender(sender) && !sender?.tab;
}

// Message router for popup.js and content.js
chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  if (!msg || typeof msg !== "object") return false;
  if (!isTrustedExtensionSender(sender)) return false;

  if (msg.type === "content_media_detected") {
    const tabId = sender?.tab?.id;
    if (typeof tabId === "number" && tabId >= 0 && Array.isArray(msg.items)) {
      const boundedItems = msg.items.slice(0, 50);
      for (const item of boundedItems) {
        if (item && isValidHttpUrl(item.url)) {
          recordTabMedia(tabId, {
            url: item.url,
            type: item.kind || "DOM",
            mimeType: item.mimeType || "",
            filename: item.filename || extractFilenameFromUrl(item.url),
            source: "dom",
          });
        }
      }
    }
    sendResponse({ ok: true });
    return false;
  }

  if (msg.type === "get_state") {
    if (!isExtensionUiSender(sender)) {
      sendResponse({ ok: false, error: "Unauthorized sender" });
      return false;
    }
    if (connectionState === "disconnected") {
      void connectWebSocket();
    }
    chrome.tabs.query({ active: true, currentWindow: true }, (tabs) => {
      const activeTab = tabs && tabs[0];
      const tabId = activeTab ? activeTab.id : -1;
      const mediaList =
        tabId >= 0 && tabMediaMap.has(tabId)
          ? Array.from(tabMediaMap.get(tabId).values()).sort(
              (a, b) => b.detectedAt - a.detectedAt
            )
          : [];
      sendResponse({
        connectionState,
        lastError,
        lastPingLatencyMs,
        config,
        tabId,
        activeTabUrl: activeTab?.url || "",
        activeTabTitle: activeTab?.title || "",
        mediaStreams: mediaList,
      });
    });
    return true;
  }

  if (msg.type === "alt_bypass") {
    if (sender?.tab && sender.tab.active === false) {
      sendResponse({ ok: false, error: "Inactive tab ignored" });
      return false;
    }
    altBypassUntil = Date.now() + 3000;
    sendResponse({ ok: true, altBypassUntil });
    return false;
  }

  if (msg.type === "open_hdm_main") {
    if (!isExtensionUiSender(sender)) {
      sendResponse({ ok: false, error: "Unauthorized sender" });
      return false;
    }
    sendViaNativeHost({ action: "show_main" }).then((res) => {
      sendResponse(res);
    });
    return true;
  }

  if (msg.type === "popup_download_all_links") {
    if (!isExtensionUiSender(sender)) {
      sendResponse({ ok: false, error: "Unauthorized sender" });
      return false;
    }
    const tabId = typeof msg.tabId === "number" ? msg.tabId : -1;
    if (tabId < 0) {
      sendResponse({ ok: false, error: "No active tab" });
      return false;
    }
    Promise.resolve(chrome.tabs.sendMessage(tabId, { type: "extract_all_page_links" }))
      .then((resp) => {
        if (resp && resp.ok && Array.isArray(resp.links) && resp.links.length > 0) {
          return dispatchBatchLinksToHdm({
            pageUrl: resp.pageUrl || msg.pageUrl || "",
            pageTitle: resp.pageTitle || msg.pageTitle || "",
            links: resp.links,
          }).then(() => ({ ok: true, count: resp.links.length }));
        }
        return { ok: false, count: 0, error: "No downloadable links found on page" };
      })
      .then((out) => sendResponse(out))
      .catch((err) => sendResponse({ ok: false, error: String(err?.message || err) }));
    return true;
  }

  if (msg.type === "get_video_button_pref") {
    sendResponse({ showVideoButton: config.showVideoButton !== false });
    return false;
  }

  if (msg.type === "update_config") {
    if (!isExtensionUiSender(sender)) {
      sendResponse({ ok: false, error: "Unauthorized sender" });
      return false;
    }
    const patch = msg.config && typeof msg.config === "object" ? msg.config : {};
    const nextConfig = {
      ...config,
      configSchemaVersion: 3,
      wsPort: sanitizePort(patch.wsPort ?? config.wsPort),
      wsToken: String(patch.wsToken ?? config.wsToken).trim(),
      autoIntercept:
        patch.autoIntercept !== undefined
          ? Boolean(patch.autoIntercept)
          : config.autoIntercept !== false,
      showVideoButton:
        patch.showVideoButton !== undefined
          ? Boolean(patch.showVideoButton)
          : config.showVideoButton !== false,
      interceptExtensions: String(
        patch.interceptExtensions ?? config.interceptExtensions
      ),
      excludedDomains: normalizeExcludedDomains(
        patch.excludedDomains ?? config.excludedDomains
      ),
      language: (patch.language ?? config.language) === "vi" ? "vi" : "en",
    };

    const needsReconnect =
      nextConfig.wsPort !== config.wsPort ||
      nextConfig.wsToken !== config.wsToken ||
      connectionState !== "connected";

    config = nextConfig;
    syncActionBadge();
    authFailedNotified = false;
    autoPairAttempted = false;
    chrome.storage.local.set(config).then(() => {
      if (needsReconnect) {
        reconnectAttempts = 0;
        connectWebSocket();
      }
      sendResponse({ ok: true, config, connectionState });
    });
    return true;
  }

  if (msg.type === "reconnect") {
    if (!isExtensionUiSender(sender)) {
      sendResponse({ ok: false, error: "Unauthorized sender" });
      return false;
    }
    authFailedNotified = false;
    autoPairAttempted = false;
    reconnectAttempts = 0;
    connectWebSocket();
    sendResponse({ ok: true, connectionState });
    return false;
  }

  if (msg.type === "ping") {
    if (!isExtensionUiSender(sender)) {
      sendResponse({ ok: false, error: "Unauthorized sender" });
      return false;
    }
    const ok = sendPing();
    sendResponse({ ok, connectionState, lastPingLatencyMs });
    return false;
  }

  if (msg.type === "send_all_media") {
    if (!isExtensionUiSender(sender)) {
      sendResponse({ ok: false, error: "Unauthorized sender" });
      return false;
    }
    const res = sendAllTabMedia(
      msg.tabId,
      msg.referrer || "",
      msg.pageTitle || ""
    );
    sendResponse(res);
    return false;
  }

  if (msg.type === "has_tab_media") {
    const tabId = sender?.tab?.id;
    const count =
      typeof tabId === "number" && tabMediaMap.has(tabId)
        ? tabMediaMap.get(tabId).size
        : 0;
    sendResponse({ hasMedia: count > 0, count });
    return false;
  }

  if (msg.type === "get_tab_media_list") {
    const tabId = sender?.tab?.id;
    if (typeof tabId !== "number" || tabId < 0) {
      sendResponse({ ok: false, streams: [] });
      return false;
    }
    sendResponse({ ok: true, streams: buildFormattedTabStreams(tabId) });
    return false;
  }

  if (msg.type === "download_best_video") {
    const isBareVideoSiteHomepage = (raw) => {
      try {
        const u = new URL(raw);
        const h = u.hostname.toLowerCase();
        const isVideoSite =
          /(^|\.)(youtube\.com|youtu\.be|facebook\.com|fb\.watch|tiktok\.com|douyin\.com|iesdouyin\.com|vimeo\.com|bilibili\.com|b23\.tv|twitch\.tv|instagram\.com|x\.com|twitter\.com|dailymotion\.com|dai\.ly|reddit\.com|v\.redd\.it|soundcloud\.com|vk\.com|ok\.ru|wetv\.vip|v\.qq\.com|pinterest\.com|threads\.net|xiaohongshu\.com|xhslink\.com)$/i.test(
            h
          );
        if (!isVideoSite) return false;
        const p = u.pathname || "/";
        const hasVideoParam = Boolean(
          u.searchParams.get("v") ||
            u.searchParams.get("list") ||
            u.searchParams.get("modal_id")
        );
        return (p === "/" || p === "") && !hasVideoParam;
      } catch {
        return true;
      }
    };

    const tabId = sender?.tab?.id;
    const sniffed =
      typeof tabId === "number" && tabMediaMap.has(tabId)
        ? Array.from(tabMediaMap.get(tabId).values())
        : [];

    // Pick the best real video stream sniffed on this tab (prefer HLS/DASH or largest video/* over audio-only)
    const videoCandidates = sniffed.filter((m) => m.type !== "AUDIO");
    const best =
      videoCandidates.find((m) => m.type === "HLS" || m.type === "DASH") ||
      videoCandidates.sort((a, b) => (b.size || 0) - (a.size || 0))[0] ||
      null;

    let targetUrl = "";
    let isMedia = false;
    let filename = msg.filename || "";

    if (
      msg.resolvedUrl &&
      isValidHttpUrl(msg.resolvedUrl) &&
      !isBareVideoSiteHomepage(msg.resolvedUrl)
    ) {
      targetUrl = msg.resolvedUrl;
      isMedia =
        typeof msg.isMedia === "boolean"
          ? msg.isMedia
          : /\.(m3u8|mpd)(\?|#|$)/i.test(targetUrl);
    } else if (best && isValidHttpUrl(best.url)) {
      targetUrl = best.url;
      isMedia = best.type === "HLS" || best.type === "DASH";
      if (!filename && best.filename) filename = best.filename;
    } else if (msg.directUrl && isValidHttpUrl(msg.directUrl)) {
      targetUrl = msg.directUrl;
      isMedia = /\.(m3u8|mpd)(\?|#|$)/i.test(targetUrl);
    } else if (
      msg.pageUrl &&
      isValidHttpUrl(msg.pageUrl) &&
      !isBareVideoSiteHomepage(msg.pageUrl)
    ) {
      targetUrl = msg.pageUrl;
      isMedia = true;
    }

    if (!targetUrl) {
      sendResponse({ ok: false, error: "No downloadable video stream detected yet" });
      return false;
    }

    const headers = getCachedHeadersForUrl(targetUrl, msg.pageUrl || "");
    const result = sendDownloadToHdm({
      url: targetUrl,
      filename,
      headers,
      isMedia,
    });
    sendResponse(result);
    return false;
  }

  if (msg.type === "send_download") {
    if (!isExtensionUiSender(sender)) {
      sendResponse({ ok: false, error: "Unauthorized sender" });
      return false;
    }
    const headers = {
      ...getCachedHeadersForUrl(msg.url, msg.referrer || ""),
      ...(msg.headers && typeof msg.headers === "object" ? msg.headers : {}),
    };
    const result = sendDownloadToHdm({
      url: msg.url,
      filename: msg.filename || "",
      headers,
      isMedia: Boolean(msg.isMedia),
    });
    sendResponse(result);
    return false;
  }

  if (msg.type === "clear_tab_media") {
    if (!isExtensionUiSender(sender)) {
      sendResponse({ ok: false, error: "Unauthorized sender" });
      return false;
    }
    if (typeof msg.tabId === "number" && msg.tabId >= 0) {
      tabMediaMap.delete(msg.tabId);
      updateTabBadge(msg.tabId);
    }
    sendResponse({ ok: true });
    return false;
  }

  return false;
});

// Lifecycle bootstrap
async function reinjectContentScriptIntoOpenTabs() {
  if (!chrome.scripting || !chrome.tabs) return;
  try {
    const tabs = await chrome.tabs.query({ url: ["http://*/*", "https://*/*"] });
    for (const tab of tabs) {
      if (typeof tab.id === "number") {
        chrome.scripting
          .executeScript({ target: { tabId: tab.id, allFrames: true }, files: ["content.js"] })
          .catch(() => {});
      }
    }
  } catch {
    // ignore
  }
}

chrome.runtime.onInstalled.addListener(async () => {
  configLoadedPromise = loadConfig();
  await configLoadedPromise;
  setupContextMenus();
  connectWebSocket();
  reinjectContentScriptIntoOpenTabs();
});

chrome.runtime.onStartup.addListener(async () => {
  configLoadedPromise = loadConfig();
  await configLoadedPromise;
  setupContextMenus();
  connectWebSocket();
});

// Clicking toolbar icon never accidentally disables interception; reconnects if offline
if (chrome.action && chrome.action.onClicked) {
  chrome.action.onClicked.addListener(() => {
    if (connectionState !== "connected") {
      authFailedNotified = false;
      autoPairAttempted = false;
      reconnectAttempts = 0;
      connectWebSocket();
    } else {
      sendPing();
    }
  });
}

// Immediate initialization on service worker wake
configLoadedPromise = loadConfig();
(async () => {
  await configLoadedPromise;
  connectWebSocket();
})();

if (typeof globalThis !== "undefined") {
  globalThis.__HDM_BG_TEST_EXPORTS__ = {
    getConfig: () => ({ ...config }),
    setConfig: (patch) => {
      config = { ...config, ...patch };
    },
    loadConfig,
    syncActionBadge,
    recordPreExistingDownloads,
    preExistingDownloadIds,
    interceptedDownloadIds,
    recentInterceptedUrls,
    parseContentDisposition,
    isPlaceholderFilename,
    getRegistrableDomain,
    sharesSameRootDomain,
    extractFilenameFromQueryParams,
    extractFilenameFromUrl,
    matchesInterceptExtension,
    setCachedResponseMetadata,
    getCachedResponseMetadata,
    handleHeadersReceivedDetails,
    tryInterceptBrowserDownload,
    isBuiltInExcludedUrl,
    pingNativeHostRunning,
    filterBatchHeadersForTarget,
    dispatchBatchLinksToHdm,
    setAltBypassUntil: (ts) => {
      altBypassUntil = ts;
    },
    getAltBypassUntil: () => altBypassUntil,
    swInitTimeMs,
  };
}
