"use strict";

(() => {
  const reportedUrls = new Set();
  let scanTimer = null;

  function isHttpUrl(raw) {
    if (!raw || typeof raw !== "string") return false;
    try {
      const parsed = new URL(raw, window.location.href);
      return parsed.protocol === "http:" || parsed.protocol === "https:";
    } catch {
      return false;
    }
  }

  function resolveUrl(raw) {
    try {
      return new URL(raw, window.location.href).href;
    } catch {
      return "";
    }
  }

  function collectMediaElements() {
    const items = [];
    const mediaNodes = document.querySelectorAll("video, audio");

    for (const node of mediaNodes) {
      const tagKind = node.tagName === "AUDIO" ? "AUDIO" : "VIDEO";
      const candidates = [];

      if (node.currentSrc) candidates.push({ url: node.currentSrc, type: "" });
      if (node.src) candidates.push({ url: node.src, type: "" });

      const sources = node.querySelectorAll("source");
      for (const srcEl of sources) {
        if (srcEl.src) {
          candidates.push({ url: srcEl.src, type: srcEl.type || "" });
        }
      }

      for (const c of candidates) {
        const resolved = resolveUrl(c.url);
        if (!resolved || !isHttpUrl(resolved) || reportedUrls.has(resolved)) {
          continue;
        }
        reportedUrls.add(resolved);

        let kind = tagKind;
        if (/\.m3u8(\?|#|$)/i.test(resolved)) kind = "HLS";
        else if (/\.mpd(\?|#|$)/i.test(resolved)) kind = "DASH";

        items.push({
          url: resolved,
          kind,
          mimeType: c.type || "",
          filename: document.title ? `${document.title.slice(0, 80)}` : "",
        });
      }
    }

    if (items.length > 0 && chrome.runtime && chrome.runtime.id) {
      chrome.runtime
        .sendMessage({
          type: "content_media_detected",
          items,
        })
        .catch(() => {
          // Background service worker may be temporarily unavailable
        });
    }
  }

  function scheduleScan() {
    if (scanTimer) return;
    scanTimer = setTimeout(() => {
      scanTimer = null;
      collectMediaElements();
    }, 600);
  }

  // Initial scan
  collectMediaElements();

  // Lightweight observer for dynamically injected players
  if (typeof MutationObserver !== "undefined" && document.documentElement) {
    const observer = new MutationObserver((mutations) => {
      for (const m of mutations) {
        if (m.type === "childList" && m.addedNodes.length > 0) {
          scheduleScan();
          return;
        }
        if (
          m.type === "attributes" &&
          (m.target.tagName === "VIDEO" ||
            m.target.tagName === "AUDIO" ||
            m.target.tagName === "SOURCE")
        ) {
          scheduleScan();
          return;
        }
      }
    });

    observer.observe(document.documentElement, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["src"],
    });
  }
})();
