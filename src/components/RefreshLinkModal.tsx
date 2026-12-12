import React, { useEffect, useState } from "react";
import { RefreshCw, X } from "lucide-react";
import type { DownloadItem } from "../types";
import type { TranslationKey } from "../i18n";
import { formatBytes, isValidHttpUrl } from "../lib/format";

interface RefreshLinkModalProps {
  item: DownloadItem | null;
  onClose: () => void;
  onSubmit: (id: string, newUrl: string) => Promise<void>;
  t: (key: TranslationKey) => string;
}

export const RefreshLinkModal: React.FC<RefreshLinkModalProps> = ({
  item,
  onClose,
  onSubmit,
  t,
}) => {
  const [newUrl, setNewUrl] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (item) {
      setNewUrl(item.url);
      setError(null);
      setSubmitting(false);
    }
  }, [item]);

  if (!item) return null;

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!isValidHttpUrl(newUrl)) {
      setError(t("invalidUrlError"));
      return;
    }
    setError(null);
    setSubmitting(true);
    try {
      await onSubmit(item.id, newUrl.trim());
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
        aria-labelledby="refresh-modal-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="refresh-modal-title" className="modal-title">
            <RefreshCw size={17} />
            <span>{t("refreshModalTitle")}</span>
          </h2>
          <button
            type="button"
            className="icon-action"
            onClick={onClose}
            aria-label={t("cancel")}
          >
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit}>
          <div className="modal-body">
            <div className="kv-card">
              <strong className="dl-filename">{item.filename}</strong>
              <span className="form-hint tnum">
                {formatBytes(item.downloadedSize)}
                {item.totalSize ? ` / ${formatBytes(item.totalSize)}` : ""}
              </span>
            </div>

            <span className="form-hint">{t("refreshModalHint")}</span>

            <div className="form-field">
              <label className="form-label" htmlFor="refresh-new-url">
                {t("refreshNewUrlLabel")}
              </label>
              <input
                id="refresh-new-url"
                type="url"
                className="form-input kv-mono"
                value={newUrl}
                onChange={(e) => {
                  setNewUrl(e.target.value);
                  if (error) setError(null);
                }}
                autoFocus
                required
              />
              {error && <span className="form-error">{error}</span>}
            </div>
          </div>

          <div className="modal-footer">
            <button type="button" className="btn" onClick={onClose}>
              {t("cancel")}
            </button>
            <button type="submit" className="btn btn-primary" disabled={submitting}>
              <RefreshCw size={15} />
              <span>{t("refreshSubmit")}</span>
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
