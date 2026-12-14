import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  CheckSquare,
  Clock,
  Cpu,
  Download,
  File,
  FileText,
  Film,
  ListVideo,
  Loader2,
  Music,
  Square,
  Wrench,
} from "lucide-react";
import type {
  AppSettings,
  DownloadCategory,
  DownloadItem,
  IncomingBrowserDownload,
  Language,
  MediaFormatOption,
  MediaProbeResult,
  PlaylistEntry,
  ProbeUrlResult,
  ThemeMode,
} from "../types";
import { getTranslator, normalizeLanguage } from "../i18n";
import {
  extractFilenameFromUrl,
  formatBytes,
  isLikelyPlaylistUrl,
  isMediaPlatformUrl,
  normalizeCategory,
} from "../lib/format";
import {
  addDownload,
  closeCurrentWindow,
  findDuplicateDownload,
  getPendingPrompt,
  getSettings,
  installFfmpegLocal,
  openProgressWindow,
  pickDirectory,
  probeMediaInfo,
  probePlaylist,
  probeUrl,
  removePendingPrompt,
  setCurrentWindowSize,
  setCurrentWindowTitle,
  setDownloadSpeedLimit,
} from "../lib/tauri";

interface StandaloneConfirmWindowProps {
  promptId: string;
}

const IDM_CATEGORY_OPTIONS: { value: DownloadCategory; label: string }[] = [
  { value: "Other", label: "General" },
  { value: "Archives", label: "Compressed" },
  { value: "Documents", label: "Documents" },
  { value: "Audio", label: "Music" },
  { value: "Programs", label: "Programs" },
  { value: "Videos", label: "Video" },
];

const CONNECTION_OPTIONS = [1, 2, 4, 8, 16, 32] as const;

function formatVideoDuration(secs: number | null | undefined): string | null {
  if (!secs || !Number.isFinite(secs) || secs <= 0) return null;
  const total = Math.floor(secs);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) {
    return `${h}:${m.toString().padStart(2, "0")}:${s.toString().padStart(2, "0")}`;
  }
  return `${m}:${s.toString().padStart(2, "0")}`;
}

function getFileExtension(name: string): string {
  const clean = name.trim();
  const dot = clean.lastIndexOf(".");
  if (dot <= 0 || dot === clean.length - 1) return "";
  const ext = clean.slice(dot + 1).toUpperCase();
  return ext.length <= 6 ? ext : "";
}

function isPlaceholderFilename(name: string | null | undefined): boolean {
  const n = (name || "").trim().toLowerCase();
  return !n || n === "download" || n === "download.bin" || n === "uc" || n === "file";
}

function renderPreviewIcon(cat: DownloadCategory): React.ReactNode {
  switch (cat) {
    case "Archives":
      return <Archive size={36} strokeWidth={1.7} />;
    case "Videos":
      return <Film size={36} strokeWidth={1.7} />;
    case "Audio":
      return <Music size={36} strokeWidth={1.7} />;
    case "Programs":
      return <Cpu size={36} strokeWidth={1.7} />;
    case "Documents":
      return <FileText size={36} strokeWidth={1.7} />;
    default:
      return <File size={36} strokeWidth={1.7} />;
  }
}

