import React, { useEffect, useMemo, useState } from "react";
import { Archive, File, Folder, Loader2, Search, X } from "lucide-react";
import type { ZipPreviewResult } from "../types";
import type { TranslationKey } from "../i18n";
import { formatBytes } from "../lib/format";

interface ZipPreviewModalProps {
  open: boolean;
  filename: string;
  loading: boolean;
  error: string | null;
  result: ZipPreviewResult | null;
  onClose: () => void;
  t: (key: TranslationKey) => string;
}

export const ZipPreviewModal: React.FC<ZipPreviewModalProps> = ({
  open,
  filename,
  loading,
  error,
  result,
  onClose,
  t,
}) => {
  const [query, setQuery] = useState("");

  useEffect(() => {
    if (open) {
      setQuery("");
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open, onClose]);

  const filteredEntries = useMemo(() => {
    if (!result) return [];
    const q = query.trim().toLowerCase();
    if (!q) return result.entries;
    return result.entries.filter((e) => e.name.toLowerCase().includes(q));
  }, [result, query]);

  if (!open) return null;

  return (
    <div className="modal-backdrop" style={{ zIndex: 1300 }} onMouseDown={onClose}>
      <div
        className="modal-panel idm-zip-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="zip-preview-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="zip-preview-title" className="modal-title">
            <Archive size={17} />
            <span>
              {t("zipPreviewTitle")}
              {filename ? ` — ${filename}` : ""}
            </span>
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

        <div className="modal-body idm-zip-body">
          <div className="idm-zip-toolbar">
            <div className="idm-search-box" style={{ flex: 1 }}>
              <Search size={13} />
              <input
                type="text"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("zipSearchPlaceholder")}
                style={{ width: "100%" }}
                autoFocus
              />
              {query && (
                <button
                  type="button"
                  className="idm-prog-close"
                  onClick={() => setQuery("")}
                  aria-label="Clear"
                >
                  <X size={12} />
                </button>
              )}
            </div>

            {result && (
              <span className="mini-pill tnum">
                {result.totalEntries.toLocaleString()} {t("zipTotalSummary")} ·{" "}
                {formatBytes(result.totalUnpackedSize)}
              </span>
            )}
          </div>

          {loading ? (
            <div className="idm-standalone-loading" style={{ minHeight: 190 }}>
              <Loader2 size={16} className="spin" />
              <span>Reading ZIP central directory…</span>
            </div>
          ) : error ? (
            <div className="dl-error-banner">{error}</div>
          ) : (
            <>
              <div className="idm-zip-table-wrap">
                <table className="idm-prog-chunk-table tnum">
                  <thead>
                    <tr>
                      <th>{t("zipColName")}</th>
                      <th style={{ width: 84 }}>{t("zipColPacked")}</th>
                      <th style={{ width: 84 }}>{t("zipColSize")}</th>
                      <th style={{ width: 120 }}>{t("zipColModified")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {filteredEntries.length === 0 ? (
                      <tr>
                        <td colSpan={4} style={{ textAlign: "center", padding: 24 }}>
                          No matching entries
                        </td>
                      </tr>
                    ) : (
                      filteredEntries.map((entry, idx) => (
                        <tr key={`${entry.name}-${idx}`}>
                          <td title={entry.name} className="idm-zip-name-cell">
                            {entry.isDir ? (
                              <Folder size={13} className="idm-zip-ico-dir" />
                            ) : (
                              <File size={13} className="idm-zip-ico-file" />
                            )}
                            <span>{entry.name}</span>
                          </td>
                          <td>{entry.isDir ? "—" : formatBytes(entry.packedSize)}</td>
                          <td>
                            {entry.isDir ? "—" : formatBytes(entry.uncompressedSize)}
                          </td>
                          <td>{entry.modified || "—"}</td>
                        </tr>
                      ))
                    )}
                  </tbody>
                </table>
              </div>
              {result?.truncated && (
                <span className="form-hint" style={{ display: "block" }}>
                  {t("zipTruncatedNotice")}
                </span>
              )}
            </>
          )}
        </div>

        <div className="modal-footer">
          <button type="button" className="btn" onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    </div>
  );
};
