import React, { useEffect, useState } from "react";
import {
  CheckCircle2,
  Copy,
  FolderOpen,
  Save,
  Settings,
  X,
  XCircle,
} from "lucide-react";
import type {
  AppSettings,
  Language,
  SchedulerConfig,
  ThemeMode,
  ToolCapabilities,
} from "../types";
import { LANGUAGES, type TranslationKey } from "../i18n";
import {
  getToolCapabilities,
  pickDirectory,
  setExplorerContextMenu,
} from "../lib/tauri";

const DEFAULT_SCHEDULER: SchedulerConfig = {
  enabled: false,
  startTime: "01:00",
  stopTime: "07:00",
  onComplete: "notify",
};

interface SettingsModalProps {
  open: boolean;
  settings: AppSettings;
  onClose: () => void;
  onSave: (next: AppSettings) => Promise<void>;
  onCopyToken: (token: string) => void;
  onNotify?: (msg: string, tone?: "info" | "success" | "warning" | "error") => void;
  t: (key: TranslationKey) => string;
}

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
  const [saving, setSaving] = useState(false);
  const [capabilities, setCapabilities] = useState<ToolCapabilities | null>(null);
  const [updatingExplorer, setUpdatingExplorer] = useState(false);

  useEffect(() => {
    if (open) {
      setDraft({
        ...settings,
        scheduler: { ...DEFAULT_SCHEDULER, ...(settings.scheduler ?? {}) },
        minimizeToTray: settings.minimizeToTray ?? true,
      });
      setSaving(false);
      getToolCapabilities()
        .then(setCapabilities)
        .catch(() => setCapabilities(null));
    }
  }, [open, settings]);

  if (!open) return null;

  const scheduler: SchedulerConfig = {
    ...DEFAULT_SCHEDULER,
    ...(draft.scheduler ?? {}),
  };

  const updateScheduler = (patch: Partial<SchedulerConfig>) => {
    setDraft((p) => ({
      ...p,
      scheduler: { ...DEFAULT_SCHEDULER, ...(p.scheduler ?? {}), ...patch },
    }));
  };

  const handleToggleExplorerMenu = async () => {
    if (updatingExplorer) return;
    const nextVal = !(capabilities?.explorerMenuEnabled ?? false);
    setUpdatingExplorer(true);
    try {
      const applied = await setExplorerContextMenu(nextVal);
      setCapabilities((prev) =>
        prev
          ? { ...prev, explorerMenuEnabled: applied }
          : { ytdlpAvailable: false, ffmpegAvailable: false, explorerMenuEnabled: applied }
      );
      onNotify?.(t("toastExplorerMenuUpdated"), "success");
    } catch (err) {
      onNotify?.(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setUpdatingExplorer(false);
    }
  };

  const handleBrowse = async () => {
    const picked = await pickDirectory(draft.defaultSaveDir);
    if (picked) setDraft((prev) => ({ ...prev, defaultSaveDir: picked }));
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
        className="modal-panel modal-wide"
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-modal-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="settings-modal-title" className="modal-title">
            <Settings size={18} />
            <span>{t("settingsModalTitle")}</span>
          </h2>
          <button type="button" className="icon-action" onClick={onClose} aria-label={t("cancel")}>
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit}>
          <div className="modal-body">
            {/* Engine Section */}
            <div className="settings-group">
              <div className="settings-group-title">{t("settingsGeneral")}</div>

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
                    <FolderOpen size={15} />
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
                <span className="form-hint">{t("speedLimitHint")}</span>
              </div>
            </div>

            {/* Behavior & Appearance */}
            <div className="settings-group">
              <div className="settings-group-title">{t("settingsBehavior")}</div>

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
                    <option value="dark">{t("themeOptionDark")}</option>
                    <option value="light">{t("themeOptionLight")}</option>
                  </select>
                </div>
              </div>

              <div className="toggle-card">
                <div className="toggle-info">
                  <span className="toggle-title">{t("autoCategorize")}</span>
                  <span className="toggle-desc">{t("autoCategorizeHint")}</span>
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

              <div className="toggle-card">
                <div className="toggle-info">
                  <span className="toggle-title">{t("clipboardWatch")}</span>
                  <span className="toggle-desc">{t("clipboardWatchHint")}</span>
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
            </div>

            {/* Scheduler Section */}
            <div className="settings-group">
              <div className="settings-group-title">{t("settingsScheduler")}</div>

              <div className="toggle-card">
                <div className="toggle-info">
                  <span className="toggle-title">{t("schedulerEnabled")}</span>
                  <span className="toggle-desc">{t("schedulerEnabledHint")}</span>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={scheduler.enabled}
                  className={`switch ${scheduler.enabled ? "on" : ""}`}
                  onClick={() => updateScheduler({ enabled: !scheduler.enabled })}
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
                    onChange={(e) => updateScheduler({ startTime: e.target.value })}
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
                    onChange={(e) => updateScheduler({ stopTime: e.target.value })}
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
                  onChange={(e) => updateScheduler({ onComplete: e.target.value })}
                >
                  <option value="notify">{t("schedulerActionNotify")}</option>
                  <option value="none">{t("schedulerActionNone")}</option>
                  <option value="sleep">{t("schedulerActionSleep")}</option>
                  <option value="shutdown">{t("schedulerActionShutdown")}</option>
                </select>
              </div>
            </div>

            {/* System Integration & Capabilities */}
            <div className="settings-group">
              <div className="settings-group-title">{t("settingsSystem")}</div>

              <div className="toggle-card">
                <div className="toggle-info">
                  <span className="toggle-title">{t("minimizeToTray")}</span>
                  <span className="toggle-desc">{t("minimizeToTrayHint")}</span>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={Boolean(draft.minimizeToTray ?? true)}
                  className={`switch ${draft.minimizeToTray ?? true ? "on" : ""}`}
                  onClick={() =>
                    setDraft((p) => ({
                      ...p,
                      minimizeToTray: !(p.minimizeToTray ?? true),
                    }))
                  }
                >
                  <span className="switch-knob" />
                </button>
              </div>

              <div className="toggle-card">
                <div className="toggle-info">
                  <span className="toggle-title">{t("explorerMenuLabel")}</span>
                  <span className="toggle-desc">{t("explorerMenuHint")}</span>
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

              <div className="kv-card">
                <div className="kv-row-inline">
                  <span className="kv-label">{t("capabilitiesLabel")}</span>
                  <div className="toolbar-group">
                    <span
                      className={`mini-pill ${
                        capabilities?.ytdlpAvailable ? "verified-ok" : "verified-fail"
                      }`}
                    >
                      {capabilities?.ytdlpAvailable ? (
                        <CheckCircle2 size={11} />
                      ) : (
                        <XCircle size={11} />
                      )}
                      <span>
                        yt-dlp:{" "}
                        {capabilities?.ytdlpAvailable
                          ? t("capDetected")
                          : t("capMissing")}
                      </span>
                    </span>
                    <span
                      className={`mini-pill ${
                        capabilities?.ffmpegAvailable ? "verified-ok" : "verified-fail"
                      }`}
                    >
                      {capabilities?.ffmpegAvailable ? (
                        <CheckCircle2 size={11} />
                      ) : (
                        <XCircle size={11} />
                      )}
                      <span>
                        ffmpeg:{" "}
                        {capabilities?.ffmpegAvailable
                          ? t("capDetected")
                          : t("capMissing")}
                      </span>
                    </span>
                  </div>
                </div>
              </div>
            </div>

            {/* Browser Bridge */}
            <div className="settings-group">
              <div className="settings-group-title">{t("settingsBridge")}</div>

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
                      className="form-input kv-mono"
                      value={draft.wsToken}
                      readOnly
                    />
                    <button
                      type="button"
                      className="btn"
                      onClick={() => onCopyToken(draft.wsToken)}
                    >
                      <Copy size={14} />
                      <span>{t("copyToken")}</span>
                    </button>
                  </div>
                </div>
              </div>
            </div>
          </div>

          <div className="modal-footer">
            <button type="button" className="btn" onClick={onClose}>
              {t("cancel")}
            </button>
            <button type="submit" className="btn btn-primary" disabled={saving}>
              <Save size={15} />
              <span>{t("saveSettings")}</span>
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
