import React, { useEffect, useState } from "react";
import { Clock, Download, FolderOpen, Loader2, X } from "lucide-react";
import type {
  AddDownloadRequest,
  DownloadCategory,
  IncomingBrowserDownload,
  ProbeUrlResult,
} from "../types";
import type { TranslationKey } from "../i18n";
import { extractFilenameFromUrl, formatBytes, normalizeCategory } from "../lib/format";
import { pickDirectory, probeUrl } from "../lib/tauri";

interface DownloadConfirmModalProps {
  incoming: IncomingBrowserDownload | null;
  defaultSaveDir: string;
  defaultConnections: number;
  onClose: () => void;
  onConfirm: (req: AddDownloadRequest) => Promise<void>;
  t: (key: TranslationKey) => string;
}

const CATEGORIES: DownloadCategory[] = [
  "Videos",
  "Audio",
  "Documents",
  "Archives",
  "Programs",
  "Other",
];

export const DownloadConfirmModal: React.FC<DownloadConfirmModalProps> = ({
  incoming,
  defaultSaveDir,
  defaultConnections,
  onClose,
  onConfirm,
  t,
}) => {
  const [filename, setFilename] = useState("");
  const [saveDir, setSaveDir] = useState(defaultSaveDir);
  const [category, setCategory] = useState<DownloadCategory>("Other");
  const [probing, setProbing] = useState(false);
  const [probe, setProbe] = useState<ProbeUrlResult | null>(null);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!incoming) return;
    let alive = true;
    const fallbackName =
      (incoming.filename || "").trim() || extractFilenameFromUrl(incoming.url);
    setFilename(fallbackName);
    setSaveDir(defaultSaveDir);
    setCategory(incoming.isMedia ? "Videos" : "Other");
    setProbe(null);

    if (!incoming.isMedia) {
      setProbing(true);
      void probeUrl(incoming.url, incoming.headers ?? undefined)
        .then((res) => {
          if (!alive) return;
          setProbe(res);
          if (res.filename && !incoming.filename) {
            setFilename(res.filename);
          }
          setCategory(normalizeCategory(res.category));
        })
        .catch(() => {})
        .finally(() => {
          if (alive) setProbing(false);
        });
    } else {
      setProbing(false);
    }

    return () => {
      alive = false;
    };
  }, [incoming, defaultSaveDir]);

  if (!incoming) return null;

  const handleBrowse = async () => {
    const picked = await pickDirectory(saveDir || undefined);
    if (picked) setSaveDir(picked);
  };

  const submit = async (startPaused: boolean) => {
    setSubmitting(true);
    try {
      await onConfirm({
        url: incoming.url,
        filename: filename.trim() || undefined,
        saveDir: saveDir.trim() || undefined,
        connections: defaultConnections,
        category,
        useYtdlp: incoming.isMedia,
        headers: incoming.headers ?? undefined,
        startPaused,
      });
      onClose();
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="idm-prog-backdrop" onMouseDown={onClose}>
      <div
        className="idm-prog-dialog"
        role="dialog"
        aria-modal="true"
        aria-label="Download File Info"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="idm-prog-header">
          <div className="idm-prog-title-wrap">
            <Download size={15} />
            <span className="idm-prog-title">Download File Info</span>
          </div>
          <button type="button" className="idm-prog-close" onClick={onClose}>
            <X size={15} />
          </button>
        </div>

        <div className="idm-prog-body">
          <div className="idm-prog-url" title={incoming.url}>
            {incoming.url}
          </div>

          <div className="form-row-2">
            <div className="form-field">
              <label className="form-label" htmlFor="confirm-cat">
                {t("categoryLabel")}
              </label>
              <select
                id="confirm-cat"
                className="form-select"
                value={category}
                onChange={(e) => setCategory(e.target.value as DownloadCategory)}
              >
                {CATEGORIES.map((c) => (
                  <option key={c} value={c}>
                    {c}
                  </option>
                ))}
              </select>
            </div>

            <div className="form-field">
              <label className="form-label">Size</label>
              <div className="form-input tnum" style={{ display: "flex", alignItems: "center", gap: 6 }}>
                {probing ? (
                  <>
                    <Loader2 size={13} className="spin" />
                    <span>Probing…</span>
                  </>
                ) : probe?.totalSize ? (
                  <span>
                    {formatBytes(probe.totalSize)} • {probe.resumable ? "Resume" : "1x"}
                  </span>
                ) : (
                  <span>{t("unknownSize")}</span>
                )}
              </div>
            </div>
          </div>

          <div className="form-field">
            <label className="form-label" htmlFor="confirm-name">
              File
            </label>
            <input
              id="confirm-name"
              type="text"
              className="form-input"
              value={filename}
              onChange={(e) => setFilename(e.target.value)}
            />
          </div>

          <div className="form-field">
            <label className="form-label" htmlFor="confirm-dir">
              {t("saveDirLabel")}
            </label>
            <div className="input-with-btn">
              <input
                id="confirm-dir"
                type="text"
                className="form-input"
                value={saveDir}
                onChange={(e) => setSaveDir(e.target.value)}
              />
              <button type="button" className="btn" onClick={handleBrowse}>
                <FolderOpen size={14} />
              </button>
            </div>
          </div>
        </div>

        <div className="idm-prog-footer">
          <button
            type="button"
            className="idm-mini-btn"
            disabled={submitting}
            onClick={() => void submit(true)}
          >
            <Clock size={13} /> Download Later
          </button>
          <button
            type="button"
            className="idm-mini-btn primary"
            disabled={submitting}
            onClick={() => void submit(false)}
          >
            <Download size={13} /> {t("startDownload")}
          </button>
          <button type="button" className="idm-mini-btn" onClick={onClose}>
            {t("cancel")}
          </button>
        </div>
      </div>
    </div>
  );
};
