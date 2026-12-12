import React from "react";
import { Trash2, X } from "lucide-react";
import type { DownloadItem } from "../types";
import type { TranslationKey } from "../i18n";

interface DeleteConfirmModalProps {
  item: DownloadItem | null;
  onClose: () => void;
  onConfirm: (id: string, deleteFile: boolean) => Promise<void>;
  t: (key: TranslationKey) => string;
}

export const DeleteConfirmModal: React.FC<DeleteConfirmModalProps> = ({
  item,
  onClose,
  onConfirm,
  t,
}) => {
  if (!item) return null;

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        className="modal-panel"
        style={{ maxWidth: 440 }}
        role="dialog"
        aria-modal="true"
        aria-labelledby="delete-modal-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="delete-modal-title" className="modal-title">
            <Trash2 size={17} />
            <span>{t("deleteConfirmTitle")}</span>
          </h2>
          <button type="button" className="icon-action" onClick={onClose} aria-label={t("cancel")}>
            <X size={16} />
          </button>
        </div>

        <div className="modal-body">
          <div className="kv-card">
            <strong className="dl-filename">{item.filename}</strong>
            <span className="kv-value kv-mono">{item.savePath}</span>
          </div>
          <span className="form-hint">{t("deleteConfirmDesc")}</span>
        </div>

        <div className="modal-footer">
          <button type="button" className="btn" onClick={onClose}>
            {t("cancel")}
          </button>
          <button
            type="button"
            className="btn"
            onClick={async () => {
              await onConfirm(item.id, false);
              onClose();
            }}
          >
            {t("deleteKeepFile")}
          </button>
          <button
            type="button"
            className="btn btn-danger"
            onClick={async () => {
              await onConfirm(item.id, true);
              onClose();
            }}
          >
            <Trash2 size={14} />
            <span>{t("deleteWithFile")}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
