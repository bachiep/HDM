import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AlertTriangle,
  Archive,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  Clock,
  Download,
  ListVideo,
  Loader2,
  Square,
  Wrench,
} from "lucide-react";
import { FileTypeIcon } from "./HdmIcons";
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
  ZipPreviewResult,
} from "../types";
import type { TranslationKey } from "../i18n";
import { getTranslator, normalizeLanguage } from "../i18n";
import {
  categorizeFilename,
  extractFilenameFromUrl,
  formatBytes,
  isHtmlTrapFromMetadata,
  isLikelyPlaylistUrl,
  isMediaPlatformUrl,
  normalizeCategory,
} from "../lib/format";
import {
  addDownload,
  closeCurrentWindow,
  confirmPoolReady,
  findDuplicateDownload,
  getPendingPrompt,
  getSettings,
  installFfmpegLocal,
  isTauriRuntime,
  openProgressWindow,
  pickDirectory,
  previewZipUrl,
  probeMediaInfo,
  probePlaylist,
  probeUrl,
  removePendingPrompt,
  setCurrentWindowSize,
  setCurrentWindowTitle,
  setDownloadSpeedLimit,
} from "../lib/tauri";
const ZipPreviewModal = React.lazy(() =>
  import("./ZipPreviewModal").then((m) => ({ default: m.ZipPreviewModal }))
);

interface StandaloneConfirmWindowProps {
  promptId: string;
  isPoolMode?: boolean;
}

interface ConfirmPoolActivatePayload {
  targetLabel: string;
  promptId: string;
  payload: IncomingBrowserDownload;
  settings?: AppSettings | null;
}

const IDM_CATEGORY_KEYS: { value: DownloadCategory; labelKey: TranslationKey }[] = [
  { value: "Other", labelKey: "catOther" },
  { value: "Archives", labelKey: "catArchives" },
  { value: "Documents", labelKey: "catDocuments" },
  { value: "Audio", labelKey: "catAudio" },
  { value: "Programs", labelKey: "catPrograms" },
  { value: "Videos", labelKey: "catVideos" },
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
  return (
    !n ||
    n === "download" ||
    n === "download.bin" ||
    n === "uc" ||
    n === "file" ||
    n === "export"
  );
}

function computeCategorizedDir(
  baseDir: string,
  cat: DownloadCategory,
  autoCat: boolean,
  categoryDirs?: Record<string, string>
): string {
  const custom = categoryDirs?.[cat]?.trim();
  if (custom) return custom;
  const trimmed = baseDir.trim().replace(/[\\/]+$/, "");
  if (!trimmed) return "";
  if (!autoCat) return trimmed;
  const sep = trimmed.includes("\\") ? "\\" : "/";
  return `${trimmed}${sep}${cat}`;
}

