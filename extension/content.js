"use strict";

(() => {
  // Clean up any stale floating icons left from a previous extension reload (prevents overlap)
  document.querySelectorAll(".hdm-video-float-host").forEach((el) => el.remove());

  const reportedUrls = new Set();
  let dismissedVideos = new WeakSet();
  let lastPageHref = window.location.href;
  const videoBars = new Map(); // video -> { host, btn, badge, hovered, btnHovered, visible, hideTimer, fadeTimer }
  const HIDE_DELAY_MS = 1500;
  let scanTimer = null;
  let rafId = null;
  let posIntervalId = null;
  let cachedTabHasSniffedMedia = false;
  let cachedTabStreams = [];
  let showVideoButton = true;

  if (typeof chrome !== "undefined" && chrome.storage && chrome.storage.local) {
    try {
      chrome.storage.local.get("showVideoButton", (res) => {
        if (!chrome.runtime?.lastError && res && res.showVideoButton !== undefined) {
          showVideoButton = res.showVideoButton !== false;
          if (!showVideoButton) {
            hideAllFloatingIcons();
          }
        }
      });
    } catch {
      // ignore
    }
    if (chrome.storage.onChanged) {
      chrome.storage.onChanged.addListener((changes, areaName) => {
        if (areaName === "local" && changes.showVideoButton) {
          showVideoButton = changes.showVideoButton.newValue !== false;
          if (!showVideoButton) {
            hideAllFloatingIcons();
          }
        }
      });
    }
  }

  function handleAltBypassEvent(e) {
    if (!e || e.isTrusted === false) return;
    if (
      e.altKey &&
      typeof chrome !== "undefined" &&
      chrome.runtime &&
      chrome.runtime.id
    ) {
      chrome.runtime.sendMessage({ type: "alt_bypass" }).catch(() => {});
    }
  }

  const iconUrl =
    typeof chrome !== "undefined" && chrome.runtime && chrome.runtime.id
      ? chrome.runtime.getURL("icons/icon48.png")
      : "";

  const KNOWN_VIDEO_SITE_REGEX =
    /(^|\.)(youtube\.com|youtu\.be|facebook\.com|fb\.watch|tiktok\.com|douyin\.com|iesdouyin\.com|vimeo\.com|bilibili\.com|b23\.tv|twitch\.tv|instagram\.com|x\.com|twitter\.com|dailymotion\.com|dai\.ly|reddit\.com|v\.redd\.it|soundcloud\.com|vk\.com|ok\.ru|wetv\.vip|v\.qq\.com|pinterest\.com|threads\.net|xiaohongshu\.com|xhslink\.com)$/i;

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

  function sanitizeTitle(raw) {
    return String(raw || "video")
      .replace(/\s+/g, " ")
      .replace(/[\\/:*?"<>|]+/g, "_")
      .trim()
      .slice(0, 100);
  }

  function cleanDocumentTitle() {
    const raw = (document.title || "video")
      .replace(/^\(\d+\)\s*/, "")
      .replace(/\s*-\s*YouTube$/i, "")
      .replace(/\s*\|\s*Facebook$/i, "")
      .trim();
    return sanitizeTitle(raw || "video");
  }

  function getDirectVideoUrl(video) {
    if (!video) return null;
    const candidates = [video.currentSrc, video.src];
    if (typeof video.querySelectorAll === "function") {
      for (const srcEl of video.querySelectorAll("source")) {
        if (srcEl.src) candidates.push(srcEl.src);
      }
    }
    for (const raw of candidates) {
      if (!raw || raw.startsWith("blob:") || raw.startsWith("data:")) continue;
      const resolved = resolveUrl(raw);
      if (isHttpUrl(resolved)) return resolved;
    }
    return null;
  }

  function isKnownVideoSite(hostname) {
    return KNOWN_VIDEO_SITE_REGEX.test(String(hostname || "").toLowerCase());
  }

  function isBareHomepageUrl(rawUrl) {
    try {
      const u = new URL(rawUrl);
      const path = u.pathname || "/";
      if (isKnownVideoSite(u.hostname)) {
        const hasVideoParam = Boolean(
          u.searchParams.get("v") ||
            u.searchParams.get("list") ||
            u.searchParams.get("modal_id")
        );
        return (path === "/" || path === "") && !hasVideoParam;
      }
      return false;
    } catch {
      return true;
    }
  }

  function findNearestLink(videoEl, selectors) {
    if (!videoEl) return null;
    const card =
      typeof videoEl.closest === "function"
        ? videoEl.closest(
            [
              "ytd-video-preview",
              "ytd-rich-item-renderer",
              "ytd-video-renderer",
              "ytd-compact-video-renderer",
              "ytd-reel-item-renderer",
              "ytd-grid-video-renderer",
              "ytm-video-with-context-renderer",
              "ytm-rich-item-renderer",
              '[role="article"]',
              "article",
              "[data-pagelet]",
            ].join(", ")
          )
        : null;

    const scopes = [];
    if (card) scopes.push(card);
    let parent = videoEl.parentElement;
    for (let i = 0; i < 6 && parent; i += 1) {
      if (!scopes.includes(parent)) scopes.push(parent);
      parent = parent.parentElement;
    }

    for (const scope of scopes) {
      if (typeof scope.querySelector !== "function") continue;
      for (const sel of selectors) {
        const anchor = scope.querySelector(sel);
        if (anchor) {
          const href = anchor.getAttribute("href") || anchor.href || "";
          const resolved = resolveUrl(href);
          if (isHttpUrl(resolved) && !isBareHomepageUrl(resolved)) {
            const titleEl = scope.querySelector("#video-title, [id='video-title'], h3, h2");
            const title =
              (titleEl && titleEl.textContent) ||
              anchor.getAttribute("aria-label") ||
              anchor.getAttribute("title") ||
              anchor.textContent ||
              "";
            return { url: resolved, title: sanitizeTitle(title || "video"), container: scope };
          }
        }
      }
    }
    return null;
  }

  function resolveRealVideoTarget(videoEl, hasSniffedStream = cachedTabHasSniffedMedia) {
    let loc;
    try {
      loc = new URL(window.location.href);
    } catch {
      return null;
    }

    const host = loc.hostname.toLowerCase();
    const path = loc.pathname || "/";

    // 1. YouTube (/watch, /shorts, /live, /embed, /playlist?list=...)
    if (
      host.endsWith("youtube.com") ||
      host.endsWith("youtube-nocookie.com") ||
      host === "youtu.be"
    ) {
      const embedMatch = path.match(/^\/embed\/([A-Za-z0-9_-]{6,32})/);
      if (embedMatch) {
        return {
          url: `https://www.youtube.com/watch?v=${embedMatch[1]}`,
          title: cleanDocumentTitle(),
          isMedia: true,
        };
      }
      if (
        (path === "/watch" && loc.searchParams.get("v")) ||
        path.startsWith("/shorts/") ||
        path.startsWith("/live/") ||
        (path === "/playlist" && loc.searchParams.get("list")) ||
        (host === "youtu.be" && path.length > 1)
      ) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, [
        'a[href*="/watch?v="]',
        'a[href*="/shorts/"]',
        'a[href*="/live/"]',
        'a[href*="/playlist?list="]',
      ]);
      if (match) {
        return { url: match.url, title: match.title, isMedia: true };
      }
      return null;
    }

    // 2. Facebook
    if (host.endsWith("facebook.com") || host === "fb.watch") {
      if (
        (path.startsWith("/watch") && loc.searchParams.get("v")) ||
        path.startsWith("/reel/") ||
        path.includes("/videos/") ||
        (host === "fb.watch" && path.length > 1)
      ) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, [
        'a[href*="/watch/?v="]',
        'a[href*="/watch?v="]',
        'a[href*="/reel/"]',
        'a[href*="/videos/"]',
        'a[href*="fb.watch/"]',
      ]);
      if (match) {
        return { url: match.url, title: match.title, isMedia: true };
      }
      return null;
    }

    // 3. Other popular video platforms (never fall back to root '/')
    if (host.endsWith("tiktok.com")) {
      if (/\/@[^/]+\/video\/\d+/.test(path) || /^\/t\/[A-Za-z0-9]+/.test(path)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/video/"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("douyin.com") || host.endsWith("iesdouyin.com")) {
      const modalId = loc.searchParams.get("modal_id");
      if (/\/(video|note)\/\d+/.test(path) || modalId) {
        const target = modalId
          ? `https://www.douyin.com/video/${encodeURIComponent(modalId)}`
          : loc.href;
        return { url: target, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/video/"]', 'a[href*="/note/"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("vimeo.com")) {
      const playerEmbed = path.match(/^\/video\/(\d+)/);
      if (playerEmbed) {
        return {
          url: `https://vimeo.com/${playerEmbed[1]}`,
          title: cleanDocumentTitle(),
          isMedia: true,
        };
      }
      if (/^\/\d+/.test(path) || /\/videos\/\d+/.test(path)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href^="/"]']);
      if (match && /^https?:\/\/[^/]*vimeo\.com\/\d+/.test(match.url)) {
        return { url: match.url, title: match.title, isMedia: true };
      }
      return null;
    }

    if (host.endsWith("bilibili.com") || host === "b23.tv") {
      if (/\/video\/(BV|av)/i.test(path) || /\/bangumi\/play\//.test(path) || (host === "b23.tv" && path.length > 1)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/video/BV"]', 'a[href*="/video/av"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("twitch.tv")) {
      if (/\/videos\/\d+/.test(path) || /\/clip\//.test(path)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/videos/"]', 'a[href*="/clip/"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("instagram.com")) {
      if (/^\/(reel|reels|p|tv|stories)\//.test(path)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, [
        'a[href*="/reel/"]',
        'a[href*="/reels/"]',
        'a[href*="/p/"]',
        'a[href*="/stories/"]',
      ]);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("x.com") || host.endsWith("twitter.com")) {
      if (/\/status\/\d+/.test(path)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/status/"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("dailymotion.com") || host === "dai.ly") {
      if (/\/video\/[A-Za-z0-9]+/.test(path) || (host === "dai.ly" && path.length > 1)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/video/"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("vk.com") || host.endsWith("ok.ru")) {
      if (/\/(video|clip|videoembed)/.test(path)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/video"]', 'a[href*="/clip"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("reddit.com") || host === "v.redd.it") {
      if (/\/comments\//.test(path) || host === "v.redd.it") {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/comments/"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("xiaohongshu.com") || host === "xhslink.com") {
      if (/\/(explore|discovery\/item)\//.test(path) || (host === "xhslink.com" && path.length > 1)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/explore/"]', 'a[href*="/discovery/item/"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    if (host.endsWith("threads.net")) {
      if (/\/post\//.test(path)) {
        return { url: loc.href, title: cleanDocumentTitle(), isMedia: true };
      }
      const match = findNearestLink(videoEl, ['a[href*="/post/"]']);
      return match ? { url: match.url, title: match.title, isMedia: true } : null;
    }

    // 4. Generic HTML5 pages: direct non-blob http(s) src OR sniffed stream on tab
    const directUrl = getDirectVideoUrl(videoEl);
    if (directUrl) {
      return {
        url: directUrl,
        title: cleanDocumentTitle(),
        isMedia: /\.(m3u8|mpd)(\?|#|$)/i.test(directUrl),
      };
    }

    if (hasSniffedStream && !isBareHomepageUrl(loc.href)) {
      return { url: null, title: cleanDocumentTitle(), isMedia: true, useSniffed: true };
    }

    return null;
  }

  function clearEntryTimers(entry) {
    if (!entry) return;
    if (entry.hideTimer) {
      clearTimeout(entry.hideTimer);
      entry.hideTimer = null;
    }
    if (entry.fadeTimer) {
      clearTimeout(entry.fadeTimer);
      entry.fadeTimer = null;
    }
  }

  function hideEntryImmediate(entry) {
    if (!entry) return;
    clearEntryTimers(entry);
    entry.hovered = false;
    entry.btnHovered = false;
    entry.menuOpen = false;
    if (entry.streamMenu) {
      entry.streamMenu.style.display = "none";
    }
    entry.visible = false;
    entry.host.style.opacity = "0";
    entry.host.style.display = "none";
  }

  function hideAllFloatingIcons() {
    for (const entry of videoBars.values()) {
      hideEntryImmediate(entry);
    }
  }

  function computeVideoHostPosition(video) {
    const rect = video.getBoundingClientRect();
    const visible =
      rect.width >= 200 &&
      rect.height >= 120 &&
      rect.bottom > 40 &&
      rect.top < window.innerHeight - 20 &&
      rect.right > 40 &&
      rect.left < window.innerWidth - 20;
    if (!visible) return null;
    return {
      top: Math.round(Math.max(8, rect.top + 8)),
      right: Math.round(Math.max(8, window.innerWidth - rect.right + 8)),
      rect,
    };
  }

  function stopPositionHeartbeat() {
    if (posIntervalId !== null) {
      clearInterval(posIntervalId);
      posIntervalId = null;
    }
  }

  function ensurePositionHeartbeat() {
    if (posIntervalId !== null || document.hidden) return;
    let anyVisible = false;
    for (const entry of videoBars.values()) {
      if (entry.visible || entry.hovered || entry.btnHovered || entry.menuOpen) {
        anyVisible = true;
        break;
      }
    }
    if (!anyVisible) return;
    posIntervalId = setInterval(() => {
      if (document.hidden || videoBars.size === 0) {
        stopPositionHeartbeat();
        return;
      }
      schedulePositionUpdate();
    }, 1200);
  }

  function showFloatingIcon(video, entry) {
    if (!entry) return;
    if (
      !showVideoButton ||
      document.fullscreenElement ||
      !video.isConnected ||
      dismissedVideos.has(video)
    ) {
      hideEntryImmediate(entry);
      return;
    }
    const target = resolveRealVideoTarget(video, cachedTabHasSniffedMedia);
    const pos = computeVideoHostPosition(video);
    if (!target || !pos) {
      hideEntryImmediate(entry);
      return;
    }
    clearEntryTimers(entry);
    if (entry.chevronBtn) {
      let showChevron = cachedTabStreams.length > 0 || cachedTabHasSniffedMedia;
      if (!showChevron) {
        try {
          showChevron = isKnownVideoSite(new URL(window.location.href).hostname);
        } catch {
          showChevron = false;
        }
      }
      entry.chevronBtn.style.display = showChevron ? "inline-flex" : "none";
    }
    entry.host.style.top = `${pos.top}px`;
    entry.host.style.right = `${pos.right}px`;
    entry.host.style.display = "block";
    entry.host.style.opacity = "1";
    entry.visible = true;
    ensurePositionHeartbeat();
  }

  function scheduleHideFloatingIcon(video, entry) {
    if (!entry || entry.hovered || entry.btnHovered || entry.menuOpen) return;
    clearEntryTimers(entry);
    entry.hideTimer = setTimeout(() => {
      entry.hideTimer = null;
      if (entry.hovered || entry.btnHovered || entry.menuOpen) return;
      entry.host.style.opacity = "0";
      entry.fadeTimer = setTimeout(() => {
        entry.fadeTimer = null;
        if (!entry.hovered && !entry.btnHovered && !entry.menuOpen) {
          entry.visible = false;
          entry.host.style.display = "none";
        }
      }, 200);
    }, HIDE_DELAY_MS);
  }

  function formatStreamSize(bytes) {
    if (typeof bytes !== "number" || bytes <= 0) return "";
    const units = ["B", "KB", "MB", "GB"];
    let idx = 0;
    let val = bytes;
    while (val >= 1024 && idx < units.length - 1) {
      val /= 1024;
      idx += 1;
    }
    return `${val.toFixed(idx === 0 ? 0 : 1)} ${units[idx]}`;
  }

  function createFloatingIcon(video) {
    const host = document.createElement("div");
    host.className = "hdm-video-float-host";
    host.style.cssText =
      "position:fixed;z-index:2147483647;pointer-events:auto;display:none;opacity:0;transition:opacity 180ms ease;";

    const shadow = host.attachShadow({ mode: "closed" });
    const style = document.createElement("style");
    style.textContent = `
      .wrap {
        position: relative;
        display: inline-flex;
        align-items: center;
        gap: 2px;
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
      .dl-btn:hover, .chevron-btn:hover {
        opacity: 1;
        transform: scale(1.06);
        background: rgba(14, 110, 194, 0.92);
      }
      .chevron-btn {
        width: 18px;
        height: 30px;
        border-radius: 6px;
        border: 1px solid rgba(255, 255, 255, 0.24);
        background: rgba(15, 23, 42, 0.78);
        backdrop-filter: blur(8px);
        box-shadow: 0 3px 10px rgba(0, 0, 0, 0.32);
        color: #e2e8f0;
        font: 700 10px/1 system-ui, sans-serif;
        display: none;
        align-items: center;
        justify-content: center;
        cursor: pointer;
        padding: 0;
        opacity: 0.9;
        transition: transform 120ms ease, opacity 120ms ease, background 120ms ease;
      }
      .stream-menu {
        position: absolute;
        top: 34px;
        right: 0;
        min-width: 220px;
        max-width: 290px;
        max-height: 240px;
        overflow-y: auto;
        border-radius: 9px;
        border: 1px solid rgba(255, 255, 255, 0.2);
        background: rgba(15, 23, 42, 0.94);
        backdrop-filter: blur(12px);
        box-shadow: 0 10px 26px rgba(0, 0, 0, 0.45);
        padding: 4px;
        display: none;
        flex-direction: column;
        gap: 2px;
        z-index: 2147483647;
      }
      .stream-item {
        width: 100%;
        border: none;
        background: transparent;
        color: #f8fafc;
        font: 500 11.5px/1.35 system-ui, sans-serif;
        text-align: left;
        padding: 6px 8px;
        border-radius: 6px;
        cursor: pointer;
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
      }
      .stream-item:hover {
        background: rgba(14, 165, 233, 0.25);
      }
      .stream-item.divider {
        border-top: 1px solid rgba(255, 255, 255, 0.12);
        margin-top: 2px;
        padding-top: 7px;
        color: #7dd3fc;
      }
      .stream-size {
        font-size: 10.5px;
        color: #94a3b8;
        flex-shrink: 0;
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

    const chevronBtn = document.createElement("button");
    chevronBtn.type = "button";
    chevronBtn.className = "chevron-btn";
    chevronBtn.textContent = "▾";
    chevronBtn.title = "Select stream / quality";

    const streamMenu = document.createElement("div");
    streamMenu.className = "stream-menu";

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "close-btn";
    closeBtn.textContent = "×";
    closeBtn.title = "Hide";

    const triggerDownloadFeedback = (resp) => {
      if ((typeof chrome !== "undefined" && chrome.runtime?.lastError) || (resp && resp.ok === false)) {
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
    };

    const populateStreamMenu = (streams) => {
      streamMenu.textContent = "";
      const list = Array.isArray(streams) ? streams : [];
      for (const s of list) {
        const itemBtn = document.createElement("button");
        itemBtn.type = "button";
        itemBtn.className = "stream-item";

        const labelSpan = document.createElement("span");
        labelSpan.textContent = s.label || (s.isManifest ? "Stream" : "Video");
        itemBtn.appendChild(labelSpan);

        const sizeStr = formatStreamSize(s.size);
        if (sizeStr) {
          const sizeSpan = document.createElement("span");
          sizeSpan.className = "stream-size";
          sizeSpan.textContent = sizeStr;
          itemBtn.appendChild(sizeSpan);
        }

        itemBtn.addEventListener("click", (ev) => {
          if (ev && ev.isTrusted === false) return;
          ev.preventDefault();
          ev.stopPropagation();
          entry.menuOpen = false;
          streamMenu.style.display = "none";

          const target = resolveRealVideoTarget(video, cachedTabHasSniffedMedia);
          const baseTitle = (target && target.title) || cleanDocumentTitle() || "video";
          const ext = s.contentType && s.contentType.includes("webm") ? "webm" : "mp4";
          if (typeof chrome !== "undefined" && chrome.runtime && chrome.runtime.id) {
            chrome.runtime.sendMessage(
              {
                type: "download_best_video",
                resolvedUrl: s.url,
                pageUrl: window.location.href,
                filename: `${baseTitle}.${ext}`,
                isMedia: Boolean(s.isManifest),
              },
              triggerDownloadFeedback
            );
          }
        });
        streamMenu.appendChild(itemBtn);
      }

      const otherBtn = document.createElement("button");
      otherBtn.type = "button";
      otherBtn.className = list.length > 0 ? "stream-item divider" : "stream-item";
      otherBtn.textContent = "Other Qualities...";
      otherBtn.addEventListener("click", (ev) => {
        if (ev && ev.isTrusted === false) return;
        ev.preventDefault();
        ev.stopPropagation();
        entry.menuOpen = false;
        streamMenu.style.display = "none";

        const target = resolveRealVideoTarget(video, cachedTabHasSniffedMedia);
        const targetUrl = (target && target.url) || (!isBareHomepageUrl(window.location.href) ? window.location.href : "");
        if (!targetUrl) {
          triggerDownloadFeedback({ ok: false });
          return;
        }
        const filename = `${(target && target.title) || cleanDocumentTitle() || "video"}.mp4`;
        if (typeof chrome !== "undefined" && chrome.runtime && chrome.runtime.id) {
          chrome.runtime.sendMessage(
            {
              type: "download_best_video",
              resolvedUrl: targetUrl,
              pageUrl: window.location.href,
              filename,
              isMedia: true,
            },
            triggerDownloadFeedback
          );
        }
      });
      streamMenu.appendChild(otherBtn);
    };

    btn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      e.preventDefault();
      e.stopPropagation();

      const target = resolveRealVideoTarget(video, cachedTabHasSniffedMedia);
      if (!target) {
        badge.className = "badge err";
        badge.textContent = "!";
        setTimeout(() => {
          badge.className = "badge";
          badge.textContent = "";
        }, 1800);
        return;
      }

      const filename = `${target.title || "video"}.mp4`;
      // Instant 0ms visual feedback on click (like IDM)
      badge.className = "badge ok";
      badge.textContent = "…";
      if (typeof chrome !== "undefined" && chrome.runtime && chrome.runtime.id) {
        chrome.runtime.sendMessage(
          {
            type: "download_best_video",
            resolvedUrl: target.url || "",
            directUrl: target.useSniffed ? "" : target.url || "",
            pageUrl: window.location.href,
            filename,
            isMedia: Boolean(target.isMedia),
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

    chevronBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      e.preventDefault();
      e.stopPropagation();

      if (entry.menuOpen) {
        entry.menuOpen = false;
        streamMenu.style.display = "none";
        return;
      }

      entry.menuOpen = true;
      populateStreamMenu(cachedTabStreams);
      streamMenu.style.display = "flex";

      if (typeof chrome !== "undefined" && chrome.runtime && chrome.runtime.id) {
        chrome.runtime.sendMessage({ type: "get_tab_media_list" }, (resp) => {
          if (!chrome.runtime.lastError && resp && resp.ok && Array.isArray(resp.streams)) {
            cachedTabStreams = resp.streams;
            if (entry.menuOpen) {
              populateStreamMenu(cachedTabStreams);
            }
          }
        });
      }
    });

    closeBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
      e.preventDefault();
      e.stopPropagation();
      dismissedVideos.add(video);
      removeFloatingIcon(video);
    });

    wrap.appendChild(btn);
    wrap.appendChild(chevronBtn);
    wrap.appendChild(badge);
    wrap.appendChild(closeBtn);
    wrap.appendChild(streamMenu);
    shadow.appendChild(style);
    shadow.appendChild(wrap);
    (document.body || document.documentElement).appendChild(host);

    const entry = {
      host,
      btn,
      chevronBtn,
      streamMenu,
      badge,
      hovered: false,
      btnHovered: false,
      menuOpen: false,
      visible: false,
      hideTimer: null,
      fadeTimer: null,
    };
    host.addEventListener("pointerenter", () => {
      entry.btnHovered = true;
      showFloatingIcon(video, entry);
    });
    host.addEventListener("pointerleave", () => {
      entry.btnHovered = false;
      if (!entry.hovered) {
        scheduleHideFloatingIcon(video, entry);
      }
    });
    // IDM behavior: reveal the download button automatically as soon as a video starts playing
    const onVideoPlayReveal = () => {
      if (!dismissedVideos.has(video) && showVideoButton && !document.fullscreenElement) {
        showFloatingIcon(video, entry);
        scheduleHideFloatingIcon(video, entry);
      }
    };
    video.addEventListener("playing", onVideoPlayReveal, { passive: true });
    videoBars.set(video, entry);
    return entry;
  }

  function removeFloatingIcon(video) {
    const entry = videoBars.get(video);
    if (!entry) return;
    clearEntryTimers(entry);
    entry.host.remove();
    videoBars.delete(video);
  }

  function handlePointerMove(e) {
    if (videoBars.size === 0) return;
    if (!showVideoButton || document.fullscreenElement) {
      hideAllFloatingIcons();
      return;
    }
    if (!e || typeof e.clientX !== "number" || typeof e.clientY !== "number") return;
    const x = e.clientX;
    const y = e.clientY;

    for (const [video, entry] of videoBars.entries()) {
      if (!video.isConnected || dismissedVideos.has(video)) {
        removeFloatingIcon(video);
        continue;
      }

      const rect = video.getBoundingClientRect();
      const inVideoRect =
        rect.width >= 200 &&
        rect.height >= 120 &&
        x >= rect.left &&
        x <= rect.right &&
        y >= rect.top &&
        y <= rect.bottom;

      if (inVideoRect) {
        entry.hovered = true;
        showFloatingIcon(video, entry);
      } else if (entry.hovered) {
        entry.hovered = false;
        if (!entry.btnHovered) {
          scheduleHideFloatingIcon(video, entry);
        }
      }
    }
  }

  function checkSpaNavigation() {
    if (window.location.href !== lastPageHref) {
      lastPageHref = window.location.href;
      dismissedVideos = new WeakSet();
      reportedUrls.clear();
      hideAllFloatingIcons();
      scheduleScan();
    }
  }

  function updateFloatingPositions() {
    rafId = null;
    checkSpaNavigation();
    if (!showVideoButton || document.fullscreenElement) {
      hideAllFloatingIcons();
      return;
    }

    const placedSpots = [];

    for (const [video, entry] of videoBars.entries()) {
      if (!video.isConnected || dismissedVideos.has(video)) {
        removeFloatingIcon(video);
        continue;
      }

      if (!entry.visible && !entry.hovered && !entry.btnHovered) {
        entry.host.style.opacity = "0";
        entry.host.style.display = "none";
        continue;
      }

      const target = resolveRealVideoTarget(video, cachedTabHasSniffedMedia);
      if (!target) {
        hideEntryImmediate(entry);
        continue;
      }

      const pos = computeVideoHostPosition(video);
      if (!pos) {
        hideEntryImmediate(entry);
        continue;
      }

      // Never stack two icons on top of each other if a page has overlapping <video> nodes
      const overlaps = placedSpots.some(
        (p) => Math.abs(p.top - pos.top) < 34 && Math.abs(p.right - pos.right) < 34
      );
      if (overlaps) {
        hideEntryImmediate(entry);
        continue;
      }

      placedSpots.push({ top: pos.top, right: pos.right });
      entry.host.style.top = `${pos.top}px`;
      entry.host.style.right = `${pos.right}px`;
      entry.host.style.display = "block";
    }

    if (placedSpots.length === 0) {
      stopPositionHeartbeat();
    }
  }

  function schedulePositionUpdate() {
    if (rafId !== null) return;
    if (typeof requestAnimationFrame === "function") {
      rafId = requestAnimationFrame(updateFloatingPositions);
    } else {
      updateFloatingPositions();
    }
  }

  function refreshTabSniffedState() {
    if (typeof chrome !== "undefined" && chrome.runtime && chrome.runtime.id) {
      chrome.runtime.sendMessage({ type: "get_tab_media_list" }, (resp) => {
        if (!chrome.runtime.lastError && resp && resp.ok && Array.isArray(resp.streams)) {
          cachedTabStreams = resp.streams;
          const hasAny = resp.streams.length > 0;
          if (cachedTabHasSniffedMedia !== hasAny) {
            cachedTabHasSniffedMedia = hasAny;
            schedulePositionUpdate();
          }
          return;
        }
        chrome.runtime.sendMessage({ type: "has_tab_media" }, (fallback) => {
          if (!chrome.runtime.lastError && fallback && typeof fallback.hasMedia === "boolean") {
            if (cachedTabHasSniffedMedia !== fallback.hasMedia) {
              cachedTabHasSniffedMedia = fallback.hasMedia;
              schedulePositionUpdate();
            }
          }
        });
      });
    }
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

      if (typeof node.querySelectorAll === "function") {
        const sources = node.querySelectorAll("source");
        for (const srcEl of sources) {
          if (srcEl.src) {
            candidates.push({ url: srcEl.src, type: srcEl.type || "" });
          }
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

    if (mediaNodes.length > 0 || isKnownVideoSite(window.location.hostname)) {
      refreshTabSniffedState();
    }
    if (videoBars.size > 0) {
      schedulePositionUpdate();
    }

    if (items.length > 0 && typeof chrome !== "undefined" && chrome.runtime && chrome.runtime.id) {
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

  function extractFilenameFromHref(rawUrl) {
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

  function pushUniqueLink(seenMap, rawUrl, label) {
    if (seenMap.size >= 500 || !rawUrl) return;
    const resolved = resolveUrl(rawUrl);
    if (!resolved || !isHttpUrl(resolved)) return;
    if (!seenMap.has(resolved)) {
      seenMap.set(resolved, {
        url: resolved,
        filename: extractFilenameFromHref(resolved),
        label: String(label || "").replace(/\s+/g, " ").trim().slice(0, 160),
      });
    }
  }

  function collectDomLinksFromRoot(root, seenMap, { skipSamePageHash = false } = {}) {
    if (!root || typeof root.querySelectorAll !== "function") return;
    const baseNoHash = String(window.location.href || "").split("#")[0];
    const nodes = root.querySelectorAll(
      "a[href], video[src], audio[src], source[src], area[href]"
    );
    for (const node of nodes) {
      if (seenMap.size >= 500) break;
      const rawAttr =
        node.tagName === "A" || node.tagName === "AREA"
          ? node.getAttribute("href") || node.href
          : node.getAttribute("src") || node.src;
      if (!rawAttr) continue;
      if (skipSamePageHash && rawAttr.startsWith("#")) continue;
      const resolved = resolveUrl(rawAttr);
      if (!resolved || !isHttpUrl(resolved)) continue;
      if (skipSamePageHash) {
        const hashIdx = resolved.indexOf("#");
        if (hashIdx >= 0 && resolved.slice(0, hashIdx) === baseNoHash) {
          continue;
        }
      }
      const label =
        node.getAttribute("title") ||
        node.getAttribute("aria-label") ||
        node.textContent ||
        "";
      pushUniqueLink(seenMap, resolved, label);
    }
  }

  function extractSelectedLinks() {
    const seenMap = new Map();
    const sel =
      typeof window.getSelection === "function" ? window.getSelection() : null;
    if (sel && sel.rangeCount > 0) {
      for (let i = 0; i < sel.rangeCount; i += 1) {
        const range = sel.getRangeAt(i);
        if (range && typeof range.cloneContents === "function") {
          collectDomLinksFromRoot(range.cloneContents(), seenMap);
        }
      }
      const plain = String(sel.toString() || "");
      const urlMatches = plain.match(/https?:\/\/[^\s"'<>)\]]+/gi) || [];
      for (const rawUrl of urlMatches) {
        if (seenMap.size >= 500) break;
        pushUniqueLink(seenMap, rawUrl, "");
      }
    }
    return {
      ok: true,
      pageUrl: window.location.href,
      pageTitle: document.title || "",
      links: Array.from(seenMap.values()),
    };
  }

  function extractAllPageLinks() {
    const seenMap = new Map();
    collectDomLinksFromRoot(document, seenMap, { skipSamePageHash: true });
    return {
      ok: true,
      pageUrl: window.location.href,
      pageTitle: document.title || "",
      links: Array.from(seenMap.values()),
    };
  }

  if (
    typeof chrome !== "undefined" &&
    chrome.runtime &&
    chrome.runtime.onMessage &&
    typeof chrome.runtime.onMessage.addListener === "function"
  ) {
    chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
      if (!msg || typeof msg !== "object" || (sender && sender.tab)) return false;
      if (msg.type === "extract_selected_links") {
        sendResponse(extractSelectedLinks());
        return false;
      }
      if (msg.type === "extract_all_page_links") {
        sendResponse(extractAllPageLinks());
        return false;
      }
      if (msg.type === "tab_media_updated") {
        if (Array.isArray(msg.streams)) {
          cachedTabStreams = msg.streams;
          cachedTabHasSniffedMedia = msg.streams.length > 0;
          for (const [video, entry] of videoBars.entries()) {
            if (entry.menuOpen && entry.streamMenu) {
              // Refresh open menu live when new streams arrive
              entry.streamMenu.style.display = "flex";
            }
            if (cachedTabHasSniffedMedia && !video.paused && !dismissedVideos.has(video)) {
              showFloatingIcon(video, entry);
            }
          }
          schedulePositionUpdate();
        }
        sendResponse({ ok: true });
        return false;
      }
      return false;
    });
  }

  // Expose resolver and hover/bypass hooks for automated Node.js unit testing
  if (typeof globalThis !== "undefined") {
    globalThis.__HDM_TEST_EXPORTS__ = {
      resolveRealVideoTarget,
      isBareHomepageUrl,
      isKnownVideoSite,
      getDirectVideoUrl,
      handleAltBypassEvent,
      handlePointerMove,
      updateFloatingPositions,
      checkSpaNavigation,
      extractSelectedLinks,
      extractAllPageLinks,
      dismissVideo: (v) => dismissedVideos.add(v),
      collectMediaElements,
      getVideoBars: () => videoBars,
      setShowVideoButton: (val) => {
        showVideoButton = Boolean(val);
        if (!showVideoButton) {
          hideAllFloatingIcons();
        }
      },
      getShowVideoButton: () => showVideoButton,
    };
  }

  collectMediaElements();
  document.addEventListener("pointerdown", handleAltBypassEvent, {
    capture: true,
    passive: true,
  });
  document.addEventListener("click", handleAltBypassEvent, {
    capture: true,
    passive: true,
  });
  document.addEventListener("pointermove", handlePointerMove, { passive: true });
  document.addEventListener("pointerleave", () => {
    for (const [video, entry] of videoBars.entries()) {
      if (entry.hovered) {
        entry.hovered = false;
        if (!entry.btnHovered) {
          scheduleHideFloatingIcon(video, entry);
        }
      }
    }
  });
  window.addEventListener("scroll", () => {
    if (videoBars.size > 0) schedulePositionUpdate();
  }, { passive: true });
  window.addEventListener("resize", () => {
    if (videoBars.size > 0) schedulePositionUpdate();
  }, { passive: true });
  window.addEventListener("popstate", checkSpaNavigation);
  window.addEventListener("yt-navigate-finish", checkSpaNavigation);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) {
      stopPositionHeartbeat();
    } else if (videoBars.size > 0) {
      schedulePositionUpdate();
    }
  });
  document.addEventListener("fullscreenchange", () => {
    if (document.fullscreenElement) {
      hideAllFloatingIcons();
      stopPositionHeartbeat();
    } else if (videoBars.size > 0) {
      schedulePositionUpdate();
    }
  });

  function nodeHasMedia(node) {
    if (!node || node.nodeType !== 1) return false;
    const tag = node.tagName;
    if (tag === "VIDEO" || tag === "AUDIO" || tag === "SOURCE") return true;
    return typeof node.querySelector === "function" && Boolean(node.querySelector("video, audio"));
  }

  if (typeof MutationObserver !== "undefined" && document.documentElement) {
    const observer = new MutationObserver((mutations) => {
      for (const m of mutations) {
        if (m.type === "childList") {
          for (const n of m.addedNodes) {
            if (nodeHasMedia(n)) {
              scheduleScan();
              return;
            }
          }
          if (videoBars.size > 0) {
            for (const n of m.removedNodes) {
              if (nodeHasMedia(n)) {
                scheduleScan();
                return;
              }
            }
          }
        } else if (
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
