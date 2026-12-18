import React, { useMemo, useState } from "react";
import {
  Archive,
  ArrowDown,
  ArrowUp,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Copy,
  Edit3,
  FileText,
  FolderOpen,
  Pause,
  Play,
  RefreshCw,
  ShieldCheck,
  Trash2,
  ExternalLink,
} from "lucide-react";
import type { DownloadItem, QueueConfig } from "../types";
import type { TranslationKey } from "../i18n";
import { FileTypeIcon } from "./HdmIcons";
import {
  formatBytes,
  formatEta,
  formatSpeed,
  getItemProgressPercent,
  normalizeCategory,
} from "../lib/format";

interface DownloadTableProps {
  items: DownloadItem[];
  selectedId: string | null;
  selectedIds: Set<string>;
  queues?: QueueConfig[];
  verifyingId: string | null;
  onSelect: (id: string | null) => void;
  onSelectRow: (id: string, opts: { multi: boolean; range: boolean; orderedIds: string[] }) => void;
  onOpenProgress: (id: string) => void;
  onPause: (id: string) => void;
  onResume: (id: string) => void;
  onOpenFile: (id: string) => void;
  onOpenFolder: (id: string) => void;
  onVerifyHash: (id: string) => void;
  onCopyUrl: (url: string) => void;
  onMovePriority: (id: string, direction: "up" | "down") => void;
  onAssignQueue: (ids: string[], queueName: string) => void;
  onOpenProperties: (item: DownloadItem) => void;
  onPreviewZip: (item: DownloadItem) => void;
  onRequestRename: (item: DownloadItem) => void;
  onRequestRefreshLink: (item: DownloadItem) => void;
  onRequestDelete: (item: DownloadItem) => void;
  t: (key: TranslationKey) => string;
}

interface ContextMenuState {
  x: number;
  y: number;
  item: DownloadItem;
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
    hour12: false,
  });
}

