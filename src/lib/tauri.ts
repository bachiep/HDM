import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type {
  AddDownloadRequest,
  AppSettings,
  BridgeStatus,
  ChunkProgress,
  ClipboardUrlEvent,
  DownloadItem,
  GrabbedResource,
  GrabberRequest,
  HashResult,
  IncomingBatchLinks,
  IncomingBrowserDownload,
  LocalMediaInfo,
  MediaProbeResult,
  MediaToolsStatus,
  PlaylistEntry,
  ProbeUrlResult,
  RefreshUrlRequest,
  SchedulerEvent,
  ToolCapabilities,
  TurboBenchmarkResult,
  TurboCopyJob,
  TurboCopyRequest,
  ZipPreviewResult,
} from "../types";
import { extractFilenameFromUrl, isValidHttpUrl } from "./format";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

// ---------- Browser Preview Mock Engine ----------
// Only active when running outside Tauri (e.g., Vite browser preview)

function makeMockChunks(total: number, connections: number, ratios: number[]): ChunkProgress[] {
  const chunkSize = Math.floor(total / connections);
  return Array.from({ length: connections }, (_, idx) => {
    const start = idx * chunkSize;
    const end = idx === connections - 1 ? total - 1 : (idx + 1) * chunkSize - 1;
    const len = end - start + 1;
    const ratio = ratios[idx] ?? 0;
    const downloaded = Math.min(len, Math.floor(len * ratio));
    const status = downloaded >= len ? "done" : ratio > 0 ? "active" : "pending";
    return { id: idx, start, end, downloaded, status };
  });
}

let mockSettings: AppSettings = {
  defaultSaveDir: "C:\\Users\\Downloads\\HDM",
  maxConcurrentDownloads: 3,
  defaultConnections: 8,
  speedLimitKbps: 0,
  language: "en",
  theme: "dark",
  autoCategorize: true,
  clipboardWatch: false,
  wsPort: 45890,
  wsToken: "hdm_preview_a7f3c92e41b8d60e2f194b7a3c8d1e20",
  scheduler: {
    enabled: false,
    startTime: "01:00",
    stopTime: "07:00",
    onComplete: "notify",
  },
  minimizeToTray: true,
  closeProgressOnComplete: false,
  launchOnStartup: true,
};

let mockExplorerMenuEnabled = false;

let mockBridge: BridgeStatus = {
  port: mockSettings.wsPort,
  token: mockSettings.wsToken,
  connectedClients: 1,
};

let mockDownloads: DownloadItem[] = [
  {
    id: "demo-1",
    url: "https://releases.ubuntu.com/24.04.1/ubuntu-24.04.1-desktop-amd64.iso",
    filename: "ubuntu-24.04.1-desktop-amd64.iso",
    savePath: "C:\\Users\\Downloads\\HDM\\Archives\\ubuntu-24.04.1-desktop-amd64.iso",
    category: "Archives",
    status: "downloading",
    totalSize: 6_186_598_400,
    downloadedSize: 3_773_825_024,
    speedBytesPerSec: 46_800_000,
    etaSeconds: 51,
    connections: 8,
    resumable: true,
    isMedia: false,
    chunks: makeMockChunks(6_186_598_400, 8, [1, 0.88, 0.72, 0.64, 0.59, 0.48, 0.35, 0.22]),
    expectedHash: "c2e6f4dc37ac944e2ed507f87c6188dd4d3179bf4a3f9e110d3c88d1f3294bdc",
    sha256: null,
    md5: null,
    hashMatched: null,
    error: null,
    createdAt: new Date(Date.now() - 180_000).toISOString(),
  },
  {
    id: "demo-2",
    url: "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
    filename: "Big_Buck_Bunny_4K_60fps.mkv",
    savePath: "C:\\Users\\Downloads\\HDM\\Videos\\Big_Buck_Bunny_4K_60fps.mkv",
    category: "Videos",
    status: "downloading",
    totalSize: 892_400_000,
    downloadedSize: 412_300_000,
    speedBytesPerSec: 18_450_000,
    etaSeconds: 26,
    connections: 4,
    resumable: true,
    isMedia: true,
    chunks: makeMockChunks(892_400_000, 4, [0.95, 0.58, 0.22, 0.10]),
    expectedHash: null,
    sha256: null,
    md5: null,
    hashMatched: null,
    error: null,
    createdAt: new Date(Date.now() - 95_000).toISOString(),
  },
  {
    id: "demo-3",
    url: "https://static.rust-lang.org/dist/rust-1.85.0-x86_64-pc-windows-msvc.msi",
    filename: "rust-1.85.0-x86_64-pc-windows-msvc.msi",
    savePath: "C:\\Users\\Downloads\\HDM\\Programs\\rust-1.85.0-x86_64-pc-windows-msvc.msi",
    category: "Programs",
    status: "completed",
    totalSize: 214_958_080,
    downloadedSize: 214_958_080,
    speedBytesPerSec: 0,
    etaSeconds: 0,
    connections: 8,
    resumable: true,
    isMedia: false,
    chunks: makeMockChunks(214_958_080, 8, [1, 1, 1, 1, 1, 1, 1, 1]),
    expectedHash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    md5: "d41d8cd98f00b204e9800998ecf8427e",
    hashMatched: true,
    error: null,
    createdAt: new Date(Date.now() - 3_600_000).toISOString(),
  },
  {
    id: "demo-4",
    url: "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.tar.xz",
    filename: "linux-6.12.tar.xz",
    savePath: "C:\\Users\\Downloads\\HDM\\Archives\\linux-6.12.tar.xz",
    category: "Archives",
    status: "paused",
    totalSize: 151_200_000,
    downloadedSize: 64_100_000,
    speedBytesPerSec: 0,
    etaSeconds: null,
    connections: 6,
    resumable: true,
    isMedia: false,
    chunks: makeMockChunks(151_200_000, 6, [1, 0.85, 0.45, 0.24, 0, 0]),
    expectedHash: null,
    sha256: null,
    md5: null,
    hashMatched: null,
    error: null,
    createdAt: new Date(Date.now() - 7_200_000).toISOString(),
  },
  {
    id: "demo-5",
    url: "https://arxiv.org/pdf/2401.00001.pdf",
    filename: "High-Throughput-Async-IO-2024.pdf",
    savePath: "C:\\Users\\Downloads\\HDM\\Documents\\High-Throughput-Async-IO-2024.pdf",
    category: "Documents",
    status: "queued",
    totalSize: 14_820_000,
    downloadedSize: 0,
    speedBytesPerSec: 0,
    etaSeconds: null,
    connections: 4,
    resumable: true,
    isMedia: false,
    chunks: makeMockChunks(14_820_000, 4, [0, 0, 0, 0]),
    expectedHash: null,
    sha256: null,
    md5: null,
    hashMatched: null,
    error: null,
    createdAt: new Date(Date.now() - 12_000).toISOString(),
  },
];

