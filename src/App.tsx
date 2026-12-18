import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Clipboard, Download, X } from "lucide-react";
import type {
  ActiveView,
  AddDownloadRequest,
  AppSettings,
  BridgeStatus,
  ClipboardUrlEvent,
  DownloadCategory,
  DownloadItem,
  IncomingBatchLinks,
  Language,
  StatusFilter,
  ThemeMode,
  ToastMessage,
  TurboCopyJob,
  TurboCopyRequest,
  ZipPreviewResult,
} from "./types";
import { getTranslator, normalizeLanguage } from "./i18n";
import { playEventSound } from "./lib/sounds";
import {
  extractFilenameFromUrl,
  formatSpeed,
  isMediaPlatformUrl,
  isValidHttpUrl,
  normalizeCategory,
} from "./lib/format";
import {
  addDownload,
  cancelDownload,
  cancelTurboCopy,
  clearFinishedTurboJobs,
  cleanupMissingDownloads,
  clearCompletedDownloads,
  exportDownloadsList,
  getBridgeStatus,
  getClipboardUrl,
  getDownloads,
  getSettings,
  getTurboCopyJobs,
  isTauriRuntime,
  listenBridgeStatus,
  listenBrowserBatchLinks,
  listenClipboardUrlDetected,
  listenDownloadsUpdated,
  listenOpenTurboCopyDir,
  listenSchedulerEvent,
  listenTurboCopyUpdated,
  moveDownloadPriority,
  openConfirmWindow,
  openDownloadedFile,
  openDownloadFolder,
  openDropTargetWindow,
  openProgressWindow,
  parseImportFile,
  pauseAllDownloads,
  pauseDownload,
  pickFile,
  previewZipItem,
  previewZipUrl,
  refreshDownloadUrl,
  renameDownloadFile,
  resumeAllDownloads,
  resumeDownload,
  runTurboBenchmark,
  saveFileDialog,
  setDownloadQueue,
  startQueue,
  startTurboCopy,
  stopQueue,
  takePendingBatchLinks,
  updateSettings,
  verifyFileHash,
} from "./lib/tauri";
import { Sidebar } from "./components/Sidebar";
import { Toolbar } from "./components/Toolbar";
import { DownloadTable } from "./components/DownloadTable";
import { AddDownloadModal } from "./components/AddDownloadModal";
import { DeleteConfirmModal } from "./components/DeleteConfirmModal";
import { RefreshLinkModal } from "./components/RefreshLinkModal";

const BatchImportModal = React.lazy(() =>
  import("./components/BatchImportModal").then((m) => ({ default: m.BatchImportModal }))
);
const SettingsModal = React.lazy(() =>
  import("./components/SettingsModal").then((m) => ({ default: m.SettingsModal }))
);
const DownloadPropertiesModal = React.lazy(() =>
  import("./components/DownloadPropertiesModal").then((m) => ({
    default: m.DownloadPropertiesModal,
  }))
);
const ZipPreviewModal = React.lazy(() =>
  import("./components/ZipPreviewModal").then((m) => ({ default: m.ZipPreviewModal }))
);
const TurboCopyPanel = React.lazy(() =>
  import("./components/TurboCopyPanel").then((m) => ({ default: m.TurboCopyPanel }))
);
const MediaToolsPanel = React.lazy(() =>
  import("./components/MediaToolsPanel").then((m) => ({ default: m.MediaToolsPanel }))
);
const SiteGrabberModal = React.lazy(() =>
  import("./components/SiteGrabberModal").then((m) => ({ default: m.SiteGrabberModal }))
);

function extractHttpUrlsFromText(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const rawLine of raw.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (
      !line ||
      line === "<" ||
      line === ">" ||
      line.startsWith("#") ||
      line.toLowerCase().startsWith("cookie:") ||
      line.toLowerCase().startsWith("referer:")
    ) {
      continue;
    }
    for (const token of line.split(/\s+/)) {
      const candidate = token.trim();
      if (isValidHttpUrl(candidate) && !seen.has(candidate)) {
        seen.add(candidate);
        out.push(candidate);
      }
    }
  }
  return out;
}

