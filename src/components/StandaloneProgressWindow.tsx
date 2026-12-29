import React, { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  ExternalLink,
  FolderOpen,
  Pause,
  Play,
  RefreshCw,
} from "lucide-react";
import type {
  AppSettings,
  DownloadItem,
  Language,
  ThemeMode,
} from "../types";
import { FileTypeIcon } from "./HdmIcons";
import { getTranslator, normalizeLanguage } from "../i18n";
import {
  formatBytes,
  formatEta,
  formatSpeed,
  getItemProgressPercent,
  normalizeCategory,
} from "../lib/format";
import {
  cancelDownload,
  closeCurrentWindow,
  getDownloads,
  getSettings,
  isTauriRuntime,
  listenDownloadsUpdated,
  openDownloadedFile,
  openDownloadFolder,
  pauseDownload,
  progressPoolReady,
  resumeDownload,
  setCurrentWindowSize,
  setCurrentWindowTitle,
  setDownloadSpeedLimit,
  updateSettings,
} from "../lib/tauri";
import { ChunkBar } from "./ChunkBar";

interface StandaloneProgressWindowProps {
  downloadId: string;
  isPoolMode?: boolean;
}

interface ProgressPoolActivatePayload {
  targetLabel: string;
  downloadId: string;
  item?: DownloadItem | null;
  settings?: AppSettings | null;
}

type ProgressTab = "status" | "limiter" | "options";

