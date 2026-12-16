import React from "react";
import type { ActiveView, DownloadCategory, DownloadItem, StatusFilter } from "../types";
import type { TranslationKey } from "../i18n";
import { normalizeCategory } from "../lib/format";
import {
  SidebarAllFolderIcon,
  SidebarArchivesFolderIcon,
  SidebarAudioFolderIcon,
  SidebarCompletedIcon,
  SidebarDocumentsFolderIcon,
  SidebarDownloadingIcon,
  SidebarMediaStudioIcon,
  SidebarOtherFolderIcon,
  SidebarPausedIcon,
  SidebarProgramsFolderIcon,
  SidebarQueuedIcon,
  SidebarTurboCopyIcon,
  SidebarVideosFolderIcon,
} from "./HdmIcons";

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
  { key: "Archives", icon: <SidebarArchivesFolderIcon size={16} /> },
  { key: "Documents", icon: <SidebarDocumentsFolderIcon size={16} /> },
  { key: "Audio", icon: <SidebarAudioFolderIcon size={16} /> },
  { key: "Programs", icon: <SidebarProgramsFolderIcon size={16} /> },
  { key: "Videos", icon: <SidebarVideosFolderIcon size={16} /> },
  { key: "Other", icon: <SidebarOtherFolderIcon size={16} /> },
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
          <SidebarAllFolderIcon size={16} />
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
          <SidebarDownloadingIcon size={16} />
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
          <SidebarPausedIcon size={16} />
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
          <SidebarQueuedIcon size={16} />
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
          <SidebarCompletedIcon size={16} />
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
          <SidebarTurboCopyIcon size={16} />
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
          <SidebarMediaStudioIcon size={16} />
          <span>{t("mediaTools")}</span>
        </span>
      </button>
    </aside>
  );
};
