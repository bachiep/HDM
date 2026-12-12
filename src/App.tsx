import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DownloadCloud } from "lucide-react";
import type {
  ActiveView,
  AddDownloadRequest,
  AppSettings,
  BridgeStatus,
  DownloadCategory,
  DownloadItem,
  Language,
  StatusFilter,
  ThemeMode,
  ToastMessage,
  TurboCopyJob,
  TurboCopyRequest,
} from "./types";
import { getTranslator, normalizeLanguage } from "./i18n";
import { isValidHttpUrl, normalizeCategory } from "./lib/format";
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
  listenDownloadsUpdated,
  listenTurboCopyUpdated,
  openDownloadedFile,
  openDownloadFolder,
  pauseDownload,
  resumeDownload,
  runTurboBenchmark,
  startTurboCopy,
  updateSettings,
  verifyFileHash,
} from "./lib/tauri";
import { Sidebar } from "./components/Sidebar";
import { Toolbar } from "./components/Toolbar";
import { SpeedGraph } from "./components/SpeedGraph";
import { DownloadCard } from "./components/DownloadCard";
import { InspectorDrawer } from "./components/InspectorDrawer";
import { AddDownloadModal } from "./components/AddDownloadModal";
import { BatchImportModal } from "./components/BatchImportModal";
import { SettingsModal } from "./components/SettingsModal";
import { DeleteConfirmModal } from "./components/DeleteConfirmModal";
import { TurboCopyPanel } from "./components/TurboCopyPanel";

const DEFAULT_SETTINGS: AppSettings = {
  defaultSaveDir: "",
  maxConcurrentDownloads: 3,
  defaultConnections: 8,
  speedLimitKbps: 0,
  language: "en",
  theme: "dark",
  autoCategorize: true,
  clipboardWatch: false,
  wsPort: 45890,
  wsToken: "",
};

