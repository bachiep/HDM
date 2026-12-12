import React from "react";
import {
  Film,
  Globe,
  ListPlus,
  Moon,
  Pause,
  Play,
  Plus,
  Search,
  Settings,
  Square,
  Sun,
  Trash2,
  Zap,
} from "lucide-react";
import type { ActiveView, DownloadItem, Language, ThemeMode } from "../types";
import type { TranslationKey } from "../i18n";
import { LANGUAGES } from "../i18n";

interface ToolbarProps {
  activeView: ActiveView;
  onToggleTurboCopy: () => void;
  selectedItem: DownloadItem | null;
  searchQuery: string;
  onSearchChange: (q: string) => void;
  searchInputRef: React.RefObject<HTMLInputElement>;
  language: Language;
  onLanguageChange: (lang: Language) => void;
  theme: ThemeMode;
  onToggleTheme: () => void;
  onOpenAdd: () => void;
  onOpenMedia: () => void;
  onOpenBatch: () => void;
  onOpenSiteGrabber: () => void;
  onOpenSettings: () => void;
  onResumeSelected: () => void;
  onPauseSelected: () => void;
  onPauseAll: () => void;
  onDeleteSelected: () => void;
  hasActiveDownloads: boolean;
  hasPausedDownloads: boolean;
  t: (key: TranslationKey) => string;
}

export const Toolbar: React.FC<ToolbarProps> = ({
  activeView,
  onToggleTurboCopy,
  selectedItem,
  searchQuery,
  onSearchChange,
  searchInputRef,
  language,
  onLanguageChange,
  theme,
  onToggleTheme,
  onOpenAdd,
  onOpenMedia,
  onOpenBatch,
  onOpenSiteGrabber,
  onOpenSettings,
  onResumeSelected,
  onPauseSelected,
  onPauseAll,
  onDeleteSelected,
  hasActiveDownloads,
  hasPausedDownloads,
  t,
}) => {
  const canResume =
    (selectedItem !== null &&
      selectedItem.status !== "downloading" &&
      selectedItem.status !== "completed") ||
    hasPausedDownloads;
  const canPause = selectedItem !== null && selectedItem.status === "downloading";

  return (
    <header className="idm-toolbar" role="toolbar" aria-label="HDM Toolbar">
      <div className="idm-toolbar-actions">
        <button type="button" className="idm-tool-btn" onClick={onOpenAdd}>
          <Plus size={18} className="ico-add" />
          <span>{t("addUrl")}</span>
        </button>

        <button
          type="button"
          className="idm-tool-btn"
          disabled={!canResume}
          onClick={onResumeSelected}
        >
          <Play size={18} className="ico-resume" />
          <span>{t("actionResume")}</span>
        </button>

        <button
          type="button"
          className="idm-tool-btn"
          disabled={!canPause}
          onClick={onPauseSelected}
        >
          <Pause size={18} className="ico-stop" />
          <span>{t("actionPause")}</span>
        </button>

        <button
          type="button"
          className="idm-tool-btn"
          disabled={!hasActiveDownloads}
          onClick={onPauseAll}
        >
          <Square size={17} className="ico-stopall" />
          <span>{t("pauseAll")}</span>
        </button>

        <button
          type="button"
          className="idm-tool-btn"
          disabled={!selectedItem}
          onClick={onDeleteSelected}
        >
          <Trash2 size={18} className="ico-delete" />
          <span>{t("actionDelete")}</span>
        </button>

        <div className="idm-toolbar-sep" />

        <button type="button" className="idm-tool-btn" onClick={onOpenMedia}>
          <Film size={18} className="ico-accent" />
          <span>{t("mediaYtdlp")}</span>
        </button>

        <button type="button" className="idm-tool-btn" onClick={onOpenBatch}>
          <ListPlus size={18} className="ico-accent" />
          <span>{t("batchImport")}</span>
        </button>

        <button type="button" className="idm-tool-btn" onClick={onOpenSiteGrabber}>
          <Globe size={18} className="ico-accent" />
          <span>{t("siteGrabber")}</span>
        </button>

        <button
          type="button"
          className={`idm-tool-btn ${activeView === "turbocopy" ? "active" : ""}`}
          onClick={onToggleTurboCopy}
        >
          <Zap size={18} className="ico-accent" />
          <span>{t("navTurboCopy")}</span>
        </button>

        <div className="idm-toolbar-sep" />

        <button type="button" className="idm-tool-btn" onClick={onOpenSettings}>
          <Settings size={18} />
          <span>{t("settings")}</span>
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
          />
        </div>

        <select
          className="idm-select-compact"
          value={language}
          onChange={(e) => onLanguageChange(e.target.value as Language)}
          aria-label={t("languageLabel")}
        >
          {LANGUAGES.map((l) => (
            <option key={l.code} value={l.code}>
              {l.code.toUpperCase()}
            </option>
          ))}
        </select>

        <button
          type="button"
          className="idm-icon-btn"
          onClick={onToggleTheme}
          title={theme === "dark" ? t("themeLight") : t("themeDark")}
        >
          {theme === "dark" ? <Sun size={14} /> : <Moon size={14} />}
        </button>
      </div>
    </header>
  );
};
