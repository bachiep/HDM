"use strict";

const I18N = {
  en: {
    subtitle: "Hyper Download Manager",
    reconnect: "Reconnect",
    autoInterceptTitle: "Auto-Intercept Downloads",
    autoInterceptHint: "Forward matching browser downloads to HDM",
    extensionsLabel: "File Extensions",
    bridgeConfigTitle: "Desktop Bridge",
    wsPortLabel: "Port",
    wsTokenLabel: "Auth Token",
    saveAndConnect: "Save & Connect",
    mediaSnifferTitle: "Detected Media",
    sendPageYtdlp: "Page (yt-dlp)",
    sendAllMedia: "Send All",
    sentBatch: "Sent",
    latency: "ping",
    clear: "Clear",
    noMediaDetected: "No HLS/DASH or video/audio streams detected on this tab yet.",
    sendToHdm: "Send to HDM",
    sent: "Sent!",
    saved: "Saved & reconnecting...",
    statusConnected: "Connected to HDM",
    statusConnecting: "Connecting...",
    statusAuthenticating: "Authenticating...",
    statusAuthFailed: "Auth Token Rejected",
    statusDisconnected: "HDM Offline",
    tokenPlaceholder: "Paste token from HDM Settings",
    failedPrefix: "Error: ",
  },
  vi: {
    subtitle: "Trình Tải Nhanh Siêu Tốc",
    reconnect: "Kết nối lại",
    autoInterceptTitle: "Tự Động Bắt Link Tải",
    autoInterceptHint: "Chuyển tệp tải từ trình duyệt sang HDM",
    extensionsLabel: "Định dạng tệp bắt tự động",
    bridgeConfigTitle: "Cầu Nối Ứng Dụng",
    wsPortLabel: "Cổng WS",
    wsTokenLabel: "Mã xác thực (Token)",
    saveAndConnect: "Lưu & Kết nối",
    mediaSnifferTitle: "Media Đã Phát Hiện",
    sendPageYtdlp: "Tải trang (yt-dlp)",
    sendAllMedia: "Gửi tất cả",
    sentBatch: "Đã gửi",
    latency: "ping",
    clear: "Xóa",
    noMediaDetected: "Chưa phát hiện luồng HLS/DASH hoặc video/âm thanh trên tab này.",
    sendToHdm: "Gửi HDM",
    sent: "Đã gửi!",
    saved: "Đã lưu & đang kết nối...",
    statusConnected: "Đã kết nối HDM",
    statusConnecting: "Đang kết nối...",
    statusAuthenticating: "Đang xác thực...",
    statusAuthFailed: "Sai Auth Token",
    statusDisconnected: "HDM chưa mở",
    tokenPlaceholder: "Dán token từ Cài đặt HDM",
    failedPrefix: "Lỗi: ",
  },
};

let currentLang = "en";
let currentState = null;

const el = {
  langEnBtn: document.getElementById("langEnBtn"),
  langViBtn: document.getElementById("langViBtn"),
  statusDot: document.getElementById("statusDot"),
  statusLabel: document.getElementById("statusLabel"),
  statusDetail: document.getElementById("statusDetail"),
  reconnectBtn: document.getElementById("reconnectBtn"),
  autoInterceptToggle: document.getElementById("autoInterceptToggle"),
  extensionsInput: document.getElementById("extensionsInput"),
  wsPortInput: document.getElementById("wsPortInput"),
  wsTokenInput: document.getElementById("wsTokenInput"),
  toggleTokenBtn: document.getElementById("toggleTokenBtn"),
  saveConfigBtn: document.getElementById("saveConfigBtn"),
  saveFeedback: document.getElementById("saveFeedback"),
  mediaCountBadge: document.getElementById("mediaCountBadge"),
  sendPageMediaBtn: document.getElementById("sendPageMediaBtn"),
  sendAllMediaBtn: document.getElementById("sendAllMediaBtn"),
  clearMediaBtn: document.getElementById("clearMediaBtn"),
  mediaList: document.getElementById("mediaList"),
  mediaEmpty: document.getElementById("mediaEmpty"),
};

function t(key) {
  return (I18N[currentLang] && I18N[currentLang][key]) || I18N.en[key] || key;
}

function formatBytes(bytes) {
  if (!bytes || bytes <= 0) return "";
  const units = ["B", "KB", "MB", "GB"];
  let idx = 0;
  let val = bytes;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx += 1;
  }
  return `${val.toFixed(idx === 0 ? 0 : 1)} ${units[idx]}`;
}

