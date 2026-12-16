"use strict";

const I18N = {
  en: {
    statusConnected: "Connected",
    statusConnecting: "Connecting...",
    statusDisconnected: "Ready (Standby)",
    autoInterceptTitle: "Auto-intercept downloads",
    altBypassHint: "Hold Alt to bypass",
    showVideoButtonTitle: "Video button on hover",
    enableOnSiteTitle: "Enable on this site",
    detectedMediaTitle: "Detected Media",
    sendAllMedia: "Send All",
    downloadItem: "Download",
    fileTypesSummary: "Intercepted File Types",
    saveBtn: "Save",
    savedLabel: "Saved",
    downloadAllLinks: "All Links",
    scanningLinks: "Scanning...",
    noLinksFound: "No links",
    openHdm: "Open HDM",
    openingHdm: "Opening HDM...",
  },
  vi: {
    statusConnected: "Đã kết nối",
    statusConnecting: "Đang kết nối...",
    statusDisconnected: "Sẵn sàng (Chờ)",
    autoInterceptTitle: "Tự động bắt liên kết tải",
    altBypassHint: "Giữ Alt để tạm bỏ qua",
    showVideoButtonTitle: "Hiện nút tải video khi di chuột",
    enableOnSiteTitle: "Bật trên trang này",
    detectedMediaTitle: "Media phát hiện",
    sendAllMedia: "Tải tất cả",
    downloadItem: "Tải",
    fileTypesSummary: "Đuôi tệp tự động bắt",
    saveBtn: "Lưu",
    savedLabel: "Đã lưu",
    downloadAllLinks: "Tải mọi link",
    scanningLinks: "Đang quét...",
    noLinksFound: "Không có link",
    openHdm: "Mở HDM",
    openingHdm: "Đang mở HDM...",
  },
};

let currentLang = "en";
let currentState = null;
let currentHostname = "";

const el = {
  langEnBtn: document.getElementById("langEnBtn"),
  langViBtn: document.getElementById("langViBtn"),
  statusDot: document.getElementById("statusDot"),
  statusLabel: document.getElementById("statusLabel"),
  autoInterceptToggle: document.getElementById("autoInterceptToggle"),
  showVideoButtonToggle: document.getElementById("showVideoButtonToggle"),
  siteDivider: document.getElementById("siteDivider"),
  siteToggleRow: document.getElementById("siteToggleRow"),
  siteDomainHint: document.getElementById("siteDomainHint"),
  enableSiteToggle: document.getElementById("enableSiteToggle"),
  mediaSection: document.getElementById("mediaSection"),
  mediaCountBadge: document.getElementById("mediaCountBadge"),
  mediaList: document.getElementById("mediaList"),
  sendAllMediaBtn: document.getElementById("sendAllMediaBtn"),
  fileTypesInput: document.getElementById("fileTypesInput"),
  saveFileTypesBtn: document.getElementById("saveFileTypesBtn"),
  fileTypesSavedHint: document.getElementById("fileTypesSavedHint"),
  downloadAllLinksBtn: document.getElementById("downloadAllLinksBtn"),
  openHdmBtn: document.getElementById("openHdmBtn"),
};

function t(key) {
  return (I18N[currentLang] && I18N[currentLang][key]) || I18N.en[key] || key;
}

function parseHostname(urlStr) {
  try {
    const u = new URL(urlStr);
    if (u.protocol === "http:" || u.protocol === "https:") {
      return u.hostname.toLowerCase().replace(/^www\./, "");
    }
  } catch {
    // ignore non-http(s) URLs
  }
  return "";
}

