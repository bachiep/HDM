import React, { useEffect, useMemo, useState } from "react";
import {
  CheckSquare,
  ChevronDown,
  ChevronRight,
  FolderOpen,
  ListPlus,
  ListVideo,
  Loader2,
  Sparkles,
  Square,
  X,
} from "lucide-react";
import type {
  AddDownloadRequest,
  DownloadCategory,
  IncomingBatchLinks,
} from "../types";
import type { TranslationKey } from "../i18n";
import {
  categorizeFilename,
  extractFilenameFromUrl,
  isMediaPlatformUrl,
  isValidHttpUrl,
} from "../lib/format";
import { pickDirectory, probePlaylist } from "../lib/tauri";

interface BatchImportModalProps {
  open: boolean;
  initialText?: string;
  incomingBatch?: IncomingBatchLinks | null;
  defaultSaveDir: string;
  defaultConnections: number;
  onClose: () => void;
  onSubmitBatch: (requests: AddDownloadRequest[]) => Promise<void>;
  t: (key: TranslationKey) => string;
}

type BatchCatFilter = "All" | "Videos" | "Archives" | "Documents" | "Audio" | "Programs";

const BATCH_CAT_FILTERS: BatchCatFilter[] = [
  "All",
  "Videos",
  "Archives",
  "Documents",
  "Audio",
  "Programs",
];

