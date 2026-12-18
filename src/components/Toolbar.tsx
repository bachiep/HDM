import React, { useState } from "react";
import { Search, X } from "lucide-react";
import type { ActiveView, DownloadItem, Language, QueueConfig, ThemeMode } from "../types";
import type { TranslationKey } from "../i18n";
import { LANGUAGES } from "../i18n";
import {
  ToolbarAddIcon,
  ToolbarDeleteIcon,
  ToolbarGrabberIcon,
  ToolbarPauseAllIcon,
  ToolbarPauseIcon,
  ToolbarResumeIcon,
  ToolbarSettingsIcon,
} from "./HdmIcons";

interface ToolbarProps {
  activeView: ActiveView;
  onSelectView: (view: ActiveView) => void;
  selectedItem: DownloadItem | null;
  language: Language;
  onLanguageChange: (lang: Language) => void;
  theme: ThemeMode;
  onToggleTheme: () => void;
  onOpenAdd: () => void;
  onOpenBatch: () => void;
  onImportFromFile: () => void;
  onExportList: (format: "txt" | "ef2") => void;
  onOpenSiteGrabber: () => void;
  onOpenDropTarget?: () => void;
  onOpenSettings: () => void;
  onResumeSelected: () => void;
  onPauseSelected: () => void;
  onPauseAll: () => void;
  onResumeAll: () => void;
  queues?: QueueConfig[];
  onStartQueue: (queueName?: string) => void;
  onStopQueue: (queueName?: string) => void;
  onClearCompleted: () => void;
  onCleanupMissing: () => void;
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
  onOpenBatch,
  onImportFromFile,
  onExportList,
  onOpenSiteGrabber,
  onOpenDropTarget,
  onOpenSettings,
  onResumeSelected,
  onPauseSelected,
  onPauseAll,
  onResumeAll,
  queues = [],
  onStartQueue,
  onStopQueue,
  onClearCompleted,
  onCleanupMissing,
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
            {t("menuTasks")}
          </button>
          {openMenu === "tasks" && (
            <div className="idm-dropdown">
              <button type="button" onClick={() => runAndClose(onOpenAdd)}>
                {t("addUrl")}…
              </button>
              <button type="button" onClick={() => runAndClose(onOpenBatch)}>
                {t("batchImport")}…
              </button>
              <div className="idm-ctx-sep" />
              <button type="button" onClick={() => runAndClose(onOpenSiteGrabber)}>
                {t("siteGrabber")}…
              </button>
              <button type="button" onClick={() => runAndClose(onCleanupMissing)}>
                {t("cleanMissingFiles")}
              </button>
              <div className="idm-ctx-sep" />
              <button type="button" onClick={() => runAndClose(onImportFromFile)}>
                {t("importFromFile")}
              </button>
              <button type="button" onClick={() => runAndClose(() => onExportList("txt"))}>
                {t("exportListTxt")}
              </button>
              <button type="button" onClick={() => runAndClose(() => onExportList("ef2"))}>
                {t("exportListEf2")}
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
              {(queues.length > 0 ? queues : [{ name: "main", maxConcurrent: 0 }, { name: "secondary", maxConcurrent: 1 }]).map(
                (q) => {
                  const qLabel =
                    q.name === "main"
                      ? t("mainQueue")
                      : q.name === "secondary"
                        ? t("secondaryQueue")
                        : q.name;
                  return (
                    <React.Fragment key={q.name}>
                      <button type="button" onClick={() => runAndClose(() => onStartQueue(q.name))}>
                        {t("startQueue")} — {qLabel}
                      </button>
                      <button type="button" onClick={() => runAndClose(() => onStopQueue(q.name))}>
                        {t("stopQueue")} — {qLabel}
                      </button>
                    </React.Fragment>
                  );
                }
              )}
              <button
                type="button"
                disabled={!hasCompletedDownloads}
                onClick={() => runAndClose(onClearCompleted)}
              >
                {t("deleteAllCompleted")}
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
                {t("mediaTools")} {activeView === "mediatools" ? "✓" : ""}
              </button>
              <button type="button" onClick={() => runAndClose(onOpenSiteGrabber)}>
                {t("siteGrabber")}
              </button>
              {onOpenDropTarget && (
                <button type="button" onClick={() => runAndClose(onOpenDropTarget)}>
                  {t("openDropTarget")}
                </button>
              )}
            </div>
          )}
        </div>

        <div className="idm-menu-wrap">
          <button
            type="button"
            className={`idm-menu-trigger ${openMenu === "view" ? "open" : ""}`}
            onClick={() => setOpenMenu(openMenu === "view" ? null : "view")}
          >
            {t("menuView")}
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
            <ToolbarAddIcon size={22} />
            <span>{t("addUrl")}</span>
          </button>

          <button
            type="button"
            className="idm-tool-btn"
            disabled={!canResume}
            onClick={onResumeSelected}
          >
            <ToolbarResumeIcon size={22} />
            <span>{t("actionResume")}</span>
          </button>

          <button
            type="button"
            className="idm-tool-btn"
            disabled={!canPause}
            onClick={onPauseSelected}
          >
            <ToolbarPauseIcon size={22} />
            <span>{t("actionPause")}</span>
          </button>

          <button
            type="button"
            className="idm-tool-btn"
            disabled={!hasActiveDownloads}
            onClick={onPauseAll}
          >
            <ToolbarPauseAllIcon size={22} />
            <span>{t("pauseAll")}</span>
          </button>

          <button
            type="button"
            className="idm-tool-btn"
            disabled={!selectedItem}
            onClick={onDeleteSelected}
          >
            <ToolbarDeleteIcon size={22} />
            <span>{t("actionDelete")}</span>
          </button>

          <div className="idm-toolbar-sep" />

          <button type="button" className="idm-tool-btn" onClick={onOpenSettings}>
            <ToolbarSettingsIcon size={22} />
            <span>{t("settings")}</span>
          </button>

          <button type="button" className="idm-tool-btn" onClick={onOpenSiteGrabber}>
            <ToolbarGrabberIcon size={22} />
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
                aria-label={t("clearSearch")}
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