const mockDownloadListeners = new Set<(items: DownloadItem[]) => void>();
const mockBridgeListeners = new Set<(status: BridgeStatus) => void>();
let mockTimer: number | null = null;

function emitMockDownloads() {
  const snapshot = mockDownloads.map((item) => ({
    ...item,
    chunks: item.chunks.map((c) => ({ ...c })),
  }));
  mockDownloadListeners.forEach((cb) => cb(snapshot));
}

function ensureMockTicker() {
  if (mockTimer !== null || typeof window === "undefined") return;
  mockTimer = window.setInterval(() => {
    let changed = false;
    mockDownloads = mockDownloads.map((item) => {
      if (item.status !== "downloading" || !item.totalSize) return item;
      changed = true;
      const chunks = item.chunks.map((c) => {
        const len = c.end - c.start + 1;
        if (c.downloaded >= len) return { ...c, downloaded: len, status: "done" };
        const step = Math.floor((1_200_000 + Math.random() * 2_400_000) * 0.4);
        const next = Math.min(len, c.downloaded + step);
        return {
          ...c,
          downloaded: next,
          status: next >= len ? "done" : "active",
        };
      });
      const downloadedSize = chunks.reduce((acc, c) => acc + c.downloaded, 0);
      const done = downloadedSize >= item.totalSize;
      const speed = done
        ? 0
        : Math.max(
            2_500_000,
            Math.floor(item.speedBytesPerSec * 0.78 + (12_000_000 + Math.random() * 44_000_000) * 0.22)
          );
      const remaining = Math.max(0, item.totalSize - downloadedSize);
      return {
        ...item,
        chunks,
        downloadedSize: Math.min(item.totalSize, downloadedSize),
        speedBytesPerSec: speed,
        etaSeconds: done ? 0 : speed > 0 ? Math.ceil(remaining / speed) : null,
        status: done ? "completed" : "downloading",
      };
    });
    if (changed) emitMockDownloads();
  }, 600);
}

// ---------- Public IPC API ----------

export async function getDownloads(): Promise<DownloadItem[]> {
  if (isTauriRuntime()) {
    return invoke<DownloadItem[]>("get_downloads");
  }
  ensureMockTicker();
  return mockDownloads.map((d) => ({ ...d, chunks: d.chunks.map((c) => ({ ...c })) }));
}

