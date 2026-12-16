import React from "react";
import {
  Archive,
  CheckCircle2,
  Clock,
  Download,
  File,
  FileText,
  Film,
  Folder,
  Music,
  Package,
  PauseCircle,
  Sliders,
  Zap,
} from "lucide-react";
import type { ActiveView, DownloadCategory, DownloadItem, StatusFilter } from "../types";
import type { TranslationKey } from "../i18n";
import { normalizeCategory } from "../lib/format";

interface SidebarProps {
  downloads: DownloadItem[];
  activeView: ActiveView;
  onSelectView: (view: ActiveView) => void;
  turboActiveCount: number;
  statusFilter: StatusFilter;
  categoryFilter: DownloadCategory | null;
  onSelectStatus: (s: StatusFilter) => void;
  onSelectCategory: (c: DownloadCategory | null) => void;
  isPreviewMode: boolean;
  t: (key: TranslationKey) => string;
}

const CATEGORIES: Array<{ key: DownloadCategory; icon: React.ReactNode }> = [
  { key: "Archives", icon: <Archive size={14} /> },
  { key: "Documents", icon: <FileText size={14} /> },
  { key: "Audio", icon: <Music size={14} /> },
  { key: "Programs", icon: <Package size={14} /> },
  { key: "Videos", icon: <Film size={14} /> },
  { key: "Other", icon: <File size={14} /> },
];

export const Sidebar: React.FC<SidebarProps> = ({
  downloads,
  activeView,
  onSelectView,
  turboActiveCount,
  statusFilter,
  categoryFilter,
  onSelectStatus,
  onSelectCategory,
  t,
}) => {
  const countByStatus = (st: StatusFilter) => {
    if (st === "all") return downloads.length;
    return downloads.filter((d) => d.status === st).length;
  };

  const countByCategory = (cat: DownloadCategory) =>
    downloads.filter((d) => normalizeCategory(d.category) === cat).length;

  const catLabel = (cat: DownloadCategory): string => {
    switch (cat) {
      case "Videos":
        return t("catVideos");
      case "Audio":
        return t("catAudio");
      case "Documents":
        return t("catDocuments");
      case "Archives":
        return t("catArchives");
      case "Programs":
        return t("catPrograms");
      default:
        return t("catOther");
    }
  };

  return (
    <aside className="idm-tree-sidebar" aria-label={t("navCategories")}>
      <button
        type="button"
        className={`idm-tree-item ${
          activeView === "downloads" && statusFilter === "all" && categoryFilter === null
            ? "active"
            : ""
        }`}
        onClick={() => {
          onSelectView("downloads");
          onSelectStatus("all");
          onSelectCategory(null);
        }}
      >
        <span className="idm-tree-left">
          <Folder size={14} />
          <span>{t("navAll")}</span>
        </span>
        {countByStatus("all") > 0 && (
          <span className="idm-tree-count tnum">{countByStatus("all")}</span>
        )}
      </button>

      {CATEGORIES.map((c) => {
        const active = activeView === "downloads" && categoryFilter === c.key;
        const cnt = countByCategory(c.key);
        return (
          <button
            key={c.key}
            type="button"
            className={`idm-tree-item indent ${active ? "active" : ""}`}
            onClick={() => {
              onSelectView("downloads");
              onSelectStatus("all");
              onSelectCategory(c.key);
            }}
          >
            <span className="idm-tree-left">
              {c.icon}
              <span>{catLabel(c.key)}</span>
            </span>
            {cnt > 0 && <span className="idm-tree-count tnum">{cnt}</span>}
          </button>
        );
      })}

      <div className="idm-tree-group-title">{t("navDownloads")}</div>

      <button
        type="button"
        className={`idm-tree-item ${
          activeView === "downloads" && statusFilter === "downloading" && !categoryFilter
            ? "active"
            : ""
        }`}
        onClick={() => {
          onSelectView("downloads");
          onSelectCategory(null);
          onSelectStatus("downloading");
        }}
      >
        <span className="idm-tree-left">
          <Download size={14} />
          <span>{t("navDownloading")}</span>
        </span>
        {countByStatus("downloading") > 0 && (
          <span className="idm-tree-count tnum">{countByStatus("downloading")}</span>
        )}
      </button>

      <button
        type="button"
        className={`idm-tree-item ${
          activeView === "downloads" && statusFilter === "paused" && !categoryFilter
            ? "active"
            : ""
        }`}
        onClick={() => {
          onSelectView("downloads");
          onSelectCategory(null);
          onSelectStatus("paused");
        }}
      >
        <span className="idm-tree-left">
          <PauseCircle size={14} />
          <span>{t("navPaused")}</span>
        </span>
        {countByStatus("paused") > 0 && (
          <span className="idm-tree-count tnum">{countByStatus("paused")}</span>
        )}
      </button>

      <button
        type="button"
        className={`idm-tree-item ${
          activeView === "downloads" && statusFilter === "queued" && !categoryFilter
            ? "active"
            : ""
        }`}
        onClick={() => {
          onSelectView("downloads");
          onSelectCategory(null);
          onSelectStatus("queued");
        }}
      >
        <span className="idm-tree-left">
          <Clock size={14} />
          <span>{t("navQueued")}</span>
        </span>
        {countByStatus("queued") > 0 && (
          <span className="idm-tree-count tnum">{countByStatus("queued")}</span>
        )}
      </button>

      <button
        type="button"
        className={`idm-tree-item ${
          activeView === "downloads" && statusFilter === "completed" && !categoryFilter
            ? "active"
            : ""
        }`}
        onClick={() => {
          onSelectView("downloads");
          onSelectCategory(null);
          onSelectStatus("completed");
        }}
      >
        <span className="idm-tree-left">
          <CheckCircle2 size={14} />
          <span>{t("navCompleted")}</span>
        </span>
        {countByStatus("completed") > 0 && (
          <span className="idm-tree-count tnum">{countByStatus("completed")}</span>
        )}
      </button>

      <div className="idm-tree-group-title">{t("navTools")}</div>

      <button
        type="button"
        className={`idm-tree-item ${activeView === "turbocopy" ? "active" : ""}`}
        onClick={() => onSelectView("turbocopy")}
      >
        <span className="idm-tree-left">
          <Zap size={14} />
          <span>{t("navTurboCopy")}</span>
        </span>
        {turboActiveCount > 0 && (
          <span className="idm-tree-count tnum">{turboActiveCount}</span>
        )}
      </button>

      <button
        type="button"
        className={`idm-tree-item ${activeView === "mediatools" ? "active" : ""}`}
        onClick={() => onSelectView("mediatools")}
      >
        <span className="idm-tree-left">
          <Sliders size={14} />
          <span>{t("mediaTools")}</span>
        </span>
      </button>
    </aside>
  );
};