function applyLanguage(lang) {
  currentLang = lang === "vi" ? "vi" : "en";
  el.langEnBtn.classList.toggle("active", currentLang === "en");
  el.langViBtn.classList.toggle("active", currentLang === "vi");

  document.querySelectorAll("[data-i18n]").forEach((node) => {
    const key = node.getAttribute("data-i18n");
    if (key) node.textContent = t(key);
  });

  el.wsTokenInput.placeholder = t("tokenPlaceholder");

  if (currentState) {
    renderConnectionStatus(
      currentState.connectionState,
      currentState.config?.wsPort || 45890,
      currentState.lastError,
      currentState.lastPingLatencyMs
    );
    renderMediaList(currentState.mediaStreams || []);
  }
}

function renderConnectionStatus(state, port, lastError, pingMs) {
  el.statusDot.className = `status-dot ${state || "disconnected"}`;

  let label = t("statusDisconnected");
  if (state === "connected") label = t("statusConnected");
  else if (state === "connecting") label = t("statusConnecting");
  else if (state === "authenticating") label = t("statusAuthenticating");
  else if (state === "auth_failed") label = t("statusAuthFailed");

  el.statusLabel.textContent = label;
  const base = `ws://127.0.0.1:${port || 45890}`;
  if (state === "auth_failed" && lastError) {
    el.statusDetail.textContent = lastError;
  } else if (state === "connected" && typeof pingMs === "number") {
    el.statusDetail.textContent = `${base} · ${t("latency")} ${pingMs} ms`;
  } else {
    el.statusDetail.textContent = base;
  }
}

function renderMediaList(streams) {
  el.mediaList.textContent = "";
  const items = Array.isArray(streams) ? streams : [];
  el.mediaCountBadge.textContent = String(items.length);

  if (items.length === 0) {
    el.mediaEmpty.classList.remove("hidden");
    return;
  }

  el.mediaEmpty.classList.add("hidden");

  for (const item of items) {
    const row = document.createElement("div");
    row.className = "media-item";

    const info = document.createElement("div");
    info.className = "media-info";

    const nameRow = document.createElement("div");
    nameRow.className = "media-name-row";

    const tag = document.createElement("span");
    tag.className = "media-type-tag";
    tag.textContent = item.type || "MEDIA";

    const name = document.createElement("span");
    name.className = "media-filename";
    const sizeText = formatBytes(item.size);
    name.textContent = sizeText
      ? `${item.filename || "stream"} (${sizeText})`
      : item.filename || "stream";
    name.title = item.url;

    nameRow.appendChild(tag);
    nameRow.appendChild(name);

    const urlLine = document.createElement("span");
    urlLine.className = "media-url";
    urlLine.textContent = item.url;
    urlLine.title = item.url;

    info.appendChild(nameRow);
    info.appendChild(urlLine);

    const sendBtn = document.createElement("button");
    sendBtn.type = "button";
    sendBtn.className = "pill-btn primary";
    sendBtn.textContent = t("sendToHdm");
    sendBtn.addEventListener("click", () => {
      chrome.runtime.sendMessage(
        {
          type: "send_download",
          url: item.url,
          filename: item.filename || "",
          referrer: currentState?.activeTabUrl || "",
          isMedia: true,
        },
        (res) => {
          if (res && res.ok) {
            sendBtn.textContent = t("sent");
            setTimeout(() => {
              sendBtn.textContent = t("sendToHdm");
            }, 1400);
          } else {
            el.saveFeedback.textContent = `${t("failedPrefix")}${res?.error || "Offline"}`;
          }
        }
      );
    });

    row.appendChild(info);
    row.appendChild(sendBtn);
    el.mediaList.appendChild(row);
  }
}

function hydrateState(state) {
  currentState = state;
  const cfg = state.config || {};

  el.autoInterceptToggle.checked = Boolean(cfg.autoIntercept);
  el.extensionsInput.value = cfg.interceptExtensions || "";
  el.wsPortInput.value = String(cfg.wsPort || 45890);
  el.wsTokenInput.value = cfg.wsToken || "";

  applyLanguage(cfg.language || "en");
  renderConnectionStatus(
    state.connectionState,
    cfg.wsPort,
    state.lastError,
    state.lastPingLatencyMs
  );
  renderMediaList(state.mediaStreams || []);
}