export const StandaloneConfirmWindow: React.FC<StandaloneConfirmWindowProps> = ({
  promptId,
}) => {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [prompt, setPrompt] = useState<IncomingBrowserDownload | null>(null);
  const [filename, setFilename] = useState("");
  const [saveDir, setSaveDir] = useState("");
  const [category, setCategory] = useState<DownloadCategory>("Other");
  const [description, setDescription] = useState("");
  const [connections, setConnections] = useState<number>(8);
  const [speedLimitKbps, setSpeedLimitKbps] = useState<number>(0);

  const [probing, setProbing] = useState(false);
  const [probe, setProbe] = useState<ProbeUrlResult | null>(null);
  const [duplicateItem, setDuplicateItem] = useState<DownloadItem | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // XGetter-class Media Picker state (ONLY active for media platform URLs)
  const [mediaProbing, setMediaProbing] = useState(false);
  const [mediaProbe, setMediaProbe] = useState<MediaProbeResult | null>(null);
  const [selectedFormatId, setSelectedFormatId] = useState<string>("");
  const [subtitleLang, setSubtitleLang] = useState<string>("");
  const [trimStart, setTrimStart] = useState<string>("");
  const [trimEnd, setTrimEnd] = useState<string>("");
  const [ffmpegAvailable, setFfmpegAvailable] = useState<boolean>(true);
  const [installingFfmpeg, setInstallingFfmpeg] = useState<boolean>(false);

  // Playlist batch state
  const [playlistOpen, setPlaylistOpen] = useState(false);
  const [playlistLoading, setPlaylistLoading] = useState(false);
  const [playlistEntries, setPlaylistEntries] = useState<PlaylistEntry[]>([]);
  const [selectedPlaylistUrls, setSelectedPlaylistUrls] = useState<Set<string>>(
    new Set()
  );

  const userEditedNameRef = useRef(false);

  const language: Language = normalizeLanguage(settings?.language);
  const theme: ThemeMode = settings?.theme === "dark" ? "dark" : "light";
  const t = useMemo(() => getTranslator(language), [language]);

  const isMediaUrl = useMemo(
    () => (prompt ? prompt.isMedia || isMediaPlatformUrl(prompt.url) : false),
    [prompt]
  );

  const selectedFormat: MediaFormatOption | null = useMemo(() => {
    if (!mediaProbe || !selectedFormatId) return null;
    return mediaProbe.formats.find((f) => f.formatId === selectedFormatId) ?? null;
  }, [mediaProbe, selectedFormatId]);

  useEffect(() => {
    const root = document.documentElement;
    root.setAttribute("data-theme", theme);
    root.classList.toggle("dark", theme === "dark");
  }, [theme]);

  useEffect(() => {
    void setCurrentWindowTitle("Download File Info — HDM");
  }, []);

  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const [loadedSettings, loadedPrompt] = await Promise.all([
          getSettings(),
          getPendingPrompt(promptId),
        ]);
        if (!alive) return;
        setSettings(loadedSettings);
        setPrompt(loadedPrompt);
        setSaveDir(loadedSettings.defaultSaveDir || "");
        setConnections(loadedSettings.defaultConnections || 8);

        void findDuplicateDownload(loadedPrompt.url)
          .then((dup) => {
            if (alive) setDuplicateItem(dup);
          })
          .catch(() => {});

        const fallbackName =
          (loadedPrompt.filename || "").trim() ||
          extractFilenameFromUrl(loadedPrompt.url);
        setFilename(fallbackName);

        const mediaTarget =
          loadedPrompt.isMedia || isMediaPlatformUrl(loadedPrompt.url);
        setCategory(mediaTarget ? "Videos" : "Other");

        if (mediaTarget) {
          void setCurrentWindowSize(560, 475);
          setMediaProbing(true);
          void probeMediaInfo(
            loadedPrompt.url,
            loadedSettings.cookieSource || undefined
          )
            .then((info) => {
              if (!alive) return;
              setMediaProbe(info);
              setFfmpegAvailable(info.ffmpegAvailable);
              if (info.formats.length > 0) {
                setSelectedFormatId(info.formats[0].formatId);
              }
              if (info.title && !userEditedNameRef.current) {
                const ext = info.formats[0]?.ext || "mp4";
                const cleanTitle = info.title.replace(/[<>:"/\\|?*]/g, "_").trim();
                if (cleanTitle) setFilename(`${cleanTitle}.${ext}`);
              }
            })
            .catch(() => {
              // Non-fatal: user can still click Start Download immediately
            })
            .finally(() => {
              if (alive) setMediaProbing(false);
            });
        } else {
          setProbing(true);
          try {
            const res = await probeUrl(
              loadedPrompt.url,
              loadedPrompt.headers ?? undefined
            );
            if (!alive) return;
            setProbe(res);
            if (
              res.filename &&
              !userEditedNameRef.current &&
              (isPlaceholderFilename(loadedPrompt.filename) ||
                res.filename !== fallbackName)
            ) {
              setFilename(res.filename);
            }
            setCategory(normalizeCategory(res.category));
          } catch {
            // Probe failure is non-fatal
          } finally {
            if (alive) setProbing(false);
          }
        }
      } catch (err) {
        if (!alive) return;
        setError(err instanceof Error ? err.message : String(err));
      }
    })();

    return () => {
      alive = false;
    };
  }, [promptId]);

  const handleCancel = useCallback(async () => {
    try {
      await removePendingPrompt(promptId);
    } catch {
      // Ignore cleanup errors
    }
    await closeCurrentWindow();
  }, [promptId]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void handleCancel();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleCancel]);

  const handleBrowse = async () => {
    const picked = await pickDirectory(saveDir || undefined);
    if (picked) setSaveDir(picked);
  };

  const handleInstallFfmpeg = async () => {
    setInstallingFfmpeg(true);
    setError(null);
    try {
      await installFfmpegLocal();
      setFfmpegAvailable(true);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setInstallingFfmpeg(false);
    }
  };

  const handleOpenPlaylist = async () => {
    if (!prompt) return;
    setPlaylistOpen(true);
    setPlaylistLoading(true);
    setError(null);
    void setCurrentWindowSize(560, 545);
    try {
      const entries = await probePlaylist(
        prompt.url,
        settings?.cookieSource || undefined
      );
      setPlaylistEntries(entries);
      setSelectedPlaylistUrls(new Set(entries.map((e) => e.url)));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setPlaylistLoading(false);
    }
  };

  const togglePlaylistEntry = (url: string) => {
    setSelectedPlaylistUrls((prev) => {
      const next = new Set(prev);
      if (next.has(url)) next.delete(url);
      else next.add(url);
      return next;
    });
  };

  const handleQueuePlaylist = async () => {
    const chosen = playlistEntries.filter((e) => selectedPlaylistUrls.has(e.url));
    if (chosen.length === 0) return;
    setSubmitting(true);
    setError(null);
    try {
      const isAudio = Boolean(selectedFormat?.audioOnly);
      for (const entry of chosen) {
        await addDownload({
          url: entry.url,
          filename: entry.title
            ? `${entry.title}.${selectedFormat?.ext || "mp4"}`
            : undefined,
          saveDir: saveDir.trim() || undefined,
          connections,
          category: isAudio ? "Audio" : category,
          useYtdlp: true,
          mediaFormatId: selectedFormatId || undefined,
          audioOnly: isAudio || undefined,
          audioFormat: isAudio ? selectedFormat?.ext : undefined,
          subtitleLang: subtitleLang || undefined,
          cookieSource: settings?.cookieSource || undefined,
        });
      }
      await removePendingPrompt(promptId);
      await closeCurrentWindow();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setSubmitting(false);
    }
  };

  const handleConfirm = async (startPaused: boolean) => {
    if (!prompt) return;
    setSubmitting(true);
    setError(null);
    try {
      const isAudio = Boolean(selectedFormat?.audioOnly);
      const created = await addDownload({
        url: prompt.url,
        filename: filename.trim() || undefined,
        saveDir: saveDir.trim() || undefined,
        connections,
        category: isAudio ? "Audio" : category,
        useYtdlp: isMediaUrl,
        headers: prompt.headers ?? undefined,
        startPaused,
        mediaFormatId: isMediaUrl && selectedFormatId ? selectedFormatId : undefined,
        audioOnly: isMediaUrl && isAudio ? true : undefined,
        audioFormat: isMediaUrl && isAudio ? selectedFormat?.ext : undefined,
        subtitleLang: isMediaUrl && subtitleLang ? subtitleLang : undefined,
        trimStart: isMediaUrl && trimStart.trim() ? trimStart.trim() : undefined,
        trimEnd: isMediaUrl && trimEnd.trim() ? trimEnd.trim() : undefined,
        cookieSource:
          isMediaUrl && settings?.cookieSource ? settings.cookieSource : undefined,
      });

      if (speedLimitKbps > 0) {
        try {
          await setDownloadSpeedLimit(created.id, Math.floor(speedLimitKbps));
        } catch {
          // Non-fatal
        }
      }

      if (!startPaused) {
        await openProgressWindow(created.id);
      }
      await removePendingPrompt(promptId);
      await closeCurrentWindow();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setSubmitting(false);
    }
  };

  const showFfmpegWarning =
    isMediaUrl &&
    !ffmpegAvailable &&
    Boolean(
      selectedFormat?.needsFfmpeg ||
        trimStart.trim() ||
        trimEnd.trim() ||
        subtitleLang
    );

  const showPlaylistButton =
    isMediaUrl &&
    !playlistOpen &&
    Boolean(
      mediaProbe?.isPlaylist || (prompt && isLikelyPlaylistUrl(prompt.url))
    );

  const fileExt = getFileExtension(filename) || (isMediaUrl ? "MP4" : "FILE");
  const isProbingAny = probing || mediaProbing;
  const previewSizeText = isMediaUrl
    ? selectedFormat?.filesize
      ? formatBytes(selectedFormat.filesize)
      : mediaProbing
        ? "Probing…"
        : "Media"
    : probe?.totalSize
      ? formatBytes(probe.totalSize)
      : probing
        ? "Probing…"
        : "Unknown";

  const previewResumable = isMediaUrl
    ? selectedFormat?.hasDirectUrl ?? true
    : probe?.resumable ?? null;

  return (
    <div className="idm-standalone-win">
      <div className="idm-standalone-body">
        {!prompt && !error ? (
          <div className="idm-standalone-loading">
            <Loader2 size={16} className="spin" />
            <span>Loading download info…</span>
          </div>
        ) : (
          <div className="idm-confirm-grid">
            {/* Left Column: Classic IDM Fields */}
            <div className="idm-confirm-left">
              {duplicateItem && (
                <div className="idm-dup-notice" title={duplicateItem.filename}>
                  Already in list: <strong>{duplicateItem.filename}</strong> (
                  {duplicateItem.status})
                </div>
              )}

              <div className="idm-confirm-field">
                <label className="idm-confirm-flabel">URL</label>
                <div className="idm-prog-url" title={prompt?.url ?? ""}>
                  {prompt?.url ?? "—"}
                </div>
              </div>

              <div className="idm-confirm-field">
                <label className="idm-confirm-flabel" htmlFor="sc-category">
                  Category
                </label>
                <select
                  id="sc-category"
                  className="idm-standalone-input"
                  value={category}
                  onChange={(e) => setCategory(e.target.value as DownloadCategory)}
                >
                  {IDM_CATEGORY_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>

              <div className="idm-confirm-field">
                <label className="idm-confirm-flabel" htmlFor="sc-filename">
                  File
                </label>
                <input
                  id="sc-filename"
                  type="text"
                  className="idm-standalone-input"
                  value={filename}
                  onChange={(e) => {
                    userEditedNameRef.current = true;
                    setFilename(e.target.value);
                  }}
                />
              </div>

              <div className="idm-confirm-field">
                <label className="idm-confirm-flabel" htmlFor="sc-savedir">
                  Save As
                </label>
                <div className="input-with-btn">
                  <input
                    id="sc-savedir"
                    type="text"
                    className="idm-standalone-input"
                    value={saveDir}
                    onChange={(e) => setSaveDir(e.target.value)}
                  />
                  <button
                    type="button"
                    className="idm-mini-btn"
                    onClick={handleBrowse}
                    title={t("browse")}
                  >
                    …
                  </button>
                </div>
              </div>

              <div className="idm-confirm-field">
                <label className="idm-confirm-flabel" htmlFor="sc-desc">
                  Description
                </label>
                <input
                  id="sc-desc"
                  type="text"
                  className="idm-standalone-input"
                  value={description}
                  onChange={(e) => setDescription(e.target.value)}
                  placeholder="Optional note…"
                />
              </div>

              {/* Compact 1-Line Connections & Speed Limit Row */}
              <div className="idm-confirm-field">
                <span className="idm-confirm-flabel">Options</span>
                <div className="idm-confirm-opts-row">
                  <label className="idm-opt-inline">
                    <span>Connections</span>
                    <select
                      className="idm-standalone-input idm-opt-select tnum"
                      value={connections}
                      onChange={(e) => setConnections(Number(e.target.value))}
                    >
                      {CONNECTION_OPTIONS.map((n) => (
                        <option key={n} value={n}>
                          {n}
                        </option>
                      ))}
                    </select>
                  </label>

                  <label className="idm-opt-inline">
                    <span>Limit</span>
                    <input
                      type="number"
                      min={0}
                      step={64}
                      className="idm-standalone-input idm-opt-limit tnum"
                      value={speedLimitKbps}
                      onChange={(e) =>
                        setSpeedLimitKbps(Math.max(0, Number(e.target.value) || 0))
                      }
                      title="0 = Unlimited"
                    />
                    <span className="idm-opt-unit">KB/s</span>
                  </label>
                </div>
              </div>

              {/* XGetter-Class Smart Media Options (ONLY shown for media platform URLs) */}
              {isMediaUrl && (
                <div className="idm-confirm-media-block">
                  {mediaProbe &&
                    (mediaProbe.uploader ||
                      formatVideoDuration(mediaProbe.durationSecs)) && (
                      <div className="idm-media-meta-strip tnum">
                        {mediaProbe.uploader && (
                          <span className="idm-media-uploader">
                            {mediaProbe.uploader}
                          </span>
                        )}
                        {mediaProbe.uploader &&
                          formatVideoDuration(mediaProbe.durationSecs) && (
                            <span>·</span>
                          )}
                        {formatVideoDuration(mediaProbe.durationSecs) && (
                          <span>{formatVideoDuration(mediaProbe.durationSecs)}</span>
                        )}
                      </div>
                    )}

                  <div className="idm-confirm-row-2">
                    <div className="idm-confirm-row">
                      <label className="idm-confirm-label" htmlFor="sc-quality">
                        Quality
                      </label>
                      <select
                        id="sc-quality"
                        className="idm-standalone-input"
                        value={selectedFormatId}
                        onChange={(e) => {
                          const nextId = e.target.value;
                          setSelectedFormatId(nextId);
                          const fmt = mediaProbe?.formats.find(
                            (f) => f.formatId === nextId
                          );
                          if (fmt) {
                            setCategory(fmt.audioOnly ? "Audio" : "Videos");
                            if (mediaProbe?.title && !userEditedNameRef.current) {
                              const clean = mediaProbe.title
                                .replace(/[<>:"/\\|?*]/g, "_")
                                .trim();
                              if (clean) setFilename(`${clean}.${fmt.ext}`);
                            }
                          }
                        }}
                      >
                        {mediaProbe && mediaProbe.formats.length > 0 ? (
                          mediaProbe.formats.map((f) => (
                            <option key={f.formatId} value={f.formatId}>
                              {f.label}
                              {f.filesize ? ` (${formatBytes(f.filesize)})` : ""}
                            </option>
                          ))
                        ) : (
                          <option value="">
                            {mediaProbing
                              ? "Best MP4 (8 conn) — Probing…"
                              : "Best MP4 (8 conn)"}
                          </option>
                        )}
                      </select>
                    </div>

                    <div className="idm-confirm-row">
                      <label className="idm-confirm-label" htmlFor="sc-subtitle">
                        Subtitles
                      </label>
                      <select
                        id="sc-subtitle"
                        className="idm-standalone-input"
                        value={subtitleLang}
                        onChange={(e) => setSubtitleLang(e.target.value)}
                      >
                        <option value="">None</option>
                        {mediaProbe?.subtitles.map((s) => (
                          <option key={s.lang} value={s.lang}>
                            {s.label}
                          </option>
                        ))}
                      </select>
                    </div>
                  </div>

                  <div className="idm-media-inline-row">
                    <div className="idm-trim-group">
                      <span className="idm-confirm-label">Trim</span>
                      <input
                        type="text"
                        className="idm-standalone-input idm-trim-input tnum"
                        value={trimStart}
                        onChange={(e) => setTrimStart(e.target.value)}
                        placeholder="00:00"
                        aria-label="Trim start"
                      />
                      <span className="idm-trim-sep">–</span>
                      <input
                        type="text"
                        className="idm-standalone-input idm-trim-input tnum"
                        value={trimEnd}
                        onChange={(e) => setTrimEnd(e.target.value)}
                        placeholder="00:00"
                        aria-label="Trim end"
                      />
                    </div>

                    {showPlaylistButton && (
                      <button
                        type="button"
                        className="idm-mini-btn"
                        onClick={() => void handleOpenPlaylist()}
                      >
                        <ListVideo size={13} />
                        <span>
                          Playlist
                          {mediaProbe && mediaProbe.playlistCount > 0
                            ? ` (${mediaProbe.playlistCount})`
                            : ""}
                          …
                        </span>
                      </button>
                    )}
                  </div>

                  {showFfmpegWarning && (
                    <div className="idm-ffmpeg-inline">
                      <span>FFmpeg required for HD muxing / MP3 / Trim.</span>
                      <button
                        type="button"
                        className="idm-mini-btn primary"
                        disabled={installingFfmpeg}
                        onClick={() => void handleInstallFfmpeg()}
                      >
                        {installingFfmpeg ? (
                          <>
                            <Loader2 size={12} className="spin" /> Installing…
                          </>
                        ) : (
                          <>
                            <Wrench size={12} /> Install FFmpeg
                          </>
                        )}
                      </button>
                    </div>
                  )}

                  {playlistOpen && (
                    <div className="idm-playlist-box">
                      <div className="idm-playlist-head">
                        <span className="idm-confirm-label tnum">
                          Playlist ({selectedPlaylistUrls.size}/{playlistEntries.length})
                        </span>
                        <div className="idm-standalone-footer-right">
                          <button
                            type="button"
                            className="idm-mini-btn"
                            onClick={() =>
                              setSelectedPlaylistUrls(
                                new Set(playlistEntries.map((e) => e.url))
                              )
                            }
                          >
                            All
                          </button>
                          <button
                            type="button"
                            className="idm-mini-btn"
                            onClick={() => setSelectedPlaylistUrls(new Set())}
                          >
                            Clear
                          </button>
                        </div>
                      </div>
                      {playlistLoading ? (
                        <div className="idm-standalone-loading" style={{ padding: 10 }}>
                          <Loader2 size={14} className="spin" />
                          <span>Loading playlist…</span>
                        </div>
                      ) : (
                        <div className="idm-playlist-scroll">
                          {playlistEntries.map((entry) => {
                            const checked = selectedPlaylistUrls.has(entry.url);
                            return (
                              <button
                                key={entry.url}
                                type="button"
                                className={`idm-playlist-row ${checked ? "selected" : ""}`}
                                onClick={() => togglePlaylistEntry(entry.url)}
                              >
                                {checked ? (
                                  <CheckSquare size={14} />
                                ) : (
                                  <Square size={14} />
                                )}
                                <span className="tnum">{entry.index}.</span>
                                <span className="idm-playlist-title">
                                  {entry.title}
                                </span>
                              </button>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              )}

              {error && <div className="dl-error-banner">{error}</div>}
            </div>

            {/* Right Column: Classic 110px IDM File Type Icon + Size + Resume Preview */}
            <aside className="idm-confirm-preview" aria-label="File summary">
              <div className={`idm-preview-icon cat-${category}`}>
                {renderPreviewIcon(category)}
              </div>
              <span className="idm-preview-ext">{fileExt}</span>
              <div className="idm-preview-size tnum">
                {isProbingAny && <Loader2 size={12} className="spin" />}
                <span>{previewSizeText}</span>
              </div>
              {previewResumable !== null && (
                <span
                  className={`idm-preview-resume ${
                    previewResumable ? "yes" : "no"
                  }`}
                >
                  {previewResumable ? "Resume: Yes" : "Single-stream"}
                </span>
              )}
            </aside>
          </div>
        )}
      </div>

      {/* Bottom Bar: 1:1 IDM */}
      <div className="idm-standalone-footer">
        <button
          type="button"
          className="idm-mini-btn"
          disabled={submitting || !prompt}
          onClick={() => void handleConfirm(true)}
        >
          <Clock size={13} /> Download Later
        </button>
        <div className="idm-standalone-footer-right">
          {playlistOpen && playlistEntries.length > 0 ? (
            <button
              type="button"
              className="idm-mini-btn primary tnum"
              disabled={submitting || selectedPlaylistUrls.size === 0}
              onClick={() => void handleQueuePlaylist()}
            >
              <Download size={13} /> Queue ({selectedPlaylistUrls.size})
            </button>
          ) : (
            <button
              type="button"
              className="idm-mini-btn primary"
              disabled={submitting || !prompt}
              onClick={() => void handleConfirm(false)}
            >
              <Download size={13} /> {t("startDownload")}
            </button>
          )}
          <button
            type="button"
            className="idm-mini-btn"
            disabled={submitting}
            onClick={() => void handleCancel()}
          >
            {t("cancel")}
          </button>
        </div>
      </div>
    </div>
  );
};