function formatSize(bytes) {
  if (!bytes || bytes <= 0) return "";
  if (bytes >= 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${bytes} B`;
}

function applyLanguage(lang) {
  currentLang = lang === "vi" ? "vi" : "en";
  if (el.langEnBtn) el.langEnBtn.classList.toggle("active", currentLang === "en");
  if (el.langViBtn) el.langViBtn.classList.toggle("active", currentLang === "vi");

  document.querySelectorAll("[data-i18n]").forEach((node) => {
    const key = node.getAttribute("data-i18n");
    if (key) node.textContent = t(key);
  });

  if (currentState) {
    renderConnectionStatus(currentState.connectionState);
    renderMediaStreams(currentState.mediaStreams || []);
  }
}

function renderConnectionStatus(state) {
  const normalized =
    state === "connected"
      ? "connected"
      : state === "connecting" || state === "authenticating"
        ? "connecting"
        : "disconnected";

  if (el.statusDot) {
    el.statusDot.className = `status-dot ${normalized}`;
  }

  let label = t("statusDisconnected");
  if (normalized === "connected") {
    label = t("statusConnected");
  } else if (normalized === "connecting") {
    label = t("statusConnecting");
  }

  if (el.statusLabel) el.statusLabel.textContent = label;
}

function renderMediaStreams(streams) {
  if (!el.mediaSection || !el.mediaList || !el.mediaCountBadge) return;
  const list = Array.isArray(streams) ? streams.slice(0, 6) : [];
  if (list.length === 0) {
    el.mediaSection.hidden = true;
    return;
  }

  el.mediaSection.hidden = false;
  el.mediaCountBadge.textContent = String(streams.length);
  el.mediaList.textContent = "";

  for (const m of list) {
    const row = document.createElement("div");
    row.className = "media-item";

    const meta = document.createElement("div");
    meta.className = "media-item-meta";

    const name = document.createElement("span");
    name.className = "media-item-name";
    name.textContent = m.filename || m.url;
    name.title = m.url;

    const sub = document.createElement("span");
    sub.className = "media-item-sub";
    const parts = [m.type || "MEDIA"];
    const sz = formatSize(m.size);
    if (sz) parts.push(sz);
    sub.textContent = parts.join(" · ");

    meta.appendChild(name);
    meta.appendChild(sub);

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "mini-action-btn primary";
    btn.textContent = t("downloadItem");
    btn.addEventListener("click", () => {
      btn.disabled = true;
      chrome.runtime.sendMessage(
        {
          type: "send_download",
          url: m.url,
          filename: m.filename || "",
          referrer: currentState?.activeTabUrl || "",
          isMedia: m.type === "HLS" || m.type === "DASH",
        },
        () => {
          void chrome.runtime?.lastError;
          window.close();
        }
      );
    });

    row.appendChild(meta);
    row.appendChild(btn);
    el.mediaList.appendChild(row);
  }
}

function hydrateState(state) {
  currentState = state;
  const cfg = state.config || {};

  if (el.autoInterceptToggle) {
    el.autoInterceptToggle.checked = cfg.autoIntercept !== false;
  }
  if (el.showVideoButtonToggle) {
    el.showVideoButtonToggle.checked = cfg.showVideoButton !== false;
  }

  currentHostname = parseHostname(state.activeTabUrl || "");
  if (currentHostname && el.siteToggleRow && el.siteDivider && el.siteDomainHint && el.enableSiteToggle) {
    el.siteDivider.hidden = false;
    el.siteToggleRow.hidden = false;
    el.siteDomainHint.textContent = currentHostname;
    const excluded = Array.isArray(cfg.excludedDomains) ? cfg.excludedDomains : [];
    const isExcluded = excluded.some((d) => {
      const clean = String(d || "").toLowerCase().replace(/^www\./, "");
      return clean === currentHostname || currentHostname.endsWith(`.${clean}`);
    });
    el.enableSiteToggle.checked = !isExcluded;
  }

  if (el.fileTypesInput && typeof cfg.interceptExtensions === "string") {
    el.fileTypesInput.value = cfg.interceptExtensions;
  }

  if (el.downloadAllLinksBtn) {
    el.downloadAllLinksBtn.disabled = !currentHostname || !(typeof state.tabId === "number" && state.tabId >= 0);
  }

  applyLanguage(cfg.language || "en");
  renderConnectionStatus(state.connectionState);
  renderMediaStreams(state.mediaStreams || []);
}

function saveConfigPatch(patch, onDone) {
  chrome.runtime.sendMessage({ type: "update_config", config: patch }, (res) => {
    if (res && res.ok) {
      if (currentState) {
        currentState.config = res.config;
        currentState.connectionState = res.connectionState;
      }
      renderConnectionStatus(res.connectionState);
      if (typeof onDone === "function") onDone(res);
    }
  });
}

if (el.langEnBtn) {
  el.langEnBtn.addEventListener("click", () => {
    applyLanguage("en");
    saveConfigPatch({ language: "en" });
  });
}

if (el.langViBtn) {
  el.langViBtn.addEventListener("click", () => {
    applyLanguage("vi");
    saveConfigPatch({ language: "vi" });
  });
}

if (el.autoInterceptToggle) {
  el.autoInterceptToggle.addEventListener("change", () => {
    saveConfigPatch({ autoIntercept: el.autoInterceptToggle.checked });
  });
}

if (el.showVideoButtonToggle) {
  el.showVideoButtonToggle.addEventListener("change", () => {
    saveConfigPatch({ showVideoButton: el.showVideoButtonToggle.checked });
  });
}

if (el.enableSiteToggle) {
  el.enableSiteToggle.addEventListener("change", () => {
    if (!currentHostname || !currentState) return;
    const existing = Array.isArray(currentState.config?.excludedDomains)
      ? currentState.config.excludedDomains.slice()
      : [];
    const filtered = existing.filter((d) => {
      const clean = String(d || "").toLowerCase().replace(/^www\./, "");
      return clean !== currentHostname && !currentHostname.endsWith(`.${clean}`);
    });
    if (!el.enableSiteToggle.checked) {
      filtered.push(currentHostname);
    }
    saveConfigPatch({ excludedDomains: filtered });
  });
}

if (el.sendAllMediaBtn) {
  el.sendAllMediaBtn.addEventListener("click", () => {
    if (!currentState || typeof currentState.tabId !== "number") return;
    el.sendAllMediaBtn.disabled = true;
    chrome.runtime.sendMessage(
      {
        type: "send_all_media",
        tabId: currentState.tabId,
        referrer: currentState.activeTabUrl || "",
        pageTitle: currentState.activeTabTitle || "",
      },
      () => {
        void chrome.runtime?.lastError;
        window.close();
      }
    );
  });
}

if (el.saveFileTypesBtn && el.fileTypesInput) {
  el.saveFileTypesBtn.addEventListener("click", () => {
    const val = el.fileTypesInput.value.trim();
    saveConfigPatch({ interceptExtensions: val }, () => {
      if (el.fileTypesSavedHint) {
        el.fileTypesSavedHint.hidden = false;
        setTimeout(() => {
          el.fileTypesSavedHint.hidden = true;
        }, 1600);
      }
    });
  });
}

if (el.downloadAllLinksBtn) {
  el.downloadAllLinksBtn.addEventListener("click", () => {
    if (!currentState || typeof currentState.tabId !== "number") return;
    el.downloadAllLinksBtn.disabled = true;
    el.downloadAllLinksBtn.textContent = t("scanningLinks");
    chrome.runtime.sendMessage(
      {
        type: "popup_download_all_links",
        tabId: currentState.tabId,
        pageUrl: currentState.activeTabUrl || "",
        pageTitle: currentState.activeTabTitle || "",
      },
      (res) => {
        void chrome.runtime?.lastError;
        if (res && res.ok) {
          window.close();
        } else {
          el.downloadAllLinksBtn.textContent = t("noLinksFound");
          setTimeout(() => {
            el.downloadAllLinksBtn.textContent = t("downloadAllLinks");
            el.downloadAllLinksBtn.disabled = false;
          }, 1500);
        }
      }
    );
  });
}

if (el.openHdmBtn) {
  el.openHdmBtn.addEventListener("click", () => {
    el.openHdmBtn.disabled = true;
    el.openHdmBtn.textContent = t("openingHdm");
    chrome.runtime.sendMessage({ type: "open_hdm_main" }, () => {
      void chrome.runtime?.lastError;
      window.close();
    });
  });
}

chrome.runtime.onMessage.addListener((msg) => {
  if (msg && msg.type === "hdm_state_changed") {
    if (currentState) {
      currentState.connectionState = msg.connectionState;
    }
    renderConnectionStatus(msg.connectionState);
  }
});

chrome.runtime.sendMessage({ type: "get_state" }, (state) => {
  if (state) {
    hydrateState(state);
  } else {
    const uiLang =
      chrome.i18n?.getUILanguage?.().toLowerCase().startsWith("vi") ? "vi" : "en";
    applyLanguage(uiLang);
    renderConnectionStatus("disconnected");
  }
});