export async function addDownload(req: AddDownloadRequest): Promise<DownloadItem> {
  if (isTauriRuntime()) {
    return invoke<DownloadItem>("add_download", { req });
  }
  const filename = req.filename?.trim() || extractFilenameFromUrl(req.url);
  const connections = req.connections ?? mockSettings.defaultConnections;
  const totalSize = 180_000_000 + Math.floor(Math.random() * 420_000_000);
  const category = req.category || (req.useYtdlp ? "Videos" : "Other");
  const saveDir = req.saveDir?.trim() || mockSettings.defaultSaveDir;
  const item: DownloadItem = {
    id: `dl-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    url: req.url.trim(),
    filename,
    savePath: `${saveDir}\\${filename}`,
    category,
    status: "downloading",
    totalSize,
    downloadedSize: 0,
    speedBytesPerSec: 16_500_000,
    etaSeconds: Math.ceil(totalSize / 16_500_000),
    connections,
    resumable: true,
    isMedia: Boolean(req.useYtdlp),
    chunks: makeMockChunks(totalSize, connections, Array(connections).fill(0)),
    expectedHash: req.expectedHash?.trim() || null,
    sha256: null,
    md5: null,
    hashMatched: null,
    error: null,
    createdAt: new Date().toISOString(),
  };
  mockDownloads = [item, ...mockDownloads];
  emitMockDownloads();
  return item;
}

export async function pauseDownload(id: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("pause_download", { id });
    return;
  }
  mockDownloads = mockDownloads.map((d) =>
    d.id === id ? { ...d, status: "paused", speedBytesPerSec: 0, etaSeconds: null } : d
  );
  emitMockDownloads();
}

export async function resumeDownload(id: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("resume_download", { id });
    return;
  }
  mockDownloads = mockDownloads.map((d) =>
    d.id === id ? { ...d, status: "downloading", speedBytesPerSec: 18_200_000 } : d
  );
  emitMockDownloads();
}

export async function pauseAllDownloads(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("pause_all_downloads");
    return;
  }
  mockDownloads = mockDownloads.map((d) =>
    d.status === "downloading" || d.status === "queued"
      ? { ...d, status: "paused", speedBytesPerSec: 0, etaSeconds: null }
      : d
  );
  emitMockDownloads();
}

export async function resumeAllDownloads(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("resume_all_downloads");
    return;
  }
  mockDownloads = mockDownloads.map((d) =>
    d.status === "paused"
      ? { ...d, status: "downloading", speedBytesPerSec: 18_200_000 }
      : d
  );
  emitMockDownloads();
}

export async function findDuplicateDownload(
  url: string
): Promise<DownloadItem | null> {
  if (isTauriRuntime()) {
    return invoke<DownloadItem | null>("find_duplicate_download", { url });
  }
  return mockDownloads.find((d) => d.url === url.trim()) ?? null;
}

export async function startQueue(queueName = "main"): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("start_queue", { queueName });
    return;
  }
  mockDownloads = mockDownloads.map((d) =>
    (d.queueName ?? "main") === queueName &&
    (d.status === "queued" || d.status === "paused")
      ? { ...d, status: "downloading", speedBytesPerSec: 18_200_000 }
      : d
  );
  emitMockDownloads();
}

export async function stopQueue(queueName = "main"): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("stop_queue", { queueName });
    return;
  }
  mockDownloads = mockDownloads.map((d) =>
    (d.queueName ?? "main") === queueName &&
    (d.status === "downloading" || d.status === "queued")
      ? { ...d, status: "paused", speedBytesPerSec: 0, etaSeconds: null }
      : d
  );
  emitMockDownloads();
}

export async function moveDownloadPriority(
  id: string,
  direction: "up" | "down"
): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("move_download_priority", { id, direction });
    return;
  }
  const idx = mockDownloads.findIndex((d) => d.id === id);
  if (idx < 0) return;
  const targetIdx = direction === "up" ? idx - 1 : idx + 1;
  if (targetIdx < 0 || targetIdx >= mockDownloads.length) return;
  const copy = [...mockDownloads];
  const [moved] = copy.splice(idx, 1);
  copy.splice(targetIdx, 0, moved);
  mockDownloads = copy;
  emitMockDownloads();
}

export async function refreshDownloadUrl(
  req: RefreshUrlRequest
): Promise<DownloadItem> {
  if (isTauriRuntime()) {
    return invoke<DownloadItem>("refresh_download_url", { req });
  }
  let updated: DownloadItem | null = null;
  mockDownloads = mockDownloads.map((d) => {
    if (d.id !== req.id) return d;
    updated = {
      ...d,
      url: req.newUrl.trim(),
      status: "downloading",
      error: null,
      speedBytesPerSec: 16_000_000,
    };
    return updated;
  });
  emitMockDownloads();
  if (!updated) throw new Error("Download not found");
  return updated;
}

export async function scanSiteGrabber(
  req: GrabberRequest
): Promise<GrabbedResource[]> {
  if (isTauriRuntime()) {
    return invoke<GrabbedResource[]>("scan_site_grabber", { req });
  }
  await new Promise((r) => window.setTimeout(r, 500));
  const base = req.url.replace(/\/+$/, "");
  const samples: GrabbedResource[] = [
    {
      url: `${base}/assets/release-v1.1.0-win64.zip`,
      filename: "release-v1.1.0-win64.zip",
      resourceType: "archive",
      extension: "zip",
    },
    {
      url: `${base}/media/intro-4k.mp4`,
      filename: "intro-4k.mp4",
      resourceType: "video",
      extension: "mp4",
    },
    {
      url: `${base}/docs/architecture-spec.pdf`,
      filename: "architecture-spec.pdf",
      resourceType: "document",
      extension: "pdf",
    },
    {
      url: `${base}/images/hero-preview.png`,
      filename: "hero-preview.png",
      resourceType: "image",
      extension: "png",
    },
  ];
  if (req.extensions.length === 0) return samples;
  const set = new Set(req.extensions.map((e) => e.toLowerCase().replace(/^\./, "")));
  return samples.filter((s) => set.has(s.extension.toLowerCase()));
}

export async function getToolCapabilities(): Promise<ToolCapabilities> {
  if (isTauriRuntime()) {
    return invoke<ToolCapabilities>("get_tool_capabilities");
  }
  return {
    ytdlpAvailable: true,
    ffmpegAvailable: true,
    explorerMenuEnabled: mockExplorerMenuEnabled,
  };
}

export async function setExplorerContextMenu(enabled: boolean): Promise<boolean> {
  if (isTauriRuntime()) {
    return invoke<boolean>("set_explorer_context_menu", { enabled });
  }
  mockExplorerMenuEnabled = enabled;
  return enabled;
}

export async function listenClipboardUrlDetected(
  handler: (event: ClipboardUrlEvent) => void
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    return listen<ClipboardUrlEvent>("clipboard-url-detected", (event) => {
      handler(event.payload);
    });
  }
  return () => {};
}

export async function listenOpenTurboCopyDir(
  handler: (dir: string) => void
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    return listen<string>("open-turbocopy-dir", (event) => {
      handler(event.payload);
    });
  }
  return () => {};
}

export async function listenSchedulerEvent(
  handler: (event: SchedulerEvent) => void
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    return listen<SchedulerEvent>("scheduler-event", (event) => {
      handler(event.payload);
    });
  }
  return () => {};
}

export async function listenIncomingBrowserDownload(
  handler: (incoming: IncomingBrowserDownload) => void
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    return listen<IncomingBrowserDownload>("incoming-browser-download", (event) => {
      handler(event.payload);
    });
  }
  return () => {};
}

export async function probeUrl(
  url: string,
  headers?: Record<string, string>
): Promise<ProbeUrlResult> {
  if (isTauriRuntime()) {
    return invoke<ProbeUrlResult>("probe_url", { url, headers: headers ?? null });
  }
  return {
    url,
    filename: extractFilenameFromUrl(url),
    totalSize: null,
    resumable: true,
    category: "Other",
    isHtmlWarning: false,
  };
}

export async function getClipboardUrl(): Promise<string | null> {
  if (isTauriRuntime()) {
    return invoke<string | null>("get_clipboard_url");
  }
  if (typeof navigator !== "undefined" && navigator.clipboard?.readText) {
    try {
      const text = (await navigator.clipboard.readText()).trim();
      return isValidHttpUrl(text) ? text : null;
    } catch {
      return null;
    }
  }
  return null;
}

export async function confirmPoolReady(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("confirm_pool_ready");
  }
}

export async function progressPoolReady(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("progress_pool_ready");
  }
}

// ---------- v2.0.0 Standalone Multi-Window & Per-Item Speed Limit IPC ----------

const mockPendingPrompts = new Map<string, IncomingBrowserDownload>();

export async function getPendingPrompt(
  promptId: string
): Promise<IncomingBrowserDownload> {
  if (isTauriRuntime()) {
    return invoke<IncomingBrowserDownload>("get_pending_prompt", { promptId });
  }
  const existing = mockPendingPrompts.get(promptId);
  if (existing) return existing;
  return {
    url: "https://releases.ubuntu.com/24.04.1/ubuntu-24.04.1-desktop-amd64.iso",
    filename: "ubuntu-24.04.1-desktop-amd64.iso",
    headers: null,
    isMedia: false,
    fileSize: null,
    contentType: null,
    referer: null,
  };
}

export async function removePendingPrompt(promptId: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("remove_pending_prompt", { promptId });
    return;
  }
  mockPendingPrompts.delete(promptId);
}

export async function openConfirmWindow(
  payload: IncomingBrowserDownload
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("open_confirm_window", { payload });
  }
  const id = `mock-prompt-${Date.now()}`;
  mockPendingPrompts.set(id, payload);
  return id;
}

export async function openProgressWindow(id: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_progress_window", { id });
  }
}

export async function setDownloadSpeedLimit(
  id: string,
  speedLimitKbps: number
): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("set_download_speed_limit", { id, speedLimitKbps });
    return;
  }
  mockDownloads = mockDownloads.map((d) =>
    d.id === id ? { ...d, speedLimitKbps } : d
  );
  emitMockDownloads();
}

export async function closeCurrentWindow(): Promise<void> {
  if (isTauriRuntime()) {
    await getCurrentWindow().close();
  }
}

export async function setCurrentWindowTitle(title: string): Promise<void> {
  if (isTauriRuntime()) {
    await getCurrentWindow().setTitle(title);
  } else if (typeof document !== "undefined") {
    document.title = title;
  }
}

export async function setCurrentWindowSize(
  width: number,
  height: number
): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await getCurrentWindow().setSize(new LogicalSize(width, height));
  } catch {
    // Ignore if window resize is unsupported or permission denied
  }
}

// ---------- v2.1.0 XGetter-Class Media Engine IPC ----------

export async function probeMediaInfo(
  url: string,
  cookieSource?: string
): Promise<MediaProbeResult> {
  if (isTauriRuntime()) {
    return invoke<MediaProbeResult>("probe_media_info", {
      url,
      cookieSource: cookieSource?.trim() || null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 450));
  return {
    title: extractFilenameFromUrl(url),
    uploader: "Preview Channel",
    durationSecs: 245,
    thumbnail: null,
    isPlaylist: url.includes("list="),
    playlistCount: url.includes("list=") ? 3 : 0,
    ffmpegAvailable: true,
    formats: [
      {
        formatId: "b[ext=mp4]/b",
        label: "Best MP4 (8 conn)",
        resolution: "720p",
        ext: "mp4",
        filesize: 48_000_000,
        audioOnly: false,
        needsFfmpeg: false,
        hasDirectUrl: true,
      },
      {
        formatId: "bv*[height<=2160]+ba/b",
        label: "4K 2160p MP4",
        resolution: "2160p",
        ext: "mp4",
        filesize: 320_000_000,
        audioOnly: false,
        needsFfmpeg: true,
        hasDirectUrl: false,
      },
      {
        formatId: "bv*[height<=1080]+ba/b",
        label: "1080p HD MP4",
        resolution: "1080p",
        ext: "mp4",
        filesize: 112_000_000,
        audioOnly: false,
        needsFfmpeg: true,
        hasDirectUrl: false,
      },
      {
        formatId: "ba[ext=m4a]/ba",
        label: "Audio Only (M4A)",
        resolution: null,
        ext: "m4a",
        filesize: 5_200_000,
        audioOnly: true,
        needsFfmpeg: false,
        hasDirectUrl: true,
      },
      {
        formatId: "ba/b",
        label: "Audio Only (MP3)",
        resolution: null,
        ext: "mp3",
        filesize: 5_000_000,
        audioOnly: true,
        needsFfmpeg: true,
        hasDirectUrl: false,
      },
    ],
    subtitles: [
      { lang: "vi", label: "Vietnamese (vi)", autoGenerated: false },
      { lang: "en", label: "English (en)", autoGenerated: false },
    ],
  };
}

export async function probePlaylist(
  url: string,
  cookieSource?: string,
  start?: number,
  end?: number
): Promise<PlaylistEntry[]> {
  if (isTauriRuntime()) {
    return invoke<PlaylistEntry[]>("probe_playlist", {
      url,
      cookieSource: cookieSource?.trim() || null,
      start: start ?? null,
      end: end ?? null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 400));
  const s = start ?? 1;
  return [
    { index: s, title: `Playlist Video #${s}`, url: `${url}&index=${s}`, durationSecs: 210 },
    { index: s + 1, title: `Playlist Video #${s + 1}`, url: `${url}&index=${s + 1}`, durationSecs: 340 },
    { index: s + 2, title: `Playlist Video #${s + 2}`, url: `${url}&index=${s + 2}`, durationSecs: 185 },
  ];
}

