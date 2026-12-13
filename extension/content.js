"use strict";

(() => {
  // Clean up any stale floating icons left from a previous extension reload (prevents overlap)
  document.querySelectorAll(".hdm-video-float-host").forEach((el) => el.remove());

  const reportedUrls = new Set();
  const dismissedVideos = new WeakSet();
  const videoBars = new Map(); // video -> { host, btn, badge }
  let scanTimer = null;
  let rafId = null;

  const iconUrl =
    chrome.runtime && chrome.runtime.id
      ? chrome.runtime.getURL("icons/icon32.png")
      : "";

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

  function createFloatingIcon(video) {
    const host = document.createElement("div");
    host.className = "hdm-video-float-host";
    host.style.cssText =
      "position:fixed;z-index:2147483647;pointer-events:auto;display:none;";

    const shadow = host.attachShadow({ mode: "closed" });
    const style = document.createElement("style");
    style.textContent = `
      .wrap {
        position: relative;
        display: inline-flex;
        align-items: center;
      }
      .dl-btn {
        width: 30px;
        height: 30px;
        border-radius: 7px;
        border: 1px solid rgba(255, 255, 255, 0.28);
        background: rgba(15, 23, 42, 0.78);
        backdrop-filter: blur(8px);
        box-shadow: 0 3px 10px rgba(0, 0, 0, 0.32);
        display: inline-flex;
        align-items: center;
        justify-content: center;
        cursor: pointer;
        padding: 0;
        opacity: 0.9;
        transition: transform 120ms ease, opacity 120ms ease, background 120ms ease;
      }
      .dl-btn:hover {
        opacity: 1;
        transform: scale(1.06);
        background: rgba(14, 110, 194, 0.92);
      }
      .dl-btn img {
        width: 20px;
        height: 20px;
        display: block;
        pointer-events: none;
      }
      .badge {
        position: absolute;
        bottom: -4px;
        right: -4px;
        min-width: 14px;
        height: 14px;
        border-radius: 99px;
        font: 700 10px/14px system-ui, sans-serif;
        text-align: center;
        color: #fff;
        display: none;
        pointer-events: none;
      }
      .badge.ok { display: block; background: #16a34a; }
      .badge.err { display: block; background: #d97706; }
      .close-btn {
        position: absolute;
        top: -6px;
        right: -6px;
        width: 15px;
        height: 15px;
        border-radius: 50%;
        border: none;
        background: rgba(15, 23, 42, 0.88);
        color: #fff;
        font: 700 10px/15px sans-serif;
        cursor: pointer;
        padding: 0;
        display: none;
        align-items: center;
        justify-content: center;
      }
      .wrap:hover .close-btn { display: inline-flex; }
      .close-btn:hover { background: #dc2626; }
    `;

    const wrap = document.createElement("div");
    wrap.className = "wrap";

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "dl-btn";
    btn.title = "Download with HDM";

    if (iconUrl) {
      const img = document.createElement("img");
      img.src = iconUrl;
      img.alt = "HDM";
      btn.appendChild(img);
    } else {
      btn.textContent = "⬇";
      btn.style.color = "#fff";
    }

    const badge = document.createElement("span");
    badge.className = "badge";

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "close-btn";
    closeBtn.textContent = "×";
    closeBtn.title = "Hide";

    btn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      const directUrl = getDirectVideoUrl(video);
      const title = (document.title || "video")
        .replace(/[\\/:*?"<>|]+/g, "_")
        .slice(0, 80);

      if (chrome.runtime && chrome.runtime.id) {
        chrome.runtime.sendMessage(
          {
            type: "download_best_video",
            directUrl: directUrl || "",
            pageUrl: window.location.href,
            filename: `${title}.mp4`,
          },
          (resp) => {
            if (chrome.runtime.lastError || (resp && resp.ok === false)) {
              badge.className = "badge err";
              badge.textContent = "!";
            } else {
              badge.className = "badge ok";
              badge.textContent = "✓";
            }
            setTimeout(() => {
              badge.className = "badge";
              badge.textContent = "";
            }, 2200);
          }
        );
      }
    });

    closeBtn.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      dismissedVideos.add(video);
      removeFloatingIcon(video);
    });

    wrap.appendChild(btn);
    wrap.appendChild(badge);
    wrap.appendChild(closeBtn);
    shadow.appendChild(style);
    shadow.appendChild(wrap);
    (document.body || document.documentElement).appendChild(host);

    const entry = { host, btn, badge };
    videoBars.set(video, entry);
    return entry;
  }

  function removeFloatingIcon(video) {
    const entry = videoBars.get(video);
    if (!entry) return;
    entry.host.remove();
    videoBars.delete(video);
  }

  function updateFloatingPositions() {
    rafId = null;
    if (document.fullscreenElement) {
      for (const { host } of videoBars.values()) {
        host.style.display = "none";
      }
      return;
    }

    const placedSpots = [];

    for (const [video, { host }] of videoBars.entries()) {
      if (!video.isConnected || dismissedVideos.has(video)) {
        removeFloatingIcon(video);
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

      const top = Math.round(Math.max(8, rect.top + 8));
      const right = Math.round(Math.max(8, window.innerWidth - rect.right + 8));

      // Never stack two icons on top of each other if a page has overlapping <video> nodes
      const overlaps = placedSpots.some(
        (p) => Math.abs(p.top - top) < 34 && Math.abs(p.right - right) < 34
      );
      if (overlaps) {
        host.style.display = "none";
        continue;
      }

      placedSpots.push({ top, right });
      host.style.top = `${top}px`;
      host.style.right = `${right}px`;
      host.style.display = "block";
    }
  }

  function schedulePositionUpdate() {
    if (rafId !== null) return;
    rafId = requestAnimationFrame(updateFloatingPositions);
  }

  function collectMediaElements() {
    const items = [];
    const mediaNodes = document.querySelectorAll("video, audio");

    for (const node of mediaNodes) {
      if (node.tagName === "VIDEO" && !dismissedVideos.has(node) && !videoBars.has(node)) {
        createFloatingIcon(node);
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
        .catch(() => {});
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
