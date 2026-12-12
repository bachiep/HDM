import React, { useEffect, useState } from "react";
import { Download, Film, FolderOpen, X } from "lucide-react";
import type { AddDownloadRequest, DownloadCategory } from "../types";
import { DOWNLOAD_CATEGORIES } from "../types";
import type { TranslationKey } from "../i18n";
import { isValidHttpUrl } from "../lib/format";
import { pickDirectory } from "../lib/tauri";

interface AddDownloadModalProps {
  open: boolean;
  initialUseYtdlp: boolean;
  initialUrl?: string;
  defaultSaveDir: string;
  defaultConnections: number;
  onClose: () => void;
  onSubmit: (req: AddDownloadRequest) => Promise<void>;
  t: (key: TranslationKey) => string;
}

const CAT_KEYS: Record<DownloadCategory, TranslationKey> = {
  Videos: "catVideos",
  Audio: "catAudio",
  Documents: "catDocuments",
  Archives: "catArchives",
  Programs: "catPrograms",
  Other: "catOther",
};

export const AddDownloadModal: React.FC<AddDownloadModalProps> = ({
  open,
  initialUseYtdlp,
  initialUrl = "",
  defaultSaveDir,
  defaultConnections,
  onClose,
  onSubmit,
  t,
}) => {
  const [url, setUrl] = useState(initialUrl);
  const [filename, setFilename] = useState("");
  const [saveDir, setSaveDir] = useState(defaultSaveDir);
  const [connections, setConnections] = useState(defaultConnections);
  const [category, setCategory] = useState<string>("");
  const [expectedHash, setExpectedHash] = useState("");
  const [useYtdlp, setUseYtdlp] = useState(initialUseYtdlp);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (open) {
      setUrl(initialUrl);
      setFilename("");
      setSaveDir(defaultSaveDir);
      setConnections(defaultConnections);
      setCategory("");
      setExpectedHash("");
      setUseYtdlp(initialUseYtdlp);
      setError(null);
      setSubmitting(false);
    }
  }, [open, initialUseYtdlp, initialUrl, defaultSaveDir, defaultConnections]);

  if (!open) return null;

  const handleBrowse = async () => {
    const picked = await pickDirectory(saveDir || defaultSaveDir);
    if (picked) setSaveDir(picked);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!isValidHttpUrl(url)) {
      setError(t("invalidUrlError"));
      return;
    }
    setError(null);
    setSubmitting(true);
    try {
      const req: AddDownloadRequest = {
        url: url.trim(),
        filename: filename.trim() || undefined,
        saveDir: saveDir.trim() || undefined,
        connections,
        category: category || undefined,
        expectedHash: expectedHash.trim() || undefined,
        useYtdlp,
      };
      await onSubmit(req);
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        className="modal-panel"
        role="dialog"
        aria-modal="true"
        aria-labelledby="add-modal-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="add-modal-title" className="modal-title">
            {useYtdlp ? <Film size={18} /> : <Download size={18} />}
            <span>{useYtdlp ? t("addModalMediaTitle") : t("addModalTitle")}</span>
          </h2>
          <button type="button" className="icon-action" onClick={onClose} aria-label={t("cancel")}>
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit}>
          <div className="modal-body">
            <div className="form-field">
              <label className="form-label" htmlFor="add-url-input">
                {t("urlLabel")}
              </label>
              <input
                id="add-url-input"
                type="url"
                className="form-input"
                value={url}
                onChange={(e) => {
                  setUrl(e.target.value);
                  if (error) setError(null);
                }}
                placeholder={t("urlPlaceholder")}
                autoFocus
                required
              />
              {error && <span className="form-error">{error}</span>}
            </div>

            <div className="form-row-2">
              <div className="form-field">
                <label className="form-label" htmlFor="add-filename-input">
                  {t("filenameLabel")}
                </label>
                <input
                  id="add-filename-input"
                  type="text"
                  className="form-input"
                  value={filename}
                  onChange={(e) => setFilename(e.target.value)}
                  placeholder={t("filenamePlaceholder")}
                />
              </div>

              <div className="form-field">
                <label className="form-label" htmlFor="add-category-select">
                  {t("categoryLabel")}
                </label>
                <select
                  id="add-category-select"
                  className="form-select"
                  value={category}
                  onChange={(e) => setCategory(e.target.value)}
                >
                  <option value="">{t("categoryAuto")}</option>
                  {DOWNLOAD_CATEGORIES.map((cat) => (
                    <option key={cat} value={cat}>
                      {t(CAT_KEYS[cat])}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            <div className="form-field">
              <label className="form-label" htmlFor="add-savedir-input">
                {t("saveDirLabel")}
              </label>
              <div className="input-with-btn">
                <input
                  id="add-savedir-input"
                  type="text"
                  className="form-input"
                  value={saveDir}
                  onChange={(e) => setSaveDir(e.target.value)}
                />
                <button type="button" className="btn" onClick={handleBrowse}>
                  <FolderOpen size={15} />
                  <span>{t("browse")}</span>
                </button>
              </div>
            </div>

            <div className="form-field">
              <label className="form-label" htmlFor="add-connections-slider">
                <span>{t("connectionsLabel")}</span>
                <strong className="tnum">{connections}</strong>
              </label>
              <input
                id="add-connections-slider"
                type="range"
                min={1}
                max={32}
                value={connections}
                onChange={(e) => setConnections(Number(e.target.value))}
                className="range-input"
                disabled={useYtdlp}
              />
            </div>

            <div className="form-field">
              <label className="form-label" htmlFor="add-hash-input">
                {t("expectedHashInputLabel")}
              </label>
              <input
                id="add-hash-input"
                type="text"
                className="form-input kv-mono"
                value={expectedHash}
                onChange={(e) => setExpectedHash(e.target.value)}
                placeholder={t("expectedHashPlaceholder")}
              />
            </div>

            <div className="toggle-card">
              <div className="toggle-info">
                <span className="toggle-title">{t("useYtdlpLabel")}</span>
                <span className="toggle-desc">{t("useYtdlpHint")}</span>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={useYtdlp}
                className={`switch ${useYtdlp ? "on" : ""}`}
                onClick={() => setUseYtdlp((v) => !v)}
              >
                <span className="switch-knob" />
              </button>
            </div>
          </div>

          <div className="modal-footer">
            <button type="button" className="btn" onClick={onClose}>
              {t("cancel")}
            </button>
            <button type="submit" className="btn btn-primary" disabled={submitting}>
              <Download size={15} />
              <span>{t("startDownload")}</span>
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
