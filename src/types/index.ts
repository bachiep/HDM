export type ChunkStatus = "pending" | "active" | "done" | "error";

export interface ChunkProgress {
  id: number;
  start: number;
  end: number;
  downloaded: number;
  status: ChunkStatus | string;
}

export type DownloadStatus =
  | "queued"
  | "downloading"
  | "paused"
  | "completed"
  | "error"
  | "verifying";

export type DownloadCategory =
  | "Videos"
  | "Audio"
  | "Documents"
  | "Archives"
  | "Programs"
  | "Other";

export const DOWNLOAD_CATEGORIES: DownloadCategory[] = [
  "Videos",
  "Audio",
  "Documents",
  "Archives",
  "Programs",
  "Other",
];

export interface DownloadItem {
  id: string;
  url: string;
  filename: string;
  savePath: string;
  category: DownloadCategory | string;
  status: DownloadStatus | string;
  totalSize: number | null;
  downloadedSize: number;
  speedBytesPerSec: number;
  etaSeconds: number | null;
  connections: number;
  resumable: boolean;
  isMedia: boolean;
  segmented?: boolean;
  chunks: ChunkProgress[];
  expectedHash: string | null;
  sha256: string | null;
  md5: string | null;
  hashMatched: boolean | null;
  error: string | null;
  createdAt: string;
  speedLimitKbps?: number;
}

export interface AddDownloadRequest {
  url: string;
  filename?: string;
  saveDir?: string;
  connections?: number;
  category?: string;
  expectedHash?: string;
  useYtdlp?: boolean;
  headers?: Record<string, string>;
  startPaused?: boolean;
}

export interface ProbeUrlResult {
  url: string;
  filename: string;
  totalSize: number | null;
  resumable: boolean;
  category: string;
}

export interface IncomingBrowserDownload {
  url: string;
  filename?: string | null;
  headers?: Record<string, string> | null;
  isMedia: boolean;
}

export type Language = "vi" | "en" | "ja" | "zh" | "ko" | "es" | "fr" | "de";
export type ThemeMode = "dark" | "light";

export type SchedulerOnComplete = "notify" | "none" | "sleep" | "shutdown";

export interface SchedulerConfig {
  enabled: boolean;
  startTime: string;
  stopTime: string;
  onComplete: SchedulerOnComplete | string;
}

export interface AppSettings {
  defaultSaveDir: string;
  maxConcurrentDownloads: number;
  defaultConnections: number;
  speedLimitKbps: number;
  language: Language | string;
  theme: ThemeMode | string;
  autoCategorize: boolean;
  clipboardWatch: boolean;
  wsPort: number;
  wsToken: string;
  scheduler?: SchedulerConfig;
  minimizeToTray?: boolean;
}

export interface ToolCapabilities {
  ytdlpAvailable: boolean;
  ffmpegAvailable: boolean;
  explorerMenuEnabled: boolean;
}

export interface GrabberRequest {
  url: string;
  depth: number;
  extensions: string[];
  maxItems: number;
}

export interface GrabbedResource {
  url: string;
  filename: string;
  resourceType: string;
  extension: string;
}

export interface RefreshUrlRequest {
  id: string;
  newUrl: string;
  headers?: Record<string, string>;
}

export interface ClipboardUrlEvent {
  url: string;
  filename: string;
}

export interface SchedulerEvent {
  kind: string;
  action: string;
}

export interface HashResult {
  sha256: string;
  md5: string;
  matched: boolean | null;
}

export interface BridgeStatus {
  port: number;
  token: string;
  connectedClients: number;
}

export type StatusFilter =
  | "all"
  | "downloading"
  | "completed"
  | "paused"
  | "queued";

export interface ToastMessage {
  id: string;
  text: string;
  tone: "info" | "success" | "warning" | "error";
}

export type ActiveView = "downloads" | "turbocopy";

export type TurboCopyMode = "auto" | "ssd" | "removable" | "burst_tar";

export interface TurboCopyRequest {
  sourceDir: string;
  destDir: string;
  mode: TurboCopyMode;
  verifyHash: boolean;
}

export interface TurboCopyJob {
  id: string;
  sourceDir: string;
  destDir: string;
  mode: TurboCopyMode | string;
  status: string;
  totalFiles: number;
  copiedFiles: number;
  totalBytes: number;
  copiedBytes: number;
  speedBytesPerSec: number;
  filesPerSec: number;
  readerThreads: number;
  writerThreads: number;
  verifyHash: boolean;
  verifiedCount: number;
  error: string | null;
  createdAt: string;
}

export interface TurboBenchmarkResult {
  fileCount: number;
  totalBytes: number;
  singleThreadMs: number;
  singleThreadMbPerSec: number;
  turboMs: number;
  turboMbPerSec: number;
  speedupRatio: number;
  verifiedOk: boolean;
}
