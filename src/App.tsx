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
  IncomingBrowserDownload,
  Language,
  StatusFilter,
  ThemeMode,
  ToastMessage,
  TurboCopyJob,
  TurboCopyRequest,
} from "./types";
import { getTranslator, normalizeLanguage } from "./i18n";
import { extractFilenameFromUrl, formatSpeed, isValidHttpUrl, normalizeCategory } from "./lib/format";
import {
  addDownload,
  cancelDownload,
  cancelTurboCopy,
  getBridgeStatus,
  getDownloads,
  getSettings,
  getTurboCopyJobs,
  isTauriRuntime,
  listenBridgeStatus,
  listenClipboardUrlDetected,
  listenDownloadsUpdated,
  listenIncomingBrowserDownload,
  listenOpenTurboCopyDir,
  listenSchedulerEvent,
  listenTurboCopyUpdated,
  openDownloadedFile,
  openDownloadFolder,
  pauseAllDownloads,
  pauseDownload,
  refreshDownloadUrl,
  resumeAllDownloads,
  resumeDownload,
  runTurboBenchmark,
  startTurboCopy,
  updateSettings,
  verifyFileHash,
} from "./lib/tauri";
import { Sidebar } from "./components/Sidebar";
import { Toolbar } from "./components/Toolbar";
import { DownloadTable } from "./components/DownloadTable";
import { DownloadProgressModal } from "./components/DownloadProgressModal";
import { DownloadConfirmModal } from "./components/DownloadConfirmModal";
import { AddDownloadModal } from "./components/AddDownloadModal";
import { BatchImportModal } from "./components/BatchImportModal";
import { SettingsModal } from "./components/SettingsModal";
import { DeleteConfirmModal } from "./components/DeleteConfirmModal";
import { TurboCopyPanel } from "./components/TurboCopyPanel";
import { SiteGrabberModal } from "./components/SiteGrabberModal";
import { RefreshLinkModal } from "./components/RefreshLinkModal";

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
  const [searchQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [progressModalId, setProgressModalId] = useState<string | null>(null);
  const [verifyingId, setVerifyingId] = useState<string | null>(null);
  const seenDownloadIdsRef = useRef<Set<string>>(new Set());
  const initialLoadedRef = useRef<boolean>(false);

  // Modals & Prompts
  const [addModalOpen, setAddModalOpen] = useState(false);
  const [addModalYtdlp, setAddModalYtdlp] = useState(false);
  const [addModalInitialUrl, setAddModalInitialUrl] = useState("");
  const [batchModalOpen, setBatchModalOpen] = useState(false);
  const [grabberModalOpen, setGrabberModalOpen] = useState(false);
  const [settingsModalOpen, setSettingsModalOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<DownloadItem | null>(null);
  const [refreshTarget, setRefreshTarget] = useState<DownloadItem | null>(null);
  const [incomingBrowserDl, setIncomingBrowserDl] = useState<IncomingBrowserDownload | null>(null);
  const [clipboardPrompt, setClipboardPrompt] = useState<ClipboardUrlEvent | null>(null);
  const [turboPrefillDir, setTurboPrefillDir] = useState<string | null>(null);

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
    let unlistenIncoming: (() => void) | null = null;

    (async () => {
      try {
        const [initialDownloads, initialSettings, initialBridge, initialTurbo] =
          await Promise.all([
            getDownloads(),
            getSettings(),
            getBridgeStatus(),
            getTurboCopyJobs(),
          ]);
        if (!active) return;
        for (const d of initialDownloads) {
          seenDownloadIdsRef.current.add(d.id);
        }
        initialLoadedRef.current = true;
        setDownloads(initialDownloads);
        setSettings(initialSettings);
        setBridgeStatus(initialBridge);
        setTurboJobs(initialTurbo);
      } catch (err) {
        console.error("HDM initialization error:", err);
      }

      try {
        unlistenDownloads = await listenDownloadsUpdated((items) => {
          if (active) {
            if (initialLoadedRef.current) {
              const newlyAdded = items.find(
                (d) => !seenDownloadIdsRef.current.has(d.id)
              );
              if (newlyAdded) {
                setProgressModalId(newlyAdded.id);
              }
            }
            for (const d of items) {
              seenDownloadIdsRef.current.add(d.id);
            }
            initialLoadedRef.current = true;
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
        unlistenIncoming = await listenIncomingBrowserDownload((incoming) => {
          if (active && incoming?.url) {
            setIncomingBrowserDl(incoming);
          }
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
      unlistenIncoming?.();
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

  useEffect(() => {
    currentSpeedRef.current = aggregateSpeed;
  }, [aggregateSpeed]);

  // Keyboard shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "n") {
        e.preventDefault();
        setAddModalYtdlp(false);
        setAddModalInitialUrl("");
        setAddModalOpen(true);
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        searchInputRef.current?.focus();
      } else if (e.key === "Escape") {
        if (deleteTarget) setDeleteTarget(null);
        else if (refreshTarget) setRefreshTarget(null);
        else if (grabberModalOpen) setGrabberModalOpen(false);
        else if (addModalOpen) setAddModalOpen(false);
        else if (batchModalOpen) setBatchModalOpen(false);
        else if (settingsModalOpen) setSettingsModalOpen(false);
        else if (selectedId) setSelectedId(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    deleteTarget,
    refreshTarget,
    grabberModalOpen,
    addModalOpen,
    batchModalOpen,
    settingsModalOpen,
    selectedId,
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

      if (q) {
        const hay = `${item.filename} ${item.url} ${item.category}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [downloads, statusFilter, categoryFilter, searchQuery]);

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
    seenDownloadIdsRef.current.add(item.id);
    setSelectedId(item.id);
    if (!req.startPaused) {
      setProgressModalId(item.id);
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
      await cancelDownload(id, deleteFile);
      if (selectedId === id) setSelectedId(null);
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

  return (
    <div className="idm-app-shell">
      <Toolbar
        activeView={activeView}
        onSelectView={setActiveView}
        selectedItem={selectedItem}
        language={language}
        onLanguageChange={handleLanguageChange}
        theme={theme}
        onToggleTheme={handleToggleTheme}
        onOpenAdd={() => {
          setAddModalYtdlp(false);
          setAddModalInitialUrl("");
          setAddModalOpen(true);
        }}
        onOpenMedia={() => {
          setAddModalYtdlp(true);
          setAddModalInitialUrl("");
          setAddModalOpen(true);
        }}
        onOpenBatch={() => setBatchModalOpen(true)}
        onOpenSiteGrabber={() => setGrabberModalOpen(true)}
        onOpenSettings={() => setSettingsModalOpen(true)}
        onResumeSelected={() => {
          if (selectedItem && selectedItem.status !== "downloading" && selectedItem.status !== "completed") {
            void resumeDownload(selectedItem.id);
          } else {
            void handleResumeAll();
          }
        }}
        onPauseSelected={() => {
          if (selectedItem && selectedItem.status === "downloading") {
            void pauseDownload(selectedItem.id);
          }
        }}
        onPauseAll={handlePauseAll}
        onResumeAll={handleResumeAll}
        onDeleteSelected={() => {
          if (selectedItem) setDeleteTarget(selectedItem);
        }}
        hasActiveDownloads={hasActiveDownloads}
        hasPausedDownloads={hasPausedDownloads}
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
          onSelectStatus={setStatusFilter}
          onSelectCategory={setCategoryFilter}
          isPreviewMode={isPreviewMode}
          t={t}
        />

        {activeView === "turbocopy" ? (
          <TurboCopyPanel
            jobs={turboJobs}
            prefillSourceDir={turboPrefillDir}
            onStartJob={handleStartTurboCopy}
            onCancelJob={handleCancelTurboCopy}
            onRunBenchmark={runTurboBenchmark}
            t={t}
          />
        ) : (
          <DownloadTable
            items={filteredDownloads}
            selectedId={selectedId}
            verifyingId={verifyingId}
            onSelect={setSelectedId}
            onOpenProgress={setProgressModalId}
            onPause={(id) => void pauseDownload(id)}
            onResume={(id) => void resumeDownload(id)}
            onOpenFile={(id) => void openDownloadedFile(id)}
            onOpenFolder={(id) => void openDownloadFolder(id)}
            onVerifyHash={(id) => void handleVerifyHash(id)}
            onCopyUrl={(url) => void handleCopyText(url, t("urlCopied"))}
            onRequestRefreshLink={(target) => setRefreshTarget(target)}
            onRequestDelete={(target) => setDeleteTarget(target)}
            t={t}
          />
        )}
      </main>

      <footer className="idm-statusbar">
        <div className="idm-status-group tnum">
          <span>{downloads.length} {t("navAll")}</span>
          <span>•</span>
          <span>{activeDownloadingCount} {t("navDownloading")}</span>
          <span>•</span>
          <span>{t("currentSpeed")}: {formatSpeed(aggregateSpeed)}</span>
          {settings.speedLimitKbps > 0 && (
            <>
              <span>•</span>
              <span>Limit: {settings.speedLimitKbps} KB/s</span>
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

      {/* Legendary IDM "Download File Info" Pre-Download Confirmation Dialog */}
      <DownloadConfirmModal
        incoming={incomingBrowserDl}
        defaultSaveDir={settings.defaultSaveDir}
        defaultConnections={settings.defaultConnections}
        onClose={() => setIncomingBrowserDl(null)}
        onConfirm={handleAddDownload}
        t={t}
      />

      {/* Legendary IDM Download Progress Dialog */}
      <DownloadProgressModal
        item={downloads.find((d) => d.id === progressModalId) ?? null}
        onClose={() => setProgressModalId(null)}
        onPause={(id) => void pauseDownload(id)}
        onResume={(id) => void resumeDownload(id)}
        onOpenFile={(id) => void openDownloadedFile(id)}
        onOpenFolder={(id) => void openDownloadFolder(id)}
        onCancel={(target) => setDeleteTarget(target)}
        t={t}
      />

      {/* Modals */}
      <AddDownloadModal
        open={addModalOpen}
        initialUseYtdlp={addModalYtdlp}
        initialUrl={addModalInitialUrl}
        defaultSaveDir={settings.defaultSaveDir}
        defaultConnections={settings.defaultConnections}
        onClose={() => setAddModalOpen(false)}
        onSubmit={handleAddDownload}
        t={t}
      />

      <BatchImportModal
        open={batchModalOpen}
        defaultSaveDir={settings.defaultSaveDir}
        defaultConnections={settings.defaultConnections}
        onClose={() => setBatchModalOpen(false)}
        onSubmitBatch={handleBatchImport}
        t={t}
      />

      <SiteGrabberModal
        open={grabberModalOpen}
        defaultSaveDir={settings.defaultSaveDir}
        defaultConnections={settings.defaultConnections}
        onClose={() => setGrabberModalOpen(false)}
        onQueueSelected={handleBatchImport}
        t={t}
      />

      <RefreshLinkModal
        item={refreshTarget}
        onClose={() => setRefreshTarget(null)}
        onSubmit={handleRefreshLink}
        t={t}
      />

      <SettingsModal
        open={settingsModalOpen}
        settings={settings}
        onClose={() => setSettingsModalOpen(false)}
        onSave={(next) => handlePersistSettings(next, true)}
        onCopyToken={(token) => void handleCopyText(token, t("tokenCopied"))}
        onNotify={pushToast}
        t={t}
      />

      <DeleteConfirmModal
        item={deleteTarget}
        onClose={() => setDeleteTarget(null)}
        onConfirm={handleConfirmDelete}
        t={t}
      />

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
