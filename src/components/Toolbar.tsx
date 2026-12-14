import React, { useState } from "react";
import {
  Globe,
  Pause,
  Play,
  Plus,
  Search,
  Settings,
  Square,
  Trash2,
  X,
} from "lucide-react";
import type { ActiveView, DownloadItem, Language, ThemeMode } from "../types";
import type { TranslationKey } from "../i18n";
import { LANGUAGES } from "../i18n";

interface ToolbarProps {
  activeView: ActiveView;
  onSelectView: (view: ActiveView) => void;
  selectedItem: DownloadItem | null;
  language: Language;
  onLanguageChange: (lang: Language) => void;
  theme: ThemeMode;
  onToggleTheme: () => void;
  onOpenAdd: () => void;
  onOpenMedia: () => void;
  onOpenBatch: () => void;
  onImportFromFile: () => void;
  onExportList: (format: "txt" | "ef2") => void;
  onOpenSiteGrabber: () => void;
  onOpenSettings: () => void;
  onResumeSelected: () => void;
  onPauseSelected: () => void;
  onPauseAll: () => void;
  onResumeAll: () => void;
  onStartQueue: () => void;
  onStopQueue: () => void;
  onClearCompleted: () => void;
  onDeleteSelected: () => void;
  searchQuery: string;
  onSearchChange: (q: string) => void;
  searchInputRef: React.RefObject<HTMLInputElement>;
  hasActiveDownloads: boolean;
  hasPausedDownloads: boolean;
  hasCompletedDownloads: boolean;
  t: (key: TranslationKey) => string;
}

type OpenMenu = "tasks" | "downloads" | "tools" | "view" | null;

