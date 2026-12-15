import React, { useEffect, useState } from "react";
import {
  CheckCircle2,
  FolderOpen,
  Loader2,
  RefreshCw,
  Settings,
  Wrench,
  X,
  XCircle,
} from "lucide-react";
import type {
  AppSettings,
  Language,
  MediaToolsStatus,
  SchedulerConfig,
  ThemeMode,
  ToolCapabilities,
} from "../types";
import type { TranslationKey } from "../i18n";
import { LANGUAGES } from "../i18n";
import {
  checkMediaTools,
  getToolCapabilities,
  installFfmpegLocal,
  pickDirectory,
  pickFile,
  setExplorerContextMenu,
  testCookieSource,
  updateYtdlpTool,
} from "../lib/tauri";

interface SettingsModalProps {
  open: boolean;
  settings: AppSettings;
  onClose: () => void;
  onSave: (settings: AppSettings) => Promise<void>;
  onCopyToken: (token: string) => void;
  onNotify?: (text: string, tone?: "info" | "success" | "warning" | "error") => void;
  t: (key: TranslationKey) => string;
}

type SettingsTab = "engine" | "general" | "scheduler" | "system";

export const SettingsModal: React.FC<SettingsModalProps> = ({
  open,
  settings,
  onClose,
  onSave,
  onNotify,
  t,
}) => {
  const [draft, setDraft] = useState<AppSettings>(settings);
  const [tab, setTab] = useState<SettingsTab>("engine");
  const [saving, setSaving] = useState(false);
  const [capabilities, setCapabilities] = useState<ToolCapabilities | null>(null);
  const [mediaTools, setMediaTools] = useState<MediaToolsStatus | null>(null);
  const [installingFfmpeg, setInstallingFfmpeg] = useState(false);
  const [updatingYtdlp, setUpdatingYtdlp] = useState(false);
  const [updatingExplorer, setUpdatingExplorer] = useState(false);
  const [testingCookie, setTestingCookie] = useState(false);
  const [cookieTestResult, setCookieTestResult] = useState<{
    ok: boolean;
    message: string;
  } | null>(null);

  useEffect(() => {
    if (open) {
      setDraft(settings);
      setTab("engine");
      setCookieTestResult(null);
      setTestingCookie(false);
      void getToolCapabilities()
        .then(setCapabilities)
        .catch(() => {});
      void checkMediaTools()
        .then(setMediaTools)
        .catch(() => {});
    }
  }, [open, settings]);

  if (!open) return null;

  const scheduler = draft.scheduler ?? {
    enabled: false,
    startTime: "01:00",
    stopTime: "07:00",
    onComplete: "notify" as const,
  };

  const handleBrowse = async () => {
    const dir = await pickDirectory(draft.defaultSaveDir || undefined);
    if (dir) {
      setDraft((prev) => ({ ...prev, defaultSaveDir: dir }));
    }
  };

  const handleToggleExplorerMenu = async () => {
    const nextEnabled = !Boolean(capabilities?.explorerMenuEnabled);
    setUpdatingExplorer(true);
    try {
      const actual = await setExplorerContextMenu(nextEnabled);
      setCapabilities((prev) =>
        prev
          ? { ...prev, explorerMenuEnabled: actual }
          : { ytdlpAvailable: false, ffmpegAvailable: false, explorerMenuEnabled: actual }
      );
      onNotify?.(t("toastExplorerMenuUpdated"), "success");
    } catch (err) {
      onNotify?.(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setUpdatingExplorer(false);
    }
  };

  const handleInstallFfmpeg = async () => {
    setInstallingFfmpeg(true);
    try {
      const path = await installFfmpegLocal();
      setMediaTools((prev) =>
        prev
          ? { ...prev, ffmpegAvailable: true, ffmpegPath: path }
          : {
              ytdlpAvailable: Boolean(capabilities?.ytdlpAvailable),
              ytdlpVersion: null,
              ffmpegAvailable: true,
              ffmpegPath: path,
            }
      );
      setCapabilities((prev) =>
        prev ? { ...prev, ffmpegAvailable: true } : prev
      );
      setDraft((prev) => ({ ...prev, ffmpegPath: path }));
      onNotify?.(`FFmpeg installed: ${path}`, "success");
    } catch (err) {
      onNotify?.(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setInstallingFfmpeg(false);
    }
  };

  const handleUpdateYtdlp = async () => {
    setUpdatingYtdlp(true);
    try {
      const version = await updateYtdlpTool();
      setMediaTools((prev) =>
        prev
          ? { ...prev, ytdlpAvailable: true, ytdlpVersion: version }
          : {
              ytdlpAvailable: true,
              ytdlpVersion: version,
              ffmpegAvailable: Boolean(capabilities?.ffmpegAvailable),
              ffmpegPath: null,
            }
      );
      setCapabilities((prev) =>
        prev ? { ...prev, ytdlpAvailable: true } : prev
      );
      onNotify?.(`yt-dlp updated to ${version}`, "success");
    } catch (err) {
      onNotify?.(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setUpdatingYtdlp(false);
    }
  };

  const handlePickCookiesFile = async () => {
    const picked = await pickFile([{ name: "Cookies", extensions: ["txt"] }]);
    if (picked) {
      setDraft((p) => ({ ...p, cookieSource: `file:${picked}` }));
      setCookieTestResult(null);
    }
  };

  const handleTestCookie = async () => {
    const src = (draft.cookieSource ?? "").trim();
    if (!src) return;
    setTestingCookie(true);
    setCookieTestResult(null);
    try {
      const msg = await testCookieSource(src);
      setCookieTestResult({ ok: true, message: msg });
    } catch (err) {
      setCookieTestResult({
        ok: false,
        message: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setTestingCookie(false);
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    try {
      await onSave({
        ...draft,
        maxConcurrentDownloads: Math.max(1, Math.min(16, draft.maxConcurrentDownloads)),
        defaultConnections: Math.max(1, Math.min(32, draft.defaultConnections)),
        speedLimitKbps: Math.max(0, draft.speedLimitKbps),
        wsPort: Math.max(1024, Math.min(65535, draft.wsPort)),
      });
      onClose();
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        className="modal-panel idm-settings-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-modal-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="settings-modal-title" className="modal-title">
            <Settings size={17} />
            <span>{t("settingsModalTitle")}</span>
          </h2>
          <button type="button" className="icon-action" onClick={onClose} aria-label={t("cancel")}>
            <X size={16} />
          </button>
        </div>

        {/* Clean IDM-style Tabs */}
        <div className="idm-settings-tabs" role="tablist">
          <button
            type="button"
            role="tab"
            aria-selected={tab === "engine"}
            className={`idm-tab-btn ${tab === "engine" ? "active" : ""}`}
            onClick={() => setTab("engine")}
          >
            {t("navDownloads")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "general"}
            className={`idm-tab-btn ${tab === "general" ? "active" : ""}`}
            onClick={() => setTab("general")}
          >
            {t("themeLabel")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "scheduler"}
            className={`idm-tab-btn ${tab === "scheduler" ? "active" : ""}`}
            onClick={() => setTab("scheduler")}
          >
            {t("tabScheduler")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "system"}
            className={`idm-tab-btn ${tab === "system" ? "active" : ""}`}
            onClick={() => setTab("system")}
          >
            {t("settingsSystem")}
          </button>
        </div>

        <form className="idm-settings-form" onSubmit={handleSubmit}>
          <div className="modal-body idm-settings-body">
            {tab === "engine" && (
              <div className="settings-group">
                <div className="form-field">
                  <label className="form-label" htmlFor="set-savedir">
                    {t("defaultSaveDir")}
                  </label>
                  <div className="input-with-btn">
                    <input
                      id="set-savedir"
                      type="text"
                      className="form-input"
                      value={draft.defaultSaveDir}
                      onChange={(e) =>
                        setDraft((p) => ({ ...p, defaultSaveDir: e.target.value }))
                      }
                    />
                    <button type="button" className="btn" onClick={handleBrowse}>
                      <FolderOpen size={14} />
                      <span>{t("browse")}</span>
                    </button>
                  </div>
                </div>

                <div className="form-row-2">
                  <div className="form-field">
                    <label className="form-label" htmlFor="set-concurrent">
                      <span>{t("maxConcurrent")}</span>
                      <strong className="tnum">{draft.maxConcurrentDownloads}</strong>
                    </label>
                    <input
                      id="set-concurrent"
                      type="range"
                      min={1}
                      max={10}
                      value={draft.maxConcurrentDownloads}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          maxConcurrentDownloads: Number(e.target.value),
                        }))
                      }
                      className="range-input"
                    />
                  </div>

                  <div className="form-field">
                    <label className="form-label" htmlFor="set-connections">
                      <span>{t("defaultConnections")}</span>
                      <strong className="tnum">{draft.defaultConnections}</strong>
                    </label>
                    <input
                      id="set-connections"
                      type="range"
                      min={1}
                      max={32}
                      value={draft.defaultConnections}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          defaultConnections: Number(e.target.value),
                        }))
                      }
                      className="range-input"
                    />
                  </div>
                </div>

                <div className="form-row-2">
                  <div className="form-field">
                    <label className="form-label" htmlFor="set-speedlimit">
                      {t("speedLimitKbps")}
                    </label>
                    <input
                      id="set-speedlimit"
                      type="number"
                      min={0}
                      step={128}
                      className="form-input tnum"
                      value={draft.speedLimitKbps}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          speedLimitKbps: Math.max(0, Number(e.target.value) || 0),
                        }))
                      }
                    />
                  </div>

                  <div className="form-field">
                    <label className="form-label" htmlFor="set-dup-policy">
                      {t("ifFileExists")}
                    </label>
                    <select
                      id="set-dup-policy"
                      className="form-select"
                      value={draft.duplicatePolicy ?? "rename"}
                      onChange={(e) =>
                        setDraft((p) => ({ ...p, duplicatePolicy: e.target.value }))
                      }
                    >
                      <option value="rename">{t("dupRename")}</option>
                      <option value="overwrite">{t("dupOverwrite")}</option>
                      <option value="skip">{t("dupSkip")}</option>
                    </select>
                  </div>
                </div>

                <div className="form-row-2">
                  <div className="form-field">
                    <label className="form-label" htmlFor="set-max-retries">
                      {t("autoRetryMax")}
                    </label>
                    <input
                      id="set-max-retries"
                      type="number"
                      min={0}
                      max={20}
                      className="form-input tnum"
                      value={draft.maxRetries ?? 5}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          maxRetries: Math.max(0, Math.min(20, Number(e.target.value) || 0)),
                        }))
                      }
                    />
                  </div>

                  <div className="form-field">
                    <label className="form-label" htmlFor="set-retry-delay">
                      {t("retryDelaySecs")}
                    </label>
                    <input
                      id="set-retry-delay"
                      type="number"
                      min={1}
                      max={60}
                      className="form-input tnum"
                      value={draft.retryDelaySecs ?? 3}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          retryDelaySecs: Math.max(1, Math.min(60, Number(e.target.value) || 3)),
                        }))
                      }
                    />
                  </div>
                </div>

                <div className="form-row-2">
                  <div className="form-field">
                    <label className="form-label" htmlFor="set-proxy-url">
                      {t("proxyUrlLabel")}
                    </label>
                    <input
                      id="set-proxy-url"
                      type="text"
                      className="form-input kv-mono"
                      value={draft.proxyUrl ?? ""}
                      onChange={(e) =>
                        setDraft((p) => ({ ...p, proxyUrl: e.target.value }))
                      }
                      placeholder="http://127.0.0.1:7890 or socks5://127.0.0.1:1080"
                    />
                  </div>

                  <div className="form-field">
                    <label className="form-label" htmlFor="set-custom-ua">
                      {t("customUserAgentLabel")}
                    </label>
                    <input
                      id="set-custom-ua"
                      type="text"
                      className="form-input"
                      value={draft.customUserAgent ?? ""}
                      onChange={(e) =>
                        setDraft((p) => ({ ...p, customUserAgent: e.target.value }))
                      }
                      placeholder={t("customUserAgentPlaceholder")}
                    />
                  </div>
                </div>

                <div className="form-field">
                  <label className="form-label" htmlFor="set-cookies">
                    {t("browserCookiesLabel")}
                  </label>
                  <div className="input-with-btn">
                    <select
                      id="set-cookies"
                      className="form-select"
                      value={
                        (draft.cookieSource ?? "").startsWith("file:")
                          ? "__file__"
                          : draft.cookieSource ?? ""
                      }
                      onChange={(e) => {
                        const val = e.target.value;
                        setCookieTestResult(null);
                        if (val === "__file__") {
                          void handlePickCookiesFile();
                        } else {
                          setDraft((p) => ({ ...p, cookieSource: val }));
                        }
                      }}
                    >
                      <option value="">{t("optNone")}</option>
                      <option value="edge">Microsoft Edge</option>
                      <option value="chrome">Google Chrome</option>
                      <option value="firefox">Mozilla Firefox</option>
                      <option value="brave">Brave</option>
                      <option value="opera">Opera</option>
                      <option value="__file__">{t("cookiesTxtOption")}</option>
                    </select>
                    {(draft.cookieSource ?? "").startsWith("file:") && (
                      <button
                        type="button"
                        className="btn"
                        onClick={() => void handlePickCookiesFile()}
                        title={t("cookiesTxtOption")}
                      >
                        <FolderOpen size={14} />
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn"
                      disabled={testingCookie || !(draft.cookieSource ?? "").trim()}
                      onClick={() => void handleTestCookie()}
                    >
                      {testingCookie ? (
                        <Loader2 size={13} className="spin" />
                      ) : (
                        <span>{t("btnTest")}</span>
                      )}
                    </button>
                  </div>
                  {(draft.cookieSource ?? "").startsWith("file:") && (
                    <span className="kv-mono" style={{ fontSize: 11, opacity: 0.78 }}>
                      {(draft.cookieSource ?? "").slice(5)}
                    </span>
                  )}
                  {cookieTestResult && (
                    <div
                      className={
                        cookieTestResult.ok ? "media-tool-success" : "dl-error-banner"
                      }
                      style={{ marginTop: 4 }}
                    >
                      {cookieTestResult.ok ? (
                        <CheckCircle2 size={13} />
                      ) : (
                        <XCircle size={13} />
                      )}
                      <span>{cookieTestResult.message}</span>
                    </div>
                  )}
                </div>

                <div className="toggle-card">
                  <div className="toggle-info">
                    <span className="toggle-title">{t("autoCategorize")}</span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={draft.autoCategorize}
                    className={`switch ${draft.autoCategorize ? "on" : ""}`}
                    onClick={() =>
                      setDraft((p) => ({ ...p, autoCategorize: !p.autoCategorize }))
                    }
                  >
                    <span className="switch-knob" />
                  </button>
                </div>

                <div className="form-row-2">
                  <div className="toggle-card">
                    <div className="toggle-info">
                      <span className="toggle-title">{t("embedMetadataThumb")}</span>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={
                        Boolean(draft.embedMetadata ?? true) &&
                        Boolean(draft.embedThumbnail ?? true)
                      }
                      className={`switch ${
                        (draft.embedMetadata ?? true) && (draft.embedThumbnail ?? true)
                          ? "on"
                          : ""
                      }`}
                      onClick={() => {
                        const next = !(
                          (draft.embedMetadata ?? true) &&
                          (draft.embedThumbnail ?? true)
                        );
                        setDraft((p) => ({
                          ...p,
                          embedMetadata: next,
                          embedThumbnail: next,
                        }));
                      }}
                    >
                      <span className="switch-knob" />
                    </button>
                  </div>

                  <div className="toggle-card">
                    <div className="toggle-info">
                      <span className="toggle-title">{t("sponsorBlockLabel")}</span>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={Boolean(draft.sponsorblock ?? false)}
                      className={`switch ${draft.sponsorblock ? "on" : ""}`}
                      onClick={() =>
                        setDraft((p) => ({ ...p, sponsorblock: !p.sponsorblock }))
                      }
                    >
                      <span className="switch-knob" />
                    </button>
                  </div>
                </div>
              </div>
            )}

            {tab === "general" && (
              <div className="settings-group">
                <div className="form-row-2">
                  <div className="form-field">
                    <label className="form-label" htmlFor="set-language">
                      {t("languageLabel")}
                    </label>
                    <select
                      id="set-language"
                      className="form-select"
                      value={draft.language}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          language: e.target.value as Language,
                        }))
                      }
                    >
                      {LANGUAGES.map((l) => (
                        <option key={l.code} value={l.code}>
                          {l.native} ({l.label})
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="form-field">
                    <label className="form-label" htmlFor="set-theme">
                      {t("themeLabel")}
                    </label>
                    <select
                      id="set-theme"
                      className="form-select"
                      value={draft.theme}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          theme: e.target.value as ThemeMode,
                        }))
                      }
                    >
                      <option value="light">{t("themeOptionLight")}</option>
                      <option value="dark">{t("themeOptionDark")}</option>
                    </select>
                  </div>
                </div>

                <div className="toggle-card">
                  <div className="toggle-info">
                    <span className="toggle-title">{t("clipboardWatch")}</span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={draft.clipboardWatch}
                    className={`switch ${draft.clipboardWatch ? "on" : ""}`}
                    onClick={() =>
                      setDraft((p) => ({ ...p, clipboardWatch: !p.clipboardWatch }))
                    }
                  >
                    <span className="switch-knob" />
                  </button>
                </div>

                <div className="toggle-card">
                  <div className="toggle-info">
                    <span className="toggle-title">{t("minimizeToTray")}</span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={Boolean(draft.minimizeToTray ?? false)}
                    className={`switch ${draft.minimizeToTray ?? false ? "on" : ""}`}
                    onClick={() =>
                      setDraft((p) => ({
                        ...p,
                        minimizeToTray: !(p.minimizeToTray ?? false),
                      }))
                    }
                  >
                    <span className="switch-knob" />
                  </button>
                </div>

                <div className="toggle-card">
                  <div className="toggle-info">
                    <span className="toggle-title">{t("closeProgressOnCompleteLabel")}</span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={Boolean(draft.closeProgressOnComplete ?? false)}
                    className={`switch ${draft.closeProgressOnComplete ? "on" : ""}`}
                    onClick={() =>
                      setDraft((p) => ({
                        ...p,
                        closeProgressOnComplete: !(p.closeProgressOnComplete ?? false),
                      }))
                    }
                  >
                    <span className="switch-knob" />
                  </button>
                </div>

                <div className="toggle-card">
                  <div className="toggle-info">
                    <span className="toggle-title">{t("launchOnStartupLabel")}</span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={Boolean(draft.launchOnStartup ?? true)}
                    className={`switch ${draft.launchOnStartup ?? true ? "on" : ""}`}
                    onClick={() =>
                      setDraft((p) => ({
                        ...p,
                        launchOnStartup: !(p.launchOnStartup ?? true),
                      }))
                    }
                  >
                    <span className="switch-knob" />
                  </button>
                </div>
              </div>
            )}

            {tab === "scheduler" && (
              <div className="settings-group">
                <div className="toggle-card">
                  <div className="toggle-info">
                    <span className="toggle-title">{t("schedulerEnabled")}</span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={scheduler.enabled}
                    className={`switch ${scheduler.enabled ? "on" : ""}`}
                    onClick={() =>
                      setDraft((p) => ({
                        ...p,
                        scheduler: { ...scheduler, enabled: !scheduler.enabled },
                      }))
                    }
                  >
                    <span className="switch-knob" />
                  </button>
                </div>

                <div className="form-row-2">
                  <div className="form-field">
                    <label className="form-label" htmlFor="set-sched-start">
                      {t("schedulerStartTime")}
                    </label>
                    <input
                      id="set-sched-start"
                      type="time"
                      className="form-input tnum"
                      value={scheduler.startTime}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          scheduler: { ...scheduler, startTime: e.target.value },
                        }))
                      }
                    />
                  </div>

                  <div className="form-field">
                    <label className="form-label" htmlFor="set-sched-stop">
                      {t("schedulerStopTime")}
                    </label>
                    <input
                      id="set-sched-stop"
                      type="time"
                      className="form-input tnum"
                      value={scheduler.stopTime}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          scheduler: { ...scheduler, stopTime: e.target.value },
                        }))
                      }
                    />
                  </div>
                </div>

                <div className="form-field">
                  <label className="form-label" htmlFor="set-sched-action">
                    {t("schedulerOnComplete")}
                  </label>
                  <select
                    id="set-sched-action"
                    className="form-select"
                    value={scheduler.onComplete}
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        scheduler: {
                          ...scheduler,
                          onComplete: e.target.value as SchedulerConfig["onComplete"],
                        },
                      }))
                    }
                  >
                    <option value="notify">{t("schedulerActionNotify")}</option>
                    <option value="none">{t("schedulerActionNone")}</option>
                    <option value="sleep">{t("schedulerActionSleep")}</option>
                    <option value="shutdown">{t("schedulerActionShutdown")}</option>
                  </select>
                </div>
              </div>
            )}

            {tab === "system" && (
              <div className="settings-group">
                <div className="toggle-card">
                  <div className="toggle-info">
                    <span className="toggle-title">{t("explorerMenuLabel")}</span>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    disabled={updatingExplorer}
                    aria-checked={Boolean(capabilities?.explorerMenuEnabled)}
                    className={`switch ${capabilities?.explorerMenuEnabled ? "on" : ""}`}
                    onClick={handleToggleExplorerMenu}
                  >
                    <span className="switch-knob" />
                  </button>
                </div>

                <div className="form-field">
                  <label className="form-label" htmlFor="set-wsport">
                    {t("wsPortLabel")}
                  </label>
                  <input
                    id="set-wsport"
                    type="number"
                    min={1024}
                    max={65535}
                    className="form-input tnum"
                    value={draft.wsPort}
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        wsPort: Number(e.target.value) || 45890,
                      }))
                    }
                  />
                </div>

                <div className="kv-card">
                  <div className="kv-row-inline">
                    <span className="kv-label">{t("capabilitiesLabel")}</span>
                    <div className="toolbar-group">
                      <span
                        className={`mini-pill ${
                          (mediaTools?.ytdlpAvailable ?? capabilities?.ytdlpAvailable)
                            ? "verified-ok"
                            : "verified-fail"
                        }`}
                      >
                        {(mediaTools?.ytdlpAvailable ?? capabilities?.ytdlpAvailable) ? (
                          <CheckCircle2 size={11} />
                        ) : (
                          <XCircle size={11} />
                        )}
                        <span>
                          yt-dlp
                          {mediaTools?.ytdlpVersion ? ` ${mediaTools.ytdlpVersion}` : ""}
                        </span>
                      </span>
                      <button
                        type="button"
                        className="idm-mini-btn"
                        disabled={updatingYtdlp}
                        onClick={() => void handleUpdateYtdlp()}
                        title="Download latest official yt-dlp.exe"
                      >
                        {updatingYtdlp ? (
                          <>
                            <Loader2 size={12} className="spin" /> {t("updatingEllipsis")}
                          </>
                        ) : (
                          <>
                            <RefreshCw size={12} /> {t("btnUpdateYtdlp")}
                          </>
                        )}
                      </button>
                      <span
                        className={`mini-pill ${
                          (mediaTools?.ffmpegAvailable ?? capabilities?.ffmpegAvailable)
                            ? "verified-ok"
                            : "verified-fail"
                        }`}
                      >
                        {(mediaTools?.ffmpegAvailable ?? capabilities?.ffmpegAvailable) ? (
                          <CheckCircle2 size={11} />
                        ) : (
                          <XCircle size={11} />
                        )}
                        <span>FFmpeg</span>
                      </span>
                      {!(mediaTools?.ffmpegAvailable ?? capabilities?.ffmpegAvailable) && (
                        <button
                          type="button"
                          className="idm-mini-btn primary"
                          disabled={installingFfmpeg}
                          onClick={() => void handleInstallFfmpeg()}
                        >
                          {installingFfmpeg ? (
                            <>
                              <Loader2 size={12} className="spin" /> {t("installingEllipsis")}
                            </>
                          ) : (
                            <>
                              <Wrench size={12} /> {t("btnInstallFfmpeg")}
                            </>
                          )}
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              </div>
            )}
          </div>

          <div className="modal-footer">
            <button type="button" className="btn" onClick={onClose}>
              {t("cancel")}
            </button>
            <button type="submit" className="btn btn-primary" disabled={saving}>
              {t("saveSettings")}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
