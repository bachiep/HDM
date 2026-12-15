"use strict";

const I18N = {
  en: {
    subtitle: "Hyper Download Manager",
    statusConnected: "HDM Connected",
    statusConnecting: "Connecting...",
    statusDisconnected: "HDM Offline",
    statusConnectedBadge: "Connected",
    statusConnectingBadge: "Connecting",
    statusOfflineBadge: "Offline",
    autoInterceptTitle: "Auto-intercept downloads",
    showVideoButtonTitle: "Show video download button on hover",
    openHdm: "Open HDM",
    openingHdm: "Opening HDM...",
  },
  vi: {
    subtitle: "Trình Tải Nhanh Siêu Tốc",
    statusConnected: "Đã kết nối HDM",
    statusConnecting: "Đang kết nối...",
    statusDisconnected: "HDM ngoại tuyến",
    statusConnectedBadge: "Đã kết nối",
    statusConnectingBadge: "Đang nối",
    statusOfflineBadge: "Ngoại tuyến",
    autoInterceptTitle: "Tự động bắt liên kết tải",
    showVideoButtonTitle: "Hiện nút tải video khi di chuột",
    openHdm: "Mở HDM",
    openingHdm: "Đang mở HDM...",
  },
};

let currentLang = "en";
let currentState = null;

const el = {
  langEnBtn: document.getElementById("langEnBtn"),
  langViBtn: document.getElementById("langViBtn"),
  statusDot: document.getElementById("statusDot"),
  statusLabel: document.getElementById("statusLabel"),
  statusBadge: document.getElementById("statusBadge"),
  autoInterceptToggle: document.getElementById("autoInterceptToggle"),
  showVideoButtonToggle: document.getElementById("showVideoButtonToggle"),
  openHdmBtn: document.getElementById("openHdmBtn"),
};

function t(key) {
  return (I18N[currentLang] && I18N[currentLang][key]) || I18N.en[key] || key;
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
  let badge = t("statusOfflineBadge");
  if (normalized === "connected") {
    label = t("statusConnected");
    badge = t("statusConnectedBadge");
  } else if (normalized === "connecting") {
    label = t("statusConnecting");
    badge = t("statusConnectingBadge");
  }

  if (el.statusLabel) el.statusLabel.textContent = label;
  if (el.statusBadge) {
    el.statusBadge.textContent = badge;
    el.statusBadge.className = `status-badge ${normalized}`;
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

  applyLanguage(cfg.language || "en");
  renderConnectionStatus(state.connectionState);
}

function saveConfigPatch(patch) {
  chrome.runtime.sendMessage({ type: "update_config", config: patch }, (res) => {
    if (res && res.ok) {
      if (currentState) {
        currentState.config = res.config;
        currentState.connectionState = res.connectionState;
      }
      renderConnectionStatus(res.connectionState);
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