export const Toolbar: React.FC<ToolbarProps> = ({
  activeView,
  onSelectView,
  selectedItem,
  language,
  onLanguageChange,
  theme,
  onToggleTheme,
  onOpenAdd,
  onOpenMedia,
  onOpenBatch,
  onImportFromFile,
  onExportList,
  onOpenSiteGrabber,
  onOpenSettings,
  onResumeSelected,
  onPauseSelected,
  onPauseAll,
  onResumeAll,
  onStartQueue,
  onStopQueue,
  onClearCompleted,
  onDeleteSelected,
  searchQuery,
  onSearchChange,
  searchInputRef,
  hasActiveDownloads,
  hasPausedDownloads,
  hasCompletedDownloads,
  t,
}) => {
  const [openMenu, setOpenMenu] = useState<OpenMenu>(null);

  const canResume =
    (selectedItem !== null &&
      selectedItem.status !== "downloading" &&
      selectedItem.status !== "completed") ||
    hasPausedDownloads;
  const canPause = selectedItem !== null && selectedItem.status === "downloading";

  const runAndClose = (fn: () => void) => {
    setOpenMenu(null);
    fn();
  };

  return (
    <div
      className="idm-chrome-top"
      onMouseLeave={() => {
        if (openMenu) setOpenMenu(null);
      }}
    >
      {/* Classic 1-line IDM Menu Bar */}
      <nav className="idm-menubar" aria-label="Main Menu">
        <div className="idm-menu-wrap">
          <button
            type="button"
            className={`idm-menu-trigger ${openMenu === "tasks" ? "open" : ""}`}
            onClick={() => setOpenMenu(openMenu === "tasks" ? null : "tasks")}
          >
            Tasks
          </button>
          {openMenu === "tasks" && (
            <div className="idm-dropdown">
              <button type="button" onClick={() => runAndClose(onOpenAdd)}>
                {t("addUrl")}…
              </button>
              <button type="button" onClick={() => runAndClose(onOpenBatch)}>
                {t("batchImport")}…
              </button>
              <button type="button" onClick={() => runAndClose(onOpenMedia)}>
                {t("mediaYtdlp")}…
              </button>
              <div className="idm-ctx-sep" />
              <button type="button" onClick={() => runAndClose(onOpenSiteGrabber)}>
                {t("siteGrabber")}…
              </button>
              <div className="idm-ctx-sep" />
              <button type="button" onClick={() => runAndClose(onImportFromFile)}>
                Import from file (.txt / .ef2)…
              </button>
              <button type="button" onClick={() => runAndClose(() => onExportList("txt"))}>
                Export list (.txt)…
              </button>
              <button type="button" onClick={() => runAndClose(() => onExportList("ef2"))}>
                Export list (.ef2)…
              </button>
            </div>
          )}
        </div>

        <div className="idm-menu-wrap">
          <button
            type="button"
            className={`idm-menu-trigger ${openMenu === "downloads" ? "open" : ""}`}
            onClick={() => setOpenMenu(openMenu === "downloads" ? null : "downloads")}
          >
            {t("navDownloads")}
          </button>
          {openMenu === "downloads" && (
            <div className="idm-dropdown">
              <button
                type="button"
                disabled={!canResume}
                onClick={() => runAndClose(onResumeSelected)}
              >
                {t("actionResume")}
              </button>
              <button
                type="button"
                disabled={!canPause}
                onClick={() => runAndClose(onPauseSelected)}
              >
                {t("actionPause")}
              </button>
              <div className="idm-ctx-sep" />
              <button
                type="button"
                disabled={!hasPausedDownloads}
                onClick={() => runAndClose(onResumeAll)}
              >
                {t("resumeAll")}
              </button>
              <button
                type="button"
                disabled={!hasActiveDownloads}
                onClick={() => runAndClose(onPauseAll)}
              >
                {t("pauseAll")}
              </button>
              <div className="idm-ctx-sep" />
              <button type="button" onClick={() => runAndClose(onStartQueue)}>
                Start Queue
              </button>
              <button type="button" onClick={() => runAndClose(onStopQueue)}>
                Stop Queue
              </button>
              <button
                type="button"
                disabled={!hasCompletedDownloads}
                onClick={() => runAndClose(onClearCompleted)}
              >
                Delete All Completed
              </button>
              <div className="idm-ctx-sep" />
              <button type="button" onClick={() => runAndClose(onOpenSettings)}>
                {t("settings")}…
              </button>
            </div>
          )}
        </div>

        <div className="idm-menu-wrap">
          <button
            type="button"
            className={`idm-menu-trigger ${openMenu === "tools" ? "open" : ""}`}
            onClick={() => setOpenMenu(openMenu === "tools" ? null : "tools")}
          >
            {t("navTools")}
          </button>
          {openMenu === "tools" && (
            <div className="idm-dropdown">
              <button
                type="button"
                onClick={() =>
                  runAndClose(() =>
                    onSelectView(activeView === "turbocopy" ? "downloads" : "turbocopy")
                  )
                }
              >
                {t("navTurboCopy")} {activeView === "turbocopy" ? "✓" : ""}
              </button>
              <button
                type="button"
                onClick={() =>
                  runAndClose(() =>
                    onSelectView(activeView === "mediatools" ? "downloads" : "mediatools")
                  )
                }
              >
                Media Tools {activeView === "mediatools" ? "✓" : ""}
              </button>
              <button type="button" onClick={() => runAndClose(onOpenSiteGrabber)}>
                {t("siteGrabber")}
              </button>
            </div>
          )}
        </div>

        <div className="idm-menu-wrap">
          <button
            type="button"
            className={`idm-menu-trigger ${openMenu === "view" ? "open" : ""}`}
            onClick={() => setOpenMenu(openMenu === "view" ? null : "view")}
          >
            View
          </button>
          {openMenu === "view" && (
            <div className="idm-dropdown">
              <button type="button" onClick={() => runAndClose(onToggleTheme)}>
                {theme === "dark" ? t("themeLight") : t("themeDark")}
              </button>
              <div className="idm-ctx-sep" />
              {LANGUAGES.map((l) => (
                <button
                  key={l.code}
                  type="button"
                  onClick={() => runAndClose(() => onLanguageChange(l.code))}
                >
                  {l.native} {language === l.code ? "✓" : ""}
                </button>
              ))}
            </div>
          )}
        </div>
      </nav>

      {/* Clean 7-Button Core IDM Toolbar */}
      <header className="idm-toolbar" role="toolbar" aria-label="HDM Toolbar">
        <div className="idm-toolbar-actions">
          <button type="button" className="idm-tool-btn" onClick={onOpenAdd}>
            <Plus size={19} className="ico-add" />
            <span>{t("addUrl")}</span>
          </button>

          <button
            type="button"
            className="idm-tool-btn"
            disabled={!canResume}
            onClick={onResumeSelected}
          >
            <Play size={19} className="ico-resume" />
            <span>{t("actionResume")}</span>
          </button>

          <button
            type="button"
            className="idm-tool-btn"
            disabled={!canPause}
            onClick={onPauseSelected}
          >
            <Pause size={19} className="ico-stop" />
            <span>{t("actionPause")}</span>
          </button>

          <button
            type="button"
            className="idm-tool-btn"
            disabled={!hasActiveDownloads}
            onClick={onPauseAll}
          >
            <Square size={18} className="ico-stopall" />
            <span>{t("pauseAll")}</span>
          </button>

          <button
            type="button"
            className="idm-tool-btn"
            disabled={!selectedItem}
            onClick={onDeleteSelected}
          >
            <Trash2 size={19} className="ico-delete" />
            <span>{t("actionDelete")}</span>
          </button>

          <div className="idm-toolbar-sep" />

          <button type="button" className="idm-tool-btn" onClick={onOpenSettings}>
            <Settings size={19} />
            <span>{t("settings")}</span>
          </button>

          <button type="button" className="idm-tool-btn" onClick={onOpenSiteGrabber}>
            <Globe size={19} className="ico-accent" />
            <span>{t("siteGrabber")}</span>
          </button>
        </div>

        <div className="idm-toolbar-right">
          <div className="idm-search-box">
            <Search size={13} />
            <input
              ref={searchInputRef}
              type="text"
              value={searchQuery}
              onChange={(e) => onSearchChange(e.target.value)}
              placeholder={t("searchPlaceholder")}
              aria-label={t("searchPlaceholder")}
            />
            {searchQuery && (
              <button
                type="button"
                className="idm-prog-close"
                onClick={() => onSearchChange("")}
                aria-label="Clear search"
              >
                <X size={12} />
              </button>
            )}
          </div>
        </div>
      </header>
    </div>
  );
};