const SPEED_HISTORY_LEN = 60;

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
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [verifyingId, setVerifyingId] = useState<string | null>(null);

  // Modals
  const [addModalOpen, setAddModalOpen] = useState(false);
  const [addModalYtdlp, setAddModalYtdlp] = useState(false);
  const [addModalInitialUrl, setAddModalInitialUrl] = useState("");
  const [batchModalOpen, setBatchModalOpen] = useState(false);
  const [settingsModalOpen, setSettingsModalOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<DownloadItem | null>(null);

  // Real-time 60-tick throughput history (bytes/sec)
  const [speedHistory, setSpeedHistory] = useState<number[]>(() =>
    Array(SPEED_HISTORY_LEN).fill(0)
  );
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
        setDownloads(initialDownloads);
        setSettings(initialSettings);
        setBridgeStatus(initialBridge);
        setTurboJobs(initialTurbo);
      } catch (err) {
        console.error("HDM initialization error:", err);
      }

      try {
        unlistenDownloads = await listenDownloadsUpdated((items) => {
          if (active) setDownloads(items);
        });
        unlistenBridge = await listenBridgeStatus((status) => {
          if (active) setBridgeStatus(status);
        });
        unlistenTurbo = await listenTurboCopyUpdated((jobs) => {
          if (active) setTurboJobs(jobs);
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
    };
  }, []);

  // Aggregate live speed & active threads
  const aggregateSpeed = useMemo(
    () =>
      downloads.reduce(
        (sum, d) => sum + (d.status === "downloading" ? d.speedBytesPerSec : 0),
        0
      ),
    [downloads]
  );

  const activeThreads = useMemo(
    () =>
      downloads.reduce((sum, d) => {
        if (d.status !== "downloading") return sum;
        const activeChunks = d.chunks.filter((c) => c.status === "active").length;
        return sum + (activeChunks > 0 ? activeChunks : d.connections);
      }, 0),
    [downloads]
  );

  useEffect(() => {
    currentSpeedRef.current = aggregateSpeed;
  }, [aggregateSpeed]);

  // Sample aggregate speed every 1s for the 60-tick sparkline
  useEffect(() => {
    const timer = window.setInterval(() => {
      setSpeedHistory((prev) => {
        const next = prev.slice(1);
        next.push(currentSpeedRef.current);
        return next;
      });
    }, 1000);
    return () => window.clearInterval(timer);
  }, []);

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
        else if (addModalOpen) setAddModalOpen(false);
        else if (batchModalOpen) setBatchModalOpen(false);
        else if (settingsModalOpen) setSettingsModalOpen(false);
        else if (selectedId) setSelectedId(null);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [deleteTarget, addModalOpen, batchModalOpen, settingsModalOpen, selectedId]);

  // Optional Clipboard URL Watch when window receives focus
  useEffect(() => {
    if (!settings.clipboardWatch) return;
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
          setAddModalYtdlp(false);
          setAddModalInitialUrl(clip);
          setAddModalOpen(true);
          pushToast(t("toastClipboardDetected"), "info");
        }
      } catch {
        // Clipboard permission denied or unavailable; ignore quietly
      }
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [settings.clipboardWatch, downloads, pushToast, t]);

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
    setSelectedId(item.id);
    pushToast(t("toastAdded"), "success");
  };

  const handleBatchImport = async (requests: AddDownloadRequest[]) => {
    for (const req of requests) {
      await addDownload(req);
    }
    pushToast(`${requests.length} ${t("toastBatchAdded")}`, "success");
  };

  const handlePauseAll = async () => {
    const active = downloads.filter((d) => d.status === "downloading");
    await Promise.all(active.map((d) => pauseDownload(d.id)));
    pushToast(t("toastPausedAll"), "info");
  };

  const handleResumeAll = async () => {
    const paused = downloads.filter((d) => d.status === "paused");
    await Promise.all(paused.map((d) => resumeDownload(d.id)));
    pushToast(t("toastResumedAll"), "info");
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

  return (
    <div className="app-shell">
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

      <div className="workspace-column">
        <Toolbar
          searchQuery={searchQuery}
          onSearchChange={setSearchQuery}
          searchInputRef={searchInputRef}
          language={language}
          onLanguageChange={handleLanguageChange}
          theme={theme}
          onToggleTheme={handleToggleTheme}
          bridgeStatus={bridgeStatus}
          onCopyBridgeToken={() => handleCopyText(activeToken, t("tokenCopied"))}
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
          onOpenSettings={() => setSettingsModalOpen(true)}
          onPauseAll={handlePauseAll}
          onResumeAll={handleResumeAll}
          hasActiveDownloads={hasActiveDownloads}
          hasPausedDownloads={hasPausedDownloads}
          t={t}
        />

        <main className="content-split">
          {activeView === "turbocopy" ? (
            <TurboCopyPanel
              jobs={turboJobs}
              onStartJob={handleStartTurboCopy}
              onCancelJob={handleCancelTurboCopy}
              onRunBenchmark={runTurboBenchmark}
              t={t}
            />
          ) : (
            <>
              <div className="content-main">
                <SpeedGraph
                  history={speedHistory}
                  currentSpeed={aggregateSpeed}
                  activeThreads={activeThreads}
                  speedLimitKbps={settings.speedLimitKbps}
                  t={t}
                />

                {filteredDownloads.length === 0 ? (
                  <div className="empty-state">
                    <div className="empty-icon">
                      <DownloadCloud size={26} />
                    </div>
                    <h3>
                      {downloads.length === 0
                        ? t("emptyTitle")
                        : t("emptyFilteredTitle")}
                    </h3>
                    <p>
                      {downloads.length === 0
                        ? t("emptyDesc")
                        : t("emptyFilteredDesc")}
                    </p>
                  </div>
                ) : (
                  <div className="download-list" role="list">
                    {filteredDownloads.map((item) => (
                      <DownloadCard
                        key={item.id}
                        item={item}
                        selected={item.id === selectedId}
                        onSelect={(id) =>
                          setSelectedId((prev) => (prev === id ? null : id))
                        }
                        onPause={(id) => void pauseDownload(id)}
                        onResume={(id) => void resumeDownload(id)}
                        onOpenFile={(id) => void openDownloadedFile(id)}
                        onOpenFolder={(id) => void openDownloadFolder(id)}
                        onVerifyHash={(id) => void handleVerifyHash(id)}
                        onRequestDelete={(target) => setDeleteTarget(target)}
                        t={t}
                      />
                    ))}
                  </div>
                )}
              </div>

              <InspectorDrawer
                item={selectedItem}
                verifyingId={verifyingId}
                onClose={() => setSelectedId(null)}
                onCopyUrl={(url) => void handleCopyText(url, t("urlCopied"))}
                onOpenFile={(id) => void openDownloadedFile(id)}
                onOpenFolder={(id) => void openDownloadFolder(id)}
                onVerifyHash={(id) => void handleVerifyHash(id)}
                t={t}
              />
            </>
          )}
        </main>
      </div>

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

      <SettingsModal
        open={settingsModalOpen}
        settings={settings}
        onClose={() => setSettingsModalOpen(false)}
        onSave={(next) => handlePersistSettings(next, true)}
        onCopyToken={(token) => void handleCopyText(token, t("tokenCopied"))}
        t={t}
      />

      <DeleteConfirmModal
        item={deleteTarget}
        onClose={() => setDeleteTarget(null)}
        onConfirm={handleConfirmDelete}
        t={t}
      />

      {/* Floating Liquid Glass Toasts */}
      {toasts.length > 0 && (
        <div className="toast-stack" aria-live="polite">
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
