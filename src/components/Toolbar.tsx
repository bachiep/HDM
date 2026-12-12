import React from "react";
import {
  Copy,
  Film,
  Globe,
  ListPlus,
  Moon,
  Pause,
  Play,
  Plus,
  Search,
  Settings,
  Sun,
  X,
} from "lucide-react";
import type { BridgeStatus, Language, ThemeMode } from "../types";
import { LANGUAGES, type TranslationKey } from "../i18n";

interface ToolbarProps {
  searchQuery: string;
  onSearchChange: (q: string) => void;
  searchInputRef: React.RefObject<HTMLInputElement>;
  language: Language;
  onLanguageChange: (lang: Language) => void;
  theme: ThemeMode;
  onToggleTheme: () => void;
  bridgeStatus: BridgeStatus;
  onCopyBridgeToken: () => void;
  onOpenAdd: () => void;
  onOpenMedia: () => void;
  onOpenBatch: () => void;
  onOpenSiteGrabber: () => void;
  onOpenSettings: () => void;
  onPauseAll: () => void;
  onResumeAll: () => void;
  hasActiveDownloads: boolean;
  hasPausedDownloads: boolean;
  t: (key: TranslationKey) => string;
}

export const Toolbar: React.FC<ToolbarProps> = ({
  searchQuery,
  onSearchChange,
  searchInputRef,
  language,
  onLanguageChange,
  theme,
  onToggleTheme,
  bridgeStatus,
  onCopyBridgeToken,
  onOpenAdd,
  onOpenMedia,
  onOpenBatch,
  onOpenSiteGrabber,
  onOpenSettings,
  onPauseAll,
  onResumeAll,
  hasActiveDownloads,
  hasPausedDownloads,
  t,
}) => {
  const isBridgeOnline = bridgeStatus.connectedClients > 0;

  return (
    <header className="toolbar-wrap">
      <div className="toolbar liquid-glass">
        <div className="toolbar-group">
          <button
            type="button"
            className="btn btn-primary"
            onClick={onOpenAdd}
            title={`${t("addUrl")} (Ctrl+N)`}
          >
            <Plus size={16} strokeWidth={2.4} />
            <span>{t("addUrl")}</span>
          </button>

          <button type="button" className="btn" onClick={onOpenBatch}>
            <ListPlus size={15} />
            <span>{t("batchImport")}</span>
          </button>

          <button type="button" className="btn" onClick={onOpenMedia}>
            <Film size={15} />
            <span>{t("mediaYtdlp")}</span>
          </button>

          <button type="button" className="btn" onClick={onOpenSiteGrabber}>
            <Globe size={15} />
            <span>{t("siteGrabber")}</span>
          </button>

          <div className="toolbar-divider" aria-hidden="true" />

          <button
            type="button"
            className="btn"
            onClick={onPauseAll}
            disabled={!hasActiveDownloads}
            title={t("pauseAll")}
          >
            <Pause size={15} />
            <span>{t("pauseAll")}</span>
          </button>

          <button
            type="button"
            className="btn"
            onClick={onResumeAll}
            disabled={!hasPausedDownloads}
            title={t("resumeAll")}
          >
            <Play size={15} />
            <span>{t("resumeAll")}</span>
          </button>
        </div>

        <div className="toolbar-group">
          <div className="search-box">
            <Search size={15} className="search-icon" />
            <input
              ref={searchInputRef}
              type="text"
              className="search-input"
              value={searchQuery}
              onChange={(e) => onSearchChange(e.target.value)}
              placeholder={t("searchPlaceholder")}
              aria-label={t("searchPlaceholder")}
            />
            {searchQuery && (
              <button
                type="button"
                className="search-clear"
                onClick={() => onSearchChange("")}
                aria-label="Clear search"
              >
                <X size={13} />
              </button>
            )}
          </div>

          <div
            className="bridge-pill"
            title={`ws://127.0.0.1:${bridgeStatus.port}`}
          >
            <span
              className={`bridge-dot ${isBridgeOnline ? "connected" : ""}`}
              aria-hidden="true"
            />
            <span className="tnum">
              {isBridgeOnline
                ? `${t("bridgeConnected")} (${bridgeStatus.connectedClients})`
                : `${t("bridgeOffline")} :${bridgeStatus.port}`}
            </span>
            <button
              type="button"
              className="bridge-copy-btn"
              onClick={onCopyBridgeToken}
              title={t("copyToken")}
            >
              <Copy size={11} />
              <span>{t("copyToken")}</span>
            </button>
          </div>

          <select
            className="lang-select"
            value={language}
            onChange={(e) => onLanguageChange(e.target.value as Language)}
            aria-label={t("languageLabel")}
          >
            {LANGUAGES.map((l) => (
              <option key={l.code} value={l.code}>
                {l.label} — {l.native}
              </option>
            ))}
          </select>

          <button
            type="button"
            className="btn btn-icon"
            onClick={onToggleTheme}
            title={theme === "dark" ? t("themeLight") : t("themeDark")}
            aria-label={theme === "dark" ? t("themeLight") : t("themeDark")}
          >
            {theme === "dark" ? <Sun size={16} /> : <Moon size={16} />}
          </button>

          <button
            type="button"
            className="btn btn-icon"
            onClick={onOpenSettings}
            title={t("settings")}
            aria-label={t("settings")}
          >
            <Settings size={16} />
          </button>
        </div>
      </div>
    </header>
  );
};
