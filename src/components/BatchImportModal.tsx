import React, { useEffect, useMemo, useState } from "react";
import { FolderOpen, ListPlus, X } from "lucide-react";
import type { AddDownloadRequest } from "../types";
import type { TranslationKey } from "../i18n";
import { isValidHttpUrl } from "../lib/format";
import { pickDirectory } from "../lib/tauri";

interface BatchImportModalProps {
  open: boolean;
  defaultSaveDir: string;
  defaultConnections: number;
  onClose: () => void;
  onSubmitBatch: (requests: AddDownloadRequest[]) => Promise<void>;
  t: (key: TranslationKey) => string;
}

export const BatchImportModal: React.FC<BatchImportModalProps> = ({
  open,
  defaultSaveDir,
  defaultConnections,
  onClose,
  onSubmitBatch,
  t,
}) => {
  const [rawText, setRawText] = useState("");
  const [saveDir, setSaveDir] = useState(defaultSaveDir);
  const [connections, setConnections] = useState(defaultConnections);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (open) {
      setRawText("");
      setSaveDir(defaultSaveDir);
      setConnections(defaultConnections);
      setSubmitting(false);
    }
  }, [open, defaultSaveDir, defaultConnections]);

  const validUrls = useMemo(() => {
    const lines = rawText
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean);
    const seen = new Set<string>();
    const result: string[] = [];
    for (const line of lines) {
      if (isValidHttpUrl(line) && !seen.has(line)) {
        seen.add(line);
        result.push(line);
      }
    }
    return result;
  }, [rawText]);

  if (!open) return null;

  const handleBrowse = async () => {
    const picked = await pickDirectory(saveDir || defaultSaveDir);
    if (picked) setSaveDir(picked);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (validUrls.length === 0) return;
    setSubmitting(true);
    try {
      const requests: AddDownloadRequest[] = validUrls.map((url) => ({
        url,
        saveDir: saveDir.trim() || undefined,
        connections,
      }));
      await onSubmitBatch(requests);
      onClose();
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
        aria-labelledby="batch-modal-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="batch-modal-title" className="modal-title">
            <ListPlus size={18} />
            <span>{t("batchModalTitle")}</span>
          </h2>
          <button type="button" className="icon-action" onClick={onClose} aria-label={t("cancel")}>
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit}>
          <div className="modal-body">
            <div className="form-field">
              <label className="form-label" htmlFor="batch-urls-textarea">
                <span>{t("urlLabel")}</span>
                <span className="mini-pill tnum">
                  {validUrls.length} {t("batchValidCount")}
                </span>
              </label>
              <textarea
                id="batch-urls-textarea"
                className="form-textarea"
                value={rawText}
                onChange={(e) => setRawText(e.target.value)}
                placeholder={t("batchPlaceholder")}
                autoFocus
              />
              <span className="form-hint">{t("batchHint")}</span>
            </div>

            <div className="form-field">
              <label className="form-label" htmlFor="batch-savedir-input">
                {t("saveDirLabel")}
              </label>
              <div className="input-with-btn">
                <input
                  id="batch-savedir-input"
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
              <label className="form-label" htmlFor="batch-connections-slider">
                <span>{t("connectionsLabel")}</span>
                <strong className="tnum">{connections}</strong>
              </label>
              <input
                id="batch-connections-slider"
                type="range"
                min={1}
                max={32}
                value={connections}
                onChange={(e) => setConnections(Number(e.target.value))}
                className="range-input"
              />
            </div>
          </div>

          <div className="modal-footer">
            <button type="button" className="btn" onClick={onClose}>
              {t("cancel")}
            </button>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={validUrls.length === 0 || submitting}
            >
              <ListPlus size={15} />
              <span className="tnum">
                {t("batchQueueAll")} ({validUrls.length})
              </span>
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
