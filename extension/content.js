"use strict";

(() => {
  const reportedUrls = new Set();
  const dismissedVideos = new WeakSet();
  const videoBars = new Map(); // video -> { host, btn, closeBtn }
  let scanTimer = null;
  let rafId = null;

  const isVi =
    typeof navigator !== "undefined" &&
    (navigator.language || "").toLowerCase().startsWith("vi");

  const LABEL_DOWNLOAD = isVi ? "Tải video này (HDM)" : "Download this video";
  const LABEL_SENT = isVi ? "Đã gửi tới HDM ✓" : "Sent to HDM ✓";
  const LABEL_OFFLINE = isVi ? "Mở HDM để tải" : "Open HDM to download";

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

  function getDirectVideoUrl(video) {
    const candidates = [video.currentSrc, video.src];
    for (const srcEl of video.querySelectorAll("source")) {
      if (srcEl.src) candidates.push(srcEl.src);
    }
    for (const raw of candidates) {
      if (!raw || raw.startsWith("blob:") || raw.startsWith("data:")) continue;
      const resolved = resolveUrl(raw);
      if (isHttpUrl(resolved)) return resolved;
    }
    return null;
  }

  function createFloatingBar(video) {
    const host = document.createElement("div");
    host.className = "hdm-video-float-host";
    host.style.cssText =
      "position:fixed;z-index:2147483647;pointer-events:auto;display:none;";

    const shadow = host.attachShadow({ mode: "closed" });
    const style = document.createElement("style");
    style.textContent = `
      .bar {
        display: inline-flex;
        align-items: center;
        gap: 6px;
        height: 28px;
        padding: 0 8px 0 10px;
        border-radius: 5px;
        background: linear-gradient(180deg, #1b88e5 0%, #0e6ec2 100%);
        color: #ffffff;
        font: 600 12px/1 "Segoe UI", system-ui, -apple-system, sans-serif;
        box-shadow: 0 3px 12px rgba(0, 0, 0, 0.28);
        border: 1px solid rgba(255, 255, 255, 0.28);
        user-select: none;
        opacity: 0.94;
        transition: opacity 120ms ease, transform 120ms ease;
      }
      .bar:hover { opacity: 1; }
      .dl-btn {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        border: none;
        background: transparent;
        color: inherit;
        font: inherit;
        cursor: pointer;
        padding: 0;
      }
      .close-btn {
        border: none;
        background: rgba(255, 255, 255, 0.16);
        color: #ffffff;
        width: 18px;
        height: 18px;
        border-radius: 3px;
        cursor: pointer;
        font: 700 12px/1 sans-serif;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        padding: 0;
        margin-left: 2px;
      }
      .close-btn:hover { background: rgba(255, 255, 255, 0.3); }
    `;

    const bar = document.createElement("div");
    bar.className = "bar";

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "dl-btn";
    btn.textContent = `⬇ ${LABEL_DOWNLOAD}`;

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "close-btn";
    closeBtn.textContent = "×";
    closeBtn.title = "Hide";

    btn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      const directUrl = getDirectVideoUrl(video);
      const targetUrl = directUrl || window.location.href;
      const isMedia = !directUrl || /\.(m3u8|mpd)(\?|#|$)/i.test(directUrl);
      const title = (document.title || "video").replace(/[\\/:*?"<>|]+/g, "_").slice(0, 80);

      if (chrome.runtime && chrome.runtime.id) {
        chrome.runtime.sendMessage(
          {
            type: "send_download",
            url: targetUrl,
            filename: directUrl ? "" : `${title}.mp4`,
            referrer: window.location.href,
            isMedia,
          },
          (resp) => {
            if (chrome.runtime.lastError || (resp && resp.ok === false)) {
              btn.textContent = `⚠ ${LABEL_OFFLINE}`;
            } else {
              btn.textContent = LABEL_SENT;
            }
            setTimeout(() => {
              btn.textContent = `⬇ ${LABEL_DOWNLOAD}`;
            }, 2200);
          }
        );
      }
    });

    closeBtn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      dismissedVideos.add(video);
      removeFloatingBar(video);
    });

    bar.appendChild(btn);
    bar.appendChild(closeBtn);
    shadow.appendChild(style);
    shadow.appendChild(bar);
    (document.body || document.documentElement).appendChild(host);

    const entry = { host, btn, closeBtn };
    videoBars.set(video, entry);
    return entry;
  }

  function removeFloatingBar(video) {
    const entry = videoBars.get(video);
    if (!entry) return;
    entry.host.remove();
    videoBars.delete(video);
  }

  function updateFloatingBarPositions() {
    rafId = null;
    if (document.fullscreenElement) {
      for (const { host } of videoBars.values()) {
        host.style.display = "none";
      }
      return;
    }

    for (const [video, { host }] of videoBars.entries()) {
      if (!video.isConnected || dismissedVideos.has(video)) {
        removeFloatingBar(video);
        continue;
      }
      const rect = video.getBoundingClientRect();
      const visible =
        rect.width >= 240 &&
        rect.height >= 140 &&
        rect.bottom > 40 &&
        rect.top < window.innerHeight - 20 &&
        rect.right > 40 &&
        rect.left < window.innerWidth - 20;

      if (!visible) {
        host.style.display = "none";
        continue;
      }

      const barTop = Math.max(6, rect.top - 30);
      const barRight = Math.max(8, window.innerWidth - rect.right);
      host.style.top = `${Math.round(barTop)}px`;
      host.style.right = `${Math.round(barRight)}px`;
      host.style.display = "block";
    }
  }

  function schedulePositionUpdate() {
    if (rafId !== null) return;
    rafId = requestAnimationFrame(updateFloatingBarPositions);
  }

  function collectMediaElements() {
    const items = [];
    const mediaNodes = document.querySelectorAll("video, audio");

    for (const node of mediaNodes) {
      if (node.tagName === "VIDEO" && !dismissedVideos.has(node) && !videoBars.has(node)) {
        createFloatingBar(node);
      }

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

    schedulePositionUpdate();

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
    }, 500);
  }

  collectMediaElements();
  window.addEventListener("scroll", schedulePositionUpdate, { passive: true });
  window.addEventListener("resize", schedulePositionUpdate, { passive: true });
  document.addEventListener("fullscreenchange", schedulePositionUpdate);
  setInterval(schedulePositionUpdate, 1200);

  if (typeof MutationObserver !== "undefined" && document.documentElement) {
    const observer = new MutationObserver((mutations) => {
      for (const m of mutations) {
        if (m.type === "childList" && (m.addedNodes.length > 0 || m.removedNodes.length > 0)) {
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