export const StandaloneProgressWindow: React.FC<StandaloneProgressWindowProps> = ({
  downloadId,
  isPoolMode = false,
}) => {
  const [activeDownloadId, setActiveDownloadId] = useState<string>(downloadId);
  const activeDownloadIdRef = useRef<string>(downloadId);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [item, setItem] = useState<DownloadItem | null>(null);
  const [tab, setTab] = useState<ProgressTab>("status");
  const [showDetails, setShowDetails] = useState(true);

  // Speed limiter tab state
  const [limiterEnabled, setLimiterEnabled] = useState(false);
  const [limitKbps, setLimitKbps] = useState<number>(1024);
  const [limiterSaved, setLimiterSaved] = useState(false);
  const [limiterError, setLimiterError] = useState<string | null>(null);

  // Options tab state synced with AppSettings
  const [closeOnComplete, setCloseOnComplete] = useState(false);
  const [openOnComplete, setOpenOnComplete] = useState(false);
  const [scanWithDefender, setScanWithDefender] = useState(false);
  const [onAllCompleteAction, setOnAllCompleteAction] = useState<string>("notify");
  const [speedHistory, setSpeedHistory] = useState<number[]>([]);
  const prevStatusRef = useRef<string | null>(null);
  const completeSizedRef = useRef(false);

  const language: Language = normalizeLanguage(settings?.language);
  const theme: ThemeMode = settings?.theme === "dark" ? "dark" : "light";
  const t = useMemo(() => getTranslator(language), [language]);

  useEffect(() => {
    const root = document.documentElement;
    root.setAttribute("data-theme", theme);
    root.classList.toggle("dark", theme === "dark");
  }, [theme]);

  useEffect(() => {
    let active = true;
    let unlistenDownloads: (() => void) | null = null;
    let unlistenPool: (() => void) | null = null;

    const applySettings = (loadedSettings: AppSettings) => {
      setSettings(loadedSettings);
      setCloseOnComplete(Boolean(loadedSettings.closeProgressOnComplete ?? false));
      setOpenOnComplete(Boolean(loadedSettings.openFileOnComplete ?? false));
      setScanWithDefender(Boolean(loadedSettings.scanWithDefender ?? false));
      setOnAllCompleteAction(loadedSettings.scheduler?.onComplete || "notify");
    };

    const hydrateItem = (id: string, found: DownloadItem | null) => {
      activeDownloadIdRef.current = id;
      setActiveDownloadId(id);
      setItem(found);
      setTab("status");
      setShowDetails(true);
      setSpeedHistory([]);
      prevStatusRef.current = found?.status ?? null;
      completeSizedRef.current = false;
      if (found?.speedLimitKbps && found.speedLimitKbps > 0) {
        setLimiterEnabled(true);
        setLimitKbps(found.speedLimitKbps);
      } else {
        setLimiterEnabled(false);
        setLimitKbps(1024);
      }
    };

    (async () => {
      try {
        unlistenDownloads = await listenDownloadsUpdated((items) => {
          if (!active) return;
          const targetId = activeDownloadIdRef.current;
          if (!targetId) return;
          const found = items.find((d) => d.id === targetId) ?? null;
          setItem(found);
          if (found && found.status === "downloading") {
            setSpeedHistory((prev) => [...prev.slice(-39), found.speedBytesPerSec || 0]);
          }
        });
      } catch {
        // Ignore listener error
      }

      if (isPoolMode) {
        try {
          const loadedSettings = await getSettings();
          if (!active) return;
          applySettings(loadedSettings);
          const currentLabel = isTauriRuntime() ? getCurrentWindow().label : "";
          if (isTauriRuntime()) {
            unlistenPool = await listen<ProgressPoolActivatePayload>(
              "progress-pool-activate",
              (event) => {
                if (!active) return;
                const data = event.payload;
                if (!data || (currentLabel && data.targetLabel !== currentLabel)) {
                  return;
                }
                if (data.settings) {
                  applySettings(data.settings);
                }
                hydrateItem(data.downloadId, data.item ?? null);
                if (!data.item) {
                  void getDownloads()
                    .then((list) => {
                      if (!active || activeDownloadIdRef.current !== data.downloadId) return;
                      const found = list.find((d) => d.id === data.downloadId) ?? null;
                      if (found) setItem(found);
                    })
                    .catch(() => {});
                }
              }
            );
          }
          if (active) {
            await progressPoolReady();
          }
        } catch {
          // Ignore initial pool load error
        }
        return;
      }

      try {
        activeDownloadIdRef.current = downloadId;
        setActiveDownloadId(downloadId);
        const [loadedSettings, list] = await Promise.all([
          getSettings(),
          getDownloads(),
        ]);
        if (!active) return;
        applySettings(loadedSettings);
        const found = list.find((d) => d.id === downloadId) ?? null;
        hydrateItem(downloadId, found);
      } catch {
        // Ignore initial load error
      }
    })();

    return () => {
      active = false;
      unlistenDownloads?.();
      unlistenPool?.();
    };
  }, [downloadId, isPoolMode]);

  const pct = item ? getItemProgressPercent(item) : 0;
  const isDownloading = item?.status === "downloading";
  const isCompleted = item?.status === "completed";
  const isError = item?.status === "error";
  const showCompleteView = isCompleted && !closeOnComplete;

  // Dynamic native OS window title
  useEffect(() => {
    if (isPoolMode && !item) return;
    if (!item) {
      void setCurrentWindowTitle(`${t("progressWindowTitle")} — HDM`);
      return;
    }
    if (showCompleteView) {
      void setCurrentWindowTitle(`${t("downloadCompleteTitle")} — ${item.filename}`);
    } else if (item.status === "completed") {
      void setCurrentWindowTitle(`${t("statusCompleted")} — ${item.filename}`);
    } else if (item.status === "error") {
      void setCurrentWindowTitle(`${t("statusError")} — ${item.filename}`);
    } else {
      void setCurrentWindowTitle(`${pct.toFixed(1)}% — ${item.filename}`);
    }
  }, [isPoolMode, item, pct, showCompleteView, t]);

  // Auto-close or compact Download Complete (560x255) resize
  useEffect(() => {
    if (!item) return;
    const prev = prevStatusRef.current;
    prevStatusRef.current = item.status;

    if (prev !== null && prev !== "completed" && item.status === "completed") {
      if (openOnComplete) {
        void openDownloadedFile(item.id);
      }
      if (closeOnComplete) {
        void closeCurrentWindow();
        return;
      }
    }

    if (item.status === "completed" && !closeOnComplete && !completeSizedRef.current) {
      completeSizedRef.current = true;
      void setCurrentWindowSize(560, 255);
    } else if (item.status !== "completed" && completeSizedRef.current) {
      completeSizedRef.current = false;
      void setCurrentWindowSize(560, showDetails ? 460 : 285);
    }
  }, [item, closeOnComplete, openOnComplete, showDetails]);

  // Keyboard shortcuts for Download Complete view (Enter = Open, Escape = Close)
  useEffect(() => {
    if (!showCompleteView || !item) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void closeCurrentWindow();
        return;
      }
      if (e.key === "Enter" && !e.defaultPrevented) {
        const active = document.activeElement as HTMLElement | null;
        if (active && active.tagName === "BUTTON") {
          return;
        }
        e.preventDefault();
        void openDownloadedFile(item.id);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [showCompleteView, item]);

  const handleToggleCloseOnComplete = async (checked: boolean) => {
    setCloseOnComplete(checked);
    try {
      const fresh = await getSettings();
      const updated = await updateSettings({
        ...fresh,
        closeProgressOnComplete: checked,
      });
      setSettings(updated);
    } catch {
      // Non-fatal
    }
  };

  const handleToggleOpenOnComplete = async (checked: boolean) => {
    setOpenOnComplete(checked);
    try {
      const fresh = await getSettings();
      const updated = await updateSettings({
        ...fresh,
        openFileOnComplete: checked,
      });
      setSettings(updated);
    } catch {
      // Non-fatal
    }
  };

  const handleToggleScanDefender = async (checked: boolean) => {
    setScanWithDefender(checked);
    try {
      const fresh = await getSettings();
      const updated = await updateSettings({
        ...fresh,
        scanWithDefender: checked,
      });
      setSettings(updated);
    } catch {
      // Non-fatal
    }
  };

  const handleChangeOnAllComplete = async (action: string) => {
    setOnAllCompleteAction(action);
    try {
      const fresh = await getSettings();
      const sched = fresh.scheduler ?? {
        enabled: false,
        startTime: "01:00",
        stopTime: "07:00",
        onComplete: "notify",
      };
      const updated = await updateSettings({
        ...fresh,
        scheduler: { ...sched, onComplete: action },
      });
      setSettings(updated);
    } catch {
      // Non-fatal
    }
  };

  const handleApplyLimiter = async () => {
    setLimiterError(null);
    setLimiterSaved(false);
    try {
      const value = limiterEnabled ? Math.max(1, Math.floor(limitKbps || 0)) : 0;
      await setDownloadSpeedLimit(activeDownloadId, value);
      setLimiterSaved(true);
      window.setTimeout(() => setLimiterSaved(false), 2000);
    } catch (err) {
      setLimiterError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleCancelDownload = async () => {
    if (!item) {
      await closeCurrentWindow();
      return;
    }
    try {
      await cancelDownload(item.id, false);
    } catch {
      // Ignore error on cancel
    }
    await closeCurrentWindow();
  };

  const handleToggleDetails = () => {
    setShowDetails((prev) => {
      const next = !prev;
      void setCurrentWindowSize(560, next ? 460 : 285);
      return next;
    });
  };

  const chunkStatusLabel = (status: string): string => {
    switch (status) {
      case "active":
        return t("chunkReceiving");
      case "done":
        return t("chunkDone");
      case "error":
        return t("chunkError");
      case "pending":
        return t("chunkWaiting");
      default:
        return status;
    }
  };

  const statusText = () => {
    if (!item) return "—";
    switch (item.status) {
      case "downloading":
        if (item.statusDetail) {
          return item.statusDetail.toLowerCase().includes("mux")
            ? t("statusMuxing")
            : item.statusDetail;
        }
        return t("statusDownloading");
      case "completed":
        return t("statusCompleted");
      case "paused":
        return t("statusPaused");
      case "queued":
        return t("statusQueued");
      case "verifying":
        return t("statusVerifying");
      case "error":
        return item.error || t("statusError");
      default:
        return item.status;
    }
  };

  // Zero-idle-waste: render nothing while hidden in standby pool mode.
  if (isPoolMode && !item) {
    return null;
  }

  if (showCompleteView && item) {
    const cat = normalizeCategory(item.category);
    const completedSize = item.totalSize ?? item.downloadedSize;
    return (
      <div className="idm-standalone-win">
        <div className="idm-standalone-body idm-complete-body">
          <div className="idm-complete-header">
            <div className="idm-preview-icon">
              <FileTypeIcon
                filename={item.filename}
                savePath={item.savePath}
                completed={true}
                category={cat}
                size={40}
              />
            </div>
            <div className="idm-complete-meta">
              <div className="idm-complete-badge">
                <CheckCircle2 size={14} />
                <span>{t("downloadCompleteTitle")}</span>
              </div>
              <div className="idm-complete-filename" title={item.filename}>
                {item.filename}
              </div>
              <div className="idm-complete-size tnum">
                {t("fieldFileSize")}: <strong>{formatBytes(completedSize)}</strong>
              </div>
            </div>
          </div>

          <div className="idm-complete-rows">
            <div className="idm-prog-row">
              <span className="k">{t("fieldUrlShort")}</span>
              <span className="v" title={item.url}>
                {item.url}
              </span>
            </div>
            <div className="idm-prog-row">
              <span className="k">{t("savedToLabel")}</span>
              <span className="v kv-mono" title={item.savePath}>
                {item.savePath}
              </span>
            </div>
          </div>
        </div>

        <div className="idm-standalone-footer">
          <div />
          <div className="idm-standalone-footer-right">
            <button
              type="button"
              className="idm-mini-btn primary"
              onClick={() => void openDownloadedFile(item.id)}
            >
              <ExternalLink size={13} /> {t("btnOpen")}
            </button>
            <button
              type="button"
              className="idm-mini-btn"
              onClick={() => void openDownloadFolder(item.id)}
            >
              <FolderOpen size={13} /> {t("btnOpenFolder")}
            </button>
            <button
              type="button"
              className="idm-mini-btn"
              onClick={() => void closeCurrentWindow()}
            >
              {t("btnClose")}
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="idm-standalone-win">
      {/* Classic 3-Tab IDM Strip */}
      <div className="idm-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "status"}
          className={`idm-tab-btn ${tab === "status" ? "active" : ""}`}
          onClick={() => setTab("status")}
        >
          {t("tabDownloadStatus")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "limiter"}
          className={`idm-tab-btn ${tab === "limiter" ? "active" : ""}`}
          onClick={() => setTab("limiter")}
        >
          {t("tabSpeedLimiter")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "options"}
          className={`idm-tab-btn ${tab === "options" ? "active" : ""}`}
          onClick={() => setTab("options")}
        >
          {t("tabOptions")}
        </button>
      </div>

      {/* Tab Content */}
      <div className="idm-standalone-body">
        {!item ? (
          <div className="idm-standalone-loading">
            <span>{t("downloadNotFound")}</span>
          </div>
        ) : tab === "status" ? (
          <>
            <div className="idm-prog-url" title={item.url}>
              {item.url}
            </div>

            <div className="idm-prog-grid tnum">
              <div className="idm-prog-row">
                <span className="k">{t("chunkColStatus")}</span>
                <span
                  className={`v ${isError ? "v-err" : isCompleted ? "v-ok" : ""}`}
                  title={statusText()}
                >
                  {statusText()}
                </span>
              </div>
              <div className="idm-prog-row">
                <span className="k">{t("fieldFileSize")}</span>
                <span className="v">
                  {item.totalSize ? formatBytes(item.totalSize) : t("unknownSize")}
                </span>
              </div>
              <div className="idm-prog-row">
                <span className="k">{t("chunkColDownloaded")}</span>
                <span className="v">
                  {formatBytes(item.downloadedSize)} ({pct.toFixed(2)}%)
                </span>
              </div>
              <div className="idm-prog-row">
                <span className="k">{t("fieldTransferRate")}</span>
                <span className="v">
                  {isDownloading ? formatSpeed(item.speedBytesPerSec) : "0 B/s"}
                </span>
              </div>
              <div className="idm-prog-row">
                <span className="k">{t("fieldTimeLeft")}</span>
                <span className="v">
                  {isDownloading ? formatEta(item.etaSeconds) : "—"}
                </span>
              </div>
              <div className="idm-prog-row">
                <span className="k">{t("fieldResumeCapability")}</span>
                <span className="v">
                  {item.resumable ? t("yesLabel") : t("noLabel")}
                </span>
              </div>
            </div>

            {/* Overall Blue Progress Bar */}
            <div className="idm-prog-overall-track">
              <div
                className={`idm-prog-overall-fill ${
                  isError ? "err" : isCompleted ? "done" : ""
                }`}
                style={{ width: `${Math.min(100, Math.max(0, pct))}%` }}
              />
            </div>

            {/* Live Speed Sparkline */}
            {isDownloading && speedHistory.length >= 2 && (() => {
              const peak = Math.max(1, ...speedHistory);
              const w = 520;
              const h = 34;
              const step = w / Math.max(1, speedHistory.length - 1);
              const pts = speedHistory
                .map((v, i) => `${(i * step).toFixed(1)},${(h - 3 - (v / peak) * (h - 6)).toFixed(1)}`)
                .join(" ");
              const area = `0,${h} ${pts} ${w},${h}`;
              return (
                <div className="idm-speed-sparkline" aria-label={t("speedGraphLabel")}>
                  <div className="idm-spark-head tnum">
                    <span>{t("speedGraphLabel")}</span>
                    <span>
                      {t("speedPeakLabel")}: {formatSpeed(peak)}
                    </span>
                  </div>
                  <svg viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" width="100%" height={h}>
                    <polygon points={area} fill="rgba(37, 99, 235, 0.14)" />
                    <polyline
                      points={pts}
                      fill="none"
                      stroke="#2563eb"
                      strokeWidth="1.8"
                      strokeLinejoin="round"
                      strokeLinecap="round"
                    />
                  </svg>
                </div>
              );
            })()}

            {/* Multi-Connection Segment Bar */}
            <div className="idm-prog-segments">
              <div className="idm-prog-seg-head tnum">
                <span>
                  {t("fieldConnections")}:{" "}
                  {item.resumable
                    ? item.connections
                    : Math.min(item.connections, item.chunks.length || 1)}
                </span>
                <span>{pct.toFixed(1)}%</span>
              </div>
              <ChunkBar
                chunks={item.chunks}
                itemStatus={item.status}
                overallPercent={pct}
                segmentLabel={t("segments")}
                segmented={item.segmented}
              />
            </div>

            {/* Toggleable Per-Connection Table */}
            {showDetails && (
              <div className="idm-prog-chunk-table-wrap idm-standalone-chunks">
                <table className="idm-prog-chunk-table tnum">
                  <thead>
                    <tr>
                      <th style={{ width: 34 }}>#</th>
                      <th>{t("chunkColDownloaded")}</th>
                      <th style={{ width: 135 }}>{t("chunkColStatus")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {item.chunks.length > 0 ? (
                      [...item.chunks]
                        .sort((a, b) => a.start - b.start)
                        .map((c, idx) => {
                        const segLen = Math.max(1, c.end - c.start + 1);
                        const segPct = Math.min(100, Math.max(0, (c.downloaded / segLen) * 100));
                        const fillCls =
                          c.status === "done" || segPct >= 99.95
                            ? "done"
                            : c.status === "error"
                              ? "err"
                              : "";
                        return (
                          <tr key={c.id}>
                            <td>{idx + 1}</td>
                            <td>
                              <div className="idm-conn-cell">
                                <div className="idm-conn-mini-track">
                                  <div
                                    className={`idm-conn-mini-fill ${fillCls}`}
                                    style={{ width: `${segPct}%` }}
                                  />
                                </div>
                                <span
                                  title={
                                    item.segmented
                                      ? `${formatBytes(c.downloaded)} / ${formatBytes(segLen)}`
                                      : undefined
                                  }
                                >
                                  {formatBytes(c.downloaded)}
                                </span>
                              </div>
                            </td>
                            <td>{chunkStatusLabel(c.status)}</td>
                          </tr>
                        );
                      })
                    ) : (
                      <tr>
                        <td>1</td>
                        <td>
                          <div className="idm-conn-cell">
                            <div className="idm-conn-mini-track">
                              <div
                                className={`idm-conn-mini-fill ${
                                  isError ? "err" : isCompleted ? "done" : ""
                                }`}
                                style={{ width: `${Math.min(100, Math.max(0, pct))}%` }}
                              />
                            </div>
                            <span>{formatBytes(item.downloadedSize)}</span>
                          </div>
                        </td>
                        <td>{statusText()}</td>
                      </tr>
                    )}
                  </tbody>
                </table>
              </div>
            )}
          </>
        ) : tab === "limiter" ? (
          <div className="idm-limiter-box">
            <label className="idm-check-row">
              <input
                type="checkbox"
                checked={limiterEnabled}
                onChange={(e) => setLimiterEnabled(e.target.checked)}
              />
              <span>{t("useSpeedLimiter")}</span>
            </label>

            <div className="idm-confirm-row">
              <label className="idm-confirm-label" htmlFor="sp-limit-kbps">
                {t("maxDownloadSpeedKbps")}
              </label>
              <div className="input-with-btn">
                <input
                  id="sp-limit-kbps"
                  type="number"
                  min={1}
                  step={64}
                  disabled={!limiterEnabled}
                  className="idm-standalone-input tnum"
                  value={limitKbps}
                  onChange={(e) => setLimitKbps(Number(e.target.value) || 0)}
                />
                <button
                  type="button"
                  className="idm-mini-btn primary"
                  onClick={() => void handleApplyLimiter()}
                >
                  {t("btnApply")}
                </button>
              </div>
            </div>

            {limiterSaved && (
              <span className="hash-ok-tag">{t("speedLimitUpdated")}</span>
            )}
            {limiterError && <div className="dl-error-banner">{limiterError}</div>}
          </div>
        ) : (
          <div className="idm-options-box">
            <label className="idm-check-row">
              <input
                type="checkbox"
                checked={closeOnComplete}
                onChange={(e) => void handleToggleCloseOnComplete(e.target.checked)}
              />
              <span>{t("closeOnCompleteLabel")}</span>
            </label>

            <label className="idm-check-row">
              <input
                type="checkbox"
                checked={openOnComplete}
                onChange={(e) => void handleToggleOpenOnComplete(e.target.checked)}
              />
              <span>{t("openOnComplete")}</span>
            </label>

            <label className="idm-check-row">
              <input
                type="checkbox"
                checked={scanWithDefender}
                onChange={(e) => void handleToggleScanDefender(e.target.checked)}
              />
              <span>{t("scanDefenderOnComplete")}</span>
            </label>

            <div className="idm-confirm-row" style={{ marginTop: 4 }}>
              <label className="idm-confirm-label" htmlFor="sp-all-complete">
                {t("schedulerOnComplete")}
              </label>
              <select
                id="sp-all-complete"
                className="idm-standalone-input"
                value={onAllCompleteAction}
                onChange={(e) => void handleChangeOnAllComplete(e.target.value)}
              >
                <option value="none">{t("schedulerActionNone")}</option>
                <option value="notify">{t("schedulerActionNotify")}</option>
                <option value="sleep">{t("schedulerActionSleep")}</option>
                <option value="shutdown">{t("schedulerActionShutdown")}</option>
              </select>
            </div>
          </div>
        )}
      </div>

      {/* Bottom Action Footer */}
      <div className="idm-standalone-footer">
        {isCompleted ? (
          <>
            <div />
            <div className="idm-standalone-footer-right">
              <button
                type="button"
                className="idm-mini-btn primary"
                onClick={() => item && void openDownloadedFile(item.id)}
              >
                <ExternalLink size={13} /> {t("btnOpen")}
              </button>
              <button
                type="button"
                className="idm-mini-btn"
                onClick={() => item && void openDownloadFolder(item.id)}
              >
                <FolderOpen size={13} /> {t("btnOpenFolder")}
              </button>
              <button
                type="button"
                className="idm-mini-btn"
                onClick={() => void closeCurrentWindow()}
              >
                {t("btnClose")}
              </button>
            </div>
          </>
        ) : isError ? (
          <>
            <div />
            <div className="idm-standalone-footer-right">
              <button
                type="button"
                className="idm-mini-btn primary"
                onClick={() => item && void resumeDownload(item.id)}
              >
                <RefreshCw size={13} /> {t("btnRetry")}
              </button>
              <button
                type="button"
                className="idm-mini-btn"
                onClick={() => void closeCurrentWindow()}
              >
                {t("btnClose")}
              </button>
            </div>
          </>
        ) : (
          <>
            <button
              type="button"
              className="idm-mini-btn"
              onClick={handleToggleDetails}
            >
              {showDetails ? (
                <>
                  <ChevronUp size={13} /> {t("btnHideDetails")}
                </>
              ) : (
                <>
                  <ChevronDown size={13} /> {t("btnShowDetails")}
                </>
              )}
            </button>
            <div className="idm-standalone-footer-right">
              {isDownloading ? (
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={() => item && void pauseDownload(item.id)}
                >
                  <Pause size={13} /> {t("actionPause")}
                </button>
              ) : (
                <button
                  type="button"
                  className="idm-mini-btn primary"
                  onClick={() => item && void resumeDownload(item.id)}
                >
                  <Play size={13} /> {t("actionResume")}
                </button>
              )}
              <button
                type="button"
                className="idm-mini-btn danger"
                onClick={() => void handleCancelDownload()}
              >
                {t("cancel")}
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
};