const DEFAULT_SETTINGS: AppSettings = {
  defaultSaveDir: "",
  maxConcurrentDownloads: 3,
  defaultConnections: 8,
  speedLimitKbps: 0,
  language: "vi",
  theme: "light",
  autoCategorize: true,
  clipboardWatch: false,
  wsPort: 45890,
  wsToken: "",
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

export const App: React.FC = () => {
  const [downloads, setDownloads] = useState<DownloadItem[]>([]);
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_SETTINGS);
  const [bridgeStatus, setBridgeStatus] = useState<BridgeStatus>({
    port: 45890,
    token: "",
    connectedClients: 0,
  });

  // Filters & Selection
  const [activeView, setActiveView] = useState<ActiveView>("downloads");
  const [turboJobs, setTurboJobs] = useState<TurboCopyJob[]>([]);
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [categoryFilter, setCategoryFilter] = useState<DownloadCategory | null>(null);
  const [queueFilter, setQueueFilter] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [verifyingId, setVerifyingId] = useState<string | null>(null);

  // Modals & Prompts
  const [addModalOpen, setAddModalOpen] = useState(false);
  const [addModalInitialUrl, setAddModalInitialUrl] = useState("");
  const [batchModalOpen, setBatchModalOpen] = useState(false);
  const [batchInitialText, setBatchInitialText] = useState("");
  const [incomingBatch, setIncomingBatch] = useState<IncomingBatchLinks | null>(null);
  const [grabberModalOpen, setGrabberModalOpen] = useState(false);
  const [settingsModalOpen, setSettingsModalOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<DownloadItem | null>(null);
  const [renameTarget, setRenameTarget] = useState<DownloadItem | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [zipPreviewOpen, setZipPreviewOpen] = useState(false);
  const [zipPreviewFilename, setZipPreviewFilename] = useState("");
  const [zipPreviewLoading, setZipPreviewLoading] = useState(false);
  const [zipPreviewError, setZipPreviewError] = useState<string | null>(null);
  const [zipPreviewResult, setZipPreviewResult] = useState<ZipPreviewResult | null>(null);
  const [propertiesTarget, setPropertiesTarget] = useState<DownloadItem | null>(null);
  const [refreshTarget, setRefreshTarget] = useState<DownloadItem | null>(null);
  const [clipboardPrompt, setClipboardPrompt] = useState<ClipboardUrlEvent | null>(null);
  const [turboPrefillDir, setTurboPrefillDir] = useState<string | null>(null);
  const [isDragOver, setIsDragOver] = useState(false);

  // Real-time throughput tracking
  const [toasts, setToasts] = useState<ToastMessage[]>([]);

  const searchInputRef = useRef<HTMLInputElement>(null);
  const lastClipboardRef = useRef<string>("");
  const currentSpeedRef = useRef<number>(0);

  const isPreviewMode = !isTauriRuntime();
  const language: Language = normalizeLanguage(settings.language);
  const theme: ThemeMode = settings.theme === "light" ? "light" : "dark";
  const t = useMemo(() => getTranslator(language), [language]);

  const pushToast = useCallback(
    (text: string, tone: ToastMessage["tone"] = "info") => {
      const id = `${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
      setToasts((prev) => [...prev.slice(-3), { id, text, tone }]);
      window.setTimeout(() => {
        setToasts((prev) => prev.filter((item) => item.id !== id));
      }, 3400);
    },
    []
  );

  // Sync theme to document root
  useEffect(() => {
    const root = document.documentElement;
    root.setAttribute("data-theme", theme);
    root.classList.toggle("dark", theme === "dark");
  }, [theme]);

  // Initial load + Tauri event subscriptions
  useEffect(() => {
    let active = true;
    let unlistenDownloads: (() => void) | null = null;
    let unlistenBridge: (() => void) | null = null;
    let unlistenTurbo: (() => void) | null = null;
    let unlistenClipboard: (() => void) | null = null;
    let unlistenTurboDir: (() => void) | null = null;
    let unlistenScheduler: (() => void) | null = null;
    let unlistenBatchLinks: (() => void) | null = null;

    (async () => {
      try {
        const [initialDownloads, initialSettings, initialBridge, initialTurbo, pendingBatch] =
          await Promise.all([
            getDownloads(),
            getSettings(),
            getBridgeStatus(),
            getTurboCopyJobs(),
            takePendingBatchLinks(),
          ]);
        if (!active) return;
        setDownloads(initialDownloads);
        setSettings(initialSettings);
        setBridgeStatus(initialBridge);
        setTurboJobs(initialTurbo);
        if (pendingBatch && pendingBatch.links.length > 0) {
          setActiveView("downloads");
          setIncomingBatch(pendingBatch);
          setBatchInitialText("");
          setBatchModalOpen(true);
        }
      } catch (err) {
        console.error("HDM initialization error:", err);
      }

      try {
        unlistenDownloads = await listenDownloadsUpdated((items) => {
          if (active) {
            setDownloads(items);
          }
        });
        unlistenBridge = await listenBridgeStatus((status) => {
          if (active) setBridgeStatus(status);
        });
        unlistenTurbo = await listenTurboCopyUpdated((jobs) => {
          if (active) setTurboJobs(jobs);
        });
        unlistenClipboard = await listenClipboardUrlDetected((ev) => {
          if (active && ev.url) {
            setClipboardPrompt(ev);
          }
        });
        unlistenTurboDir = await listenOpenTurboCopyDir((dir) => {
          if (active) {
            if (dir) setTurboPrefillDir(dir);
            setActiveView("turbocopy");
          }
        });
        unlistenScheduler = await listenSchedulerEvent((ev) => {
          if (!active || !ev) return;
          const text =
            typeof ev === "string"
              ? ev
              : `Scheduler: ${ev.kind}${ev.action ? ` (${ev.action})` : ""}`;
          pushToast(text, "info");
        });
        unlistenBatchLinks = await listenBrowserBatchLinks((batch) => {
          if (!active || !batch || batch.links.length === 0) return;
          setActiveView("downloads");
          setIncomingBatch(batch);
          setBatchInitialText("");
          setBatchModalOpen(true);
        });
      } catch (err) {
        console.error("HDM event listener error:", err);
      }
    })();

    return () => {
      active = false;
      unlistenDownloads?.();
      unlistenBridge?.();
      unlistenTurbo?.();
      unlistenClipboard?.();
      unlistenTurboDir?.();
      unlistenScheduler?.();
      unlistenBatchLinks?.();
    };
  }, [pushToast]);

  // Aggregate live speed & active threads
  const aggregateSpeed = useMemo(
    () =>
      downloads.reduce(
        (sum, d) => sum + (d.status === "downloading" ? d.speedBytesPerSec : 0),
        0
      ),
    [downloads]
  );

  const prevStatusRef = useRef<Map<string, string>>(new Map());

  useEffect(() => {
    currentSpeedRef.current = aggregateSpeed;
  }, [aggregateSpeed]);

  useEffect(() => {
    const prev = prevStatusRef.current;
    const next = new Map<string, string>();
    let playedComplete = false;
    let playedError = false;
    for (const d of downloads) {
      next.set(d.id, d.status);
      const oldStatus = prev.get(d.id);
      if (oldStatus && oldStatus !== d.status && (oldStatus === "downloading" || oldStatus === "verifying")) {
        if (d.status === "completed" && !playedComplete) {
          playedComplete = true;
          playEventSound("complete");
        } else if (d.status === "error" && !playedError) {
          playedError = true;
          playEventSound("error");
        }
      }
    }
    prevStatusRef.current = next;
  }, [downloads]);

  const handleIncomingUrls = useCallback(async (urls: string[]) => {
    if (urls.length === 1) {
      await openConfirmWindow({
        url: urls[0],
        isMedia: isMediaPlatformUrl(urls[0]),
      });
    } else if (urls.length > 1) {
      setBatchInitialText(urls.join("\n"));
      setBatchModalOpen(true);
    }
  }, []);

  // Keyboard shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const isEditing =
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable);

      const noModalOpen =
        !deleteTarget &&
        !propertiesTarget &&
        !refreshTarget &&
        !grabberModalOpen &&
        !addModalOpen &&
        !batchModalOpen &&
        !settingsModalOpen;

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "n") {
        e.preventDefault();
        setAddModalInitialUrl("");
        setAddModalOpen(true);
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        searchInputRef.current?.focus();
      } else if (
        (e.ctrlKey || e.metaKey) &&
        e.key.toLowerCase() === "v" &&
        !isEditing &&
        noModalOpen
      ) {
        e.preventDefault();
        void (async () => {
          let raw = "";
          try {
            raw = await navigator.clipboard.readText();
          } catch {
            // Fallback to native Rust clipboard probe
          }
          let urls = extractHttpUrlsFromText(raw);
          if (urls.length === 0) {
            try {
              const single = await getClipboardUrl();
              if (single && isValidHttpUrl(single)) {
                urls = [single];
              }
            } catch {
              // ignore
            }
          }
          if (urls.length > 0) {
            await handleIncomingUrls(urls);
          }
        })();
      } else if (e.key === "Escape") {
        if (deleteTarget) setDeleteTarget(null);
        else if (propertiesTarget) setPropertiesTarget(null);
        else if (refreshTarget) setRefreshTarget(null);
        else if (grabberModalOpen) setGrabberModalOpen(false);
        else if (addModalOpen) setAddModalOpen(false);
        else if (batchModalOpen) setBatchModalOpen(false);
        else if (settingsModalOpen) setSettingsModalOpen(false);
        else if (selectedId || selectedIds.size > 0) {
          setSelectedId(null);
          setSelectedIds(new Set());
        }
      } else if (
        (e.ctrlKey || e.metaKey) &&
        e.key.toLowerCase() === "a" &&
        !isEditing &&
        activeView === "downloads"
      ) {
        e.preventDefault();
        const allIds = filteredDownloads.map((d) => d.id);
        setSelectedIds(new Set(allIds));
        if (allIds.length > 0 && !selectedId) setSelectedId(allIds[0]);
      } else if (
        !isEditing &&
        !deleteTarget &&
        !propertiesTarget &&
        !refreshTarget &&
        !grabberModalOpen &&
        !addModalOpen &&
        !batchModalOpen &&
        !settingsModalOpen &&
        activeView === "downloads"
      ) {
        const current = downloads.find((d) => d.id === selectedId) ?? null;
        if (!current) return;
        if (e.key === "Delete") {
          e.preventDefault();
          setDeleteTarget(current);
        } else if (e.key === " ") {
          e.preventDefault();
          if (current.status === "downloading") {
            void pauseDownload(current.id);
          } else if (current.status !== "completed") {
            void resumeDownload(current.id);
          }
        } else if (e.key === "Enter") {
          e.preventDefault();
          if (current.status === "completed") {
            void openDownloadedFile(current.id);
          } else {
            void openProgressWindow(current.id);
          }
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    activeView,
    downloads,
    deleteTarget,
    propertiesTarget,
    refreshTarget,
    grabberModalOpen,
    addModalOpen,
    batchModalOpen,
    settingsModalOpen,
    selectedId,
    handleIncomingUrls,
  ]);

  // Browser preview fallback for Clipboard URL Watch (native Tauri uses Rust clipboard-url-detected event)
  useEffect(() => {
    if (!settings.clipboardWatch || isTauriRuntime()) return;
    const onFocus = async () => {
      try {
        const clip = (await navigator.clipboard.readText()).trim();
        if (
          clip &&
          clip !== lastClipboardRef.current &&
          isValidHttpUrl(clip) &&
          !downloads.some((d) => d.url === clip)
        ) {
          lastClipboardRef.current = clip;
          setClipboardPrompt({
            url: clip,
            filename: extractFilenameFromUrl(clip),
          });
        }
      } catch {
        // Clipboard permission denied or unavailable; ignore quietly
      }
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [settings.clipboardWatch, downloads]);

  // Filtered list
  const filteredDownloads = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return downloads.filter((item) => {
      if (categoryFilter !== null) {
        if (normalizeCategory(item.category) !== categoryFilter) return false;
      } else if (statusFilter !== "all") {
        if (statusFilter === "downloading") {
          if (item.status !== "downloading" && item.status !== "verifying") return false;
        } else if (item.status !== statusFilter) {
          return false;
        }
      }

      if (queueFilter) {
        if ((item.queueName || "main").toLowerCase() !== queueFilter.toLowerCase()) {
          return false;
        }
      }

      if (q) {
        const hay = `${item.filename} ${item.url} ${item.category}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [downloads, statusFilter, categoryFilter, queueFilter, searchQuery]);

  const selectedItem = useMemo(
    () => downloads.find((d) => d.id === selectedId) ?? null,
    [downloads, selectedId]
  );

  const hasActiveDownloads = useMemo(
    () => downloads.some((d) => d.status === "downloading"),
    [downloads]
  );

  const hasPausedDownloads = useMemo(
    () => downloads.some((d) => d.status === "paused"),
    [downloads]
  );

  const hasCompletedDownloads = useMemo(
    () => downloads.some((d) => d.status === "completed"),
    [downloads]
  );

  // Handlers
  const handlePersistSettings = useCallback(
    async (next: AppSettings, notify = false) => {
      setSettings(next);
      try {
        const saved = await updateSettings(next);
        setSettings(saved);
        if (notify) pushToast(t("settingsSaved"), "success");
      } catch (err) {
        pushToast(err instanceof Error ? err.message : String(err), "error");
      }
    },
    [pushToast, t]
  );

  const handleLanguageChange = (lang: Language) => {
    void handlePersistSettings({ ...settings, language: lang }, false);
  };

  const handleToggleTheme = () => {
    const nextTheme: ThemeMode = theme === "dark" ? "light" : "dark";
    void handlePersistSettings({ ...settings, theme: nextTheme }, false);
  };

  const handleCopyText = async (text: string, successMsg: string) => {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      pushToast(successMsg, "success");
    } catch {
      pushToast(successMsg, "info");
    }
  };

  const handleAddDownload = async (req: AddDownloadRequest) => {
    const item = await addDownload(req);
    setSelectedId(item.id);
    if (!req.startPaused) {
      void openProgressWindow(item.id);
    }
    pushToast(t("toastAdded"), "success");
  };

  const handleBatchImport = async (requests: AddDownloadRequest[]) => {
    for (const req of requests) {
      await addDownload(req);
    }
    pushToast(`${requests.length} ${t("toastBatchAdded")}`, "success");
  };

  const handlePauseAll = async () => {
    try {
      await pauseAllDownloads();
      pushToast(t("toastPausedAll"), "info");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleResumeAll = async () => {
    try {
      await resumeAllDownloads();
      pushToast(t("toastResumedAll"), "info");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleStartQueue = async (queueName = "main") => {
    try {
      await startQueue(queueName);
      pushToast(t("toastQueueStarted"), "info");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleStopQueue = async (queueName = "main") => {
    try {
      await stopQueue(queueName);
      pushToast(t("toastQueueStopped"), "info");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleAssignQueue = async (ids: string[], queueName: string) => {
    try {
      for (const id of ids) {
        await setDownloadQueue(id, queueName);
      }
      const qLabel =
        queueName === "main"
          ? t("mainQueue")
          : queueName === "secondary"
            ? t("secondaryQueue")
            : queueName;
      pushToast(`${ids.length} → ${qLabel}`, "info");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleSelectRow = (
    id: string,
    opts: { multi: boolean; range: boolean; orderedIds: string[] }
  ) => {
    if (opts.range && selectedId) {
      const a = opts.orderedIds.indexOf(selectedId);
      const b = opts.orderedIds.indexOf(id);
      if (a >= 0 && b >= 0) {
        const [lo, hi] = a < b ? [a, b] : [b, a];
        setSelectedIds(new Set(opts.orderedIds.slice(lo, hi + 1)));
        return;
      }
    }
    if (opts.multi) {
      setSelectedIds((prev) => {
        const next = new Set(prev);
        if (next.has(id)) next.delete(id);
        else next.add(id);
        return next;
      });
      setSelectedId(id);
      return;
    }
    setSelectedId(id);
    setSelectedIds(new Set([id]));
  };

  const handleClearCompleted = async () => {
    try {
      const count = await clearCompletedDownloads();
      pushToast(`${count} ${t("toastClearedCompleted")}`, "info");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleMovePriority = async (id: string, direction: "up" | "down") => {
    try {
      await moveDownloadPriority(id, direction);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleImportFromFile = async () => {
    try {
      const filePath = await pickFile([
        { name: "Download Lists (.txt, .ef2)", extensions: ["txt", "ef2"] },
      ]);
      if (!filePath) return;
      const urls = await parseImportFile(filePath);
      if (urls.length === 0) {
        pushToast(t("toastNoValidUrlsInFile"), "warning");
        return;
      }
      setBatchInitialText(urls.join("\n"));
      setBatchModalOpen(true);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleExportList = async (format: "txt" | "ef2") => {
    try {
      const targetPath = await saveFileDialog(`hdm-downloads.${format}`, [
        {
          name: format === "ef2" ? "IDM Export (.ef2)" : "Text URL List (.txt)",
          extensions: [format],
        },
      ]);
      if (!targetPath) return;
      const count = await exportDownloadsList(targetPath, format);
      pushToast(`${t("toastExportedUrls")}: ${count} (.${format})`, "success");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleRefreshLink = async (id: string, newUrl: string) => {
    await refreshDownloadUrl({ id, newUrl });
    pushToast(t("toastLinkRefreshed"), "success");
  };

  const handleClipboardAccept = async () => {
    if (!clipboardPrompt) return;
    const target = clipboardPrompt;
    setClipboardPrompt(null);
    try {
      await handleAddDownload({
        url: target.url,
        filename: target.filename || undefined,
        saveDir: settings.defaultSaveDir || undefined,
        connections: settings.defaultConnections,
      });
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleVerifyHash = async (id: string) => {
    setVerifyingId(id);
    try {
      const res = await verifyFileHash(id);
      if (res.matched === true) {
        pushToast(t("toastHashMatch"), "success");
      } else if (res.matched === false) {
        pushToast(t("toastHashMismatch"), "error");
      } else {
        pushToast(t("toastHashComputed"), "info");
      }
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setVerifyingId(null);
    }
  };

  const handleConfirmDelete = async (id: string, deleteFile: boolean) => {
    try {
      const targets =
        selectedIds.size > 1 && selectedIds.has(id) ? Array.from(selectedIds) : [id];
      for (const targetId of targets) {
        await cancelDownload(targetId, deleteFile);
      }
      if (targets.includes(selectedId ?? "")) setSelectedId(null);
      setSelectedIds((prev) => {
        const next = new Set(prev);
        targets.forEach((tid) => next.delete(tid));
        return next;
      });
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleOpenZipPreview = async (item: DownloadItem) => {
    setZipPreviewFilename(item.filename);
    setZipPreviewOpen(true);
    setZipPreviewLoading(true);
    setZipPreviewError(null);
    setZipPreviewResult(null);
    try {
      const res =
        item.status === "completed"
          ? await previewZipItem(item.id)
          : await previewZipUrl(item.url, null);
      setZipPreviewResult(res);
    } catch (err) {
      setZipPreviewError(err instanceof Error ? err.message : String(err));
    } finally {
      setZipPreviewLoading(false);
    }
  };

  const handleRenameSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!renameTarget || !renameDraft.trim()) return;
    try {
      await renameDownloadFile(renameTarget.id, renameDraft.trim());
      pushToast(t("renameSuccess"), "success");
      setRenameTarget(null);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleCleanupMissing = async () => {
    try {
      const removed = await cleanupMissingDownloads();
      pushToast(`${t("cleanMissingSuccess")} (${removed})`, "info");
    } catch (err) {
      pushToast(err instanceof Error ? err.message : String(err), "error");
    }
  };

  const handleStartTurboCopy = async (req: TurboCopyRequest) => {
    await startTurboCopy(req);
    pushToast(t("turboToastStarted"), "success");
  };

  const handleCancelTurboCopy = async (id: string) => {
    await cancelTurboCopy(id);
    pushToast(t("turboToastCancelled"), "info");
  };

  const turboActiveCount = useMemo(
    () =>
      turboJobs.filter(
        (j) =>
          j.status === "scanning" ||
          j.status === "copying" ||
          j.status === "verifying" ||
          j.status === "running"
      ).length,
    [turboJobs]
  );

  const activeToken = bridgeStatus.token || settings.wsToken;
  const activeDownloadingCount = downloads.filter((d) => d.status === "downloading").length;

  const handleRootDrop = async (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setIsDragOver(false);
    const parts: string[] = [];
    const uriList = e.dataTransfer.getData("text/uri-list");
    const plain = e.dataTransfer.getData("text/plain");
    if (uriList) parts.push(uriList);
    if (plain) parts.push(plain);
    for (const file of Array.from(e.dataTransfer.files || [])) {
      if (/\.(txt|ef2)$/i.test(file.name)) {
        try {
          parts.push(await file.text());
        } catch {
          // ignore unreadable drop file
        }
      }
    }
    const urls = extractHttpUrlsFromText(parts.join("\n"));
    if (urls.length > 0) {
      await handleIncomingUrls(urls);
    }
  };

  return (
    <div
      className={`idm-app-shell ${isDragOver ? "idm-drag-over" : ""}`}
      onDragOver={(e) => {
        e.preventDefault();
        if (!isDragOver) setIsDragOver(true);
      }}
      onDragLeave={(e) => {
        if (e.currentTarget === e.target) setIsDragOver(false);
      }}
      onDrop={(e) => void handleRootDrop(e)}
    >
      <Toolbar
        activeView={activeView}
        onSelectView={setActiveView}
        selectedItem={selectedItem}
        language={language}
        onLanguageChange={handleLanguageChange}
        theme={theme}
        onToggleTheme={handleToggleTheme}
        onOpenAdd={() => {
          setAddModalInitialUrl("");
          setAddModalOpen(true);
        }}
        onOpenBatch={() => {
          setIncomingBatch(null);
          setBatchInitialText("");
          setBatchModalOpen(true);
        }}
        onImportFromFile={() => void handleImportFromFile()}
        onExportList={(fmt) => void handleExportList(fmt)}
        onOpenSiteGrabber={() => setGrabberModalOpen(true)}
        onOpenDropTarget={() => void openDropTargetWindow()}
        onCleanupMissing={() => void handleCleanupMissing()}
        onOpenSettings={() => setSettingsModalOpen(true)}
        onResumeSelected={() => {
          const bulkIds = selectedIds.size > 1 ? Array.from(selectedIds) : selectedItem ? [selectedItem.id] : [];
          const resumable = downloads.filter(
            (d) => bulkIds.includes(d.id) && d.status !== "downloading" && d.status !== "completed"
          );
          if (resumable.length > 0) {
            resumable.forEach((d) => void resumeDownload(d.id));
          } else {
            void handleResumeAll();
          }
        }}
        onPauseSelected={() => {
          const bulkIds = selectedIds.size > 1 ? Array.from(selectedIds) : selectedItem ? [selectedItem.id] : [];
          downloads
            .filter((d) => bulkIds.includes(d.id) && d.status === "downloading")
            .forEach((d) => void pauseDownload(d.id));
        }}
        onPauseAll={handlePauseAll}
        onResumeAll={handleResumeAll}
        queues={settings.queues}
        onStartQueue={(q) => void handleStartQueue(q)}
        onStopQueue={(q) => void handleStopQueue(q)}
        onClearCompleted={() => void handleClearCompleted()}
        onDeleteSelected={() => {
          if (selectedItem) setDeleteTarget(selectedItem);
        }}
        searchQuery={searchQuery}
        onSearchChange={setSearchQuery}
        searchInputRef={searchInputRef}
        hasActiveDownloads={hasActiveDownloads}
        hasPausedDownloads={hasPausedDownloads}
        hasCompletedDownloads={hasCompletedDownloads}
        t={t}
      />

      <main className="idm-main-split">
        <Sidebar
          downloads={downloads}
          activeView={activeView}
          onSelectView={setActiveView}
          turboActiveCount={turboActiveCount}
          statusFilter={statusFilter}
          categoryFilter={categoryFilter}
          queueFilter={queueFilter}
          queues={settings.queues}
          onSelectStatus={setStatusFilter}
          onSelectCategory={setCategoryFilter}
          onSelectQueue={setQueueFilter}
          isPreviewMode={isPreviewMode}
          t={t}
        />

        {activeView === "turbocopy" ? (
          <React.Suspense fallback={null}>
            <TurboCopyPanel
              jobs={turboJobs}
              prefillSourceDir={turboPrefillDir}
              onStartJob={handleStartTurboCopy}
              onCancelJob={handleCancelTurboCopy}
              onClearFinished={async () => {
                await clearFinishedTurboJobs();
                const list = await getTurboCopyJobs();
                setTurboJobs(list);
              }}
              onRunBenchmark={runTurboBenchmark}
              t={t}
            />
          </React.Suspense>
        ) : activeView === "mediatools" ? (
          <React.Suspense fallback={null}>
            <MediaToolsPanel
              defaultSaveDir={settings.defaultSaveDir}
              defaultConnections={settings.defaultConnections}
              cookieSource={settings.cookieSource}
              language={language}
              onQueueRequests={handleBatchImport}
              onNotify={pushToast}
              t={t}
            />
          </React.Suspense>
        ) : (
          <DownloadTable
            items={filteredDownloads}
            selectedId={selectedId}
            selectedIds={selectedIds}
            queues={settings.queues}
            verifyingId={verifyingId}
            onSelect={(id) => {
              setSelectedId(id);
              setSelectedIds(id ? new Set([id]) : new Set());
            }}
            onSelectRow={handleSelectRow}
            onOpenProgress={(id) => void openProgressWindow(id)}
            onPause={(id) => void pauseDownload(id)}
            onResume={(id) => void resumeDownload(id)}
            onOpenFile={(id) => void openDownloadedFile(id)}
            onOpenFolder={(id) => void openDownloadFolder(id)}
            onVerifyHash={(id) => void handleVerifyHash(id)}
            onCopyUrl={(url) => void handleCopyText(url, t("urlCopied"))}
            onMovePriority={(id, dir) => void handleMovePriority(id, dir)}
            onAssignQueue={(ids, q) => void handleAssignQueue(ids, q)}
            onOpenProperties={(target) => setPropertiesTarget(target)}
            onPreviewZip={(target) => void handleOpenZipPreview(target)}
            onRequestRename={(target) => {
              setRenameTarget(target);
              setRenameDraft(target.filename);
            }}
            onRequestRefreshLink={(target) => setRefreshTarget(target)}
            onRequestDelete={(target) => setDeleteTarget(target)}
            t={t}
          />
        )}
      </main>

      <footer className="idm-statusbar">
        <div className="idm-status-group tnum">
          <span>{downloads.length} {t("navAll")}</span>
          {selectedIds.size > 1 && (
            <>
              <span>•</span>
              <span>{selectedIds.size} {t("selectedCountLabel")}</span>
            </>
          )}
          <span>•</span>
          <span>{activeDownloadingCount} {t("navDownloading")}</span>
          <span>•</span>
          <span>{t("currentSpeed")}: {formatSpeed(aggregateSpeed)}</span>
          {settings.speedLimitKbps > 0 && (
            <>
              <span>•</span>
              <span>{t("limitStatusLabel")}: {settings.speedLimitKbps} KB/s</span>
            </>
          )}
        </div>
        <button
          type="button"
          className={`idm-bridge-indicator ${bridgeStatus.connectedClients > 0 ? "connected" : ""}`}
          onClick={() => handleCopyText(activeToken, t("tokenCopied"))}
          title={`ws://127.0.0.1:${bridgeStatus.port}`}
        >
          <span className="dot" />
          <span>
            {bridgeStatus.connectedClients > 0
              ? `${t("bridgeConnected")} (${bridgeStatus.connectedClients})`
              : t("bridgeOffline")}
          </span>
        </button>
      </footer>

      {/* Modals */}
      <AddDownloadModal
        open={addModalOpen}
        initialUrl={addModalInitialUrl}
        onClose={() => setAddModalOpen(false)}
        t={t}
      />

      <React.Suspense fallback={null}>
        {batchModalOpen && (
          <BatchImportModal
            open={batchModalOpen}
            initialText={batchInitialText}
            incomingBatch={incomingBatch}
            defaultSaveDir={settings.defaultSaveDir}
            defaultConnections={settings.defaultConnections}
            onClose={() => {
              setBatchModalOpen(false);
              setBatchInitialText("");
              setIncomingBatch(null);
            }}
            onSubmitBatch={handleBatchImport}
            t={t}
          />
        )}

        {grabberModalOpen && (
          <SiteGrabberModal
            open={grabberModalOpen}
            defaultSaveDir={settings.defaultSaveDir}
            defaultConnections={settings.defaultConnections}
            onClose={() => setGrabberModalOpen(false)}
            onQueueSelected={handleBatchImport}
            t={t}
          />
        )}

        {settingsModalOpen && (
          <SettingsModal
            open={settingsModalOpen}
            settings={settings}
            onClose={() => setSettingsModalOpen(false)}
            onSave={(next) => handlePersistSettings(next, true)}
            onCopyToken={(token) => void handleCopyText(token, t("tokenCopied"))}
            onNotify={pushToast}
            t={t}
          />
        )}

        {propertiesTarget && (
          <DownloadPropertiesModal
            item={propertiesTarget}
            onClose={() => setPropertiesTarget(null)}
            onCopyUrl={(url) => void handleCopyText(url, t("urlCopied"))}
            onOpenFolder={(id) => void openDownloadFolder(id)}
            onPreviewZip={(target) => void handleOpenZipPreview(target)}
            t={t}
          />
        )}

        {zipPreviewOpen && (
          <ZipPreviewModal
            open={zipPreviewOpen}
            filename={zipPreviewFilename}
            loading={zipPreviewLoading}
            error={zipPreviewError}
            result={zipPreviewResult}
            onClose={() => setZipPreviewOpen(false)}
            t={t}
          />
        )}
      </React.Suspense>

      <RefreshLinkModal
        item={refreshTarget}
        onClose={() => setRefreshTarget(null)}
        onSubmit={handleRefreshLink}
        t={t}
      />

      <DeleteConfirmModal
        item={deleteTarget}
        onClose={() => setDeleteTarget(null)}
        onConfirm={handleConfirmDelete}
        t={t}
      />

      {renameTarget && (
        <div className="modal-backdrop" onMouseDown={() => setRenameTarget(null)}>
          <div
            className="modal-panel"
            style={{ maxWidth: 420 }}
            role="dialog"
            aria-modal="true"
            aria-labelledby="rename-modal-title"
            onMouseDown={(e) => e.stopPropagation()}
          >
            <div className="modal-header">
              <h2 id="rename-modal-title" className="modal-title">
                <span>{t("renameModalTitle")}</span>
              </h2>
              <button
                type="button"
                className="icon-action"
                onClick={() => setRenameTarget(null)}
                aria-label={t("cancel")}
              >
                <X size={16} />
              </button>
            </div>
            <form onSubmit={(e) => void handleRenameSubmit(e)}>
              <div className="modal-body">
                <div className="form-field">
                  <input
                    type="text"
                    className="form-input"
                    value={renameDraft}
                    onChange={(e) => setRenameDraft(e.target.value)}
                    autoFocus
                    required
                  />
                </div>
              </div>
              <div className="modal-footer">
                <button
                  type="button"
                  className="btn"
                  onClick={() => setRenameTarget(null)}
                >
                  {t("cancel")}
                </button>
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={!renameDraft.trim()}
                >
                  {t("actionRename")}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {/* Floating Liquid Glass Clipboard Prompt & Toasts */}
      {(clipboardPrompt || toasts.length > 0) && (
        <div className="toast-stack" aria-live="polite">
          {clipboardPrompt && (
            <div className="clipboard-pill liquid-glass" role="status">
              <div className="clipboard-pill-icon" aria-hidden="true">
                <Clipboard size={15} />
              </div>
              <div className="clipboard-pill-info">
                <span className="clipboard-pill-title">
                  {t("clipboardBannerTitle")}
                </span>
                <span
                  className="clipboard-pill-url kv-mono"
                  title={clipboardPrompt.url}
                >
                  {clipboardPrompt.filename || clipboardPrompt.url}
                </span>
              </div>
              <div className="clipboard-pill-actions">
                <button
                  type="button"
                  className="btn btn-primary clipboard-btn"
                  onClick={() => void handleClipboardAccept()}
                >
                  <Download size={13} />
                  <span>{t("clipboardDownload")}</span>
                </button>
                <button
                  type="button"
                  className="btn clipboard-btn"
                  onClick={() => setClipboardPrompt(null)}
                  title={t("clipboardIgnore")}
                  aria-label={t("clipboardIgnore")}
                >
                  <X size={13} />
                  <span>{t("clipboardIgnore")}</span>
                </button>
              </div>
            </div>
          )}
          {toasts.map((toast) => (
            <div key={toast.id} className={`toast liquid-glass toast-${toast.tone}`}>
              <span className="toast-dot" aria-hidden="true" />
              <span>{toast.text}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
};

export default App;