export async function downloadSubtitleOnly(req: {
  url: string;
  lang: string;
  format: string;
  saveDir: string;
  cookieSource?: string;
}): Promise<string[]> {
  if (isTauriRuntime()) {
    return invoke<string[]>("download_subtitle_only", {
      url: req.url,
      lang: req.lang,
      format: req.format,
      saveDir: req.saveDir,
      cookieSource: req.cookieSource?.trim() || null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 500));
  return [`${req.saveDir}\\subtitle.${req.lang}.${req.format}`];
}

export async function convertSubtitleFile(
  inputPath: string,
  targetFormat: string,
  offsetMs?: number
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("convert_subtitle_file", {
      inputPath,
      targetFormat,
      offsetMs: offsetMs ?? null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 250));
  return inputPath.replace(/\.[^.]+$/, `.${targetFormat}`);
}

export async function convertLocalMedia(req: {
  inputPath: string;
  outputFormat: string;
  audioBitrate?: string;
  trimStart?: string;
  trimEnd?: string;
  resolution?: string;
  quality?: string;
  encoder?: string;
}): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("convert_local_media", {
      inputPath: req.inputPath,
      outputFormat: req.outputFormat,
      audioBitrate: req.audioBitrate?.trim() || null,
      trimStart: req.trimStart?.trim() || null,
      trimEnd: req.trimEnd?.trim() || null,
      resolution: req.resolution?.trim() || null,
      quality: req.quality?.trim() || null,
      encoder: req.encoder?.trim() || null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 700));
  return req.inputPath.replace(/\.[^.]+$/, `_converted.${req.outputFormat}`);
}

