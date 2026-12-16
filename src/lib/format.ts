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

const ARCHIVE_EXTS = new Set([
  "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "iso", "img", "cab", "tgz", "tbz2", "txz",
]);
const VIDEO_EXTS = new Set([
  "mp4", "mkv", "webm", "avi", "mov", "wmv", "flv", "m4v", "ts", "m2ts", "3gp",
]);
const AUDIO_EXTS = new Set([
  "mp3", "flac", "wav", "aac", "ogg", "opus", "m4a", "wma", "alac", "aiff",
]);
const DOCUMENT_EXTS = new Set([
  "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "rtf", "csv", "epub", "odt", "ods", "odp", "md",
]);
const PROGRAM_EXTS = new Set([
  "exe", "msi", "dmg", "pkg", "deb", "rpm", "appimage", "apk", "msix", "bat", "cmd", "ps1", "sh",
]);
const NON_HTML_DOWNLOAD_EXTS = new Set([
  ...ARCHIVE_EXTS,
  ...VIDEO_EXTS,
  ...AUDIO_EXTS,
  ...DOCUMENT_EXTS,
  ...PROGRAM_EXTS,
  "torrent",
  "bin",
]);

function extractExtLower(nameOrUrl: string | null | undefined): string {
  if (!nameOrUrl) return "";
  const clean = nameOrUrl.trim().split(/[?#]/)[0];
  const lastSegment = clean.split(/[\\/]/).pop() ?? clean;
  const dot = lastSegment.lastIndexOf(".");
  if (dot <= 0 || dot === lastSegment.length - 1) return "";
  return lastSegment.slice(dot + 1).toLowerCase();
}

export function categorizeFilename(filename: string): DownloadCategory {
  const ext = extractExtLower(filename);
  if (VIDEO_EXTS.has(ext)) return "Videos";
  if (AUDIO_EXTS.has(ext)) return "Audio";
  if (DOCUMENT_EXTS.has(ext)) return "Documents";
  if (ARCHIVE_EXTS.has(ext)) return "Archives";
  if (PROGRAM_EXTS.has(ext)) return "Programs";
  return "Other";
}

export function isHtmlTrapFromMetadata(
  url: string,
  filename?: string | null,
  contentType?: string | null
): boolean {
  const ct = (contentType || "").trim().toLowerCase();
  if (!ct.includes("text/html") && !ct.includes("application/xhtml+xml")) {
    return false;
  }
  const extFromName = extractExtLower(filename);
  const extFromUrl = extractExtLower(url);
  if (NON_HTML_DOWNLOAD_EXTS.has(extFromName) || NON_HTML_DOWNLOAD_EXTS.has(extFromUrl)) {
    return true;
  }
  const lowerUrl = url.toLowerCase();
  return (
    lowerUrl.includes("/login") ||
    lowerUrl.includes("/signin") ||
    lowerUrl.includes("/auth") ||
    lowerUrl.includes("/sso") ||
    lowerUrl.includes("/oauth") ||
    lowerUrl.includes("/saml") ||
    lowerUrl.includes("/cas/login") ||
    lowerUrl.includes("accounts.google.com") ||
    lowerUrl.includes("login.microsoftonline.com")
  );
}

export function isValidHttpUrl(input: string): boolean {
  try {
    const u = new URL(input.trim());
    return u.protocol === "http:" || u.protocol === "https:";
  } catch {
    return false;
  }
}

function extractFilenameFromQuery(u: URL): string | null {
  for (const key of ["response-content-disposition", "rscd"]) {
    const val = u.searchParams.get(key);
    if (!val) continue;
    const extMatch = val.match(/filename\*\s*=\s*["']?[^;'"\r\n]*'[^']*'([^;"'\r\n]+)["']?/i);
    if (extMatch && extMatch[1]) {
      const raw = extMatch[1].trim().replace(/^["']|["']$/g, "");
      try {
        const decoded = decodeURIComponent(raw).split(/[\\/]/).pop()?.trim();
        if (decoded) return decoded;
      } catch {
        const clean = raw.split(/[\\/]/).pop()?.trim();
        if (clean) return clean;
      }
    }
    const stdMatch =
      val.match(/filename\s*=\s*"([^"]+)"/i) || val.match(/filename\s*=\s*([^;\r\n]+)/i);
    if (stdMatch && stdMatch[1]) {
      const clean = stdMatch[1].trim().replace(/^["']|["']$/g, "").split(/[\\/]/).pop()?.trim();
      if (clean) return clean;
    }
  }
  for (const key of ["filename", "file", "name"]) {
    const val = u.searchParams.get(key);
    if (val) {
      const clean = val.trim().split(/[\\/]/).pop()?.trim();
      if (clean && /\.[a-z0-9]{1,8}$/i.test(clean)) {
        return clean;
      }
    }
  }
  return null;
}

export function extractFilenameFromUrl(url: string): string {
  try {
    const u = new URL(url);
    const fromQuery = extractFilenameFromQuery(u);
    if (fromQuery) return fromQuery;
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
