import React from "react";
import {
  Archive,
  CheckCircle2,
  Cpu,
  ExternalLink,
  FileText,
  Film,
  Folder,
  FolderOpen,
  Music,
  Pause,
  Play,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import type { DownloadCategory, DownloadItem } from "../types";
import type { TranslationKey } from "../i18n";
import {
  formatBytes,
  formatEta,
  formatSpeed,
  getItemProgressPercent,
  normalizeCategory,
} from "../lib/format";
import { ChunkBar } from "./ChunkBar";

interface DownloadCardProps {
  item: DownloadItem;
  selected: boolean;
  onSelect: (id: string) => void;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onOpenFile: (id: string) => void;
  onOpenFolder: (id: string) => void;
  onVerifyHash: (id: string) => void;
  onRequestRefreshLink: (item: DownloadItem) => void;
  onRequestDelete: (item: DownloadItem) => void;
  t: (key: TranslationKey) => string;
}

const CAT_ICONS: Record<DownloadCategory, React.ReactNode> = {
  Videos: <Film size={18} />,
  Audio: <Music size={18} />,
  Documents: <FileText size={18} />,
  Archives: <Archive size={18} />,
  Programs: <Cpu size={18} />,
  Other: <Folder size={18} />,
};

function statusLabelKey(status: string): TranslationKey {
  switch (status) {
    case "downloading":
      return "statusDownloading";
    case "completed":
      return "statusCompleted";
    case "paused":
      return "statusPaused";
    case "queued":
      return "statusQueued";
    case "verifying":
      return "statusVerifying";
    case "error":
      return "statusError";
    default:
      return "statusQueued";
  }
}

export const DownloadCard: React.FC<DownloadCardProps> = ({
  item,
  selected,
  onSelect,
  onPause,
  onResume,
  onOpenFile,
  onOpenFolder,
  onVerifyHash,
  onRequestRefreshLink,
  onRequestDelete,
  t,
}) => {
  const cat = normalizeCategory(item.category);
  const pct = getItemProgressPercent(item);
  const isDownloading = item.status === "downloading";
  const isCompleted = item.status === "completed";
  const canResume =
    item.status === "paused" || item.status === "error" || item.status === "queued";
  const canRefreshLink = item.status === "paused" || item.status === "error";

  const stop = (e: React.MouseEvent, fn: () => void) => {
    e.stopPropagation();
    fn();
  };

  return (
    <article
      className={`dl-card ${selected ? "selected" : ""}`}
      onClick={() => onSelect(item.id)}
      tabIndex={0}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onSelect(item.id);
        }
      }}
    >
      <div className="dl-card-top">
        <div className="dl-identity">
          <div className={`dl-cat-icon cat-${cat}`} aria-hidden="true">
            {CAT_ICONS[cat]}
          </div>

          <div className="dl-title-col">
            <div className="dl-filename-row">
              <span className="dl-filename" title={item.filename}>
                {item.filename}
              </span>
              <span className={`status-badge status-${item.status}`}>
                {t(statusLabelKey(item.status))}
              </span>
              {item.isMedia && (
                <span className="mini-pill media">{t("mediaBadge")}</span>
              )}
              {item.hashMatched === true && (
                <span className="mini-pill verified-ok" title={t("hashMatch")}>
                  <CheckCircle2 size={11} />
                  <span>{t("hashMatch")}</span>
                </span>
              )}
              {item.hashMatched === false && (
                <span className="mini-pill verified-fail" title={t("hashMismatch")}>
                  <ShieldAlert size={11} />
                  <span>{t("hashMismatch")}</span>
                </span>
              )}
            </div>

            <div className="dl-meta-row tnum">
              <span>
                {formatBytes(item.downloadedSize)}
                {" / "}
                {item.totalSize !== null ? formatBytes(item.totalSize) : t("unknownSize")}
              </span>
              <span className="dl-meta-dot">•</span>
              <span>
                {item.chunks.length > 0 ? item.chunks.length : item.connections}{" "}
                {t("segments")}
              </span>
              <span className="dl-meta-dot">•</span>
              <span>{item.resumable ? t("resumable") : t("nonResumable")}</span>
            </div>
          </div>
        </div>

        <div className="dl-actions">
          {isDownloading && (
            <button
              type="button"
              className="icon-action primary"
              onClick={(e) => stop(e, () => onPause(item.id))}
              title={t("actionPause")}
              aria-label={t("actionPause")}
            >
              <Pause size={15} />
            </button>
          )}

          {canResume && (
            <button
              type="button"
              className="icon-action primary"
              onClick={(e) => stop(e, () => onResume(item.id))}
              title={t("actionResume")}
              aria-label={t("actionResume")}
            >
              <Play size={15} />
            </button>
          )}

          {canRefreshLink && (
            <button
              type="button"
              className="icon-action"
              onClick={(e) => stop(e, () => onRequestRefreshLink(item))}
              title={t("actionRefreshLink")}
              aria-label={t("actionRefreshLink")}
            >
              <RefreshCw size={15} />
            </button>
          )}

          {isCompleted && (
            <button
              type="button"
              className="icon-action"
              onClick={(e) => stop(e, () => onOpenFile(item.id))}
              title={t("actionOpenFile")}
              aria-label={t("actionOpenFile")}
            >
              <ExternalLink size={15} />
            </button>
          )}

          <button
            type="button"
            className="icon-action"
            onClick={(e) => stop(e, () => onOpenFolder(item.id))}
            title={t("actionOpenFolder")}
            aria-label={t("actionOpenFolder")}
          >
            <FolderOpen size={15} />
          </button>

          {canRefreshLink && (
            <button
              type="button"
              className="icon-action"
              onClick={(e) => stop(e, () => onRequestRefreshLink(item))}
              title={t("actionRefreshLink")}
              aria-label={t("actionRefreshLink")}
            >
              <RefreshCw size={15} />
            </button>
          )}

          {isCompleted && (
            <button
              type="button"
              className="icon-action"
              onClick={(e) => stop(e, () => onVerifyHash(item.id))}
              title={t("actionVerifyHash")}
              aria-label={t("actionVerifyHash")}
            >
              <ShieldCheck size={15} />
            </button>
          )}

          <button
            type="button"
            className="icon-action danger"
            onClick={(e) => stop(e, () => onRequestDelete(item))}
            title={t("actionDelete")}
            aria-label={t("actionDelete")}
          >
            <Trash2 size={15} />
          </button>
        </div>
      </div>

      <div className="chunk-bar-wrap">
        <ChunkBar
          chunks={item.chunks}
          itemStatus={item.status}
          overallPercent={pct}
          segmentLabel={t("segment")}
          segmented={item.segmented}
        />

        <div className="dl-telemetry-row tnum">
          <div className="dl-telemetry-left">
            <span className="dl-speed-strong">{pct.toFixed(1)}%</span>
            {isDownloading && (
              <span className="dl-speed-strong">
                {formatSpeed(item.speedBytesPerSec)}
              </span>
            )}
          </div>
          <div className="dl-telemetry-right">
            {isDownloading && (
              <span>
                {t("etaLabel")}: {formatEta(item.etaSeconds)}
              </span>
            )}
          </div>
        </div>
      </div>

      {item.error && <div className="dl-error-banner">{item.error}</div>}
    </article>
  );
};