export async function mergeMediaFiles(
  inputPaths: string[],
  outputFormat: string
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("merge_media_files", { inputPaths, outputFormat });
  }
  await new Promise((r) => window.setTimeout(r, 600));
  return `C:\\Users\\Downloads\\merged_output.${outputFormat}`;
}

export async function muxVideoAudio(
  videoPath: string,
  audioPath: string,
  outputFormat?: string
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("mux_video_audio", {
      videoPath,
      audioPath,
      outputFormat: outputFormat?.trim() || null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 500));
  return videoPath.replace(/\.[^.]+$/, `_muxed.${outputFormat || "mp4"}`);
}

export async function compressVideo(req: {
  inputPath: string;
  targetMb?: number;
  crf?: number;
  resolution?: string;
}): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("compress_video", {
      inputPath: req.inputPath,
      targetMb: req.targetMb ?? null,
      crf: req.crf ?? null,
      resolution: req.resolution?.trim() || null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 650));
  return req.inputPath.replace(/\.[^.]+$/, "_compressed.mp4");
}

export async function processAudioTool(req: {
  inputPath: string;
  action: "normalize" | "gain" | "mute_video";
  gainDb?: number;
  outputFormat?: string;
}): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("process_audio_tool", {
      inputPath: req.inputPath,
      action: req.action,
      gainDb: req.gainDb ?? null,
      outputFormat: req.outputFormat?.trim() || null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 500));
  return req.inputPath.replace(/\.[^.]+$/, `_${req.action}.${req.outputFormat || "mp4"}`);
}

export async function burnSubtitles(
  videoPath: string,
  subtitlePath: string
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("burn_subtitles", { videoPath, subtitlePath });
  }
  await new Promise((r) => window.setTimeout(r, 650));
  return videoPath.replace(/\.[^.]+$/, "_hardsub.mp4");
}

export async function extractVideoFrame(
  videoPath: string,
  timestamp: string,
  format: string
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("extract_video_frame", { videoPath, timestamp, format });
  }
  await new Promise((r) => window.setTimeout(r, 350));
  return videoPath.replace(/\.[^.]+$/, `_frame.${format}`);
}

export async function inspectLocalMedia(
  inputPath: string
): Promise<LocalMediaInfo> {
  if (isTauriRuntime()) {
    return invoke<LocalMediaInfo>("inspect_local_media", { inputPath });
  }
  await new Promise((r) => window.setTimeout(r, 300));
  return {
    filename: inputPath.split(/[\\/]/).pop() || "sample.mp4",
    format: "mov,mp4,m4a,3gp,3g2,mj2",
    durationSecs: 245.6,
    fileSize: 84_200_000,
    videoCodec: "h264",
    width: 1920,
    height: 1080,
    fps: 60,
    audioCodec: "aac",
    sampleRate: 48000,
    channels: "stereo",
    bitrateKbps: 2742,
  };
}

export async function listTtsVoices(): Promise<string[]> {
  if (isTauriRuntime()) {
    return invoke<string[]>("list_tts_voices");
  }
  return ["Microsoft David Desktop", "Microsoft Zira Desktop"];
}

export async function textToSpeechFile(req: {
  text: string;
  voice?: string;
  rate?: number;
  outputFormat: string;
  saveDir: string;
}): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("text_to_speech_file", {
      text: req.text,
      voice: req.voice?.trim() || null,
      rate: req.rate ?? null,
      outputFormat: req.outputFormat,
      saveDir: req.saveDir,
    });
  }
  await new Promise((r) => window.setTimeout(r, 500));
  return `${req.saveDir}\\hdm_tts_${Date.now()}.${req.outputFormat}`;
}

