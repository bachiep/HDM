import React from "react";
import {
  CheckCircle2,
  Copy,
  ExternalLink,
  FolderOpen,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  X,
} from "lucide-react";
import type { DownloadItem } from "../types";
import type { TranslationKey } from "../i18n";
import {
  formatBytes,
  formatDateTime,
  formatSpeed,
  getItemProgressPercent,
} from "../lib/format";
import { ChunkBar } from "./ChunkBar";

interface InspectorDrawerProps {
  item: DownloadItem | null;
  verifyingId: string | null;
  onClose: () => void;
  onCopyUrl: (url: string) => void;
  onOpenFile: (id: string) => void;
  onOpenFolder: (id: string) => void;
  onVerifyHash: (id: string) => void;
  onRequestRefreshLink: (item: DownloadItem) => void;
  t: (key: TranslationKey) => string;
}

function chunkStatusKey(status: string): TranslationKey {
  switch (status) {
    case "active":
      return "chunkActive";
    case "done":
      return "chunkDone";
    case "error":
      return "chunkError";
    default:
      return "chunkPending";
  }
}

export const InspectorDrawer: React.FC<InspectorDrawerProps> = ({
  item,
  verifyingId,
  onClose,
  onCopyUrl,
  onOpenFile,
  onOpenFolder,
  onVerifyHash,
  onRequestRefreshLink,
  t,
}) => {
  if (!item) return null;

  const isCompleted = item.status === "completed";
  const isVerifying = verifyingId === item.id || item.status === "verifying";
  const overallPct = getItemProgressPercent(item);

  return (
    <aside className="inspector" aria-label={t("inspectorTitle")}>
      <div className="inspector-header">
        <span className="inspector-title">{t("inspectorTitle")}</span>
        <button
          type="button"
          className="icon-action"
          onClick={onClose}
          title={t("closeInspector")}
          aria-label={t("closeInspector")}
        >
          <X size={16} />
        </button>
      </div>

      <div className="inspector-body">
        {/* General Info */}
        <section className="inspector-section">
          <div className="inspector-section-title">
            <span>{item.filename}</span>
            <span className={`status-badge status-${item.status}`}>
              {overallPct.toFixed(1)}%
            </span>
          </div>

          <ChunkBar
            chunks={item.chunks}
            itemStatus={item.status}
            overallPercent={overallPct}
            segmentLabel={t("segment")}
            segmented={item.segmented}
          />

          <div className="kv-card">
            <div className="kv-row">
              <div className="kv-row-inline">
                <span className="kv-label">{t("fieldUrl")}</span>
                <button
                  type="button"
                  className="bridge-copy-btn"
                  onClick={() => onCopyUrl(item.url)}
                >
                  <Copy size={11} />
                  <span>{t("copyUrl")}</span>
                </button>
              </div>
              <span className="kv-value kv-mono">{item.url}</span>
            </div>

            <div className="kv-row">
              <span className="kv-label">{t("fieldSavePath")}</span>
              <span className="kv-value kv-mono">{item.savePath}</span>
            </div>

            <div className="kv-row-inline">
              <span className="kv-label">{t("fieldCategory")}</span>
              <span className="kv-value">{item.category}</span>
            </div>

            <div className="kv-row-inline">
              <span className="kv-label">{t("fieldConnections")}</span>
              <span className="kv-value tnum">
                {item.connections} ({formatSpeed(item.speedBytesPerSec)})
              </span>
            </div>

            <div className="kv-row-inline">
              <span className="kv-label">{t("fieldResumeSupport")}</span>
              <span className="mini-pill">
                {item.resumable ? t("resumable") : t("nonResumable")}
              </span>
            </div>

            <div className="kv-row-inline">
              <span className="kv-label">{t("fieldCreatedAt")}</span>
              <span className="kv-value tnum">{formatDateTime(item.createdAt)}</span>
            </div>

            {item.error && (
              <div className="kv-row">
                <span className="kv-label">{t("fieldError")}</span>
                <div className="dl-error-banner">{item.error}</div>
              </div>
            )}
          </div>

          <div className="toolbar-group">
            {(item.status === "paused" || item.status === "error") && (
              <button
                type="button"
                className="btn"
                onClick={() => onRequestRefreshLink(item)}
              >
                <RefreshCw size={14} />
                <span>{t("actionRefreshLink")}</span>
              </button>
            )}
            {isCompleted && (
              <button
                type="button"
                className="btn"
                onClick={() => onOpenFile(item.id)}
              >
                <ExternalLink size={14} />
                <span>{t("actionOpenFile")}</span>
              </button>
            )}
            <button
              type="button"
              className="btn"
              onClick={() => onOpenFolder(item.id)}
            >
              <FolderOpen size={14} />
              <span>{t("actionOpenFolder")}</span>
            </button>
          </div>
        </section>

        {/* Hash Verification Section */}
        <section className="inspector-section">
          <div className="inspector-section-title">
            <span>{t("hashSection")}</span>
            {item.hashMatched === true && (
              <span className="mini-pill verified-ok">
                <CheckCircle2 size={11} />
                <span>{t("hashMatch")}</span>
              </span>
            )}
            {item.hashMatched === false && (
              <span className="mini-pill verified-fail">
                <ShieldAlert size={11} />
                <span>{t("hashMismatch")}</span>
              </span>
            )}
            {item.hashMatched === null && item.sha256 && (
              <span className="mini-pill">{t("hashComputed")}</span>
            )}
          </div>

          <div className="hash-box">
            {item.expectedHash && (
              <div className="kv-row">
                <span className="kv-label">{t("expectedHashLabel")}</span>
                <span className="kv-value kv-mono">{item.expectedHash}</span>
              </div>
            )}

            <div className="kv-row">
              <span className="kv-label">{t("sha256Label")}</span>
              <span className="kv-value kv-mono">
                {item.sha256 ?? t("hashNotVerified")}
              </span>
            </div>

            <div className="kv-row">
              <span className="kv-label">{t("md5Label")}</span>
              <span className="kv-value kv-mono">
                {item.md5 ?? t("hashNotVerified")}
              </span>
            </div>

            <button
              type="button"
              className="btn btn-primary"
              disabled={!isCompleted || isVerifying}
              onClick={() => onVerifyHash(item.id)}
            >
              <ShieldCheck size={15} />
              <span>{isVerifying ? t("verifyingNow") : t("verifyNow")}</span>
            </button>

            {!isCompleted && (
              <span className="form-hint">{t("hashOnlyCompleted")}</span>
            )}
          </div>
        </section>

        {/* Per-Chunk Table */}
        {item.chunks.length > 0 && (
          <section className="inspector-section">
            <div className="inspector-section-title">
              <span>{t("chunksSection")}</span>
              <span className="tnum">
                {item.chunks.length} {t("segments")}
              </span>
            </div>

            <div className="chunk-table-wrap">
              <table className="chunk-table tnum">
                <thead>
                  <tr>
                    <th>{t("chunkColId")}</th>
                    <th>{t("chunkColRange")}</th>
                    <th>{t("chunkColDownloaded")}</th>
                    <th>{t("chunkColProgress")}</th>
                    <th>{t("chunkColStatus")}</th>
                  </tr>
                </thead>
                <tbody>
                  {item.chunks.map((chunk) => {
                    const len = Math.max(1, chunk.end - chunk.start + 1);
                    const pct = Math.min(100, (chunk.downloaded / len) * 100);
                    return (
                      <tr key={chunk.id}>
                        <td>#{chunk.id + 1}</td>
                        <td>
                          {item.segmented
                            ? `${chunk.start + 1}–${chunk.end + 1}`
                            : `${formatBytes(chunk.start, 0)}–${formatBytes(chunk.end, 0)}`}
                        </td>
                        <td>
                          {item.segmented
                            ? `${chunk.downloaded.toLocaleString()} / ${len.toLocaleString()}`
                            : formatBytes(chunk.downloaded)}
                        </td>
                        <td>{pct.toFixed(0)}%</td>
                        <td>{t(chunkStatusKey(chunk.status))}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </section>
        )}
      </div>
    </aside>
  );
};