export const BatchImportModal: React.FC<BatchImportModalProps> = ({
  open,
  initialText = "",
  incomingBatch = null,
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

  // IDMGetAll interactive checklist state (active when incomingBatch is provided)
  const [selectedBatchUrls, setSelectedBatchUrls] = useState<Set<string>>(new Set());
  const [catFilter, setCatFilter] = useState<BatchCatFilter>("All");
  const [extFilter, setExtFilter] = useState("");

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
      setCatFilter("All");
      setExtFilter("");
      if (incomingBatch && incomingBatch.links.length > 0) {
        setSelectedBatchUrls(new Set(incomingBatch.links.map((l) => l.url)));
      } else {
        setSelectedBatchUrls(new Set());
      }
    }
  }, [open, initialText, incomingBatch, defaultSaveDir, defaultConnections]);

  const isChecklistMode = Boolean(incomingBatch && incomingBatch.links.length > 0);

  const normalizedBatchLinks = useMemo(() => {
    if (!incomingBatch) return [];
    return incomingBatch.links.map((entry) => {
      const name = (entry.filename || "").trim() || extractFilenameFromUrl(entry.url);
      const cat: DownloadCategory = categorizeFilename(name);
      const dot = name.lastIndexOf(".");
      const ext = dot >= 0 ? name.slice(dot).toLowerCase() : "";
      return {
        ...entry,
        resolvedName: name,
        category: cat,
        ext,
      };
    });
  }, [incomingBatch]);

  const filteredBatchLinks = useMemo(() => {
    const extTokens = extFilter
      .split(/[\s,;]+/)
      .map((s) => s.trim().toLowerCase())
      .filter(Boolean)
      .map((s) => (s.startsWith(".") ? s : `.${s}`));

    return normalizedBatchLinks.filter((item) => {
      if (catFilter !== "All" && item.category !== catFilter) return false;
      if (extTokens.length > 0) {
        const lowerUrl = item.url.split(/[?#]/)[0].toLowerCase();
        const lowerName = item.resolvedName.toLowerCase();
        const matches = extTokens.some(
          (tok) => lowerName.endsWith(tok) || lowerUrl.endsWith(tok)
        );
        if (!matches) return false;
      }
      return true;
    });
  }, [normalizedBatchLinks, catFilter, extFilter]);

  const selectedVisibleCount = useMemo(
    () => filteredBatchLinks.filter((l) => selectedBatchUrls.has(l.url)).length,
    [filteredBatchLinks, selectedBatchUrls]
  );

  const toggleBatchUrl = (url: string) => {
    setSelectedBatchUrls((prev) => {
      const next = new Set(prev);
      if (next.has(url)) next.delete(url);
      else next.add(url);
      return next;
    });
  };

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

const CCTLD_SECOND_LEVELS = new Set([
  "co.uk", "org.uk", "ac.uk", "gov.uk", "com.vn", "net.vn", "org.vn", "edu.vn", "gov.vn",
  "com.au", "net.au", "org.au", "co.jp", "ne.jp", "or.jp", "ac.jp", "go.jp",
  "com.cn", "net.cn", "org.cn", "com.tw", "com.hk", "com.sg", "com.br", "com.mx",
  "co.kr", "or.kr", "co.in", "net.in", "org.in", "co.nz", "co.za", "com.tr", "com.my",
]);

const SHARED_HOSTING_SUFFIXES = new Set([
  "github.io", "githubusercontent.com", "pages.dev", "workers.dev", "vercel.app",
  "netlify.app", "herokuapp.com", "firebaseapp.com", "web.app", "appspot.com",
  "cloudfront.net", "amazonaws.com", "s3.amazonaws.com", "azurewebsites.net",
  "blob.core.windows.net", "storage.googleapis.com", "googleusercontent.com",
  "r2.dev", "fly.dev", "render.com", "onrender.com", "railway.app", "glitch.me",
  "replit.dev", "blogspot.com", "wordpress.com", "tumblr.com", "neocities.org",
]);

function getRegistrableDomain(hostname: string): string {
  const host = hostname.toLowerCase().replace(/\.$/, "");
  if (!host || host === "localhost" || /^[\d.:[\]]+$/.test(host)) return host;
  const parts = host.split(".").filter(Boolean);
  if (parts.length <= 2) return host;
  const last2 = `${parts[parts.length - 2]}.${parts[parts.length - 1]}`;
  if (SHARED_HOSTING_SUFFIXES.has(last2) || CCTLD_SECOND_LEVELS.has(last2)) {
    return parts.slice(-3).join(".");
  }
  return last2;
}

function buildSafeBatchHeaders(
  incomingBatch: IncomingBatchLinks | null | undefined,
  targetUrl: string
): Record<string, string> | undefined {
  const raw = incomingBatch?.headers;
  if (!raw || Object.keys(raw).length === 0) return undefined;
  let sameRoot = false;
  if (incomingBatch?.pageUrl) {
    try {
      const pageHost = new URL(incomingBatch.pageUrl).hostname;
      const targetHost = new URL(targetUrl).hostname;
      sameRoot =
        Boolean(pageHost) &&
        getRegistrableDomain(pageHost) === getRegistrableDomain(targetHost);
    } catch {
      sameRoot = false;
    }
  }
  const safe: Record<string, string> = {};
  for (const [k, v] of Object.entries(raw)) {
    if (!v) continue;
    const lc = k.toLowerCase();
    if (
      !sameRoot &&
      (lc === "cookie" ||
        lc === "cookie2" ||
        lc === "authorization" ||
        lc === "proxy-authorization")
    ) {
      continue;
    }
    if (!sameRoot && lc === "referer") {
      try {
        safe[k] = new URL(v).origin + "/";
      } catch {
        // omit invalid referer
      }
      continue;
    }
    safe[k] = v;
  }
  return Object.keys(safe).length > 0 ? safe : undefined;
}

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (isChecklistMode) {
      const picked = filteredBatchLinks.filter((l) => selectedBatchUrls.has(l.url));
      if (picked.length === 0) return;
      setSubmitting(true);
      try {
        const requests: AddDownloadRequest[] = picked.map((item) => ({
          url: item.url,
          filename: item.filename?.trim() || undefined,
          saveDir: saveDir.trim() || undefined,
          connections,
          headers: buildSafeBatchHeaders(incomingBatch, item.url),
          useYtdlp: isMediaPlatformUrl(item.url) ? true : undefined,
        }));
        await onSubmitBatch(requests);
        onClose();
      } finally {
        setSubmitting(false);
      }
      return;
    }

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
        className={`modal-panel ${isChecklistMode ? "modal-wide" : ""}`}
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
            {isChecklistMode ? (
              <>
                {(incomingBatch?.pageTitle || incomingBatch?.pageUrl) && (
                  <div className="kv-card" style={{ padding: "8px 10px" }}>
                    <span className="kv-label">{t("batchFromPage")}</span>
                    <span
                      className="kv-value kv-mono"
                      style={{
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                      }}
                      title={incomingBatch.pageUrl || incomingBatch.pageTitle || ""}
                    >
                      {incomingBatch.pageTitle || incomingBatch.pageUrl}
                    </span>
                  </div>
                )}

                <div className="chip-row">
                  {BATCH_CAT_FILTERS.map((cat) => (
                    <button
                      key={cat}
                      type="button"
                      className={`filter-chip ${catFilter === cat ? "active" : ""}`}
                      onClick={() => setCatFilter(cat)}
                    >
                      {cat === "All" ? t("grabberFilterAll") : cat}
                    </button>
                  ))}
                </div>

                <div className="grabber-results-bar">
                  <input
                    type="text"
                    className="form-input kv-mono"
                    style={{ maxWidth: 260, padding: "6px 10px" }}
                    value={extFilter}
                    onChange={(e) => setExtFilter(e.target.value)}
                    placeholder={t("batchFilterPlaceholder")}
                  />
                  <div className="toolbar-group">
                    <span className="mini-pill tnum">
                      {selectedVisibleCount} / {filteredBatchLinks.length}
                    </span>
                    <button
                      type="button"
                      className="bridge-copy-btn"
                      onClick={() =>
                        setSelectedBatchUrls(
                          new Set(filteredBatchLinks.map((l) => l.url))
                        )
                      }
                    >
                      {t("grabberSelectAll")}
                    </button>
                    <button
                      type="button"
                      className="bridge-copy-btn"
                      onClick={() => setSelectedBatchUrls(new Set())}
                    >
                      {t("grabberDeselectAll")}
                    </button>
                  </div>
                </div>

                <div className="grabber-list">
                  {filteredBatchLinks.map((item) => {
                    const checked = selectedBatchUrls.has(item.url);
                    return (
                      <button
                        key={item.url}
                        type="button"
                        className={`grabber-row ${checked ? "selected" : ""}`}
                        onClick={() => toggleBatchUrl(item.url)}
                      >
                        <span className="grabber-check" aria-hidden="true">
                          {checked ? <CheckSquare size={15} /> : <Square size={15} />}
                        </span>
                        <div className="grabber-row-info">
                          <span className="grabber-row-name">
                            {item.label || item.resolvedName}
                          </span>
                          <span className="grabber-row-url kv-mono">{item.url}</span>
                        </div>
                        <span className="mini-pill">{item.ext || item.category}</span>
                      </button>
                    );
                  })}
                </div>
              </>
            ) : (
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
            )}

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

            {!isChecklistMode && (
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
            )}
          </div>

          <div className="modal-footer">
            <button type="button" className="btn" onClick={onClose}>
              {t("cancel")}
            </button>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={
                submitting ||
                (isChecklistMode ? selectedVisibleCount === 0 : validUrls.length === 0)
              }
            >
              <ListPlus size={15} />
              <span className="tnum">
                {t("batchQueueAll")} (
                {isChecklistMode ? selectedVisibleCount : validUrls.length})
              </span>
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