export async function testCookieSource(cookieSource: string): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("test_cookie_source", { cookieSource });
  }
  await new Promise((r) => window.setTimeout(r, 400));
  return `Cookies valid (${cookieSource})`;
}

export async function getAvailableEncoders(): Promise<string[]> {
  if (isTauriRuntime()) {
    return invoke<string[]>("get_available_encoders");
  }
  return ["libx264"];
}

export async function updateYtdlpTool(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("update_ytdlp_tool");
  }
  await new Promise((r) => window.setTimeout(r, 700));
  return "2025.03.14";
}

export async function transformVideo(req: {
  inputPath: string;
  speed?: number;
  rotate?: string;
  cropVertical?: boolean;
}): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("transform_video", {
      inputPath: req.inputPath,
      speed: req.speed ?? null,
      rotate: req.rotate?.trim() || null,
      cropVertical: req.cropVertical ?? null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 600));
  return req.inputPath.replace(/\.[^.]+$/, "_transformed.mp4");
}

export async function checkMediaTools(): Promise<MediaToolsStatus> {
  if (isTauriRuntime()) {
    return invoke<MediaToolsStatus>("check_media_tools");
  }
  return {
    ytdlpAvailable: true,
    ytdlpVersion: "2025.01.15",
    ffmpegAvailable: true,
    ffmpegPath: "C:\\Users\\AppData\\Local\\HDM\\bin\\ffmpeg.exe",
  };
}

export async function installFfmpegLocal(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>("install_ffmpeg_local");
  }
  await new Promise((r) => window.setTimeout(r, 800));
  return "C:\\Users\\AppData\\Local\\HDM\\bin\\ffmpeg.exe";
}

export async function cancelDownload(id: string, deleteFile: boolean): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("cancel_download", { id, deleteFile });
    return;
  }
  mockDownloads = mockDownloads.filter((d) => d.id !== id);
  emitMockDownloads();
}

export async function clearCompletedDownloads(): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>("clear_completed_downloads");
  }
  const before = mockDownloads.length;
  mockDownloads = mockDownloads.filter((d) => d.status !== "completed");
  const removed = before - mockDownloads.length;
  if (removed > 0) emitMockDownloads();
  return removed;
}

export async function previewZipUrl(
  url: string,
  headers?: Record<string, string> | null
): Promise<ZipPreviewResult> {
  if (isTauriRuntime()) {
    return invoke<ZipPreviewResult>("preview_zip_url", {
      url,
      headers: headers ?? null,
    });
  }
  await new Promise((r) => window.setTimeout(r, 350));
  return {
    totalEntries: 3,
    totalUnpackedSize: 15_728_640,
    truncated: false,
    entries: [
      {
        name: "README.txt",
        packedSize: 1024,
        uncompressedSize: 2048,
        modified: "2026-12-16 10:00",
        isDir: false,
      },
      {
        name: "bin/",
        packedSize: 0,
        uncompressedSize: 0,
        modified: "2026-12-16 10:00",
        isDir: true,
      },
      {
        name: "bin/hdm-cli.exe",
        packedSize: 6_291_456,
        uncompressedSize: 15_726_592,
        modified: "2026-12-16 10:00",
        isDir: false,
      },
    ],
  };
}

export async function previewZipItem(id: string): Promise<ZipPreviewResult> {
  if (isTauriRuntime()) {
    return invoke<ZipPreviewResult>("preview_zip_item", { id });
  }
  return previewZipUrl(`https://example.com/${id}.zip`, null);
}

export async function renameDownloadFile(
  id: string,
  newFilename: string
): Promise<DownloadItem> {
  if (isTauriRuntime()) {
    return invoke<DownloadItem>("rename_download_file", { id, newFilename });
  }
  let updated: DownloadItem | null = null;
  mockDownloads = mockDownloads.map((d) => {
    if (d.id !== id) return d;
    updated = { ...d, filename: newFilename };
    return updated;
  });
  emitMockDownloads();
  if (!updated) throw new Error("Download not found");
  return updated;
}

export async function cleanupMissingDownloads(): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>("cleanup_missing_downloads");
  }
  return 0;
}

export async function takePendingBatchLinks(): Promise<IncomingBatchLinks | null> {
  if (isTauriRuntime()) {
    return invoke<IncomingBatchLinks | null>("take_pending_batch_links");
  }
  return null;
}

export async function listenBrowserBatchLinks(
  handler: (batch: IncomingBatchLinks) => void
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    return listen<IncomingBatchLinks>("browser-batch-links", (event) => {
      handler(event.payload);
    });
  }
  return () => {};
}

export async function verifyFileHash(id: string): Promise<HashResult> {
  if (isTauriRuntime()) {
    return invoke<HashResult>("verify_file_hash", { id });
  }
  const target = mockDownloads.find((d) => d.id === id);
  const sha256 =
    target?.expectedHash && target.expectedHash.length === 64
      ? target.expectedHash.toLowerCase()
      : "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a";
  const md5 =
    target?.expectedHash && target.expectedHash.length === 32
      ? target.expectedHash.toLowerCase()
      : "9e107d9d372bb6826bd81d3542a419d6";
  const matched = target?.expectedHash
    ? target.expectedHash.toLowerCase() === sha256 ||
      target.expectedHash.toLowerCase() === md5
    : null;
  mockDownloads = mockDownloads.map((d) =>
    d.id === id ? { ...d, sha256, md5, hashMatched: matched } : d
  );
  emitMockDownloads();
  return { sha256, md5, matched };
}

export async function getSettings(): Promise<AppSettings> {
  if (isTauriRuntime()) {
    return invoke<AppSettings>("get_settings");
  }
  return { ...mockSettings };
}

