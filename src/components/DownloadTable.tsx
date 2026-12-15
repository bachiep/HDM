import React, { useMemo, useState } from "react";
import {
  Archive,
  ArrowDown,
  ArrowUp,
  CheckCircle2,
  Copy,
  File,
  FileText,
  Film,
  FolderOpen,
  Music,
  Package,
  Pause,
  Play,
  RefreshCw,
  ShieldCheck,
  Trash2,
  ExternalLink,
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

interface DownloadTableProps {
  items: DownloadItem[];
  selectedId: string | null;
  verifyingId: string | null;
  onSelect: (id: string | null) => void;
  onOpenProgress: (id: string) => void;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onOpenFile: (id: string) => void;
  onOpenFolder: (id: string) => void;
  onVerifyHash: (id: string) => void;
  onCopyUrl: (url: string) => void;
  onMovePriority: (id: string, direction: "up" | "down") => void;
  onOpenProperties: (item: DownloadItem) => void;
  onRequestRefreshLink: (item: DownloadItem) => void;
  onRequestDelete: (item: DownloadItem) => void;
  t: (key: TranslationKey) => string;
}

interface ContextMenuState {
  x: number;
  y: number;
  item: DownloadItem;
}

function CategoryIcon({ category }: { category: DownloadCategory }) {
  switch (category) {
    case "Videos":
      return <Film size={15} className="idm-file-ico ico-video" />;
    case "Audio":
      return <Music size={15} className="idm-file-ico ico-audio" />;
    case "Documents":
      return <FileText size={15} className="idm-file-ico ico-doc" />;
    case "Archives":
      return <Archive size={15} className="idm-file-ico ico-arc" />;
    case "Programs":
      return <Package size={15} className="idm-file-ico ico-prog" />;
    default:
      return <File size={15} className="idm-file-ico ico-other" />;
  }
}

function formatShortDate(iso: string): string {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso.slice(0, 16);
  return d.toLocaleString(undefined, {
    month: "short",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export const DownloadTable: React.FC<DownloadTableProps> = ({
  items,
  selectedId,
  verifyingId,
  onSelect,
  onOpenProgress,
  onPause,
  onResume,
  onOpenFile,
  onOpenFolder,
  onVerifyHash,
  onCopyUrl,
  onMovePriority,
  onOpenProperties,
  onRequestRefreshLink,
  onRequestDelete,
  t,
}) => {
  const [ctxMenu, setCtxMenu] = useState<ContextMenuState | null>(null);
  const [sortCol, setSortCol] = useState<
    "filename" | "totalSize" | "status" | "eta" | "speed" | "createdAt"
  >("createdAt");
  const [sortDir, setSortDir] = useState<"asc" | "desc">("desc");

  const toggleSort = (
    col: "filename" | "totalSize" | "status" | "eta" | "speed" | "createdAt"
  ) => {
    if (sortCol === col) {
      setSortDir((prev) => (prev === "asc" ? "desc" : "asc"));
    } else {
      setSortCol(col);
      setSortDir(col === "filename" || col === "status" ? "asc" : "desc");
    }
  };

  const sortedItems = useMemo(() => {
    const dir = sortDir === "asc" ? 1 : -1;
    return [...items].sort((a, b) => {
      switch (sortCol) {
        case "filename":
          return a.filename.localeCompare(b.filename) * dir;
        case "totalSize":
          return ((a.totalSize ?? a.downloadedSize) - (b.totalSize ?? b.downloadedSize)) * dir;
        case "status":
          return a.status.localeCompare(b.status) * dir;
        case "eta":
          return ((a.etaSeconds ?? Number.MAX_SAFE_INTEGER) - (b.etaSeconds ?? Number.MAX_SAFE_INTEGER)) * dir;
        case "speed":
          return (a.speedBytesPerSec - b.speedBytesPerSec) * dir;
        case "createdAt":
        default:
          return a.createdAt.localeCompare(b.createdAt) * dir;
      }
    });
  }, [items, sortCol, sortDir]);

  const sortArrow = (col: typeof sortCol) =>
    sortCol === col ? (sortDir === "asc" ? " ▲" : " ▼") : "";

  const selectedItem = sortedItems.find((i) => i.id === selectedId) ?? null;
  const showStrip =
    selectedItem !== null &&
    (selectedItem.status === "downloading" || selectedItem.status === "verifying");

  const statusText = (item: DownloadItem): string => {
    const pct = getItemProgressPercent(item);
    switch (item.status) {
      case "downloading":
        if (item.statusDetail) {
          return item.statusDetail.toLowerCase().includes("mux")
            ? t("statusMuxing")
            : item.statusDetail;
        }
        return `${pct.toFixed(1)}%`;
      case "completed":
        return t("statusCompleted");
      case "paused":
        return `${t("statusPaused")} (${pct.toFixed(1)}%)`;
      case "queued":
        return t("statusQueued");
      case "verifying":
        return t("statusVerifying");
      case "error":
        return item.error ? `${t("statusError")}: ${item.error.slice(0, 40)}` : t("statusError");
      default:
        return item.status;
    }
  };

  return (
    <div
      className="idm-table-pane"
      onClick={() => {
        if (ctxMenu) setCtxMenu(null);
      }}
    >
      <div className="idm-table-scroll">
        <table className="idm-table">
          <thead>
            <tr>
              <th className="col-name idm-sortable-th" onClick={() => toggleSort("filename")}>
                {t("colFile")}{sortArrow("filename")}
              </th>
              <th className="col-size idm-sortable-th" onClick={() => toggleSort("totalSize")}>
                {t("chunkColDownloaded")}{sortArrow("totalSize")}
              </th>
              <th className="col-status idm-sortable-th" onClick={() => toggleSort("status")}>
                {t("chunkColStatus")}{sortArrow("status")}
              </th>
              <th className="col-eta idm-sortable-th" onClick={() => toggleSort("eta")}>
                {t("etaLabel")}{sortArrow("eta")}
              </th>
              <th className="col-speed idm-sortable-th" onClick={() => toggleSort("speed")}>
                {t("currentSpeed")}{sortArrow("speed")}
              </th>
              <th className="col-date idm-sortable-th" onClick={() => toggleSort("createdAt")}>
                {t("fieldCreatedAt")}{sortArrow("createdAt")}
              </th>
            </tr>
          </thead>
          <tbody>
            {sortedItems.length === 0 ? (
              <tr className="idm-empty-row">
                <td colSpan={6}>
                  <div className="idm-empty-box">
                    <span>{t("emptyTitle")}</span>
                    <small>{t("emptyDesc")}</small>
                  </div>
                </td>
              </tr>
            ) : (
              sortedItems.map((item) => {
                const isSelected = item.id === selectedId;
                const pct = getItemProgressPercent(item);
                const cat = normalizeCategory(item.category);
                return (
                  <tr
                    key={item.id}
                    className={`idm-row ${isSelected ? "selected" : ""} status-${item.status}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      setCtxMenu(null);
                      onSelect(item.id);
                    }}
                    onDoubleClick={() => {
                      if (item.status === "completed") {
                        onOpenFile(item.id);
                      } else if (item.status === "downloading" || item.status === "queued" || item.status === "verifying") {
                        onOpenProgress(item.id);
                      } else if (item.status === "paused" || item.status === "error") {
                        onResume(item.id);
                        onOpenProgress(item.id);
                      }
                    }}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      onSelect(item.id);
                      setCtxMenu({ x: e.clientX, y: e.clientY, item });
                    }}
                  >
                    <td className="col-name" title={item.savePath || item.url}>
                      <div className="idm-name-cell">
                        <CategoryIcon category={cat} />
                        <span className="idm-filename">{item.filename}</span>
                        {item.hashMatched === true && (
                          <CheckCircle2 size={13} className="idm-hash-ok" />
                        )}
                      </div>
                    </td>
                    <td className="col-size tnum">
                      {item.totalSize
                        ? formatBytes(item.totalSize)
                        : formatBytes(item.downloadedSize)}
                    </td>
                    <td className="col-status">
                      <div className="idm-status-cell">
                        <div className="idm-mini-progress">
                          <div
                            className={`idm-mini-fill fill-${item.status}`}
                            style={{ width: `${Math.min(100, Math.max(0, pct))}%` }}
                          />
                        </div>
                        <span className="idm-status-label tnum" title={item.error || ""}>
                          {statusText(item)}
                        </span>
                      </div>
                    </td>
                    <td className="col-eta tnum">
                      {item.status === "downloading" ? formatEta(item.etaSeconds) : "—"}
                    </td>
                    <td className="col-speed tnum">
                      {item.status === "downloading"
                        ? formatSpeed(item.speedBytesPerSec)
                        : "—"}
                    </td>
                    <td className="col-date tnum">{formatShortDate(item.createdAt)}</td>
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>

      {/* Show IDM Segment & Action Strip only while actively downloading or when inspecting */}
      {showStrip && selectedItem && (
        <div className="idm-detail-strip">
          <div className="idm-detail-top">
            <div className="idm-detail-meta">
              <strong className="idm-detail-name">{selectedItem.filename}</strong>
              <span className="idm-detail-url" title={selectedItem.url}>
                {selectedItem.url}
              </span>
            </div>
            <div className="idm-detail-actions">
              {selectedItem.status === "downloading" ? (
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={() => onPause(selectedItem.id)}
                >
                  <Pause size={13} /> {t("actionPause")}
                </button>
              ) : selectedItem.status !== "completed" ? (
                <button
                  type="button"
                  className="idm-mini-btn primary"
                  onClick={() => onResume(selectedItem.id)}
                >
                  <Play size={13} /> {t("actionResume")}
                </button>
              ) : null}

              {selectedItem.status === "completed" && (
                <button
                  type="button"
                  className="idm-mini-btn primary"
                  onClick={() => onOpenFile(selectedItem.id)}
                >
                  <ExternalLink size={13} /> {t("actionOpenFile")}
                </button>
              )}

              <button
                type="button"
                className="idm-mini-btn"
                onClick={() => onOpenFolder(selectedItem.id)}
              >
                <FolderOpen size={13} /> {t("actionOpenFolder")}
              </button>

              {(selectedItem.status === "paused" || selectedItem.status === "error") && (
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={() => onRequestRefreshLink(selectedItem)}
                >
                  <RefreshCw size={13} /> {t("actionRefreshLink")}
                </button>
              )}

              {selectedItem.status === "completed" && (
                <button
                  type="button"
                  className="idm-mini-btn"
                  disabled={verifyingId === selectedItem.id}
                  onClick={() => onVerifyHash(selectedItem.id)}
                >
                  <ShieldCheck size={13} />{" "}
                  {verifyingId === selectedItem.id ? t("verifyingNow") : t("actionVerifyHash")}
                </button>
              )}

              <button
                type="button"
                className="idm-mini-btn danger"
                onClick={() => onRequestDelete(selectedItem)}
              >
                <Trash2 size={13} /> {t("actionDelete")}
              </button>
            </div>
          </div>

          <div className="idm-detail-chunks">
            <ChunkBar
              chunks={selectedItem.chunks}
              itemStatus={selectedItem.status}
              overallPercent={getItemProgressPercent(selectedItem)}
              segmentLabel={t("segments")}
              segmented={selectedItem.segmented}
            />
            {selectedItem.sha256 && (
              <div className="idm-hash-line tnum">
                <span>SHA-256: {selectedItem.sha256}</span>
                {selectedItem.hashMatched === true && (
                  <span className="hash-ok-tag">{t("hashMatch")}</span>
                )}
                {selectedItem.hashMatched === false && (
                  <span className="hash-bad-tag">{t("hashMismatch")}</span>
                )}
              </div>
            )}
          </div>
        </div>
      )}

      {/* Right-click context menu */}
      {ctxMenu && (
        <div
          className="idm-context-menu"
          style={{
            left: Math.min(ctxMenu.x, window.innerWidth - 210),
            top: Math.min(ctxMenu.y, window.innerHeight - 260),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          {ctxMenu.item.status === "downloading" ? (
            <button
              type="button"
              onClick={() => {
                onPause(ctxMenu.item.id);
                setCtxMenu(null);
              }}
            >
              <Pause size={14} /> {t("actionPause")}
            </button>
          ) : ctxMenu.item.status !== "completed" ? (
            <button
              type="button"
              onClick={() => {
                onResume(ctxMenu.item.id);
                setCtxMenu(null);
              }}
            >
              <Play size={14} /> {t("actionResume")}
            </button>
          ) : null}

          {ctxMenu.item.status === "completed" && (
            <button
              type="button"
              onClick={() => {
                onOpenFile(ctxMenu.item.id);
                setCtxMenu(null);
              }}
            >
              <ExternalLink size={14} /> {t("actionOpenFile")}
            </button>
          )}

          <button
            type="button"
            onClick={() => {
              onOpenFolder(ctxMenu.item.id);
              setCtxMenu(null);
            }}
          >
            <FolderOpen size={14} /> {t("actionOpenFolder")}
          </button>

          {ctxMenu.item.status === "queued" && (
            <>
              <button
                type="button"
                onClick={() => {
                  onMovePriority(ctxMenu.item.id, "up");
                  setCtxMenu(null);
                }}
              >
                <ArrowUp size={14} /> {t("ctxMoveUp")}
              </button>
              <button
                type="button"
                onClick={() => {
                  onMovePriority(ctxMenu.item.id, "down");
                  setCtxMenu(null);
                }}
              >
                <ArrowDown size={14} /> {t("ctxMoveDown")}
              </button>
            </>
          )}

          {(ctxMenu.item.status === "paused" || ctxMenu.item.status === "error") && (
            <button
              type="button"
              onClick={() => {
                onRequestRefreshLink(ctxMenu.item);
                setCtxMenu(null);
              }}
            >
              <RefreshCw size={14} /> {t("actionRefreshLink")}
            </button>
          )}

          {ctxMenu.item.status === "completed" && (
            <button
              type="button"
              onClick={() => {
                onVerifyHash(ctxMenu.item.id);
                setCtxMenu(null);
              }}
            >
              <ShieldCheck size={14} /> {t("actionVerifyHash")}
            </button>
          )}

          <button
            type="button"
            onClick={() => {
              onOpenProgress(ctxMenu.item.id);
              setCtxMenu(null);
            }}
          >
            <FileText size={14} /> {t("actionInspect")}
          </button>

          <button
            type="button"
            onClick={() => {
              onOpenProperties(ctxMenu.item);
              setCtxMenu(null);
            }}
          >
            <ShieldCheck size={14} /> {t("ctxPropertiesHash")}
          </button>

          <button
            type="button"
            onClick={() => {
              onCopyUrl(ctxMenu.item.url);
              setCtxMenu(null);
            }}
          >
            <Copy size={14} /> {t("copyUrl")}
          </button>

          <div className="idm-ctx-sep" />

          <button
            type="button"
            className="danger"
            onClick={() => {
              onRequestDelete(ctxMenu.item);
              setCtxMenu(null);
            }}
          >
            <Trash2 size={14} /> {t("actionDelete")}
          </button>
        </div>
      )}
    </div>
  );
};
