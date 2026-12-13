import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronUp,
  ExternalLink,
  FolderOpen,
  Pause,
  Play,
  RefreshCw,
} from "lucide-react";
import type { AppSettings, DownloadItem, Language, ThemeMode } from "../types";
import { getTranslator, normalizeLanguage } from "../i18n";
import {
  formatBytes,
  formatEta,
  formatSpeed,
  getItemProgressPercent,
} from "../lib/format";
import {
  cancelDownload,
  closeCurrentWindow,
  getDownloads,
  getSettings,
  listenDownloadsUpdated,
  openDownloadedFile,
  openDownloadFolder,
  pauseDownload,
  resumeDownload,
  setCurrentWindowSize,
  setCurrentWindowTitle,
  setDownloadSpeedLimit,
} from "../lib/tauri";
import { ChunkBar } from "./ChunkBar";

interface StandaloneProgressWindowProps {
  downloadId: string;
}

type ProgressTab = "status" | "limiter" | "options";

export const StandaloneProgressWindow: React.FC<StandaloneProgressWindowProps> = ({
  downloadId,
}) => {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [item, setItem] = useState<DownloadItem | null>(null);
  const [tab, setTab] = useState<ProgressTab>("status");
  const [showDetails, setShowDetails] = useState(true);

  // Speed limiter tab state
  const [limiterEnabled, setLimiterEnabled] = useState(false);
  const [limitKbps, setLimitKbps] = useState<number>(1024);
  const [limiterSaved, setLimiterSaved] = useState(false);
  const [limiterError, setLimiterError] = useState<string | null>(null);

  // Options tab state
  const [closeOnComplete, setCloseOnComplete] = useState(false);
  const prevStatusRef = useRef<string | null>(null);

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
    let unlisten: (() => void) | null = null;

    (async () => {
      try {
        const [loadedSettings, list] = await Promise.all([
          getSettings(),
          getDownloads(),
        ]);
        if (!active) return;
        setSettings(loadedSettings);
        const found = list.find((d) => d.id === downloadId) ?? null;
        setItem(found);
        if (found?.speedLimitKbps && found.speedLimitKbps > 0) {
          setLimiterEnabled(true);
          setLimitKbps(found.speedLimitKbps);
        }
      } catch {
        // Ignore initial load error
      }

      try {
        unlisten = await listenDownloadsUpdated((items) => {
          if (!active) return;
          const found = items.find((d) => d.id === downloadId) ?? null;
          setItem(found);
        });
      } catch {
        // Ignore listener error
      }
    })();

    return () => {
      active = false;
      unlisten?.();
    };
  }, [downloadId]);

  const pct = item ? getItemProgressPercent(item) : 0;

  // Dynamic native OS window title
  useEffect(() => {
    if (!item) {
      void setCurrentWindowTitle("HDM Download");
      return;
    }
    if (item.status === "completed") {
      void setCurrentWindowTitle(`${t("statusCompleted")} — ${item.filename}`);
    } else if (item.status === "error") {
      void setCurrentWindowTitle(`${t("statusError")} — ${item.filename}`);
    } else {
      void setCurrentWindowTitle(`${pct.toFixed(1)}% — ${item.filename}`);
    }
  }, [item, pct, t]);

  // Auto-close dialog when download transitions to completed
  useEffect(() => {
    if (!item) return;
    const prev = prevStatusRef.current;
    prevStatusRef.current = item.status;
    if (closeOnComplete && prev !== "completed" && item.status === "completed") {
      void closeCurrentWindow();
    }
  }, [item, closeOnComplete]);

  const handleApplyLimiter = async () => {
    setLimiterError(null);
    setLimiterSaved(false);
    try {
      const value = limiterEnabled ? Math.max(1, Math.floor(limitKbps || 0)) : 0;
      await setDownloadSpeedLimit(downloadId, value);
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
        return "Receiving data…";
      case "done":
        return "Done";
      case "error":
        return "Error";
      case "pending":
        return "Waiting…";
      default:
        return status;
    }
  };

  const isDownloading = item?.status === "downloading";
  const isCompleted = item?.status === "completed";
  const isError = item?.status === "error";

  const statusText = () => {
    if (!item) return "—";
    switch (item.status) {
      case "downloading":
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
          Download status
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "limiter"}
          className={`idm-tab-btn ${tab === "limiter" ? "active" : ""}`}
          onClick={() => setTab("limiter")}
        >
          Speed Limiter
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "options"}
          className={`idm-tab-btn ${tab === "options" ? "active" : ""}`}
          onClick={() => setTab("options")}
        >
          Options
        </button>
      </div>

      {/* Tab Content */}
      <div className="idm-standalone-body">
        {!item ? (
          <div className="idm-standalone-loading">
            <span>Download not found or removed.</span>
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
                <span className="k">File size</span>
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
                <span className="k">Transfer rate</span>
                <span className="v">
                  {isDownloading ? formatSpeed(item.speedBytesPerSec) : "0 B/s"}
                </span>
              </div>
              <div className="idm-prog-row">
                <span className="k">Time left</span>
                <span className="v">
                  {isDownloading ? formatEta(item.etaSeconds) : "—"}
                </span>
              </div>
              <div className="idm-prog-row">
                <span className="k">Resume capability</span>
                <span className="v">
                  {item.resumable ? "Yes" : "No"}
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

            {/* Multi-Connection Segment Bar */}
            <div className="idm-prog-segments">
              <div className="idm-prog-seg-head tnum">
                <span>
                  {t("fieldConnections")}: {item.chunks.length || item.connections}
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
                      item.chunks.map((c) => {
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
                            <td>{c.id + 1}</td>
                            <td>
                              <div className="idm-conn-cell">
                                <div className="idm-conn-mini-track">
                                  <div
                                    className={`idm-conn-mini-fill ${fillCls}`}
                                    style={{ width: `${segPct}%` }}
                                  />
                                </div>
                                <span>
                                  {item.segmented
                                    ? `${c.downloaded} / ${segLen}`
                                    : formatBytes(c.downloaded)}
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
              <span>Use speed limiter for this download</span>
            </label>

            <div className="idm-confirm-row">
              <label className="idm-confirm-label" htmlFor="sp-limit-kbps">
                Maximum download speed (KB/s)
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
                  Apply
                </button>
              </div>
            </div>

            {limiterSaved && (
              <span className="hash-ok-tag">Speed limit updated.</span>
            )}
            {limiterError && <div className="dl-error-banner">{limiterError}</div>}
          </div>
        ) : (
          <div className="idm-options-box">
            <label className="idm-check-row">
              <input
                type="checkbox"
                checked={closeOnComplete}
                onChange={(e) => setCloseOnComplete(e.target.checked)}
              />
              <span>Close dialog when download completes</span>
            </label>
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
                <ExternalLink size={13} /> Open
              </button>
              <button
                type="button"
                className="idm-mini-btn"
                onClick={() => item && void openDownloadFolder(item.id)}
              >
                <FolderOpen size={13} /> Open folder
              </button>
              <button
                type="button"
                className="idm-mini-btn"
                onClick={() => void closeCurrentWindow()}
              >
                Close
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
                <RefreshCw size={13} /> Retry
              </button>
              <button
                type="button"
                className="idm-mini-btn"
                onClick={() => void closeCurrentWindow()}
              >
                Close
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
                  <ChevronUp size={13} /> Hide details
                </>
              ) : (
                <>
                  <ChevronDown size={13} /> Show details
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