export async function updateSettings(settings: AppSettings): Promise<AppSettings> {
  if (isTauriRuntime()) {
    return invoke<AppSettings>("update_settings", { settings });
  }
  mockSettings = { ...settings };
  mockBridge = { ...mockBridge, port: settings.wsPort, token: settings.wsToken };
  mockBridgeListeners.forEach((cb) => cb({ ...mockBridge }));
  return { ...mockSettings };
}

export async function getBridgeStatus(): Promise<BridgeStatus> {
  if (isTauriRuntime()) {
    return invoke<BridgeStatus>("get_bridge_status");
  }
  return { ...mockBridge };
}

export async function openDownloadFolder(id: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_download_folder", { id });
  }
}

export async function openDownloadedFile(id: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_downloaded_file", { id });
  }
}

export async function pickDirectory(defaultPath?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return defaultPath || mockSettings.defaultSaveDir;
  }
  const selected = await openDialog({
    directory: true,
    multiple: false,
    defaultPath: defaultPath || undefined,
  });
  return typeof selected === "string" ? selected : null;
}

export async function pickFile(
  filters?: { name: string; extensions: string[] }[]
): Promise<string | null> {
  if (!isTauriRuntime()) {
    return "C:\\Users\\Downloads\\sample.mp4";
  }
  const selected = await openDialog({
    directory: false,
    multiple: false,
    filters,
  });
  return typeof selected === "string" ? selected : null;
}

export async function pickMultipleFiles(
  filters?: { name: string; extensions: string[] }[]
): Promise<string[]> {
  if (!isTauriRuntime()) {
    return [
      "C:\\Users\\Downloads\\clip_01.mp4",
      "C:\\Users\\Downloads\\clip_02.mp4",
    ];
  }
  const selected = await openDialog({
    directory: false,
    multiple: true,
    filters,
  });
  if (Array.isArray(selected)) {
    return selected.filter((item): item is string => typeof item === "string");
  }
  if (typeof selected === "string") {
    return [selected];
  }
  return [];
}

export async function saveFileDialog(
  defaultName: string,
  filters?: { name: string; extensions: string[] }[]
): Promise<string | null> {
  if (!isTauriRuntime()) {
    return `C:\\Users\\Downloads\\${defaultName}`;
  }
  const selected = await saveDialog({
    defaultPath: defaultName,
    filters,
  });
  return typeof selected === "string" ? selected : null;
}

export async function exportDownloadsList(
  path: string,
  format: "txt" | "ef2"
): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>("export_downloads_list", { path, format });
  }
  return mockDownloads.length;
}

export async function parseImportFile(path: string): Promise<string[]> {
  if (isTauriRuntime()) {
    return invoke<string[]>("parse_import_file", { path });
  }
  return mockDownloads.map((d) => d.url);
}

export async function openFileFolder(filePath: string): Promise<void> {
  if (!isTauriRuntime() || !filePath.trim()) return;
  try {
    await revealItemInDir(filePath);
  } catch {
    // Ignore if platform opener fails
  }
}

export async function listenDownloadsUpdated(
  handler: (items: DownloadItem[]) => void
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    return listen<DownloadItem[]>("downloads-updated", (event) => {
      handler(event.payload);
    });
  }
  ensureMockTicker();
  mockDownloadListeners.add(handler);
  return () => {
    mockDownloadListeners.delete(handler);
  };
}

export async function listenBridgeStatus(
  handler: (status: BridgeStatus) => void
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    return listen<BridgeStatus>("bridge-status", (event) => {
      handler(event.payload);
    });
  }
  mockBridgeListeners.add(handler);
  return () => {
    mockBridgeListeners.delete(handler);
  };
}

// ---------- HDM TurboCopy IPC ----------

let mockTurboJobs: TurboCopyJob[] = [];
const mockTurboListeners = new Set<(jobs: TurboCopyJob[]) => void>();

function emitMockTurboJobs() {
  const snap = mockTurboJobs.map((j) => ({ ...j }));
  mockTurboListeners.forEach((cb) => cb(snap));
}

export async function getTurboCopyJobs(): Promise<TurboCopyJob[]> {
  if (isTauriRuntime()) {
    return invoke<TurboCopyJob[]>("get_turbo_copy_jobs");
  }
  return mockTurboJobs.map((j) => ({ ...j }));
}

export async function startTurboCopy(req: TurboCopyRequest): Promise<TurboCopyJob> {
  if (isTauriRuntime()) {
    return invoke<TurboCopyJob[] extends never ? never : TurboCopyJob>("start_turbo_copy", { req });
  }
  const readers = req.mode === "ssd" ? 12 : req.mode === "removable" ? 8 : 10;
  const writers = req.mode === "ssd" ? 8 : req.mode === "removable" ? 3 : req.mode === "burst_tar" ? 1 : 5;
  const totalFiles = 2400;
  const totalBytes = 148_500_000;
  const job: TurboCopyJob = {
    id: `tc-${Date.now()}`,
    sourceDir: req.sourceDir,
    destDir: req.destDir,
    mode: req.mode,
    status: "copying",
    totalFiles,
    copiedFiles: 0,
    totalBytes,
    copiedBytes: 0,
    speedBytesPerSec: 84_000_000,
    filesPerSec: 1350,
    readerThreads: readers,
    writerThreads: writers,
    verifyHash: req.verifyHash,
    verifiedCount: 0,
    error: null,
    createdAt: new Date().toISOString(),
  };
  mockTurboJobs = [job, ...mockTurboJobs];
  emitMockTurboJobs();

  const interval = window.setInterval(() => {
    const current = mockTurboJobs.find((j) => j.id === job.id);
    if (!current || (current.status !== "copying" && current.status !== "scanning")) {
      window.clearInterval(interval);
      return;
    }
    const nextFiles = Math.min(current.totalFiles, current.copiedFiles + 320);
    const ratio = nextFiles / current.totalFiles;
    const nextBytes = Math.min(current.totalBytes, Math.floor(current.totalBytes * ratio));
    const done = nextFiles >= current.totalFiles;
    mockTurboJobs = mockTurboJobs.map((j) =>
      j.id === job.id
        ? {
            ...j,
            copiedFiles: nextFiles,
            copiedBytes: nextBytes,
            verifiedCount: j.verifyHash ? nextFiles : 0,
            speedBytesPerSec: done ? 0 : 72_000_000 + Math.floor(Math.random() * 48_000_000),
            filesPerSec: done ? 0 : 1100 + Math.floor(Math.random() * 700),
            status: done ? "completed" : "copying",
          }
        : j
    );
    emitMockTurboJobs();
    if (done) window.clearInterval(interval);
  }, 400);

  return job;
}

