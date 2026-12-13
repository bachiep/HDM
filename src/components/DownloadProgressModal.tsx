import React from "react";
import {
  CheckCircle2,
  ExternalLink,
  FolderOpen,
  Pause,
  Play,
  X,
} from "lucide-react";
import type { DownloadItem } from "../types";
import type { TranslationKey } from "../i18n";
import {
  formatBytes,
  formatEta,
  formatSpeed,
  getItemProgressPercent,
} from "../lib/format";
import { ChunkBar } from "./ChunkBar";

interface DownloadProgressModalProps {
  item: DownloadItem | null;
  onClose: () => void;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onOpenFile: (id: string) => void;
  onOpenFolder: (id: string) => void;
  onCancel: (item: DownloadItem) => void;
  t: (key: TranslationKey) => string;
}

export const DownloadProgressModal: React.FC<DownloadProgressModalProps> = ({
  item,
  onClose,
  onPause,
  onResume,
  onOpenFile,
  onOpenFolder,
  onCancel,
  t,
}) => {
  if (!item) return null;

  const pct = getItemProgressPercent(item);
  const isDownloading = item.status === "downloading";
  const isCompleted = item.status === "completed";
  const isError = item.status === "error";

  const statusLabel = () => {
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
    <div className="idm-prog-backdrop" onMouseDown={onClose}>
      <div
        className="idm-prog-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={item.filename}
        onMouseDown={(e) => e.stopPropagation()}
      >
        {/* Classic IDM Dialog Title Bar */}
        <div className="idm-prog-header">
          <div className="idm-prog-title-wrap">
            {isCompleted && <CheckCircle2 size={15} className="ico-done" />}
            <span className="idm-prog-title tnum">
              {isCompleted
                ? `${t("statusCompleted")} — ${item.filename}`
                : `${pct.toFixed(1)}% — ${item.filename}`}
            </span>
          </div>
          <button
            type="button"
            className="idm-prog-close"
            onClick={onClose}
            aria-label={t("cancel")}
          >
            <X size={15} />
          </button>
        </div>

        {/* Classic IDM Telemetry Grid */}
        <div className="idm-prog-body">
          <div className="idm-prog-url" title={item.url}>
            {item.url}
          </div>

          <div className="idm-prog-grid tnum">
            <div className="idm-prog-row">
              <span className="k">{t("chunkColStatus")}</span>
              <span className={`v ${isError ? "v-err" : isCompleted ? "v-ok" : ""}`}>
                {statusLabel()}
              </span>
            </div>
            <div className="idm-prog-row">
              <span className="k">{t("chunkColDownloaded")}</span>
              <span className="v">
                {formatBytes(item.downloadedSize)}
                {item.totalSize ? ` / ${formatBytes(item.totalSize)} (${pct.toFixed(2)}%)` : ""}
              </span>
            </div>
            <div className="idm-prog-row">
              <span className="k">{t("currentSpeed")}</span>
              <span className="v">
                {isDownloading ? formatSpeed(item.speedBytesPerSec) : "0 B/s"}
              </span>
            </div>
            <div className="idm-prog-row">
              <span className="k">{t("etaLabel")}</span>
              <span className="v">
                {isDownloading ? formatEta(item.etaSeconds) : "—"}
              </span>
            </div>
            <div className="idm-prog-row">
              <span className="k">{t("fieldResumeSupport")}</span>
              <span className="v">
                {item.resumable ? t("resumable") : t("nonResumable")}
              </span>
            </div>
          </div>

          {/* Big Overall IDM Progress Bar */}
          <div className="idm-prog-overall-track">
            <div
              className={`idm-prog-overall-fill ${
                isError ? "err" : isCompleted ? "done" : ""
              }`}
              style={{ width: `${Math.min(100, Math.max(0, pct))}%` }}
            />
          </div>

          {/* Legendary IDM Multi-Connection Segment Bars */}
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

          {/* Compact Per-Connection Table */}
          {item.chunks.length > 0 && (
            <div className="idm-prog-chunk-table-wrap">
              <table className="idm-prog-chunk-table tnum">
                <thead>
                  <tr>
                    <th>#</th>
                    <th>{t("chunkColDownloaded")}</th>
                    <th>{t("chunkColStatus")}</th>
                  </tr>
                </thead>
                <tbody>
                  {item.chunks.map((c) => (
                    <tr key={c.id}>
                      <td>{c.id + 1}</td>
                      <td>
                        {item.segmented
                          ? `${c.downloaded} / ${c.end - c.start + 1}`
                          : formatBytes(c.downloaded)}
                      </td>
                      <td>{c.status}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>

        {/* Classic IDM Dialog Footer Buttons */}
        <div className="idm-prog-footer">
          {isCompleted ? (
            <>
              <button
                type="button"
                className="idm-mini-btn primary"
                onClick={() => onOpenFile(item.id)}
              >
                <ExternalLink size={13} /> {t("actionOpenFile")}
              </button>
              <button
                type="button"
                className="idm-mini-btn"
                onClick={() => onOpenFolder(item.id)}
              >
                <FolderOpen size={13} /> {t("actionOpenFolder")}
              </button>
              <button type="button" className="idm-mini-btn" onClick={onClose}>
                {t("cancel")}
              </button>
            </>
          ) : (
            <>
              {isDownloading ? (
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={() => onPause(item.id)}
                >
                  <Pause size={13} /> {t("actionPause")}
                </button>
              ) : (
                <button
                  type="button"
                  className="idm-mini-btn primary"
                  onClick={() => onResume(item.id)}
                >
                  <Play size={13} /> {t("actionResume")}
                </button>
              )}
              <button
                type="button"
                className="idm-mini-btn danger"
                onClick={() => {
                  onCancel(item);
                  onClose();
                }}
              >
                {t("actionDelete")}
              </button>
              <button type="button" className="idm-mini-btn" onClick={onClose}>
                Hide
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
};
