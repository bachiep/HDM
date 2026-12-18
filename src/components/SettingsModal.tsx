import React, { useEffect, useState } from "react";
import {
  CheckCircle2,
  Copy,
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
  HdmUpdateInfo,
  Language,
  MediaToolsStatus,
  SchedulerConfig,
  SiteLoginPublic,
  ThemeMode,
  ToolCapabilities,
} from "../types";
import type { TranslationKey } from "../i18n";
import { LANGUAGES } from "../i18n";
import {
  checkHdmUpdate,
  checkMediaTools,
  deleteSiteLogin,
  getToolCapabilities,
  installFfmpegLocal,
  listSiteLogins,
  pickDirectory,
  pickFile,
  setExplorerContextMenu,
  syncQueueNow,
  testCookieSource,
  updateYtdlpTool,
  upsertSiteLogin,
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

type SettingsTab = "general" | "engine" | "connection" | "scheduler" | "system";

const CONNECTION_CHOICES = [1, 2, 4, 8, 16, 32] as const;
const CONCURRENT_CHOICES = [1, 2, 3, 4, 5, 8, 10] as const;

export const SettingsModal: React.FC<SettingsModalProps> = ({
  open,
  settings,
  onClose,
  onSave,
  onCopyToken,
  onNotify,
  t,
}) => {
  const [draft, setDraft] = useState<AppSettings>(settings);
  const [tab, setTab] = useState<SettingsTab>("general");
  const [saving, setSaving] = useState(false);
  const [newHostPattern, setNewHostPattern] = useState("");
  const [newHostMaxConn, setNewHostMaxConn] = useState(2);
  const [newQueueName, setNewQueueName] = useState("");
  const [newQueueMaxConc, setNewQueueMaxConc] = useState(1);
  const [siteLogins, setSiteLogins] = useState<SiteLoginPublic[]>([]);
  const [loginPattern, setLoginPattern] = useState("");
  const [loginUser, setLoginUser] = useState("");
  const [loginPass, setLoginPass] = useState("");
  const [syncingQueue, setSyncingQueue] = useState<string | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<HdmUpdateInfo | null>(null);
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
      setTab("general");
      setCookieTestResult(null);
      setTestingCookie(false);
      void getToolCapabilities()
        .then(setCapabilities)
        .catch(() => {});
      void checkMediaTools()
        .then(setMediaTools)
        .catch(() => {});
      void listSiteLogins()
        .then(setSiteLogins)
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
            <Settings size={15} />
            <span>{t("settingsModalTitle")}</span>
          </h2>
          <button
            type="button"
            className="icon-action"
            onClick={onClose}
            aria-label={t("cancel")}
          >
            <X size={15} />
          </button>
        </div>

        {/* Classic 5-Tab IDM Options Strip */}
        <div className="idm-settings-tabs" role="tablist">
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
            aria-selected={tab === "engine"}
            className={`idm-tab-btn ${tab === "engine" ? "active" : ""}`}
            onClick={() => setTab("engine")}
          >
            {t("navDownloads")}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "connection"}
            className={`idm-tab-btn ${tab === "connection" ? "active" : ""}`}
            onClick={() => setTab("connection")}
          >
            {t("tabConnection")}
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
            {/* TAB 1: GENERAL & APPEARANCE */}
            {tab === "general" && (
              <div className="settings-group">
                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={Boolean(draft.launchOnStartup ?? true)}
                    onChange={(e) =>
                      setDraft((p) => ({ ...p, launchOnStartup: e.target.checked }))
                    }
                  />
                  <span>{t("launchOnStartupLabel")}</span>
                </label>

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={Boolean(draft.minimizeToTray ?? true)}
                    onChange={(e) =>
                      setDraft((p) => ({ ...p, minimizeToTray: e.target.checked }))
                    }
                  />
                  <span>{t("minimizeToTray")}</span>
                </label>

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={Boolean(draft.closeProgressOnComplete ?? false)}
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        closeProgressOnComplete: e.target.checked,
                      }))
                    }
                  />
                  <span>{t("closeProgressOnCompleteLabel")}</span>
                </label>

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={draft.prestartWhileConfirm ?? true}
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        prestartWhileConfirm: e.target.checked,
                      }))
                    }
                  />
                  <span>{t("prestartWhileConfirmLabel")}</span>
                </label>

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={draft.clipboardWatch}
                    onChange={(e) =>
                      setDraft((p) => ({ ...p, clipboardWatch: e.target.checked }))
                    }
                  />
                  <span>{t("clipboardWatch")}</span>
                </label>

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    disabled={updatingExplorer}
                    checked={Boolean(capabilities?.explorerMenuEnabled)}
                    onChange={() => void handleToggleExplorerMenu()}
                  />
                  <span>{t("explorerMenuLabel")}</span>
                </label>

                <div className="idm-settings-sep" />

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
              </div>
            )}

            {/* TAB 2: DOWNLOADS & MEDIA */}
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
                      <FolderOpen size={13} />
                      <span>{t("browse")}</span>
                    </button>
                  </div>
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

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={draft.autoCategorize}
                    onChange={(e) =>
                      setDraft((p) => ({ ...p, autoCategorize: e.target.checked }))
                    }
                  />
                  <span>{t("autoCategorize")}</span>
                </label>

                <details className="idm-catdirs-details">
                  <summary className="form-label" style={{ cursor: "pointer", userSelect: "none" }}>
                    {t("categoryDirsTitle")}
                  </summary>
                  <div className="settings-group" style={{ marginTop: 8, gap: 6 }}>
                    {(["Archives", "Documents", "Audio", "Programs", "Videos", "Other"] as const).map(
                      (catKey) => {
                        const val = draft.categoryDirs?.[catKey] ?? "";
                        return (
                          <div key={catKey} className="input-with-btn" style={{ alignItems: "center" }}>
                            <span
                              className="form-label"
                              style={{ minWidth: 86, marginBottom: 0, fontSize: 12 }}
                            >
                              {catKey}
                            </span>
                            <input
                              type="text"
                              className="form-input"
                              placeholder={`${draft.defaultSaveDir}\\${catKey}`}
                              value={val}
                              onChange={(e) =>
                                setDraft((p) => ({
                                  ...p,
                                  categoryDirs: {
                                    ...(p.categoryDirs ?? {}),
                                    [catKey]: e.target.value,
                                  },
                                }))
                              }
                            />
                            <button
                              type="button"
                              className="btn"
                              onClick={async () => {
                                const picked = await pickDirectory(val || draft.defaultSaveDir || undefined);
                                if (picked) {
                                  setDraft((p) => ({
                                    ...p,
                                    categoryDirs: {
                                      ...(p.categoryDirs ?? {}),
                                      [catKey]: picked,
                                    },
                                  }));
                                }
                              }}
                              title={t("browse")}
                            >
                              <FolderOpen size={13} />
                            </button>
                          </div>
                        );
                      }
                    )}
                  </div>
                </details>

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={Boolean(draft.preserveServerTimestamp ?? true)}
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        preserveServerTimestamp: e.target.checked,
                      }))
                    }
                  />
                  <span>{t("preserveServerTimestamp")}</span>
                </label>

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={Boolean(draft.scanWithDefender ?? false)}
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        scanWithDefender: e.target.checked,
                      }))
                    }
                  />
                  <span>{t("scanWithDefender")}</span>
                </label>

                <div className="idm-settings-sep" />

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
                        <FolderOpen size={13} />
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

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={
                      Boolean(draft.embedMetadata ?? true) &&
                      Boolean(draft.embedThumbnail ?? true)
                    }
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        embedMetadata: e.target.checked,
                        embedThumbnail: e.target.checked,
                      }))
                    }
                  />
                  <span>{t("embedMetadataThumb")}</span>
                </label>

                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={Boolean(draft.sponsorblock ?? false)}
                    onChange={(e) =>
                      setDraft((p) => ({ ...p, sponsorblock: e.target.checked }))
                    }
                  />
                  <span>{t("sponsorBlockLabel")}</span>
                </label>
              </div>
            )}

            {/* TAB 3: CONNECTION, RETRY & PROXY */}
            {tab === "connection" && (
              <div className="settings-group">
                <div className="idm-settings-row-3">
                  <div className="form-field">
                    <label className="form-label" htmlFor="set-connections">
                      {t("defaultConnections")}
                    </label>
                    <select
                      id="set-connections"
                      className="form-select tnum"
                      value={draft.defaultConnections}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          defaultConnections: Number(e.target.value),
                        }))
                      }
                    >
                      {CONNECTION_CHOICES.map((n) => (
                        <option key={n} value={n}>
                          {n}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="form-field">
                    <label className="form-label" htmlFor="set-concurrent">
                      {t("maxConcurrent")}
                    </label>
                    <select
                      id="set-concurrent"
                      className="form-select tnum"
                      value={draft.maxConcurrentDownloads}
                      onChange={(e) =>
                        setDraft((p) => ({
                          ...p,
                          maxConcurrentDownloads: Number(e.target.value),
                        }))
                      }
                    >
                      {CONCURRENT_CHOICES.map((n) => (
                        <option key={n} value={n}>
                          {n}
                        </option>
                      ))}
                    </select>
                  </div>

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
                      title={t("optLimitTooltip")}
                    />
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
                          maxRetries: Math.max(
                            0,
                            Math.min(20, Number(e.target.value) || 0)
                          ),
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
                          retryDelaySecs: Math.max(
                            1,
                            Math.min(60, Number(e.target.value) || 3)
                          ),
                        }))
                      }
                    />
                  </div>
                </div>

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

                <div className="idm-settings-sep" />

                <details className="idm-catdirs-details">
                  <summary className="form-label" style={{ cursor: "pointer", userSelect: "none" }}>
                    {t("hostLimitsTitle")}
                  </summary>
                  <div className="settings-group" style={{ marginTop: 8, gap: 6 }}>
                    <div className="input-with-btn">
                      <input
                        type="text"
                        className="form-input kv-mono"
                        placeholder="*.example.com"
                        value={newHostPattern}
                        onChange={(e) => setNewHostPattern(e.target.value)}
                      />
                      <input
                        type="number"
                        min={1}
                        max={32}
                        className="form-input tnum"
                        style={{ width: 64 }}
                        value={newHostMaxConn}
                        onChange={(e) =>
                          setNewHostMaxConn(Math.max(1, Math.min(32, Number(e.target.value) || 1)))
                        }
                      />
                      <button
                        type="button"
                        className="btn"
                        onClick={() => {
                          const key = newHostPattern.trim().toLowerCase();
                          if (!key) return;
                          setDraft((p) => ({
                            ...p,
                            hostConnectionLimits: {
                              ...(p.hostConnectionLimits ?? {}),
                              [key]: newHostMaxConn,
                            },
                          }));
                          setNewHostPattern("");
                        }}
                      >
                        {t("btnAdd")}
                      </button>
                    </div>
                    {Object.entries(draft.hostConnectionLimits ?? {}).map(([host, cap]) => (
                      <div key={host} className="input-with-btn" style={{ alignItems: "center" }}>
                        <span className="kv-mono" style={{ flex: 1, fontSize: 12 }}>
                          {host}
                        </span>
                        <span className="tnum" style={{ fontSize: 12, minWidth: 36, textAlign: "right" }}>
                          {cap}x
                        </span>
                        <button
                          type="button"
                          className="btn"
                          onClick={() =>
                            setDraft((p) => {
                              const next = { ...(p.hostConnectionLimits ?? {}) };
                              delete next[host];
                              return { ...p, hostConnectionLimits: next };
                            })
                          }
                        >
                          <X size={12} />
                        </button>
                      </div>
                    ))}
                    {Object.keys(draft.learnedHostLimits ?? {}).length > 0 && (
                      <>
                        <div className="form-label" style={{ marginTop: 6, fontSize: 11.5 }}>
                          {t("learnedHostLimitsTitle")}
                        </div>
                        {Object.entries(draft.learnedHostLimits ?? {}).map(([host, cap]) => (
                          <div key={`learned-${host}`} className="input-with-btn" style={{ alignItems: "center" }}>
                            <span className="kv-mono" style={{ flex: 1, fontSize: 12 }}>
                              {host}
                            </span>
                            <span className="tnum" style={{ fontSize: 12, minWidth: 36, textAlign: "right" }}>
                              {cap}x
                            </span>
                            <button
                              type="button"
                              className="btn"
                              onClick={() =>
                                setDraft((p) => {
                                  const next = { ...(p.learnedHostLimits ?? {}) };
                                  delete next[host];
                                  return { ...p, learnedHostLimits: next };
                                })
                              }
                            >
                              <X size={12} />
                            </button>
                          </div>
                        ))}
                      </>
                    )}
                  </div>
                </details>

                <details className="idm-catdirs-details">
                  <summary className="form-label" style={{ cursor: "pointer", userSelect: "none" }}>
                    {t("quotaTitle")}
                  </summary>
                  <div className="settings-group" style={{ marginTop: 8, gap: 6 }}>
                    <label className="idm-check-row">
                      <input
                        type="checkbox"
                        checked={Boolean(draft.quota?.enabled)}
                        onChange={(e) =>
                          setDraft((p) => ({
                            ...p,
                            quota: {
                              enabled: e.target.checked,
                              megabytes: p.quota?.megabytes ?? 1024,
                              hours: p.quota?.hours ?? 1,
                            },
                          }))
                        }
                      />
                      <span>{t("quotaEnableLabel")}</span>
                    </label>
                    <div className="form-row-2">
                      <div className="form-field">
                        <label className="form-label">{t("quotaMegabytesLabel")}</label>
                        <input
                          type="number"
                          min={10}
                          className="form-input tnum"
                          value={draft.quota?.megabytes ?? 1024}
                          onChange={(e) =>
                            setDraft((p) => ({
                              ...p,
                              quota: {
                                enabled: p.quota?.enabled ?? false,
                                megabytes: Math.max(10, Number(e.target.value) || 10),
                                hours: p.quota?.hours ?? 1,
                              },
                            }))
                          }
                        />
                      </div>
                      <div className="form-field">
                        <label className="form-label">{t("quotaHoursLabel")}</label>
                        <input
                          type="number"
                          min={1}
                          max={720}
                          className="form-input tnum"
                          value={draft.quota?.hours ?? 1}
                          onChange={(e) =>
                            setDraft((p) => ({
                              ...p,
                              quota: {
                                enabled: p.quota?.enabled ?? false,
                                megabytes: p.quota?.megabytes ?? 1024,
                                hours: Math.max(1, Math.min(720, Number(e.target.value) || 1)),
                              },
                            }))
                          }
                        />
                      </div>
                    </div>
                  </div>
                </details>

                <details className="idm-settings-collapse">
                  <summary>{t("siteLoginsTitle")}</summary>
                  <div className="idm-settings-collapse-body">
                    <div className="idm-settings-row" style={{ gap: 6, flexWrap: "wrap" }}>
                      <input
                        className="idm-input"
                        style={{ flex: "1 1 130px" }}
                        placeholder={t("sitePatternPlaceholder")}
                        value={loginPattern}
                        onChange={(e) => setLoginPattern(e.target.value)}
                      />
                      <input
                        className="idm-input"
                        style={{ flex: "1 1 100px" }}
                        placeholder={t("siteUserPlaceholder")}
                        value={loginUser}
                        onChange={(e) => setLoginUser(e.target.value)}
                      />
                      <input
                        className="idm-input"
                        type="password"
                        style={{ flex: "1 1 100px" }}
                        placeholder={t("sitePassPlaceholder")}
                        value={loginPass}
                        onChange={(e) => setLoginPass(e.target.value)}
                      />
                      <button
                        type="button"
                        className="idm-btn"
                        disabled={!loginPattern.trim() || !loginUser.trim()}
                        onClick={async () => {
                          try {
                            const updated = await upsertSiteLogin({
                              pattern: loginPattern.trim(),
                              username: loginUser.trim(),
                              password: loginPass,
                            });
                            setSiteLogins(updated);
                            setLoginPattern("");
                            setLoginUser("");
                            setLoginPass("");
                            onNotify?.("Site login saved (DPAPI encrypted).", "success");
                          } catch (err) {
                            onNotify?.(String(err), "error");
                          }
                        }}
                      >
                        +
                      </button>
                    </div>
                    {siteLogins.length > 0 && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 4, marginTop: 6 }}>
                        {siteLogins.map((entry) => (
                          <div
                            key={entry.id}
                            style={{
                              display: "flex",
                              alignItems: "center",
                              justifyContent: "space-between",
                              fontSize: 12,
                              padding: "4px 8px",
                              background: "var(--idm-surface-2, rgba(0,0,0,0.03))",
                              borderRadius: 4,
                            }}
                          >
                            <span>
                              <strong>{entry.pattern}</strong> · {entry.username} (••••)
                            </span>
                            <button
                              type="button"
                              className="idm-btn idm-btn-sm"
                              onClick={async () => {
                                const updated = await deleteSiteLogin(entry.id);
                                setSiteLogins(updated);
                              }}
                            >
                              <X size={12} />
                            </button>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                </details>
              </div>
            )}

            {/* TAB 4: SCHEDULER */}
            {tab === "scheduler" && (
              <div className="settings-group">
                <label className="idm-check-row">
                  <input
                    type="checkbox"
                    checked={scheduler.enabled}
                    onChange={(e) =>
                      setDraft((p) => ({
                        ...p,
                        scheduler: { ...scheduler, enabled: e.target.checked },
                      }))
                    }
                  />
                  <span>{t("schedulerEnabled")}</span>
                </label>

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

                <div className="idm-settings-sep" />

                <details className="idm-catdirs-details" open>
                  <summary className="form-label" style={{ cursor: "pointer", userSelect: "none" }}>
                    {t("customQueuesTitle")}
                  </summary>
                  <div className="settings-group" style={{ marginTop: 8, gap: 6 }}>
                    <div className="input-with-btn">
                      <input
                        type="text"
                        className="form-input"
                        placeholder={t("customQueueNamePlaceholder")}
                        value={newQueueName}
                        onChange={(e) => setNewQueueName(e.target.value)}
                      />
                      <input
                        type="number"
                        min={0}
                        max={32}
                        className="form-input tnum"
                        style={{ width: 64 }}
                        title={t("queueMaxConcurrentHint")}
                        value={newQueueMaxConc}
                        onChange={(e) =>
                          setNewQueueMaxConc(Math.max(0, Math.min(32, Number(e.target.value) || 0)))
                        }
                      />
                      <button
                        type="button"
                        className="btn"
                        onClick={() => {
                          const name = newQueueName.trim();
                          if (!name) return;
                          setDraft((p) => {
                            const list = p.queues ?? [
                              { name: "main", maxConcurrent: 0 },
                              { name: "secondary", maxConcurrent: 1 },
                            ];
                            if (list.some((q) => q.name.toLowerCase() === name.toLowerCase())) {
                              return p;
                            }
                            return {
                              ...p,
                              queues: [...list, { name, maxConcurrent: newQueueMaxConc }],
                            };
                          });
                          setNewQueueName("");
                        }}
                      >
                        {t("btnAdd")}
                      </button>
                    </div>
                    {(draft.queues ?? [
                      { name: "main", maxConcurrent: 0 },
                      { name: "secondary", maxConcurrent: 1 },
                    ]).map((q) => (
                      <div key={q.name} className="input-with-btn" style={{ alignItems: "center" }}>
                        <span style={{ flex: 1, fontSize: 12 }}>
                          {q.name === "main"
                            ? t("mainQueue")
                            : q.name === "secondary"
                              ? t("secondaryQueue")
                              : q.name}
                        </span>
                        <input
                          type="number"
                          min={0}
                          max={32}
                          className="form-input tnum"
                          style={{ width: 64 }}
                          title={t("queueMaxConcurrentHint")}
                          value={q.maxConcurrent}
                          onChange={(e) => {
                            const val = Math.max(0, Math.min(32, Number(e.target.value) || 0));
                            setDraft((p) => ({
                              ...p,
                              queues: (p.queues ?? []).map((item) =>
                                item.name === q.name ? { ...item, maxConcurrent: val } : item
                              ),
                            }));
                          }}
                        />
                        <label
                          style={{ display: "inline-flex", alignItems: "center", gap: 4, fontSize: 11 }}
                          title={t("queueSyncLabel")}
                        >
                          <input
                            type="checkbox"
                            checked={Boolean(q.syncEnabled)}
                            onChange={(e) => {
                              const checked = e.target.checked;
                              setDraft((p) => ({
                                ...p,
                                queues: (p.queues ?? []).map((item) =>
                                  item.name === q.name ? { ...item, syncEnabled: checked } : item
                                ),
                              }));
                            }}
                          />
                          {t("queueSyncLabel")}
                        </label>
                        {q.syncEnabled && (
                          <>
                            <input
                              type="number"
                              min={5}
                              max={1440}
                              className="idm-input"
                              style={{ width: 64 }}
                              title={t("queueSyncMinsHint")}
                              value={q.syncIntervalMins ?? 60}
                              onChange={(e) => {
                                const mins = Math.max(5, Math.min(1440, Number(e.target.value) || 60));
                                setDraft((p) => ({
                                  ...p,
                                  queues: (p.queues ?? []).map((item) =>
                                    item.name === q.name ? { ...item, syncIntervalMins: mins } : item
                                  ),
                                }));
                              }}
                            />
                            <button
                              type="button"
                              className="idm-btn idm-btn-sm"
                              disabled={syncingQueue === q.name}
                              onClick={async () => {
                                setSyncingQueue(q.name);
                                try {
                                  const count = await syncQueueNow(q.name);
                                  onNotify?.(`Synced queue "${q.name}": ${count} updated.`, "info");
                                } catch (err) {
                                  onNotify?.(String(err), "error");
                                } finally {
                                  setSyncingQueue(null);
                                }
                              }}
                            >
                              {syncingQueue === q.name ? "..." : t("syncNowBtn")}
                            </button>
                          </>
                        )}
                        {q.name !== "main" && (
                          <button
                            type="button"
                            className="btn"
                            onClick={() =>
                              setDraft((p) => ({
                                ...p,
                                queues: (p.queues ?? []).filter((item) => item.name !== q.name),
                              }))
                            }
                          >
                            <X size={12} />
                          </button>
                        )}
                      </div>
                    ))}
                  </div>
                </details>
              </div>
            )}

            {/* TAB 5: SYSTEM, BROWSER BRIDGE & TOOLS */}
            {tab === "system" && (
              <div className="settings-group">
                <div className="form-row-2">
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

                  <div className="form-field">
                    <label className="form-label" htmlFor="set-wstoken">
                      {t("wsTokenLabel")}
                    </label>
                    <div className="input-with-btn">
                      <input
                        id="set-wstoken"
                        type="text"
                        readOnly
                        className="form-input kv-mono"
                        value={draft.wsToken || "—"}
                      />
                      <button
                        type="button"
                        className="btn"
                        disabled={!draft.wsToken}
                        onClick={() => onCopyToken(draft.wsToken)}
                        title={t("copyToken")}
                      >
                        <Copy size={13} />
                      </button>
                    </div>
                  </div>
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
                <div className="idm-settings-card" style={{ marginTop: 10 }}>
                  <div className="idm-settings-card-head">
                    <span>HDM Software Update</span>
                    <button
                      type="button"
                      className="idm-btn"
                      disabled={checkingUpdate}
                      onClick={async () => {
                        setCheckingUpdate(true);
                        try {
                          const info = await checkHdmUpdate();
                          setUpdateInfo(info);
                        } catch (err) {
                          onNotify?.(String(err), "error");
                        } finally {
                          setCheckingUpdate(false);
                        }
                      }}
                    >
                      {checkingUpdate ? <Loader2 size={13} className="spin" /> : <RefreshCw size={13} />}{" "}
                      {t("checkUpdateBtn")}
                    </button>
                  </div>
                  {updateInfo && (
                    <div style={{ fontSize: 12, marginTop: 6, display: "flex", alignItems: "center", gap: 8 }}>
                      <span>
                        v{updateInfo.currentVersion} → v{updateInfo.latestVersion}:{" "}
                        <strong>
                          {updateInfo.hasUpdate ? t("updateAvailable") : t("updateUpToDate")}
                        </strong>
                      </span>
                      {updateInfo.hasUpdate && updateInfo.releaseUrl && (
                        <a
                          href={updateInfo.releaseUrl}
                          target="_blank"
                          rel="noreferrer"
                          className="idm-link"
                        >
                          GitHub Release ↗
                        </a>
                      )}
                    </div>
                  )}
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