export async function cancelTurboCopy(id: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("cancel_turbo_copy", { id });
    return;
  }
  mockTurboJobs = mockTurboJobs.map((j) =>
    j.id === id ? { ...j, status: "cancelled", speedBytesPerSec: 0, filesPerSec: 0 } : j
  );
  emitMockTurboJobs();
}

export async function runTurboBenchmark(): Promise<TurboBenchmarkResult> {
  if (isTauriRuntime()) {
    return invoke<TurboBenchmarkResult>("run_turbo_benchmark");
  }
  await new Promise((r) => window.setTimeout(r, 900));
  return {
    fileCount: 1000,
    totalBytes: 18_432_000,
    singleThreadMs: 842,
    singleThreadMbPerSec: 20.88,
    turboMs: 214,
    turboMbPerSec: 82.14,
    speedupRatio: 3.93,
    verifiedOk: true,
  };
}

export async function listenTurboCopyUpdated(
  handler: (jobs: TurboCopyJob[]) => void
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    return listen<TurboCopyJob[]>("turbocopy-updated", (event) => {
      handler(event.payload);
    });
  }
  mockTurboListeners.add(handler);
  return () => {
    mockTurboListeners.delete(handler);
  };
}

export async function getFileIcon(
  filename: string,
  savePath?: string | null,
  completed?: boolean
): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  try {
    return await invoke<string | null>("get_file_icon", {
      filename,
      savePath: savePath ?? null,
      completed: Boolean(completed),
    });
  } catch {
    return null;
  }
}

export async function setDownloadQueue(id: string, queueName: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("set_download_queue", { id, queueName });
    return;
  }
  const idx = mockDownloads.findIndex((d) => d.id === id);
  if (idx >= 0) {
    mockDownloads[idx] = { ...mockDownloads[idx], queueName };
    emitMockDownloads();
  }
}

export async function cancelMediaToolJob(): Promise<boolean> {
  if (isTauriRuntime()) {
    return invoke<boolean>("cancel_media_tool_job");
  }
  return false;
}

export async function listenMediaToolProgress(
  handler: (progress: import("../types").MediaToolProgress) => void
): Promise<UnlistenFn> {
  if (isTauriRuntime()) {
    return listen<import("../types").MediaToolProgress>("media-tool-progress", (event) => {
      handler(event.payload);
    });
  }
  return () => {};
}

export async function clearFinishedTurboJobs(): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>("clear_finished_turbo_jobs");
  }
  const before = mockTurboJobs.length;
  mockTurboJobs = mockTurboJobs.filter(
    (j) =>
      j.status === "scanning" ||
      j.status === "copying" ||
      j.status === "verifying" ||
      j.status === "running"
  );
  emitMockTurboJobs();
  return before - mockTurboJobs.length;
}

export async function openLocalFolder(path: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_local_folder", { path });
  }
}

export async function pauseTurboCopy(id: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("pause_turbo_copy", { id });
  }
}

export async function resumeTurboCopy(id: string): Promise<TurboCopyJob | null> {
  if (isTauriRuntime()) {
    return invoke<TurboCopyJob>("resume_turbo_copy", { id });
  }
  return null;
}

export async function listSiteLogins(): Promise<import("../types").SiteLoginPublic[]> {
  if (isTauriRuntime()) {
    return invoke<import("../types").SiteLoginPublic[]>("list_site_logins");
  }
  return [];
}

export async function upsertSiteLogin(args: {
  id?: string | null;
  pattern: string;
  username: string;
  password: string;
}): Promise<import("../types").SiteLoginPublic[]> {
  if (isTauriRuntime()) {
    return invoke<import("../types").SiteLoginPublic[]>("upsert_site_login", {
      id: args.id ?? null,
      pattern: args.pattern,
      username: args.username,
      password: args.password,
    });
  }
  return [];
}

export async function deleteSiteLogin(id: string): Promise<import("../types").SiteLoginPublic[]> {
  if (isTauriRuntime()) {
    return invoke<import("../types").SiteLoginPublic[]>("delete_site_login", { id });
  }
  return [];
}

export async function syncQueueNow(queueName: string): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>("sync_queue_now", { queueName });
  }
  return 0;
}

export async function openDropTargetWindow(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke("open_drop_target_window");
  }
}

export async function checkHdmUpdate(): Promise<import("../types").HdmUpdateInfo> {
  if (isTauriRuntime()) {
    return invoke<import("../types").HdmUpdateInfo>("check_hdm_update");
  }
  return {
    currentVersion: "4.4.1",
    latestVersion: "4.4.1",
    hasUpdate: false,
    releaseUrl: "https://github.com/bachiep/HDM/releases/latest",
    installerUrl: null,
    notes: "",
  };
}
