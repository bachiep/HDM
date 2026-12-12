import React, { useEffect, useState } from "react";
import { Copy, FolderOpen, Save, Settings, X } from "lucide-react";
import type { AppSettings, Language, ThemeMode } from "../types";
import { LANGUAGES, type TranslationKey } from "../i18n";
import { pickDirectory } from "../lib/tauri";

interface SettingsModalProps {
  open: boolean;
  settings: AppSettings;
  onClose: () => void;
  onSave: (next: AppSettings) => Promise<void>;
  onCopyToken: (token: string) => void;
  t: (key: TranslationKey) => string;
}

export const SettingsModal: React.FC<SettingsModalProps> = ({
  open,
  settings,
  onClose,
  onSave,
  onCopyToken,
  t,
}) => {
  const [draft, setDraft] = useState<AppSettings>(settings);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (open) {
      setDraft({ ...settings });
      setSaving(false);
    }
  }, [open, settings]);

  if (!open) return null;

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
