import React, { useEffect, useState } from "react";
import {
  Archive,
  CheckCircle2,
  Copy,
  FileText,
  FolderOpen,
  Loader2,
  ShieldAlert,
  ShieldCheck,
  X,
} from "lucide-react";
import type { DownloadItem } from "../types";
import type { TranslationKey } from "../i18n";
import { formatBytes, formatDateTime } from "../lib/format";
import { verifyFileHash } from "../lib/tauri";

interface DownloadPropertiesModalProps {
  item: DownloadItem | null;
  onClose: () => void;
  onCopyUrl: (url: string) => void;
  onOpenFolder: (id: string) => void;
  onPreviewZip?: (item: DownloadItem) => void;
  t: (key: TranslationKey) => string;
}

export const DownloadPropertiesModal: React.FC<DownloadPropertiesModalProps> = ({
  item,
  onClose,
  onCopyUrl,
  onOpenFolder,
  onPreviewZip,
  t,
}) => {
  const [expectedHash, setExpectedHash] = useState("");
  const [sha256, setSha256] = useState<string | null>(null);
  const [md5, setMd5] = useState<string | null>(null);
  const [verifying, setVerifying] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (item) {
      setExpectedHash(item.expectedHash ?? "");
      setSha256(item.sha256 ?? null);
      setMd5(item.md5 ?? null);
      setVerifying(false);
      setError(null);
    }
  }, [item]);

  if (!item) return null;

  const isCompleted = item.status === "completed";
  const normExpected = expectedHash.trim().toLowerCase();
  const computedMatch: boolean | null =
    normExpected && (sha256 || md5)
      ? normExpected === (sha256 ?? "").toLowerCase() ||
        normExpected === (md5 ?? "").toLowerCase()
      : item.hashMatched;

  const handleComputeHashes = async () => {
    setVerifying(true);
    setError(null);
    try {
      const res = await verifyFileHash(item.id);
      setSha256(res.sha256);
      setMd5(res.md5);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setVerifying(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        className="modal-panel"
        style={{ maxWidth: 540 }}
        role="dialog"
        aria-modal="true"
        aria-labelledby="props-modal-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="props-modal-title" className="modal-title">
            <FileText size={15} />
            <span>{t("propsModalTitle")}</span>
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

        <div className="modal-body">
          <div className="kv-card">
            <div className="kv-row">
              <span className="kv-label">{t("fieldFile")}</span>
              <strong className="kv-value">{item.filename}</strong>
            </div>

            <div className="kv-row">
              <div className="kv-row-inline">
                <span className="kv-label">{t("fieldUrl")}</span>
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={() => onCopyUrl(item.url)}
                >
                  <Copy size={11} /> {t("copyUrl")}
                </button>
              </div>
              <span className="kv-value kv-mono">{item.url}</span>
            </div>

            <div className="kv-row">
              <div className="kv-row-inline">
                <span className="kv-label">{t("fieldSavePath")}</span>
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={() => onOpenFolder(item.id)}
                >
                  <FolderOpen size={11} /> {t("actionOpenFolder")}
                </button>
              </div>
              <span className="kv-value kv-mono">{item.savePath}</span>
            </div>

            <div className="kv-row-inline tnum">
              <span className="kv-label">Size / Status</span>
              <span className="kv-value">
                {formatBytes(item.downloadedSize)}
                {item.totalSize ? ` / ${formatBytes(item.totalSize)}` : ""} ·{" "}
                {item.status}
              </span>
            </div>

            <div className="kv-row-inline tnum">
              <span className="kv-label">Category / Queue / Connections</span>
              <span className="kv-value">
                {item.category} · {item.queueName ?? "main"} · {item.connections} conn
              </span>
            </div>

            <div className="kv-row-inline tnum">
              <span className="kv-label">{t("fieldCreatedAt")}</span>
              <span className="kv-value">{formatDateTime(item.createdAt)}</span>
            </div>
          </div>

          {/* Checksum Verifier */}
          <div className="hash-box">
            <div className="kv-row-inline">
              <span className="kv-label" style={{ fontWeight: 600 }}>
                {t("hashSection")}
              </span>
              {computedMatch === true && (
                <span className="mini-pill verified-ok">
                  <CheckCircle2 size={11} /> {t("hashMatch")}
                </span>
              )}
              {computedMatch === false && (
                <span className="mini-pill verified-fail">
                  <ShieldAlert size={11} /> {t("hashMismatch")}
                </span>
              )}
            </div>

            <div className="form-field">
              <label className="form-label" htmlFor="prop-expected-hash">
                {t("expectedHashLabel")}
              </label>
              <input
                id="prop-expected-hash"
                type="text"
                className="form-input kv-mono"
                value={expectedHash}
                onChange={(e) => setExpectedHash(e.target.value)}
                placeholder="Paste SHA-256 or MD5 to compare…"
              />
            </div>

            <div className="kv-row">
              <span className="kv-label">SHA-256</span>
              <span className="kv-value kv-mono">{sha256 ?? t("hashNotVerified")}</span>
            </div>

            <div className="kv-row">
              <span className="kv-label">MD5</span>
              <span className="kv-value kv-mono">{md5 ?? t("hashNotVerified")}</span>
            </div>

            {error && <div className="dl-error-banner">{error}</div>}

            <button
              type="button"
              className="btn btn-primary"
              disabled={!isCompleted || verifying}
              onClick={() => void handleComputeHashes()}
            >
              {verifying ? (
                <>
                  <Loader2 size={14} className="spin" />
                  <span>{t("verifyingNow")}</span>
                </>
              ) : (
                <>
                  <ShieldCheck size={14} />
                  <span>{t("verifyNow")}</span>
                </>
              )}
            </button>
          </div>
        </div>

        <div className="modal-footer">
          {onPreviewZip &&
            (item.filename.toLowerCase().endsWith(".zip") ||
              item.url.split(/[?#]/)[0].toLowerCase().endsWith(".zip")) && (
              <button
                type="button"
                className="btn"
                onClick={() => onPreviewZip(item)}
              >
                <Archive size={14} />
                <span>{t("zipPreviewMenu")}</span>
              </button>
            )}
          <button type="button" className="btn" onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
};
