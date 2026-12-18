import React, { useEffect, useMemo, useState } from "react";
import { CheckSquare, Download, Globe, Search, Square, X } from "lucide-react";
import type { AddDownloadRequest, GrabbedResource } from "../types";
import type { TranslationKey } from "../i18n";
import { isValidHttpUrl } from "../lib/format";
import { scanSiteGrabber } from "../lib/tauri";

interface SiteGrabberModalProps {
  open: boolean;
  defaultSaveDir: string;
  defaultConnections: number;
  onClose: () => void;
  onQueueSelected: (requests: AddDownloadRequest[]) => Promise<void>;
  t: (key: TranslationKey) => string;
}

type PresetId = "all" | "videos" | "archives" | "documents" | "images" | "custom";

const PRESET_EXTS: Record<Exclude<PresetId, "all" | "custom">, string[]> = {
  videos: ["mp4", "mkv", "webm", "mov", "avi", "m3u8", "mpd"],
  archives: ["zip", "rar", "7z", "tar", "gz", "xz", "iso"],
  documents: ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "epub", "txt"],
  images: ["png", "jpg", "jpeg", "webp", "gif", "svg", "avif"],
};

export const SiteGrabberModal: React.FC<SiteGrabberModalProps> = ({
  open,
  defaultSaveDir,
  defaultConnections,
  onClose,
  onQueueSelected,
  t,
}) => {
  const [url, setUrl] = useState("");
  const [depth, setDepth] = useState<number>(1);
  const [preset, setPreset] = useState<PresetId>("all");
  const [customExts, setCustomExts] = useState("");
  const [includePattern, setIncludePattern] = useState("");
  const [excludePattern, setExcludePattern] = useState("");
  const [sameHostOnly, setSameHostOnly] = useState(false);
  const [savedProjects, setSavedProjects] = useState<
    Array<{ name: string; url: string; depth: number; preset: PresetId; customExts: string; includePattern: string; excludePattern: string; sameHostOnly: boolean }>
  >(() => {
    try {
      const raw = localStorage.getItem("hdm.grabberProjects");
      return raw ? JSON.parse(raw) : [];
    } catch {
      return [];
    }
  });
  const [scanning, setScanning] = useState(false);
  const [queueing, setQueueing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [resources, setResources] = useState<GrabbedResource[]>([]);
  const [selectedUrls, setSelectedUrls] = useState<Set<string>>(new Set());

  useEffect(() => {
    if (open) {
      setError(null);
      setScanning(false);
      setQueueing(false);
    }
  }, [open]);

  const effectiveExtensions = useMemo(() => {
    if (preset === "all") return [];
    if (preset === "custom") {
      return customExts
        .split(/[,\s]+/)
        .map((s) => s.trim().toLowerCase().replace(/^\./, ""))
        .filter(Boolean);
    }
    return PRESET_EXTS[preset];
  }, [preset, customExts]);

  if (!open) return null;

  const handleScan = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!isValidHttpUrl(url)) {
      setError(t("invalidUrlError"));
      return;
    }
    setError(null);
    setScanning(true);
    try {
      const found = await scanSiteGrabber({
        url: url.trim(),
        depth,
        extensions: effectiveExtensions,
        maxItems: 250,
        includePattern: includePattern.trim() || undefined,
        excludePattern: excludePattern.trim() || undefined,
        sameHostOnly,
      });
      setResources(found);
      setSelectedUrls(new Set(found.map((r) => r.url)));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setResources([]);
      setSelectedUrls(new Set());
    } finally {
      setScanning(false);
    }
  };

  const toggleOne = (targetUrl: string) => {
    setSelectedUrls((prev) => {
      const next = new Set(prev);
      if (next.has(targetUrl)) next.delete(targetUrl);
      else next.add(targetUrl);
      return next;
    });
  };

  const handleQueue = async () => {
    const picked = resources.filter((r) => selectedUrls.has(r.url));
    if (picked.length === 0) return;
    setQueueing(true);
    try {
      const requests: AddDownloadRequest[] = picked.map((r) => ({
        url: r.url,
        filename: r.filename || undefined,
        saveDir: defaultSaveDir || undefined,
        connections: defaultConnections,
      }));
      await onQueueSelected(requests);
      onClose();
    } finally {
      setQueueing(false);
    }
  };

  const presets: { id: PresetId; label: string }[] = [
    { id: "all", label: t("grabberFilterAll") },
    { id: "videos", label: t("catVideos") },
    { id: "archives", label: t("catArchives") },
    { id: "documents", label: t("catDocuments") },
    { id: "images", label: t("grabberFilterImages") },
    { id: "custom", label: t("grabberFilterCustom") },
  ];

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        className="modal-panel modal-wide"
        role="dialog"
        aria-modal="true"
        aria-labelledby="grabber-modal-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="grabber-modal-title" className="modal-title">
            <Globe size={18} />
            <span>{t("grabberModalTitle")}</span>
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

        <div className="modal-body">
          <form onSubmit={handleScan} className="grabber-form">
            <div className="form-field">
              <label className="form-label" htmlFor="grabber-url">
                {t("urlLabel")}
              </label>
              <div className="input-with-btn">
                <input
                  id="grabber-url"
                  type="url"
                  className="form-input"
                  value={url}
                  onChange={(e) => {
                    setUrl(e.target.value);
                    if (error) setError(null);
                  }}
                  placeholder={t("grabberUrlPlaceholder")}
                  autoFocus
                  required
                />
                <button type="submit" className="btn btn-primary" disabled={scanning}>
                  <Search size={15} />
                  <span>{scanning ? t("grabberScanning") : t("grabberScan")}</span>
                </button>
              </div>
              {error && <span className="form-error">{error}</span>}
            </div>

            <div className="form-row-2">
              <div className="form-field">
                <label className="form-label" htmlFor="grabber-depth">
                  {t("grabberDepthLabel")}
                </label>
                <select
                  id="grabber-depth"
                  className="form-select"
                  value={depth}
                  onChange={(e) => setDepth(Number(e.target.value))}
                >
                  <option value={1}>{t("grabberDepth1")}</option>
                  <option value={2}>{t("grabberDepth2")}</option>
                </select>
              </div>

              <div className="form-field">
                <span className="form-label">{t("grabberFilterLabel")}</span>
                <div className="chip-row">
                  {presets.map((p) => (
                    <button
                      key={p.id}
                      type="button"
                      className={`filter-chip ${preset === p.id ? "active" : ""}`}
                      onClick={() => setPreset(p.id)}
                    >
                      {p.label}
                    </button>
                  ))}
                </div>
              </div>
            </div>

            {preset === "custom" && (
              <div className="form-field">
                <input
                  type="text"
                  className="form-input kv-mono"
                  value={customExts}
                  onChange={(e) => setCustomExts(e.target.value)}
                  placeholder={t("grabberCustomExtPlaceholder")}
                />
              </div>
            )}

            <div className="form-row-2">
              <div className="form-field">
                <input
                  type="text"
                  className="form-input kv-mono"
                  value={includePattern}
                  onChange={(e) => setIncludePattern(e.target.value)}
                  placeholder={t("grabberIncludePlaceholder")}
                />
              </div>
              <div className="form-field">
                <input
                  type="text"
                  className="form-input kv-mono"
                  value={excludePattern}
                  onChange={(e) => setExcludePattern(e.target.value)}
                  placeholder={t("grabberExcludePlaceholder")}
                />
              </div>
            </div>

            <div className="input-with-btn" style={{ justifyContent: "space-between", alignItems: "center" }}>
              <label className="idm-check-row">
                <input
                  type="checkbox"
                  checked={sameHostOnly}
                  onChange={(e) => setSameHostOnly(e.target.checked)}
                />
                <span>{t("grabberSameHostOnly")}</span>
              </label>
              <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                {savedProjects.length > 0 && (
                  <select
                    className="form-select"
                    style={{ width: "auto", maxWidth: 160 }}
                    value=""
                    onChange={(e) => {
                      const p = savedProjects.find((x) => x.name === e.target.value);
                      if (!p) return;
                      setUrl(p.url);
                      setDepth(p.depth);
                      setPreset(p.preset);
                      setCustomExts(p.customExts);
                      setIncludePattern(p.includePattern);
                      setExcludePattern(p.excludePattern);
                      setSameHostOnly(p.sameHostOnly);
                    }}
                  >
                    <option value="">{t("grabberLoadProject")}</option>
                    {savedProjects.map((p) => (
                      <option key={p.name} value={p.name}>
                        {p.name}
                      </option>
                    ))}
                  </select>
                )}
                <button
                  type="button"
                  className="idm-mini-btn"
                  disabled={!url.trim()}
                  onClick={() => {
                    let hostName = url.trim();
                    try {
                      hostName = new URL(hostName).hostname;
                    } catch {
                      // keep raw
                    }
                    const next = [
                      {
                        name: `${hostName} (${preset})`,
                        url: url.trim(),
                        depth,
                        preset,
                        customExts,
                        includePattern,
                        excludePattern,
                        sameHostOnly,
                      },
                      ...savedProjects.filter((p) => p.url !== url.trim() || p.preset !== preset),
                    ].slice(0, 12);
                    setSavedProjects(next);
                    try {
                      localStorage.setItem("hdm.grabberProjects", JSON.stringify(next));
                    } catch {}
                  }}
                >
                  {t("grabberSaveProject")}
                </button>
              </div>
            </div>
          </form>

          {/* Discovered Results */}
          <div className="grabber-results-bar">
            <span className="mini-pill tnum">
              {resources.length} {t("grabberFoundCount")}
            </span>
            {resources.length > 0 && (
              <div className="toolbar-group">
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={() => setSelectedUrls(new Set(resources.map((r) => r.url)))}
                >
                  {t("grabberSelectAll")}
                </button>
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={() => setSelectedUrls(new Set())}
                >
                  {t("grabberDeselectAll")}
                </button>
              </div>
            )}
          </div>

          {resources.length === 0 ? (
            <div className="kv-card" style={{ textAlign: "center", padding: "22px 14px" }}>
              <span className="form-hint">{t("grabberEmptyResults")}</span>
            </div>
          ) : (
            <div className="grabber-list">
              {resources.map((res) => {
                const checked = selectedUrls.has(res.url);
                return (
                  <button
                    key={res.url}
                    type="button"
                    className={`grabber-row ${checked ? "selected" : ""}`}
                    onClick={() => toggleOne(res.url)}
                  >
                    <span className="grabber-check" aria-hidden="true">
                      {checked ? <CheckSquare size={16} /> : <Square size={16} />}
                    </span>
                    <div className="grabber-row-info">
                      <span className="grabber-row-name">{res.filename || res.url}</span>
                      <span className="grabber-row-url kv-mono">{res.url}</span>
                    </div>
                    <span className="mini-pill">
                      {res.extension ? `.${res.extension}` : res.resourceType}
                    </span>
                  </button>
                );
              })}
            </div>
          )}
        </div>

        <div className="modal-footer">
          <button type="button" className="btn" onClick={onClose}>
            {t("cancel")}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={selectedUrls.size === 0 || queueing}
            onClick={handleQueue}
          >
            <Download size={15} />
            <span className="tnum">
              {t("grabberQueueSelected")} ({selectedUrls.size})
            </span>
          </button>
        </div>
      </div>
    </div>
  );
};
