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
  let cachedTabHasSniffedMedia = false;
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

    // 1. YouTube (/watch, /shorts, /live, /playlist?list=...)
    if (host.endsWith("youtube.com") || host === "youtu.be") {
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
      rect.width >= 240 &&
      rect.height >= 140 &&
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
    entry.host.style.top = `${pos.top}px`;
    entry.host.style.right = `${pos.right}px`;
    entry.host.style.display = "block";
    entry.host.style.opacity = "1";
    entry.visible = true;
  }

  function scheduleHideFloatingIcon(video, entry) {
    if (!entry || entry.hovered || entry.btnHovered) return;
    clearEntryTimers(entry);
    entry.hideTimer = setTimeout(() => {
      entry.hideTimer = null;
      if (entry.hovered || entry.btnHovered) return;
      entry.host.style.opacity = "0";
      entry.fadeTimer = setTimeout(() => {
        entry.fadeTimer = null;
        if (!entry.hovered && !entry.btnHovered) {
          entry.visible = false;
          entry.host.style.display = "none";
        }
      }, 200);
    }, HIDE_DELAY_MS);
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

    closeBtn.addEventListener("click", (e) => {
      if (e && e.isTrusted === false) return;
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

    const entry = {
      host,
      btn,
      badge,
      hovered: false,
      btnHovered: false,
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
        rect.width >= 240 &&
        rect.height >= 140 &&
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
      chrome.runtime.sendMessage({ type: "has_tab_media" }, (resp) => {
        if (!chrome.runtime.lastError && resp && typeof resp.hasMedia === "boolean") {
          if (cachedTabHasSniffedMedia !== resp.hasMedia) {
            cachedTabHasSniffedMedia = resp.hasMedia;
            schedulePositionUpdate();
          }
        }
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

    refreshTabSniffedState();
    schedulePositionUpdate();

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
  window.addEventListener("scroll", schedulePositionUpdate, { passive: true });
  window.addEventListener("resize", schedulePositionUpdate, { passive: true });
  window.addEventListener("popstate", checkSpaNavigation);
  window.addEventListener("yt-navigate-finish", checkSpaNavigation);
  document.addEventListener("fullscreenchange", () => {
    if (document.fullscreenElement) {
      hideAllFloatingIcons();
    } else {
      schedulePositionUpdate();
    }
  });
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