export const DownloadTable: React.FC<DownloadTableProps> = ({
  items,
  selectedId,
  selectedIds,
  queues = [],
  verifyingId,
  onSelect,
  onSelectRow,
  onOpenProgress,
  onPause,
  onResume,
  onOpenFile,
  onOpenFolder,
  onVerifyHash,
  onCopyUrl,
  onMovePriority,
  onAssignQueue,
  onOpenProperties,
  onPreviewZip,
  onRequestRename,
  onRequestRefreshLink,
  onRequestDelete,
  t,
}) => {
  const [ctxMenu, setCtxMenu] = useState<ContextMenuState | null>(null);
  const [colMenu, setColMenu] = useState<{ x: number; y: number } | null>(null);
  const [hiddenCols, setHiddenCols] = useState<Record<string, boolean>>(() => {
    try {
      const raw = localStorage.getItem("hdm.hiddenCols");
      return raw ? (JSON.parse(raw) as Record<string, boolean>) : {};
    } catch {
      return {};
    }
  });
  const toggleCol = (colKey: string) => {
    setHiddenCols((prev) => {
      const next = { ...prev, [colKey]: !prev[colKey] };
      try {
        localStorage.setItem("hdm.hiddenCols", JSON.stringify(next));
      } catch {}
      return next;
    });
  };
  const visibleColCount = 1 + (["size", "status", "eta", "speed", "date"].filter((k) => !hiddenCols[k]).length);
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

  const sortIcon = (col: typeof sortCol) => {
    if (sortCol !== col) return null;
    return sortDir === "asc" ? (
      <ChevronUp size={12} className="idm-sort-ico" />
    ) : (
      <ChevronDown size={12} className="idm-sort-ico" />
    );
  };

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
        return pct > 0 ? `${t("statusPaused")} · ${pct.toFixed(1)}%` : t("statusPaused");
      case "queued":
        return t("statusQueued");
      case "verifying":
        return t("statusVerifying");
      case "error":
        return t("statusError");
      default:
        return item.status;
    }
  };

  return (
    <div
      className="idm-table-pane"
      onClick={() => {
        if (ctxMenu) setCtxMenu(null);
        if (colMenu) setColMenu(null);
      }}
    >
      <div className="idm-table-scroll">
        <table className="idm-table">
          <thead
            onContextMenu={(e) => {
              e.preventDefault();
              setCtxMenu(null);
              setColMenu({ x: e.clientX, y: e.clientY });
            }}
          >
            <tr>
              <th className="col-name idm-sortable-th" onClick={() => toggleSort("filename")}>
                <span className="idm-th-inner">
                  {t("colFile")}
                  {sortIcon("filename")}
                </span>
              </th>
              {!hiddenCols.size && (
                <th className="col-size idm-sortable-th" onClick={() => toggleSort("totalSize")}>
                  <span className="idm-th-inner right">
                    {sortIcon("totalSize")}
                    {t("fieldFileSize")}
                  </span>
                </th>
              )}
              {!hiddenCols.status && (
                <th className="col-status idm-sortable-th" onClick={() => toggleSort("status")}>
                  <span className="idm-th-inner">
                    {t("chunkColStatus")}
                    {sortIcon("status")}
                  </span>
                </th>
              )}
              {!hiddenCols.eta && (
                <th className="col-eta idm-sortable-th" onClick={() => toggleSort("eta")}>
                  <span className="idm-th-inner right">
                    {sortIcon("eta")}
                    {t("fieldTimeLeft")}
                  </span>
                </th>
              )}
              {!hiddenCols.speed && (
                <th className="col-speed idm-sortable-th" onClick={() => toggleSort("speed")}>
                  <span className="idm-th-inner right">
                    {sortIcon("speed")}
                    {t("fieldTransferRate")}
                  </span>
                </th>
              )}
              {!hiddenCols.date && (
                <th className="col-date idm-sortable-th" onClick={() => toggleSort("createdAt")}>
                  <span className="idm-th-inner right">
                    {sortIcon("createdAt")}
                    {t("fieldCreatedAt")}
                  </span>
                </th>
              )}
            </tr>
          </thead>
          <tbody>
            {sortedItems.length === 0 ? (
              <tr className="idm-empty-row">
                <td colSpan={visibleColCount}>
                  <div className="idm-empty-box">
                    <span>{t("emptyTitle")}</span>
                    <small>{t("emptyDesc")}</small>
                  </div>
                </td>
              </tr>
            ) : (
              sortedItems.map((item) => {
                const isSelected = selectedIds.has(item.id) || item.id === selectedId;
                const pct = getItemProgressPercent(item);
                const cat = normalizeCategory(item.category);
                const showBar =
                  item.status === "downloading" ||
                  item.status === "verifying" ||
                  (item.status === "paused" && pct > 0);
                const displaySize =
                  item.totalSize && item.totalSize > 0
                    ? formatBytes(item.totalSize)
                    : item.downloadedSize > 0
                      ? formatBytes(item.downloadedSize)
                      : null;
                return (
                  <tr
                    key={item.id}
                    className={`idm-row ${isSelected ? "selected" : ""} row-${item.status}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      setCtxMenu(null);
                      onSelectRow(item.id, {
                        multi: e.ctrlKey || e.metaKey,
                        range: e.shiftKey,
                        orderedIds: sortedItems.map((it) => it.id),
                      });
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
                      if (!selectedIds.has(item.id)) {
                        onSelect(item.id);
                      }
                      setCtxMenu({ x: e.clientX, y: e.clientY, item });
                    }}
                  >
                    <td className="col-name" title={item.savePath || item.url}>
                      <div className="idm-name-cell">
                        <FileTypeIcon
                          filename={item.filename}
                          savePath={item.savePath}
                          completed={item.status === "completed"}
                          category={cat}
                          size={20}
                        />
                        <span className="idm-filename">{item.filename}</span>
                        {item.queueName && item.queueName !== "main" && (
                          <span className="idm-q-badge" title={item.queueName}>
                            {item.queueName === "secondary" ? "Q2" : item.queueName}
                          </span>
                        )}
                        {item.hashMatched === true && (
                          <CheckCircle2 size={13} className="idm-hash-ok" />
                        )}
                      </div>
                    </td>
                    {!hiddenCols.size && (
                      <td className="col-size tnum">
                        {displaySize ?? <span className="idm-empty-dash">—</span>}
                      </td>
                    )}
                    {!hiddenCols.status && (
                      <td className="col-status" title={item.error || ""}>
                      <div className="idm-status-cell">
                        {showBar ? (
                          <div className="idm-mini-progress">
                            <div
                              className={`idm-mini-fill fill-${item.status}`}
                              style={{ width: `${Math.min(100, Math.max(0, pct))}%` }}
                            />
                          </div>
                        ) : (
                          <span className={`idm-status-dot dot-${item.status}`} />
                        )}
                        <span className={`idm-status-label st-${item.status} tnum`}>
                          {statusText(item)}
                        </span>
                      </div>
                      </td>
                    )}
                    {!hiddenCols.eta && (
                      <td className="col-eta tnum">
                        {item.status === "downloading" ? (
                          formatEta(item.etaSeconds)
                        ) : (
                          <span className="idm-empty-dash">—</span>
                        )}
                      </td>
                    )}
                    {!hiddenCols.speed && (
                      <td className="col-speed tnum">
                        {item.status === "downloading" && item.speedBytesPerSec > 0 ? (
                          <span className="idm-speed-active">
                            {formatSpeed(item.speedBytesPerSec)}
                          </span>
                        ) : (
                          <span className="idm-empty-dash">—</span>
                        )}
                      </td>
                    )}
                    {!hiddenCols.date && (
                      <td className="col-date tnum">{formatShortDate(item.createdAt)}</td>
                    )}
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>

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
              disabled={verifyingId === ctxMenu.item.id}
              onClick={() => {
                onVerifyHash(ctxMenu.item.id);
                setCtxMenu(null);
              }}
            >
              <ShieldCheck size={14} />{" "}
              {verifyingId === ctxMenu.item.id ? t("verifyingNow") : t("actionVerifyHash")}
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

          {(ctxMenu.item.filename.toLowerCase().endsWith(".zip") ||
            ctxMenu.item.url.split(/[?#]/)[0].toLowerCase().endsWith(".zip")) && (
            <button
              type="button"
              onClick={() => {
                onPreviewZip(ctxMenu.item);
                setCtxMenu(null);
              }}
            >
              <Archive size={14} /> {t("zipPreviewMenu")}
            </button>
          )}

          {ctxMenu.item.status !== "downloading" && (
            <button
              type="button"
              onClick={() => {
                onRequestRename(ctxMenu.item);
                setCtxMenu(null);
              }}
            >
              <Edit3 size={14} /> {t("actionRename")}
            </button>
          )}

          <button
            type="button"
            onClick={() => {
              onCopyUrl(ctxMenu.item.url);
              setCtxMenu(null);
            }}
          >
            <Copy size={14} /> {t("copyUrl")}
          </button>

          {(queues.length > 0
            ? queues
            : [
                { name: "main", maxConcurrent: 0 },
                { name: "secondary", maxConcurrent: 1 },
              ]
          )
            .filter(
              (q) =>
                q.name.toLowerCase() !== (ctxMenu.item.queueName || "main").toLowerCase()
            )
            .map((q) => {
              const label =
                q.name === "main"
                  ? t("moveToMainQueue")
                  : q.name === "secondary"
                    ? t("moveToSecondaryQueue")
                    : `${t("moveToQueuePrefix")} ${q.name}`;
              return (
                <button
                  key={q.name}
                  type="button"
                  onClick={() => {
                    const targetIds =
                      selectedIds.size > 1 && selectedIds.has(ctxMenu.item.id)
                        ? Array.from(selectedIds)
                        : [ctxMenu.item.id];
                    onAssignQueue(targetIds, q.name);
                    setCtxMenu(null);
                  }}
                >
                  <ArrowDown size={14} /> {label}
                </button>
              );
            })}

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
      {colMenu && (
        <div
          className="idm-context-menu"
          style={{ left: Math.min(colMenu.x, window.innerWidth - 200), top: Math.min(colMenu.y, window.innerHeight - 220) }}
          onClick={(e) => e.stopPropagation()}
        >
          {(
            [
              ["size", t("fieldFileSize")],
              ["status", t("chunkColStatus")],
              ["eta", t("fieldTimeLeft")],
              ["speed", t("fieldTransferRate")],
              ["date", t("fieldCreatedAt")],
            ] as const
          ).map(([key, label]) => (
            <button key={key} type="button" onClick={() => toggleCol(key)}>
              <span style={{ width: 14, display: "inline-block" }}>{hiddenCols[key] ? "" : "✓"}</span>
              {label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
};
