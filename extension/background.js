"use strict";

const DEFAULT_EXTENSIONS =
  ".zip,.rar,.7z,.tar,.gz,.exe,.msi,.dmg,.iso,.img,.mp4,.mkv,.webm,.avi,.mov,.mp3,.flac,.wav,.pdf,.docx,.xlsx,.pptx,.apk";

const DEFAULT_CONFIG = {
  wsPort: 45890,
  wsToken: "",
  autoIntercept: true,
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

const MEDIA_URL_REGEX = /\.(m3u8|mpd|mp4|webm|mkv|ts|m4s|mp3|m4a|aac|ogg|opus)(\?|#|$)/i;
const STREAM_MANIFEST_REGEX = /\.(m3u8|mpd)(\?|#|$)/i;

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
const MAX_HEADER_CACHE = 150;
const HEADER_TTL_MS = 5 * 60 * 1000;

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

function extractFilenameFromUrl(rawUrl) {
  try {
    const u = new URL(rawUrl);
    const parts = u.pathname.split("/").filter(Boolean);
    if (parts.length > 0) {
      return decodeURIComponent(parts[parts.length - 1]).slice(0, 180);
    }
    return u.hostname;
  } catch {
    return "download";
  }
}

function parseExtensionList(extStr) {
  return String(extStr || "")
    .split(/[\s,;]+/)
    .map((s) => s.trim().toLowerCase())
    .filter(Boolean)
    .map((s) => (s.startsWith(".") ? s : `.${s}`));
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

function matchesInterceptExtension(url, filename) {
  const exts = parseExtensionList(config.interceptExtensions);
  if (exts.length === 0) return false;

  const candidates = [];
  if (filename) candidates.push(filename.toLowerCase());
  try {
    const u = new URL(url);
    candidates.push(u.pathname.toLowerCase());
  } catch {
    // ignore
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

function isDesktopBridgeRunning() {
  return new Promise((resolve) => {
    if (!chrome.runtime || typeof chrome.runtime.sendNativeMessage !== "function") {
      resolve({ status: "unavailable" });
      return;
    }
    try {
      chrome.runtime.sendNativeMessage(
        "com.bachiep.hdm",
        { action: "ping" },
        (resp) => {
          if (chrome.runtime.lastError || !resp) {
            resolve({ status: "unavailable" });
            return;
          }
          if (resp.ok && resp.running === true) {
            resolve({ status: "running" });
          } else {
            resolve({ status: "stopped" });
          }
        }
      );
    } catch {
      resolve({ status: "unavailable" });
    }
  });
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

async function connectWebSocket({ skipPing = false } = {}) {
  if (isConnectingWs) return;
  isConnectingWs = true;
  try {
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

    if (!skipPing) {
      const bridge = await isDesktopBridgeRunning();
      if (bridge.status === "stopped") {
        setConnectionState("disconnected", "");
        scheduleNativePoll(10000);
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

    // Fallback transition if server authenticates silently without an ACK frame
    authFallbackTimer = setTimeout(() => {
      if (ws && ws.readyState === WebSocket.OPEN && connectionState === "authenticating") {
        setConnectionState("connected", "");
        startHeartbeat();
        sendPing();
        flushPendingQueue();
      }
    }, 350);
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
    Object.assign(out, cached.headers);
  }
  if (!out["Referer"] && fallbackReferrer && isValidHttpUrl(fallbackReferrer)) {
    out["Referer"] = fallbackReferrer;
  }
  if (!out["User-Agent"] && typeof navigator !== "undefined" && navigator.userAgent) {
    out["User-Agent"] = navigator.userAgent;
  }
  return out;
}

function sendViaNativeHost(payload) {
  return new Promise((resolve) => {
    if (!chrome.runtime || typeof chrome.runtime.sendNativeMessage !== "function") {
      resolve({ ok: false, error: "nativeMessaging unavailable" });
      return;
    }
    try {
      chrome.runtime.sendNativeMessage("com.bachiep.hdm", payload, (resp) => {
        if (chrome.runtime.lastError || !resp || !resp.ok) {
          resolve({
            ok: false,
            error: chrome.runtime.lastError?.message || resp?.error || "Native host failed",
          });
        } else {
          // Reconnect WS shortly since HDM desktop is now running
          reconnectAttempts = 0;
          setTimeout(() => connectWebSocket({ skipPing: true }), 500);
          resolve({ ok: true, via: "native" });
        }
      });
    } catch (err) {
      resolve({ ok: false, error: String(err?.message || err) });
    }
  });
}

function sendDownloadToHdm({
  url,
  filename = "",
  headers = {},
  isMedia = false,
  silent = false,
}) {
  if (!isValidHttpUrl(url)) {
    return { ok: false, error: "Only http:// and https:// URLs are supported" };
  }

  const finalFilename = filename || extractFilenameFromUrl(url);
  const payload = {
    type: "add_download",
    url,
    filename: finalFilename,
    headers: headers && typeof headers === "object" ? headers : {},
    isMedia: Boolean(isMedia),
  };

  if (ws && ws.readyState === WebSocket.OPEN && connectionState === "connected") {
    try {
      ws.send(JSON.stringify(payload));
      if (!silent) {
        notify("notifSentTitle", "notifSentBody", [finalFilename]);
      }
      return { ok: true };
    } catch (err) {
      return { ok: false, error: String(err?.message || err) };
    }
  }

  // HDM is offline or WS is asleep: wake HDM via Chrome/Edge Native Messaging host (like IDMMsgHost)
  sendViaNativeHost(payload).then((nativeRes) => {
    if (nativeRes.ok) {
      if (!silent) {
        notify("notifSentTitle", "notifSentBody", [finalFilename]);
      }
    } else if (!silent) {
      notify("notifDisconnectedTitle", "notifDisconnectedBody");
    }
  });
  return { ok: true, via: "native_pending" };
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

async function loadConfig() {
  const stored = await chrome.storage.local.get(Object.keys(DEFAULT_CONFIG));
  config = {
    ...DEFAULT_CONFIG,
    ...stored,
    autoIntercept: true,
    wsPort: sanitizePort(stored.wsPort ?? DEFAULT_CONFIG.wsPort),
  };
  chrome.action?.setBadgeText?.({ text: "" }).catch?.(() => {});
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

function recordTabMedia(tabId, item) {
  if (typeof tabId !== "number" || tabId < 0) return;
  if (!isValidHttpUrl(item.url)) return;

  let mediaMap = tabMediaMap.get(tabId);
  if (!mediaMap) {
    mediaMap = new Map();
    tabMediaMap.set(tabId, mediaMap);
  }

  if (mediaMap.size >= 40 && !mediaMap.has(item.url)) {
    const oldestKey = mediaMap.keys().next().value;
    if (oldestKey) mediaMap.delete(oldestKey);
  }

  const existing = mediaMap.get(item.url);
  mediaMap.set(item.url, {
    url: item.url,
    type: item.type || existing?.type || "media",
    mimeType: item.mimeType || existing?.mimeType || "",
    size: item.size || existing?.size || 0,
    filename: item.filename || existing?.filename || extractFilenameFromUrl(item.url),
    source: item.source || existing?.source || "network",
    detectedAt: existing?.detectedAt || Date.now(),
  });

  updateTabBadge(tabId);
}

// Cache selected request headers so intercepted downloads can forward Referer / Cookie / UA
chrome.webRequest.onBeforeSendHeaders.addListener(
  (details) => {
    if (!isValidHttpUrl(details.url) || !Array.isArray(details.requestHeaders)) {
      return;
    }
    const captured = {};
    for (const h of details.requestHeaders) {
      const lower = h.name.toLowerCase();
      if (lower === "referer" || lower === "user-agent" || lower === "cookie") {
        if (h.value) captured[h.name] = h.value;
      }
    }
    if (Object.keys(captured).length > 0) {
      if (recentRequestHeaders.size >= MAX_HEADER_CACHE) {
        const firstKey = recentRequestHeaders.keys().next().value;
        if (firstKey) recentRequestHeaders.delete(firstKey);
      }
      recentRequestHeaders.set(details.url, {
        headers: captured,
        ts: Date.now(),
      });
    }
  },
  { urls: ["<all_urls>"] },
  ["requestHeaders"]
);

// Media sniffer via webRequest.onHeadersReceived
chrome.webRequest.onHeadersReceived.addListener(
  (details) => {
    if (details.tabId < 0 || !isValidHttpUrl(details.url)) return;
    if (details.statusCode && details.statusCode >= 400) return;

    let contentType = "";
    let contentLength = 0;

    if (Array.isArray(details.responseHeaders)) {
      for (const h of details.responseHeaders) {
        const name = h.name.toLowerCase();
        if (name === "content-type" && h.value) {
          contentType = h.value.split(";")[0].trim().toLowerCase();
        } else if (name === "content-length" && h.value) {
          contentLength = parseInt(h.value, 10) || 0;
        }
      }
    }

    const isStreamManifest = STREAM_MANIFEST_REGEX.test(details.url);
    const isMediaMime = MEDIA_CONTENT_TYPES.some((prefix) =>
      contentType.startsWith(prefix)
    );
    const isMediaUrl = MEDIA_URL_REGEX.test(details.url);

    if (!isStreamManifest && !isMediaMime && !isMediaUrl) return;

    // Ignore tiny non-manifest segments (< 64KB) like short HLS .ts chunks unless it's a manifest
    if (!isStreamManifest && contentLength > 0 && contentLength < 65536) {
      return;
    }

    let kind = "media";
    if (details.url.toLowerCase().includes(".m3u8") || contentType.includes("mpegurl")) {
      kind = "HLS";
    } else if (details.url.toLowerCase().includes(".mpd") || contentType.includes("dash+xml")) {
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
      size: contentLength,
      filename: extractFilenameFromUrl(details.url),
      source: "network",
    });
  },
  { urls: ["<all_urls>"] },
  ["responseHeaders"]
);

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

if (chrome.runtime && chrome.runtime.onStartup) {
  chrome.runtime.onStartup.addListener(() => {
    // Ignore history-replay and restored-tab downloads for 5s after browser startup
    startupIgnoreUntil = Date.now() + 5000;
  });
}

function tryInterceptBrowserDownload(downloadItem, resolvedFilename) {
  if (!config.autoIntercept) return false;
  if (!downloadItem || typeof downloadItem !== "object") return false;
  if (Date.now() < startupIgnoreUntil) return false;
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
  if (isExcludedDomain(targetUrl, config.excludedDomains)) return false;

  const filename = (
    resolvedFilename ||
    (downloadItem.filename ? downloadItem.filename.split(/[\\/]/).pop() : "") ||
    extractFilenameFromUrl(targetUrl)
  ).trim();

  const fileSize = typeof downloadItem.fileSize === "number" ? downloadItem.fileSize : -1;
  const mime = String(downloadItem.mime || "").toLowerCase();
  const hasKnownExt = matchesInterceptExtension(targetUrl, filename);
  const isSpecificArchiveOrAppMime =
    mime.startsWith("application/zip") ||
    mime.startsWith("application/x-zip") ||
    mime.startsWith("application/x-rar") ||
    mime.startsWith("application/x-7z") ||
    mime.startsWith("application/x-msdownload") ||
    mime.startsWith("application/x-iso") ||
    mime.startsWith("application/vnd.microsoft") ||
    mime.startsWith("video/") ||
    mime.startsWith("audio/");
  const isGenericBinaryLarge =
    (mime.startsWith("application/octet-stream") || mime.startsWith("application/pdf")) &&
    fileSize >= 256 * 1024;
  const isLargeFile = fileSize >= 1024 * 1024;
  const isGDrive =
    isGoogleDriveUrl(targetUrl) || isGoogleDriveUrl(downloadItem.url);

  if (
    !hasKnownExt &&
    !isSpecificArchiveOrAppMime &&
    !isGenericBinaryLarge &&
    !isLargeFile &&
    !isGDrive
  ) {
    return false;
  }

  // Deduplicate rapid redirect / double-event triggers for the same URL within 3 seconds
  const now = Date.now();
  const prevUrlTs = recentInterceptedUrls.get(targetUrl);
  if (typeof prevUrlTs === "number" && now - prevUrlTs < 3000) {
    return false;
  }
  recentInterceptedUrls.set(targetUrl, now);
  if (recentInterceptedUrls.size > 100) {
    for (const [k, ts] of recentInterceptedUrls.entries()) {
      if (now - ts >= 3000) recentInterceptedUrls.delete(k);
    }
  }

  interceptedDownloadIds.add(downloadItem.id);
  if (interceptedDownloadIds.size > 200) {
    const first = interceptedDownloadIds.values().next().value;
    if (first !== undefined) interceptedDownloadIds.delete(first);
  }

  const headers = getCachedHeadersForUrl(targetUrl, downloadItem.referrer);
  const payload = {
    type: "add_download",
    url: targetUrl,
    filename,
    headers,
    isMedia: false,
  };

  // Path 1: WS is already connected -> send immediately and take over download cleanly
  if (ws && ws.readyState === WebSocket.OPEN && connectionState === "connected") {
    try {
      ws.send(JSON.stringify(payload));
      chrome.downloads.cancel(downloadItem.id, () => {
        chrome.downloads.erase({ id: downloadItem.id }, () => {});
      });
      return true;
    } catch {
      return false;
    }
  }

  // Path 2: HDM is closed -> pause Edge download immediately while waking HDM via Native Messaging!
  if (chrome.downloads && typeof chrome.downloads.pause === "function") {
    chrome.downloads.pause(downloadItem.id, () => {
      void chrome.runtime.lastError;
    });
  }
  sendViaNativeHost(payload).then((nativeRes) => {
    if (nativeRes.ok) {
      chrome.downloads.cancel(downloadItem.id, () => {
        void chrome.runtime.lastError;
        chrome.downloads.erase({ id: downloadItem.id }, () => {
          void chrome.runtime.lastError;
        });
      });
    } else {
      interceptedDownloadIds.delete(downloadItem.id);
      if (chrome.downloads && typeof chrome.downloads.resume === "function") {
        chrome.downloads.resume(downloadItem.id, () => {
          void chrome.runtime.lastError;
        });
      }
    }
  });
  return true;
}

// Intercept browser downloads both onCreated (fast URL match) and onDeterminingFilename
// (after Chrome/Edge resolves Content-Disposition filename & MIME type, like GitHub/GDrive/CDNs)
chrome.downloads.onCreated.addListener((downloadItem) => {
  tryInterceptBrowserDownload(downloadItem, "");
});

if (chrome.downloads && chrome.downloads.onDeterminingFilename) {
  chrome.downloads.onDeterminingFilename.addListener((downloadItem, suggest) => {
    const intercepted = tryInterceptBrowserDownload(downloadItem, downloadItem.filename || "");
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
  }
});

// Message router for popup.js and content.js
chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  if (!msg || typeof msg !== "object") return false;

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

  if (msg.type === "update_config") {
    const patch = msg.config && typeof msg.config === "object" ? msg.config : {};
    const nextConfig = {
      ...config,
      wsPort: sanitizePort(patch.wsPort ?? config.wsPort),
      wsToken: String(patch.wsToken ?? config.wsToken).trim(),
      autoIntercept: Boolean(patch.autoIntercept ?? config.autoIntercept),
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
    authFailedNotified = false;
    autoPairAttempted = false;
    reconnectAttempts = 0;
    connectWebSocket();
    sendResponse({ ok: true, connectionState });
    return false;
  }

  if (msg.type === "ping") {
    const ok = sendPing();
    sendResponse({ ok, connectionState, lastPingLatencyMs });
    return false;
  }

  if (msg.type === "send_all_media") {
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
          .executeScript({ target: { tabId: tab.id }, files: ["content.js"] })
          .catch(() => {});
      }
    }
  } catch {
    // ignore
  }
}

chrome.runtime.onInstalled.addListener(async () => {
  await loadConfig();
  setupContextMenus();
  connectWebSocket();
  reinjectContentScriptIntoOpenTabs();
});

chrome.runtime.onStartup.addListener(async () => {
  await loadConfig();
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
(async () => {
  await loadConfig();
  connectWebSocket();
})();
