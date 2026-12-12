import React from "react";
import {
  Archive,
  CheckCircle2,
  Clock,
  Cpu,
  Download,
  FileText,
  Film,
  Folder,
  Inbox,
  Music,
  PauseCircle,
  Zap,
} from "lucide-react";
import type {
  ActiveView,
  DownloadCategory,
  DownloadItem,
  StatusFilter,
} from "../types";
import { DOWNLOAD_CATEGORIES } from "../types";
import type { TranslationKey } from "../i18n";
import { formatBytes, normalizeCategory } from "../lib/format";

interface SidebarProps {
  downloads: DownloadItem[];
  activeView: ActiveView;
  onSelectView: (view: ActiveView) => void;
  turboActiveCount: number;
  statusFilter: StatusFilter;
  categoryFilter: DownloadCategory | null;
  onSelectStatus: (filter: StatusFilter) => void;
  onSelectCategory: (cat: DownloadCategory | null) => void;
  isPreviewMode: boolean;
  t: (key: TranslationKey) => string;
}

const CATEGORY_ICONS: Record<DownloadCategory, React.ReactNode> = {
  Videos: <Film size={16} />,
  Audio: <Music size={16} />,
  Documents: <FileText size={16} />,
  Archives: <Archive size={16} />,
  Programs: <Cpu size={16} />,
  Other: <Folder size={16} />,
};

const CATEGORY_KEYS: Record<DownloadCategory, TranslationKey> = {
  Videos: "catVideos",
  Audio: "catAudio",
  Documents: "catDocuments",
  Archives: "catArchives",
  Programs: "catPrograms",
  Other: "catOther",
};

export const Sidebar: React.FC<SidebarProps> = ({
  downloads,
  activeView,
  onSelectView,
  turboActiveCount,
  statusFilter,
  categoryFilter,
  onSelectStatus,
  onSelectCategory,
  isPreviewMode,
  t,
}) => {
  const counts = {
    all: downloads.length,
    downloading: downloads.filter(
      (d) => d.status === "downloading" || d.status === "verifying"
    ).length,
    completed: downloads.filter((d) => d.status === "completed").length,
    paused: downloads.filter((d) => d.status === "paused").length,
    queued: downloads.filter((d) => d.status === "queued").length,
  };

  const categoryCounts = DOWNLOAD_CATEGORIES.reduce<Record<DownloadCategory, number>>(
    (acc, cat) => {
      acc[cat] = downloads.filter((d) => normalizeCategory(d.category) === cat).length;
      return acc;
    },
    {
      Videos: 0,
      Audio: 0,
      Documents: 0,
      Archives: 0,
      Programs: 0,
      Other: 0,
    }
  );

  const totalDownloadedBytes = downloads.reduce((sum, d) => sum + d.downloadedSize, 0);

  const statusItems: { id: StatusFilter; label: string; icon: React.ReactNode; count: number }[] = [
    { id: "all", label: t("navAll"), icon: <Inbox size={16} />, count: counts.all },
    {
      id: "downloading",
      label: t("navDownloading"),
      icon: <Download size={16} />,
      count: counts.downloading,
    },
    {
      id: "completed",
      label: t("navCompleted"),
      icon: <CheckCircle2 size={16} />,
      count: counts.completed,
    },
    {
      id: "paused",
      label: t("navPaused"),
      icon: <PauseCircle size={16} />,
      count: counts.paused,
    },
    {
      id: "queued",
      label: t("navQueued"),
      icon: <Clock size={16} />,
      count: counts.queued,
    },
  ];

  return (
    <aside className="sidebar" aria-label="Navigation">
      <div className="brand-header">
        <div className="brand-mark" aria-hidden="true">
          <Zap size={18} strokeWidth={2.4} />
        </div>
        <div className="brand-text">
          <div className="brand-title">
            <span>{t("appTitle")}</span>
            {isPreviewMode && (
              <span className="preview-chip">{t("previewModeBadge")}</span>
            )}
          </div>
          <div className="brand-sub">{t("appSubtitle")}</div>
        </div>
      </div>

      <div className="nav-section">
        <div className="nav-section-label">{t("navDownloads")}</div>
        <nav className="nav-list">
          {statusItems.map((item) => {
            const active =
              activeView === "downloads" &&
              categoryFilter === null &&
              statusFilter === item.id;
            return (
              <button
                key={item.id}
                type="button"
                className={`nav-item ${active ? "active" : ""}`}
                onClick={() => {
                  onSelectView("downloads");
                  onSelectCategory(null);
                  onSelectStatus(item.id);
                }}
              >
                <span className="nav-item-left">
                  {item.icon}
                  <span className="nav-item-label">{item.label}</span>
                </span>
                <span className="nav-badge tnum">{item.count}</span>
              </button>
            );
          })}
        </nav>
      </div>

      <div className="nav-section">
        <div className="nav-section-label">{t("navCategories")}</div>
        <nav className="nav-list">
          {DOWNLOAD_CATEGORIES.map((cat) => {
            const active = activeView === "downloads" && categoryFilter === cat;
            return (
              <button
                key={cat}
                type="button"
                className={`nav-item ${active ? "active" : ""}`}
                onClick={() => {
                  onSelectView("downloads");
                  onSelectCategory(active ? null : cat);
                }}
              >
                <span className="nav-item-left">
                  {CATEGORY_ICONS[cat]}
                  <span className="nav-item-label">{t(CATEGORY_KEYS[cat])}</span>
                </span>
                <span className="nav-badge tnum">{categoryCounts[cat]}</span>
              </button>
            );
          })}
        </nav>
      </div>

      <div className="nav-section">
        <div className="nav-section-label">{t("navTools")}</div>
        <nav className="nav-list">
          <button
            type="button"
            className={`nav-item ${activeView === "turbocopy" ? "active" : ""}`}
            onClick={() => onSelectView("turbocopy")}
          >
            <span className="nav-item-left">
              <Zap size={16} />
              <span className="nav-item-label">{t("navTurboCopy")}</span>
            </span>
            {turboActiveCount > 0 && (
              <span className="nav-badge tnum">{turboActiveCount}</span>
            )}
          </button>
        </nav>
      </div>

      <div className="sidebar-footer">
        <div className="sidebar-stat-row">
          <span>{t("navAll")}</span>
          <strong className="tnum">{downloads.length}</strong>
        </div>
        <div className="sidebar-stat-row">
          <span>{t("chunkColDownloaded")}</span>
          <strong className="tnum">{formatBytes(totalDownloadedBytes)}</strong>
        </div>
      </div>
    </aside>
  );
};