export const StandaloneConfirmWindow: React.FC<StandaloneConfirmWindowProps> = ({
  promptId,
  isPoolMode = false,
}) => {
  const [activePromptId, setActivePromptId] = useState<string>(promptId);
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [prompt, setPrompt] = useState<IncomingBrowserDownload | null>(null);
  const [filename, setFilename] = useState("");
  const [saveDir, setSaveDir] = useState("");
  const [category, setCategory] = useState<DownloadCategory>("Other");
  const [description, setDescription] = useState("");
  const [connections, setConnections] = useState<number>(8);
  const [speedLimitKbps, setSpeedLimitKbps] = useState<number>(0);
  const [showAdvanced, setShowAdvanced] = useState(false);

  const [probing, setProbing] = useState(false);
  const [probe, setProbe] = useState<ProbeUrlResult | null>(null);
  const [duplicateItem, setDuplicateItem] = useState<DownloadItem | null>(null);
  const [submitting, setSubmitting] = useState(false);

  // ZIP preview state
  const [zipPreviewOpen, setZipPreviewOpen] = useState(false);
  const [zipPreviewLoading, setZipPreviewLoading] = useState(false);
  const [zipPreviewError, setZipPreviewError] = useState<string | null>(null);
  const [zipPreviewResult, setZipPreviewResult] = useState<ZipPreviewResult | null>(null);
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
  const userEditedDirRef = useRef(false);
  const hydrationGenRef = useRef(0);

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
    if (isPoolMode && !prompt) return;
    void setCurrentWindowTitle(`${t("confirmWindowTitle")} — HDM`);
  }, [isPoolMode, prompt, t]);

  const hydratePrompt = useCallback(
    (
      nextPromptId: string,
      loadedPrompt: IncomingBrowserDownload,
      loadedSettings: AppSettings | null,
      isMounted: () => boolean
    ) => {
      const gen = ++hydrationGenRef.current;

      // Reset all transient state & refs cleanly for pool reuse
      userEditedNameRef.current = false;
      userEditedDirRef.current = false;
      setActivePromptId(nextPromptId);
      setError(null);
      setSubmitting(false);
      setPlaylistOpen(false);
      setPlaylistLoading(false);
      setPlaylistEntries([]);
      setSelectedPlaylistUrls(new Set());
      setProbe(null);
      setMediaProbe(null);
      setSelectedFormatId("");
      setSubtitleLang("");
      setTrimStart("");
      setTrimEnd("");
      setDuplicateItem(null);
      setDescription("");
      setSpeedLimitKbps(0);
      setShowAdvanced(false);
      setProbing(false);
      setMediaProbing(false);

      const fallbackName =
        (loadedPrompt.filename || "").trim() ||
        extractFilenameFromUrl(loadedPrompt.url);
      setFilename(fallbackName);

      const mediaTarget =
        loadedPrompt.isMedia || isMediaPlatformUrl(loadedPrompt.url);
      const initialCategory: DownloadCategory = mediaTarget
        ? "Videos"
        : categorizeFilename(fallbackName);
      setCategory(initialCategory);

      if (loadedSettings) {
        setSettings(loadedSettings);
        setSaveDir(
          computeCategorizedDir(
            loadedSettings.defaultSaveDir || "",
            initialCategory,
            Boolean(loadedSettings.autoCategorize),
            loadedSettings.categoryDirs
          )
        );
        setConnections(loadedSettings.defaultConnections || 8);
      }

      setPrompt(loadedPrompt);

      void findDuplicateDownload(loadedPrompt.url)
        .then((dup) => {
          if (isMounted() && hydrationGenRef.current === gen) {
            setDuplicateItem(dup);
          }
        })
        .catch(() => {});

      const preKnownSize =
        loadedPrompt.fileSize && loadedPrompt.fileSize > 0
          ? loadedPrompt.fileSize
          : null;

      if (mediaTarget) {
        setMediaProbing(true);
        void probeMediaInfo(
          loadedPrompt.url,
          loadedSettings?.cookieSource || undefined
        )
          .then((info) => {
            if (!isMounted() || hydrationGenRef.current !== gen) return;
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
            if (isMounted() && hydrationGenRef.current === gen) {
              setMediaProbing(false);
            }
          });
      } else if (preKnownSize !== null && !isPlaceholderFilename(loadedPrompt.filename)) {
        // Zero-delay display: size & filename already captured from browser headers/downloadItem
        setProbing(false);
      } else {
        setProbing(true);
        void probeUrl(loadedPrompt.url, loadedPrompt.headers ?? undefined)
          .then((res) => {
            if (!isMounted() || hydrationGenRef.current !== gen) return;
            setProbe(res);
            const hasRealName = Boolean(res.filename && !isPlaceholderFilename(res.filename));
            if (hasRealName && !userEditedNameRef.current) {
              setFilename(res.filename);
            }
            const nextCat = normalizeCategory(res.category);
            if (hasRealName || nextCat !== "Other") {
              setCategory(nextCat);
              if (!userEditedDirRef.current && loadedSettings?.autoCategorize) {
                setSaveDir(
                  computeCategorizedDir(
                    loadedSettings.defaultSaveDir || "",
                    nextCat,
                    true,
                    loadedSettings.categoryDirs
                  )
                );
              }
            }
          })
          .catch(() => {
            // Probe failure is non-fatal
          })
          .finally(() => {
            if (isMounted() && hydrationGenRef.current === gen) {
              setProbing(false);
            }
          });
      }
    },
    []
  );

  useEffect(() => {
    let alive = true;
    const isMounted = () => alive;

    if (isPoolMode) {
      let unlisten: (() => void) | null = null;
      (async () => {
        try {
          const loadedSettings = await getSettings();
          if (!alive) return;
          setSettings(loadedSettings);
          setSaveDir(loadedSettings.defaultSaveDir || "");
          setConnections(loadedSettings.defaultConnections || 8);

          const currentLabel = isTauriRuntime() ? getCurrentWindow().label : "";

          if (isTauriRuntime()) {
            unlisten = await listen<ConfirmPoolActivatePayload>(
              "confirm-pool-activate",
              (event) => {
                if (!alive) return;
                const data = event.payload;
                if (!data || (currentLabel && data.targetLabel !== currentLabel)) {
                  return;
                }
                const nextSettings = data.settings ?? null;
                if (nextSettings) {
                  hydratePrompt(data.promptId, data.payload, nextSettings, isMounted);
                } else {
                  void getSettings()
                    .then((fresh) => {
                      if (alive) {
                        hydratePrompt(data.promptId, data.payload, fresh, isMounted);
                      }
                    })
                    .catch(() => {
                      if (alive) {
                        hydratePrompt(
                          data.promptId,
                          data.payload,
                          loadedSettings,
                          isMounted
                        );
                      }
                    });
                }
              }
            );
          }

          if (alive) {
            await confirmPoolReady();
          }
        } catch (err) {
          if (alive) {
            setError(err instanceof Error ? err.message : String(err));
          }
        }
      })();

      return () => {
        alive = false;
        unlisten?.();
      };
    }

    (async () => {
      try {
        const [loadedSettings, loadedPrompt] = await Promise.all([
          getSettings(),
          getPendingPrompt(promptId),
        ]);
        if (!alive) return;
        hydratePrompt(promptId, loadedPrompt, loadedSettings, isMounted);
      } catch (err) {
        if (!alive) return;
        setError(err instanceof Error ? err.message : String(err));
      }
    })();

    return () => {
      alive = false;
    };
  }, [isPoolMode, promptId, hydratePrompt]);

  const handleCancel = useCallback(async () => {
    if (activePromptId) {
      try {
        await removePendingPrompt(activePromptId);
      } catch {
        // Ignore cleanup errors
      }
    }
    await closeCurrentWindow();
  }, [activePromptId]);

  const handleConfirm = useCallback(
    async (startPaused: boolean) => {
      if (!prompt || submitting) return;
      setSubmitting(true);
      setError(null);
      try {
        const isAudio = Boolean(selectedFormat?.audioOnly);
        const effectiveFilename =
          !isMediaUrl && isPlaceholderFilename(filename) && !userEditedNameRef.current
            ? undefined
            : filename.trim() || undefined;
        const created = await addDownload({
          url: prompt.url,
          filename: effectiveFilename,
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
          // Adopt the download that already started in the background when this dialog opened.
          prefetchPromptId: !isMediaUrl && activePromptId ? activePromptId : undefined,
        });

        const tasks: Promise<unknown>[] = [];
        if (speedLimitKbps > 0) {
          tasks.push(
            setDownloadSpeedLimit(created.id, Math.floor(speedLimitKbps)).catch(() => {})
          );
        }
        if (!startPaused) {
          tasks.push(openProgressWindow(created.id));
        }
        if (activePromptId) {
          tasks.push(removePendingPrompt(activePromptId).catch(() => {}));
        }
        await Promise.all(tasks);
        await closeCurrentWindow();
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
        setSubmitting(false);
      }
    },
    [
      activePromptId,
      category,
      connections,
      filename,
      isMediaUrl,
      prompt,
      saveDir,
      selectedFormat,
      selectedFormatId,
      settings?.cookieSource,
      speedLimitKbps,
      submitting,
      subtitleLang,
      trimEnd,
      trimStart,
    ]
  );

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      if (e.key === "Escape") {
        e.preventDefault();
        void handleCancel();
        return;
      }
      if (e.key === "Enter" && !e.defaultPrevented && !submitting && prompt) {
        const active = document.activeElement as HTMLElement | null;
        const tag = active?.tagName;
        if (tag === "BUTTON" || tag === "SELECT" || tag === "TEXTAREA" || tag === "A") {
          return;
        }
        e.preventDefault();
        void handleConfirm(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleCancel, handleConfirm, prompt, submitting]);

  const handleBrowse = async () => {
    const picked = await pickDirectory(saveDir || undefined);
    if (picked) {
      userEditedDirRef.current = true;
      setSaveDir(picked);
    }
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
      if (activePromptId) {
        await removePendingPrompt(activePromptId);
      }
      await closeCurrentWindow();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setSubmitting(false);
    }
  };

  const handleOpenZipPreview = async () => {
    if (!prompt) return;
    setZipPreviewOpen(true);
    setZipPreviewLoading(true);
    setZipPreviewError(null);
    setZipPreviewResult(null);
    try {
      const res = await previewZipUrl(prompt.url, prompt.headers ?? null);
      setZipPreviewResult(res);
    } catch (err) {
      setZipPreviewError(err instanceof Error ? err.message : String(err));
    } finally {
      setZipPreviewLoading(false);
    }
  };

  const isZipTarget = useMemo(() => {
    const f = filename.trim().toLowerCase();
    const u = (prompt?.url ?? "").split(/[?#]/)[0].toLowerCase();
    return f.endsWith(".zip") || u.endsWith(".zip");
  }, [filename, prompt]);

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

  const preKnownSize =
    prompt?.fileSize && prompt.fileSize > 0 ? prompt.fileSize : null;
  const isPreCapturedHtmlTrap = prompt
    ? isHtmlTrapFromMetadata(prompt.url, prompt.filename, prompt.contentType)
    : false;
  const showHtmlWarning = Boolean(probe?.isHtmlWarning || isPreCapturedHtmlTrap);

  // Dynamically keep OS window height tightly fitted to visible IDM fields
  useEffect(() => {
    if (!prompt) return;
    const baseHeight = isMediaUrl ? 348 : 296;
    const computedHeight =
      baseHeight +
      (showAdvanced ? (isMediaUrl ? 112 : 68) : 0) +
      (playlistOpen ? 165 : 0) +
      (showHtmlWarning ? 42 : 0) +
      (duplicateItem ? 30 : 0) +
      (showFfmpegWarning ? 36 : 0) +
      (error ? 36 : 0);
    void setCurrentWindowSize(540, computedHeight);
  }, [
    prompt,
    isMediaUrl,
    showAdvanced,
    playlistOpen,
    showHtmlWarning,
    duplicateItem,
    showFfmpegWarning,
    error,
  ]);

  const fileExt = getFileExtension(filename) || (isMediaUrl ? "MP4" : "FILE");
  const isProbingAny = probing || mediaProbing;
  const previewSizeText = isMediaUrl
    ? selectedFormat?.filesize
      ? formatBytes(selectedFormat.filesize)
      : mediaProbing
        ? t("probingEllipsis")
        : t("mediaLabel")
    : probe?.totalSize
      ? formatBytes(probe.totalSize)
      : preKnownSize !== null
        ? formatBytes(preKnownSize)
        : probing
          ? t("probingEllipsis")
          : t("unknownLabel");

  const previewResumable = isMediaUrl
    ? selectedFormat?.hasDirectUrl ?? true
    : probe?.resumable ?? (preKnownSize !== null ? true : null);

  // Zero-idle-waste: keep hidden pre-warmed standby pool window completely blank
  // (no SVG/CSS infinite `.spin` animation burning GPU/CPU at 60 FPS in background).
  if (isPoolMode && !prompt && !error) {
    return null;
  }

  return (
    <div className="idm-standalone-win">
      <div className="idm-standalone-body">
        {!prompt && !error ? (
          <div className="idm-standalone-loading">
            <Loader2 size={16} className="spin" />
            <span>{t("loadingDownloadInfo")}</span>
          </div>
        ) : (
          <div className="idm-confirm-grid">
            {/* Left Column: Classic IDM Fields */}
            <div className="idm-confirm-left">
              {showHtmlWarning && (
                <div className="idm-html-warning-banner" role="alert">
                  <AlertTriangle size={14} />
                  <span>{t("htmlWarningBanner")}</span>
                </div>
              )}

              {duplicateItem && (
                <div className="idm-dup-notice" title={duplicateItem.filename}>
                  {t("alreadyInList")}: <strong>{duplicateItem.filename}</strong> (
                  {duplicateItem.status})
                </div>
              )}

              <div className="idm-confirm-field">
                <label className="idm-confirm-flabel">{t("fieldUrlShort")}</label>
                <div className="idm-prog-url" title={prompt?.url ?? ""}>
                  {prompt?.url ?? "—"}
                </div>
              </div>

              <div className="idm-confirm-field">
                <label className="idm-confirm-flabel" htmlFor="sc-category">
                  {t("fieldCategory")}
                </label>
                <select
                  id="sc-category"
                  className="idm-standalone-input"
                  value={category}
                  onChange={(e) => {
                    const nextCat = e.target.value as DownloadCategory;
                    setCategory(nextCat);
                    if (!userEditedDirRef.current && settings?.autoCategorize) {
                      setSaveDir(
                        computeCategorizedDir(
                          settings.defaultSaveDir || "",
                          nextCat,
                          true
                        )
                      );
                    }
                  }}
                >
                  {IDM_CATEGORY_KEYS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {t(opt.labelKey)}
                    </option>
                  ))}
                </select>
              </div>

              <div className="idm-confirm-field">
                <label className="idm-confirm-flabel" htmlFor="sc-filename">
                  {t("fieldFile")}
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
                  {t("fieldSaveAs")}
                </label>
                <div className="input-with-btn">
                  <input
                    id="sc-savedir"
                    type="text"
                    className="idm-standalone-input"
                    value={saveDir}
                    onChange={(e) => {
                      userEditedDirRef.current = true;
                      setSaveDir(e.target.value);
                    }}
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

              {/* Media Quality Row (ONLY shown for media platform URLs) */}
              {isMediaUrl && (
                <>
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

                  <div className="idm-confirm-field">
                    <label className="idm-confirm-flabel" htmlFor="sc-quality">
                      {t("optQuality")}
                    </label>
                    <div className="input-with-btn">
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
                            const nextCat: DownloadCategory = fmt.audioOnly ? "Audio" : "Videos";
                            setCategory(nextCat);
                            if (!userEditedDirRef.current && settings?.autoCategorize) {
                              setSaveDir(
                                computeCategorizedDir(
                                  settings.defaultSaveDir || "",
                                  nextCat,
                                  true
                                )
                              );
                            }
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
                              ? `${t("bestMp4Default")} — ${t("probingEllipsis")}`
                              : t("bestMp4Default")}
                          </option>
                        )}
                      </select>
                      {showPlaylistButton && (
                        <button
                          type="button"
                          className="idm-mini-btn"
                          onClick={() => void handleOpenPlaylist()}
                        >
                          <ListVideo size={13} />
                          <span>
                            {t("optPlaylist")}
                            {mediaProbe && mediaProbe.playlistCount > 0
                              ? ` (${mediaProbe.playlistCount})`
                              : ""}
                            …
                          </span>
                        </button>
                      )}
                    </div>
                  </div>
                </>
              )}

              {/* Subtle Collapsible Advanced Options Toggle */}
              <div className="idm-adv-row">
                <button
                  type="button"
                  className="idm-adv-toggle"
                  onClick={() => setShowAdvanced((v) => !v)}
                  aria-expanded={showAdvanced}
                >
                  {showAdvanced ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                  <span>{t("advancedOptions")}</span>
                </button>
              </div>

              {showAdvanced && (
                <div className="idm-adv-section">
                  <div className="idm-confirm-field">
                    <label className="idm-confirm-flabel" htmlFor="sc-desc">
                      {t("fieldDescription")}
                    </label>
                    <input
                      id="sc-desc"
                      type="text"
                      className="idm-standalone-input"
                      value={description}
                      onChange={(e) => setDescription(e.target.value)}
                      placeholder={t("descPlaceholder")}
                    />
                  </div>

                  <div className="idm-confirm-field">
                    <span className="idm-confirm-flabel">{t("fieldOptions")}</span>
                    <div className="idm-confirm-opts-row">
                      <label className="idm-opt-inline">
                        <span>{t("optConnections")}</span>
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
                        <span>{t("optLimit")}</span>
                        <input
                          type="number"
                          min={0}
                          step={64}
                          className="idm-standalone-input idm-opt-limit tnum"
                          value={speedLimitKbps}
                          onChange={(e) =>
                            setSpeedLimitKbps(Math.max(0, Number(e.target.value) || 0))
                          }
                          title={t("optLimitTooltip")}
                        />
                        <span className="idm-opt-unit">KB/s</span>
                      </label>
                    </div>
                  </div>

                  {isMediaUrl && (
                    <>
                      <div className="idm-confirm-field">
                        <label className="idm-confirm-flabel" htmlFor="sc-subtitle">
                          {t("optSubtitles")}
                        </label>
                        <select
                          id="sc-subtitle"
                          className="idm-standalone-input"
                          value={subtitleLang}
                          onChange={(e) => setSubtitleLang(e.target.value)}
                        >
                          <option value="">{t("optNone")}</option>
                          {mediaProbe?.subtitles.map((s) => (
                            <option key={s.lang} value={s.lang}>
                              {s.label}
                            </option>
                          ))}
                        </select>
                      </div>

                      <div className="idm-confirm-field">
                        <span className="idm-confirm-flabel">{t("optTrim")}</span>
                        <div className="idm-trim-group">
                          <input
                            type="text"
                            className="idm-standalone-input idm-trim-input tnum"
                            value={trimStart}
                            onChange={(e) => setTrimStart(e.target.value)}
                            placeholder="00:00"
                            aria-label={`${t("optTrim")} start`}
                          />
                          <span className="idm-trim-sep">–</span>
                          <input
                            type="text"
                            className="idm-standalone-input idm-trim-input tnum"
                            value={trimEnd}
                            onChange={(e) => setTrimEnd(e.target.value)}
                            placeholder="00:00"
                            aria-label={`${t("optTrim")} end`}
                          />
                        </div>
                      </div>
                    </>
                  )}
                </div>
              )}

              {isMediaUrl && showFfmpegWarning && (
                <div className="idm-ffmpeg-inline">
                  <span>{t("ffmpegRequiredHint")}</span>
                  <button
                    type="button"
                    className="idm-mini-btn primary"
                    disabled={installingFfmpeg}
                    onClick={() => void handleInstallFfmpeg()}
                  >
                    {installingFfmpeg ? (
                      <>
                        <Loader2 size={12} className="spin" /> {t("installingEllipsis")}
                      </>
                    ) : (
                      <>
                        <Wrench size={12} /> {t("btnInstallFfmpeg")}
                      </>
                    )}
                  </button>
                </div>
              )}

              {isMediaUrl && playlistOpen && (
                <div className="idm-playlist-box">
                  <div className="idm-playlist-head">
                    <span className="idm-confirm-label tnum">
                      {t("optPlaylist")} ({selectedPlaylistUrls.size}/
                      {playlistEntries.length})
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
                        {t("btnAll")}
                      </button>
                      <button
                        type="button"
                        className="idm-mini-btn"
                        onClick={() => setSelectedPlaylistUrls(new Set())}
                      >
                        {t("btnClear")}
                      </button>
                    </div>
                  </div>
                  {playlistLoading ? (
                    <div className="idm-standalone-loading" style={{ padding: 10 }}>
                      <Loader2 size={14} className="spin" />
                      <span>{t("loadingPlaylist")}</span>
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

              {error && <div className="dl-error-banner">{error}</div>}
            </div>

            {/* Right Column: Classic 108px IDM File Type Icon + Size + Resume Preview */}
            <aside className="idm-confirm-preview" aria-label={t("confirmWindowTitle")}>
              <div className="idm-preview-icon">
                <FileTypeIcon filename={filename} category={category} size={40} />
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
                  {previewResumable ? t("resumeYes") : t("nonResumable")}
                </span>
              )}
            </aside>
          </div>
        )}
      </div>

      {/* Bottom Bar: 1:1 IDM */}
      <div className="idm-standalone-footer">
        <div className="idm-standalone-footer-right">
          <button
            type="button"
            className="idm-mini-btn"
            disabled={submitting || !prompt}
            onClick={() => void handleConfirm(true)}
          >
            <Clock size={13} /> {t("btnDownloadLater")}
          </button>
          {isZipTarget && (
            <button
              type="button"
              className="idm-mini-btn"
              disabled={submitting || !prompt}
              onClick={() => void handleOpenZipPreview()}
            >
              <Archive size={13} /> {t("zipPreviewBtn")}
            </button>
          )}
        </div>
        <div className="idm-standalone-footer-right">
          {playlistOpen && playlistEntries.length > 0 ? (
            <button
              type="button"
              className="idm-mini-btn primary tnum"
              disabled={submitting || selectedPlaylistUrls.size === 0}
              onClick={() => void handleQueuePlaylist()}
            >
              <Download size={13} /> {t("btnQueueCount")} ({selectedPlaylistUrls.size})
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

      {zipPreviewOpen && (
        <React.Suspense fallback={null}>
          <ZipPreviewModal
            open={zipPreviewOpen}
            filename={filename}
            loading={zipPreviewLoading}
            error={zipPreviewError}
            result={zipPreviewResult}
            onClose={() => setZipPreviewOpen(false)}
            t={t}
          />
        </React.Suspense>
      )}
    </div>
  );
};