function saveConfig(extraPatch = {}) {
  const payload = {
    wsPort: Number(el.wsPortInput.value) || 45890,
    wsToken: el.wsTokenInput.value.trim(),
    autoIntercept: el.autoInterceptToggle.checked,
    interceptExtensions: el.extensionsInput.value.trim(),
    language: currentLang,
    ...extraPatch,
  };

  chrome.runtime.sendMessage({ type: "update_config", config: payload }, (res) => {
    if (res && res.ok) {
      if (currentState) {
        currentState.config = res.config;
        currentState.connectionState = res.connectionState;
      }
      el.saveFeedback.textContent = t("saved");
      renderConnectionStatus(res.connectionState, res.config.wsPort, "");
      setTimeout(() => {
        el.saveFeedback.textContent = "";
      }, 2200);
    }
  });
}

// Event bindings
el.langEnBtn.addEventListener("click", () => {
  applyLanguage("en");
  saveConfig({ language: "en" });
});

el.langViBtn.addEventListener("click", () => {
  applyLanguage("vi");
  saveConfig({ language: "vi" });
});

el.autoInterceptToggle.addEventListener("change", () => {
  saveConfig();
});

el.saveConfigBtn.addEventListener("click", () => {
  saveConfig();
});

el.reconnectBtn.addEventListener("click", () => {
  chrome.runtime.sendMessage({ type: "reconnect" }, (res) => {
    if (res) {
      renderConnectionStatus(
        res.connectionState,
        currentState?.config?.wsPort || 45890,
        ""
      );
    }
  });
});

el.toggleTokenBtn.addEventListener("click", () => {
  el.wsTokenInput.type =
    el.wsTokenInput.type === "password" ? "text" : "password";
});

el.sendPageMediaBtn.addEventListener("click", () => {
  const pageUrl = currentState?.activeTabUrl || "";
  if (!pageUrl || (!pageUrl.startsWith("http://") && !pageUrl.startsWith("https://"))) {
    return;
  }
  chrome.runtime.sendMessage(
    {
      type: "send_download",
      url: pageUrl,
      filename: (currentState?.activeTabTitle || "").slice(0, 140),
      referrer: pageUrl,
      isMedia: true,
    },
    (res) => {
      if (res && res.ok) {
        el.saveFeedback.textContent = t("sent");
        setTimeout(() => {
          el.saveFeedback.textContent = "";
        }, 1600);
      } else {
        el.saveFeedback.textContent = `${t("failedPrefix")}${res?.error || "Offline"}`;
      }
    }
  );
});

el.sendAllMediaBtn.addEventListener("click", () => {
  if (!currentState) return;
  chrome.runtime.sendMessage(
    {
      type: "send_all_media",
      tabId: currentState.tabId,
      referrer: currentState.activeTabUrl || "",
      pageTitle: currentState.activeTabTitle || "",
    },
    (res) => {
      if (res && res.ok) {
        el.saveFeedback.textContent = `${t("sentBatch")}: ${res.count}`;
        setTimeout(() => {
          el.saveFeedback.textContent = "";
        }, 1800);
      } else {
        el.saveFeedback.textContent = `${t("failedPrefix")}${res?.error || "Offline"}`;
      }
    }
  );
});

el.clearMediaBtn.addEventListener("click", () => {
  if (!currentState || typeof currentState.tabId !== "number") return;
  chrome.runtime.sendMessage(
    { type: "clear_tab_media", tabId: currentState.tabId },
    () => {
      currentState.mediaStreams = [];
      renderMediaList([]);
    }
  );
});

// Live status updates from background.js
chrome.runtime.onMessage.addListener((msg) => {
  if (msg && msg.type === "hdm_state_changed") {
    if (currentState) {
      currentState.connectionState = msg.connectionState;
      currentState.lastError = msg.lastError || "";
      currentState.lastPingLatencyMs = msg.lastPingLatencyMs;
    }
    renderConnectionStatus(
      msg.connectionState,
      currentState?.config?.wsPort || Number(el.wsPortInput.value) || 45890,
      msg.lastError,
      msg.lastPingLatencyMs
    );
  }
});

// Initial load
chrome.runtime.sendMessage({ type: "get_state" }, (state) => {
  if (state) {
    hydrateState(state);
  }
});
