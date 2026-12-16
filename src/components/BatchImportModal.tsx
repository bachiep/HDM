import React, { useEffect, useMemo, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  FolderOpen,
  ListPlus,
  ListVideo,
  Loader2,
  Sparkles,
  X,
} from "lucide-react";
import type { AddDownloadRequest } from "../types";
import type { TranslationKey } from "../i18n";
import { isMediaPlatformUrl, isValidHttpUrl } from "../lib/format";
import { pickDirectory, probePlaylist } from "../lib/tauri";

interface BatchImportModalProps {
  open: boolean;
  initialText?: string;
  defaultSaveDir: string;
  defaultConnections: number;
  onClose: () => void;
  onSubmitBatch: (requests: AddDownloadRequest[]) => Promise<void>;
  t: (key: TranslationKey) => string;
}

export const BatchImportModal: React.FC<BatchImportModalProps> = ({
  open,
  initialText = "",
  defaultSaveDir,
  defaultConnections,
  onClose,
  onSubmitBatch,
  t,
}) => {
  const [rawText, setRawText] = useState("");
  const [wildcardTemplate, setWildcardTemplate] = useState("");
  const [wildcardError, setWildcardError] = useState<string | null>(null);
  const [playlistUrl, setPlaylistUrl] = useState("");
  const [loadingPlaylist, setLoadingPlaylist] = useState(false);
  const [playlistError, setPlaylistError] = useState<string | null>(null);
  const [saveDir, setSaveDir] = useState(defaultSaveDir);
  const [connections, setConnections] = useState(defaultConnections);
  const [showGenerators, setShowGenerators] = useState(false);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (open) {
      setRawText(initialText);
      setWildcardTemplate("");
      setWildcardError(null);
      setPlaylistUrl("");
      setLoadingPlaylist(false);
      setPlaylistError(null);
      setSaveDir(defaultSaveDir);
      setConnections(defaultConnections);
      setShowGenerators(false);
      setSubmitting(false);
    }
  }, [open, initialText, defaultSaveDir, defaultConnections]);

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

  const handleExpandWildcard = () => {
    const tpl = wildcardTemplate.trim();
    const numMatch = tpl.match(/\[(\d+)-(\d+)\]/);
    const alphaMatch = tpl.match(/\[([a-zA-Z])-([a-zA-Z])\]/);
    const expanded: string[] = [];

    if (numMatch) {
      const startStr = numMatch[1];
      const endStr = numMatch[2];
      const start = parseInt(startStr, 10);
      const end = parseInt(endStr, 10);
      if (Number.isNaN(start) || Number.isNaN(end) || end < start) {
        setWildcardError("Invalid numeric range (e.g. [01-24]).");
        return;
      }
      const pad = startStr.length;
      const count = Math.min(200, end - start + 1);
      for (let i = 0; i < count; i++) {
        const val = String(start + i).padStart(pad, "0");
        const candidate = tpl.replace(numMatch[0], val);
        if (isValidHttpUrl(candidate)) expanded.push(candidate);
      }
    } else if (alphaMatch) {
      const startCode = alphaMatch[1].charCodeAt(0);
      const endCode = alphaMatch[2].charCodeAt(0);
      if (endCode < startCode) {
        setWildcardError("Invalid letter range (e.g. [a-z]).");
        return;
      }
      const count = Math.min(200, endCode - startCode + 1);
      for (let i = 0; i < count; i++) {
        const ch = String.fromCharCode(startCode + i);
        const candidate = tpl.replace(alphaMatch[0], ch);
        if (isValidHttpUrl(candidate)) expanded.push(candidate);
      }
    } else {
      setWildcardError("Include a range like [01-24] or [a-z] in an http(s) URL.");
      return;
    }

    if (expanded.length === 0) {
      setWildcardError(t("invalidUrlError"));
      return;
    }

    setWildcardError(null);
    setRawText((prev) => {
      const existing = prev
        .split(/\r?\n/)
        .map((l) => l.trim())
        .filter(Boolean);
      return Array.from(new Set([...existing, ...expanded])).join("\n");
    });
    setWildcardTemplate("");
  };

  const handleLoadPlaylist = async () => {
    const target = (playlistUrl.trim() || validUrls[0] || "").trim();
    if (!isValidHttpUrl(target)) {
      setPlaylistError(t("invalidUrlError"));
      return;
    }
    setPlaylistError(null);
    setLoadingPlaylist(true);
    try {
      const entries = await probePlaylist(target);
      if (entries.length === 0) {
        setPlaylistError("No playlist entries found.");
        return;
      }
      const urls = entries.map((e) => e.url);
      setRawText((prev) => {
        const existing = prev
          .split(/\r?\n/)
          .map((l) => l.trim())
          .filter((l) => l && l !== target);
        const merged = Array.from(new Set([...existing, ...urls]));
        return merged.join("\n");
      });
      setPlaylistUrl("");
    } catch (err) {
      setPlaylistError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoadingPlaylist(false);
    }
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
        useYtdlp: isMediaPlatformUrl(url) ? true : undefined,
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

            <div className="form-row-2">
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
                    <FolderOpen size={13} />
                    <span>{t("browse")}</span>
                  </button>
                </div>
              </div>

              <div className="form-field">
                <label className="form-label" htmlFor="batch-connections-select">
                  {t("connectionsLabel")}
                </label>
                <select
                  id="batch-connections-select"
                  className="form-select tnum"
                  value={connections}
                  onChange={(e) => setConnections(Number(e.target.value))}
                >
                  {[1, 2, 4, 8, 16, 32].map((n) => (
                    <option key={n} value={n}>
                      {n}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            <div className="idm-auth-section">
              <button
                type="button"
                className="idm-auth-toggle"
                onClick={() => setShowGenerators((v) => !v)}
                aria-expanded={showGenerators}
              >
                {showGenerators ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                <span>{t("batchGeneratorsToggle")}</span>
              </button>

              {showGenerators && (
                <div className="idm-auth-fields" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                  <div className="form-field">
                    <label className="form-label" htmlFor="batch-playlist-input">
                      {t("batchPlaylistLabel")}
                    </label>
                    <div className="input-with-btn">
                      <input
                        id="batch-playlist-input"
                        type="url"
                        className="form-input"
                        value={playlistUrl}
                        onChange={(e) => {
                          setPlaylistUrl(e.target.value);
                          if (playlistError) setPlaylistError(null);
                        }}
                        placeholder="https://www.youtube.com/playlist?list=..."
                      />
                      <button
                        type="button"
                        className="btn"
                        disabled={loadingPlaylist || (!playlistUrl.trim() && validUrls.length === 0)}
                        onClick={() => void handleLoadPlaylist()}
                      >
                        {loadingPlaylist ? (
                          <Loader2 size={13} className="spin" />
                        ) : (
                          <ListVideo size={13} />
                        )}
                        <span>{t("batchLoadPlaylist")}</span>
                      </button>
                    </div>
                    {playlistError && <span className="form-error">{playlistError}</span>}
                  </div>

                  <div className="form-field">
                    <label className="form-label" htmlFor="batch-wildcard-input">
                      {t("batchWildcardLabel")}
                    </label>
                    <div className="input-with-btn">
                      <input
                        id="batch-wildcard-input"
                        type="text"
                        className="form-input kv-mono"
                        value={wildcardTemplate}
                        onChange={(e) => {
                          setWildcardTemplate(e.target.value);
                          if (wildcardError) setWildcardError(null);
                        }}
                        placeholder="https://example.com/ep-[01-24].mp4"
                      />
                      <button
                        type="button"
                        className="btn"
                        disabled={!wildcardTemplate.trim()}
                        onClick={handleExpandWildcard}
                      >
                        <Sparkles size={13} />
                        <span>{t("batchExpandWildcard")}</span>
                      </button>
                    </div>
                    {wildcardError && <span className="form-error">{wildcardError}</span>}
                  </div>
                </div>
              )}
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
