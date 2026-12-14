import type { DownloadCategory, DownloadItem } from "../types";

export function formatBytes(bytes: number | null | undefined, decimals = 1): string {
  if (bytes === null || bytes === undefined || Number.isNaN(bytes) || bytes < 0) {
    return "—";
  }
  if (bytes === 0) return "0 B";
  const k = 1024;
  const units = ["B", "KB", "MB", "GB", "TB"];
  const i = Math.min(Math.floor(Math.log(bytes) / Math.log(k)), units.length - 1);
  const value = bytes / Math.pow(k, i);
  const precision = i === 0 ? 0 : value >= 100 ? 1 : decimals;
  return `${value.toFixed(precision)} ${units[i]}`;
}

export function formatSpeed(bytesPerSec: number | null | undefined): string {
  if (!bytesPerSec || bytesPerSec <= 0) return "0.0 KB/s";
  const k = 1024;
  if (bytesPerSec < k) return `${bytesPerSec.toFixed(0)} B/s`;
  if (bytesPerSec < k * k) return `${(bytesPerSec / k).toFixed(1)} KB/s`;
  if (bytesPerSec < k * k * k) return `${(bytesPerSec / (k * k)).toFixed(2)} MB/s`;
  return `${(bytesPerSec / (k * k * k)).toFixed(2)} GB/s`;
}

export function formatEta(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined || !Number.isFinite(seconds) || seconds < 0) {
    return "—";
  }
  const s = Math.floor(seconds);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  const remS = s % 60;
  if (m < 60) return `${m}m ${remS.toString().padStart(2, "0")}s`;
  const h = Math.floor(m / 60);
  const remM = m % 60;
  return `${h}h ${remM.toString().padStart(2, "0")}m`;
}

export function formatPercent(downloaded: number, total: number | null): number {
  if (!total || total <= 0) return 0;
  return Math.max(0, Math.min(100, (downloaded / total) * 100));
}

export function getItemProgressPercent(item: DownloadItem): number {
  if (item.status === "completed") return 100;
  if (item.totalSize !== null && item.totalSize > 0) {
    return formatPercent(item.downloadedSize, item.totalSize);
  }
  if (item.segmented && item.chunks.length > 0) {
    const totalSegs = item.chunks.reduce(
      (sum, c) => sum + Math.max(0, c.end - c.start + 1),
      0
    );
    const doneSegs = item.chunks.reduce((sum, c) => sum + c.downloaded, 0);
    return formatPercent(doneSegs, totalSegs);
  }
  return 0;
}

export function formatDateTime(iso: string): string {
  try {
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return iso;
    return d.toLocaleString(undefined, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return iso;
  }
}

export function normalizeCategory(cat: string): DownloadCategory {
  const map: Record<string, DownloadCategory> = {
    videos: "Videos",
    video: "Videos",
    audio: "Audio",
    music: "Audio",
    documents: "Documents",
    document: "Documents",
    archives: "Archives",
    archive: "Archives",
    compressed: "Archives",
    programs: "Programs",
    program: "Programs",
    software: "Programs",
    other: "Other",
  };
  return map[cat.toLowerCase()] ?? "Other";
}

export function isValidHttpUrl(input: string): boolean {
  try {
    const u = new URL(input.trim());
    return u.protocol === "http:" || u.protocol === "https:";
  } catch {
    return false;
  }
}

export function extractFilenameFromUrl(url: string): string {
  try {
    const u = new URL(url);
    const parts = u.pathname.split("/").filter(Boolean);
    const last = parts[parts.length - 1];
    if (last) return decodeURIComponent(last);
    return u.hostname || "download.bin";
  } catch {
    return "download.bin";
  }
}

const MEDIA_PLATFORM_HOSTS = [
  "youtube.com",
  "youtu.be",
  "music.youtube.com",
  "tiktok.com",
  "douyin.com",
  "iesdouyin.com",
  "instagram.com",
  "facebook.com",
  "fb.watch",
  "x.com",
  "twitter.com",
  "bilibili.com",
  "b23.tv",
  "vimeo.com",
  "twitch.tv",
  "dailymotion.com",
  "reddit.com",
  "soundcloud.com",
  "vk.com",
  "ok.ru",
  "wetv.vip",
  "v.qq.com",
  "pinterest.com",
  "threads.net",
  "xiaohongshu.com",
  "xhslink.com",
];

export function isMediaPlatformUrl(rawUrl: string): boolean {
  try {
    const host = new URL(rawUrl.trim()).hostname.toLowerCase().replace(/^www\./, "");
    return MEDIA_PLATFORM_HOSTS.some(
      (domain) => host === domain || host.endsWith(`.${domain}`)
    );
  } catch {
    return false;
  }
}

export function isLikelyPlaylistUrl(rawUrl: string): boolean {
  try {
    const u = new URL(rawUrl.trim());
    return (
      u.searchParams.has("list") ||
      u.pathname.toLowerCase().includes("/playlist")
    );
  } catch {
    return false;
  }
}
