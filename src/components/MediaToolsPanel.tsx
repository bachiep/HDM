import React, { useEffect, useState } from "react";
import {
  ArrowDown,
  ArrowUp,
  Combine,
  FileAudio,
  FolderOpen,
  Info,
  Layers,
  ListVideo,
  Loader2,
  Minimize2,
  Plus,
  RotateCw,
  Scissors,
  Square,
  Subtitles,
  Trash2,
  Volume2,
  Wrench,
} from "lucide-react";
import type { AddDownloadRequest, Language, MediaToolProgress, MediaToolsStatus } from "../types";
import type { TranslationKey } from "../i18n";
import {
  cancelMediaToolJob,
  checkMediaTools,
  compressVideo,
  convertLocalMedia,
  getAvailableEncoders,
  installFfmpegLocal,
  listenMediaToolProgress,
  mergeMediaFiles,
  muxVideoAudio,
  pickFile,
  pickMultipleFiles,
  transformVideo,
} from "../lib/tauri";
import {
  AudioTtsTab,
  ChannelPlaylistTab,
  InspectorFrameTab,
  OutputFileBanner,
  SubtitlesStudioTab,
} from "./media/MediaStudioExtraTabs";

interface MediaToolsPanelProps {
  defaultSaveDir: string;
  defaultConnections: number;
  cookieSource?: string;
  language: Language;
  onQueueRequests: (requests: AddDownloadRequest[]) => Promise<void>;
  onNotify: (text: string, tone?: "info" | "success" | "warning" | "error") => void;
  t: (key: TranslationKey) => string;
}

type MediaToolsTab =
  | "converter"
  | "merge"
  | "audio"
  | "subtitles"
  | "channel"
  | "inspector";

const OUTPUT_FORMATS = [
  "mp4",
  "mkv",
  "webm",
  "mov",
  "avi",
  "mp3",
  "m4a",
  "wav",
  "flac",
  "ogg",
  "opus",
  "gif",
] as const;

const MEDIA_FILTERS = [
  {
    name: "Media Files",
    extensions: [
      "mp4",
      "mkv",
      "webm",
      "mov",
      "avi",
      "flv",
      "ts",
      "mp3",
      "m4a",
      "wav",
      "flac",
      "ogg",
      "opus",
      "aac",
    ],
  },
];

const VIDEO_FILTERS = [
  { name: "Video Files", extensions: ["mp4", "mkv", "webm", "mov", "avi", "ts"] },
];

const AUDIO_FILTERS = [
  { name: "Audio Files", extensions: ["m4a", "mp3", "webm", "opus", "ogg", "wav", "aac", "flac"] },
];

export const MediaToolsPanel: React.FC<MediaToolsPanelProps> = ({
  defaultSaveDir,
  defaultConnections,
  cookieSource,
  language,
  onQueueRequests,
  onNotify,
  t,
}) => {
  const L = (en: string, vi: string) => (language === "vi" ? vi : en);
  const [tab, setTab] = useState<MediaToolsTab>("converter");
  const [toolsStatus, setToolsStatus] = useState<MediaToolsStatus | null>(null);
  const [encoders, setEncoders] = useState<string[]>(["libx264"]);
  const [installingFfmpeg, setInstallingFfmpeg] = useState(false);
  const [mediaProgress, setMediaProgress] = useState<MediaToolProgress | null>(null);
  const [cancellingMedia, setCancellingMedia] = useState(false);

  // Tab 1: Convert (Single or Batch)
  const [convertInputs, setConvertInputs] = useState<string[]>([]);
  const [outputFormat, setOutputFormat] = useState<string>("mp4");
  const [resolution, setResolution] = useState<string>("");
  const [quality, setQuality] = useState<string>("balanced");
  const [encoder, setEncoder] = useState<string>("auto");
  const [audioBitrate, setAudioBitrate] = useState<string>("192k");
  const [trimStart, setTrimStart] = useState("");
  const [trimEnd, setTrimEnd] = useState("");
  const [converting, setConverting] = useState(false);
  const [convertResults, setConvertResults] = useState<string[]>([]);
  const [convertError, setConvertError] = useState<string | null>(null);

  // Tab 2A: Mux Video + Audio
  const [muxVideoPath, setMuxVideoPath] = useState("");
  const [muxAudioPath, setMuxAudioPath] = useState("");
  const [muxOutFmt, setMuxOutFmt] = useState<"mp4" | "mkv">("mp4");
  const [muxing, setMuxing] = useState(false);
  const [muxOutput, setMuxOutput] = useState<string | null>(null);
  const [muxError, setMuxError] = useState<string | null>(null);

  // Tab 2B: Concat / Merge 2+ Videos
  const [mergePaths, setMergePaths] = useState<string[]>([]);
  const [mergeFmt, setMergeFmt] = useState<"mp4" | "mkv">("mp4");
  const [merging, setMerging] = useState(false);
  const [mergeOutput, setMergeOutput] = useState<string | null>(null);
  const [mergeError, setMergeError] = useState<string | null>(null);

  // Tab 2C: Smart Compress
  const [compressInput, setCompressInput] = useState("");
  const [compressMode, setCompressMode] = useState<"target" | "crf">("target");
  const [targetMb, setTargetMb] = useState<number>(25);
  const [crf, setCrf] = useState<number>(26);
  const [compressRes, setCompressRes] = useState<string>("");
  const [compressing, setCompressing] = useState(false);
  const [compressOutput, setCompressOutput] = useState<string | null>(null);
  const [compressError, setCompressError] = useState<string | null>(null);

  // Tab 2D: Transform / 9:16 Shorts
  const [transformInput, setTransformInput] = useState("");
  const [transformSpeed, setTransformSpeed] = useState<number>(1.0);
  const [transformRotate, setTransformRotate] = useState<string>("");
  const [transformCropVertical, setTransformCropVertical] = useState<boolean>(false);
  const [transforming, setTransforming] = useState(false);
  const [transformOutput, setTransformOutput] = useState<string | null>(null);
  const [transformError, setTransformError] = useState<string | null>(null);

  useEffect(() => {
    void checkMediaTools()
      .then(setToolsStatus)
      .catch(() => {});
    void getAvailableEncoders()
      .then((list) => {
        if (list.length > 0) setEncoders(list);
      })
      .catch(() => {});

    let unlisten: (() => void) | null = null;
    void listenMediaToolProgress((ev) => {
      if (ev.done) {
        setMediaProgress(null);
        setCancellingMedia(false);
      } else {
        setMediaProgress(ev);
      }
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      unlisten?.();
    };
  }, []);

  const handleCancelActiveMedia = async () => {
    setCancellingMedia(true);
    try {
      await cancelMediaToolJob();
    } catch {
      // ignore if already finished
    }
  };

  const handleInstallFfmpeg = async () => {
    setInstallingFfmpeg(true);
    try {
      const path = await installFfmpegLocal();
      setToolsStatus((prev) =>
        prev
          ? { ...prev, ffmpegAvailable: true, ffmpegPath: path }
          : { ytdlpAvailable: true, ytdlpVersion: null, ffmpegAvailable: true, ffmpegPath: path }
      );
      onNotify(`FFmpeg installed: ${path}`, "success");
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setInstallingFfmpeg(false);
    }
  };

  // --- Tab 1 handlers ---
  const handleConvertBatch = async (e: React.FormEvent) => {
    e.preventDefault();
    if (convertInputs.length === 0) {
      setConvertError("Please pick one or more video/audio files.");
      return;
    }
    setConverting(true);
    setConvertError(null);
    setConvertResults([]);
    const outputs: string[] = [];
    try {
      for (const path of convertInputs) {
        const out = await convertLocalMedia({
          inputPath: path,
          outputFormat,
          audioBitrate: audioBitrate || undefined,
          trimStart: trimStart.trim() || undefined,
          trimEnd: trimEnd.trim() || undefined,
          resolution: resolution || undefined,
          quality: quality || undefined,
          encoder: encoder !== "auto" ? encoder : undefined,
        });
        outputs.push(out);
      }
      setConvertResults(outputs);
      onNotify(`Converted ${outputs.length} file(s)`, "success");
    } catch (err) {
      setConvertError(err instanceof Error ? err.message : String(err));
      if (outputs.length > 0) setConvertResults(outputs);
    } finally {
      setConverting(false);
    }
  };

  // --- Tab 2 handlers ---
  const handleMux = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!muxVideoPath.trim() || !muxAudioPath.trim()) {
      setMuxError("Please select both a video file and an audio file.");
      return;
    }
    setMuxing(true);
    setMuxError(null);
    setMuxOutput(null);
    try {
      const out = await muxVideoAudio(
        muxVideoPath.trim(),
        muxAudioPath.trim(),
        muxOutFmt
      );
      setMuxOutput(out);
      onNotify("Muxed video + audio cleanly", "success");
    } catch (err) {
      setMuxError(err instanceof Error ? err.message : String(err));
    } finally {
      setMuxing(false);
    }
  };

  const moveMergeItem = (idx: number, delta: -1 | 1) => {
    const nextIdx = idx + delta;
    if (nextIdx < 0 || nextIdx >= mergePaths.length) return;
    setMergePaths((prev) => {
      const copy = [...prev];
      const [item] = copy.splice(idx, 1);
      copy.splice(nextIdx, 0, item);
      return copy;
    });
  };

  const handleMerge = async (e: React.FormEvent) => {
    e.preventDefault();
    if (mergePaths.length < 2) {
      setMergeError("Select at least 2 media files to merge.");
      return;
    }
    setMerging(true);
    setMergeError(null);
    setMergeOutput(null);
    try {
      const out = await mergeMediaFiles(mergePaths, mergeFmt);
      setMergeOutput(out);
      onNotify("Videos merged successfully", "success");
    } catch (err) {
      setMergeError(err instanceof Error ? err.message : String(err));
    } finally {
      setMerging(false);
    }
  };

  const handleCompress = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!compressInput.trim()) {
      setCompressError("Please select a video file to compress.");
      return;
    }
    setCompressing(true);
    setCompressError(null);
    setCompressOutput(null);
    try {
      const out = await compressVideo({
        inputPath: compressInput.trim(),
        targetMb: compressMode === "target" ? Math.max(1, targetMb) : undefined,
        crf: compressMode === "crf" ? crf : undefined,
        resolution: compressRes || undefined,
      });
      setCompressOutput(out);
      onNotify("Video compression completed", "success");
    } catch (err) {
      setCompressError(err instanceof Error ? err.message : String(err));
    } finally {
      setCompressing(false);
    }
  };

  const handleTransform = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!transformInput.trim()) {
      setTransformError("Please select a video file to transform.");
      return;
    }
    setTransforming(true);
    setTransformError(null);
    setTransformOutput(null);
    try {
      const out = await transformVideo({
        inputPath: transformInput.trim(),
        speed: transformSpeed !== 1.0 ? transformSpeed : undefined,
        rotate: transformRotate || undefined,
        cropVertical: transformCropVertical || undefined,
      });
      setTransformOutput(out);
      onNotify("Video transform completed", "success");
    } catch (err) {
      setTransformError(err instanceof Error ? err.message : String(err));
    } finally {
      setTransforming(false);
    }
  };

  const needsFfmpegBanner =
    toolsStatus &&
    !toolsStatus.ffmpegAvailable &&
    (tab === "converter" || tab === "merge" || tab === "audio" || tab === "inspector");

  return (
    <section className="media-tools-pane" aria-label="Pro Media Studio">
      {/* Crisp 6-Tab Pro Media Studio Header */}
      <div className="idm-tabs media-studio-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "converter"}
          className={`idm-tab-btn ${tab === "converter" ? "active" : ""}`}
          onClick={() => setTab("converter")}
        >
          <Scissors size={13} /> {t("mediaTabConvert")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "merge"}
          className={`idm-tab-btn ${tab === "merge" ? "active" : ""}`}
          onClick={() => setTab("merge")}
        >
          <Combine size={13} /> {t("mediaTabMerge")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "audio"}
          className={`idm-tab-btn ${tab === "audio" ? "active" : ""}`}
          onClick={() => setTab("audio")}
        >
          <Volume2 size={13} /> {t("mediaTabAudio")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "subtitles"}
          className={`idm-tab-btn ${tab === "subtitles" ? "active" : ""}`}
          onClick={() => setTab("subtitles")}
        >
          <Subtitles size={13} /> {t("mediaTabSubtitles")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "channel"}
          className={`idm-tab-btn ${tab === "channel" ? "active" : ""}`}
          onClick={() => setTab("channel")}
        >
          <ListVideo size={13} /> {t("mediaTabChannel")}
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "inspector"}
          className={`idm-tab-btn ${tab === "inspector" ? "active" : ""}`}
          onClick={() => setTab("inspector")}
        >
          <Info size={13} /> {t("mediaTabInspector")}
        </button>
      </div>

      <div className="media-tools-body">
        {mediaProgress && !mediaProgress.done && (
          <div className="media-live-progress">
            <div className="media-live-progress-head">
              <span className="media-live-progress-title">
                <Loader2 size={13} className="spin" />
                <span>{mediaProgress.label || t("mediaProcessing")}</span>
              </span>
              <span className="media-live-progress-meta tnum">
                {mediaProgress.percent != null ? `${mediaProgress.percent.toFixed(1)}%` : "…"}
                {mediaProgress.speed ? ` · ${mediaProgress.speed}` : ""}
                {mediaProgress.outTimeSecs > 0
                  ? ` · ${Math.floor(mediaProgress.outTimeSecs)}s`
                  : ""}
              </span>
              <button
                type="button"
                className="idm-mini-btn danger"
                disabled={cancellingMedia}
                onClick={() => void handleCancelActiveMedia()}
              >
                <Square size={11} /> {t("mediaCancelJob")}
              </button>
            </div>
            <div className="media-live-progress-track">
              <div
                className="media-live-progress-fill"
                style={{
                  width: `${
                    mediaProgress.percent != null
                      ? Math.min(100, Math.max(2, mediaProgress.percent))
                      : 35
                  }%`,
                }}
              />
            </div>
          </div>
        )}

        {needsFfmpegBanner && (
          <div className="idm-ffmpeg-inline">
            <span>{L("FFmpeg is required for local video/audio processing.", "Cần FFmpeg để xử lý video/âm thanh trên máy.")}</span>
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

        {/* TAB 1: SINGLE / BATCH CONVERTER & TRIM */}
        {tab === "converter" && (
          <form className="media-tool-card" onSubmit={handleConvertBatch}>
            <div className="idm-playlist-head">
              <div className="media-tool-card-title">
                <FileAudio size={14} />
                <span>{L("Batch Media Converter & Trimmer", "Chuyển đổi & Cắt hàng loạt")}</span>
              </div>
              <div className="idm-standalone-footer-right">
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={async () => {
                    const picked = await pickMultipleFiles(MEDIA_FILTERS);
                    if (picked.length > 0) {
                      setConvertInputs((prev) => Array.from(new Set([...prev, ...picked])));
                      setConvertError(null);
                    }
                  }}
                >
                  <Plus size={13} /> {L("Add Files", "Thêm tệp")}
                </button>
                {convertInputs.length > 0 && (
                  <button
                    type="button"
                    className="idm-mini-btn"
                    onClick={() => setConvertInputs([])}
                  >
                    {t("btnClear")}
                  </button>
                )}
              </div>
            </div>

            {convertInputs.length > 0 ? (
              <div className="media-file-list">
                {convertInputs.map((p) => (
                  <div key={p} className="media-file-row">
                    <span className="kv-mono media-file-name" title={p}>
                      {p.split(/[\\/]/).pop() || p}
                    </span>
                    <button
                      type="button"
                      className="idm-prog-close"
                      onClick={() =>
                        setConvertInputs((prev) => prev.filter((item) => item !== p))
                      }
                      aria-label={t("actionDelete")}
                    >
                      <Trash2 size={13} />
                    </button>
                  </div>
                ))}
              </div>
            ) : (
              <div className="media-drop-hint">
                {L(
                  "Click Add Files to pick 1 or more video/audio files.",
                  "Nhấn Thêm tệp để chọn 1 hoặc nhiều tệp video/âm thanh."
                )}
              </div>
            )}

            <div className="media-studio-grid-4">
              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="mt-fmt">
                  {L("Format", "Định dạng")}
                </label>
                <select
                  id="mt-fmt"
                  className="idm-standalone-input"
                  value={outputFormat}
                  onChange={(e) => setOutputFormat(e.target.value)}
                >
                  {OUTPUT_FORMATS.map((fmt) => (
                    <option key={fmt} value={fmt}>
                      .{fmt.toUpperCase()}
                    </option>
                  ))}
                </select>
              </div>

              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="mt-res">
                  {L("Resolution", "Độ phân giải")}
                </label>
                <select
                  id="mt-res"
                  className="idm-standalone-input"
                  value={resolution}
                  onChange={(e) => setResolution(e.target.value)}
                >
                  <option value="">{L("Original", "Bản gốc")}</option>
                  <option value="2160">4K (2160p)</option>
                  <option value="1080">1080p HD</option>
                  <option value="720">720p</option>
                  <option value="480">480p</option>
                </select>
              </div>

              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="mt-qual">
                  {L("Quality", "Chất lượng")}
                </label>
                <select
                  id="mt-qual"
                  className="idm-standalone-input"
                  value={quality}
                  onChange={(e) => setQuality(e.target.value)}
                >
                  <option value="high">{L("High", "Cao")}</option>
                  <option value="balanced">{L("Balanced", "Cân bằng")}</option>
                  <option value="small">{L("Small", "Nhỏ gọn")}</option>
                </select>
              </div>

              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="mt-enc">
                  {L("Encoder", "Bộ mã hóa")}
                </label>
                <select
                  id="mt-enc"
                  className="idm-standalone-input"
                  value={encoder}
                  onChange={(e) => setEncoder(e.target.value)}
                >
                  <option value="auto">{L("Auto", "Tự động")}</option>
                  {encoders.map((enc) => (
                    <option key={enc} value={enc}>
                      {enc}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            <div className="idm-media-inline-row">
              <div className="idm-trim-group">
                <span className="idm-confirm-label">{L("Audio", "Âm thanh")}</span>
                <select
                  className="idm-standalone-input"
                  style={{ width: 96 }}
                  value={audioBitrate}
                  onChange={(e) => setAudioBitrate(e.target.value)}
                >
                  <option value="320k">320 kbps</option>
                  <option value="192k">192 kbps</option>
                  <option value="128k">128 kbps</option>
                  <option value="">{L("Default", "Mặc định")}</option>
                </select>

                <span className="idm-confirm-label" style={{ marginLeft: 8 }}>
                  {L("Trim", "Cắt đoạn")}
                </span>
                <input
                  type="text"
                  className="idm-standalone-input idm-trim-input tnum"
                  value={trimStart}
                  onChange={(e) => setTrimStart(e.target.value)}
                  placeholder="00:00"
                />
                <span className="idm-trim-sep">–</span>
                <input
                  type="text"
                  className="idm-standalone-input idm-trim-input tnum"
                  value={trimEnd}
                  onChange={(e) => setTrimEnd(e.target.value)}
                  placeholder="00:00"
                />
              </div>

              <button
                type="submit"
                className="idm-mini-btn primary tnum"
                disabled={converting || convertInputs.length === 0}
              >
                {converting ? (
                  <>
                    <Loader2 size={13} className="spin" /> {L("Converting…", "Đang chuyển đổi…")}
                  </>
                ) : (
                  <>
                    <FileAudio size={13} /> {L("Convert", "Chuyển đổi")} ({convertInputs.length})
                  </>
                )}
              </button>
            </div>

            {convertError && <div className="dl-error-banner">{convertError}</div>}
            {convertResults.length > 0 && (
              <OutputFileBanner path={convertResults[convertResults.length - 1]} language={language} />
            )}
          </form>
        )}

        {/* TAB 2: MERGE & COMPRESS */}
        {tab === "merge" && (
          <div className="media-tools-stack">
            {/* 2A: Mux Video + Audio */}
            <form className="media-tool-card" onSubmit={handleMux}>
              <div className="media-tool-card-title">
                <Layers size={14} />
                <span>{L("Mux Separate Video + Audio", "Ghép tệp Video + Audio rời (Mux)")}</span>
              </div>

              <div className="idm-confirm-row-2">
                <div className="input-with-btn">
                  <input
                    type="text"
                    className="idm-standalone-input"
                    value={muxVideoPath}
                    onChange={(e) => setMuxVideoPath(e.target.value)}
                    placeholder={L("Video stream (.mp4 / .webm)…", "Tệp Video (.mp4 / .webm)…")}
                  />
                  <button
                    type="button"
                    className="idm-mini-btn"
                    onClick={async () => {
                      const p = await pickFile(VIDEO_FILTERS);
                      if (p) setMuxVideoPath(p);
                    }}
                  >
                    <FolderOpen size={13} />
                  </button>
                </div>

                <div className="input-with-btn">
                  <input
                    type="text"
                    className="idm-standalone-input"
                    value={muxAudioPath}
                    onChange={(e) => setMuxAudioPath(e.target.value)}
                    placeholder={L("Audio stream (.m4a / .webm / .mp3)…", "Tệp Audio (.m4a / .webm / .mp3)…")}
                  />
                  <button
                    type="button"
                    className="idm-mini-btn"
                    onClick={async () => {
                      const p = await pickFile(AUDIO_FILTERS);
                      if (p) setMuxAudioPath(p);
                    }}
                  >
                    <FolderOpen size={13} />
                  </button>
                </div>
              </div>

              <div className="idm-media-inline-row">
                <select
                  className="idm-standalone-input"
                  style={{ width: 100 }}
                  value={muxOutFmt}
                  onChange={(e) => setMuxOutFmt(e.target.value as "mp4" | "mkv")}
                >
                  <option value="mp4">.MP4</option>
                  <option value="mkv">.MKV</option>
                </select>
                <button type="submit" className="idm-mini-btn primary" disabled={muxing}>
                  {muxing ? (
                    <>
                      <Loader2 size={13} className="spin" /> {L("Muxing…", "Đang ghép…")}
                    </>
                  ) : (
                    <span>{L("Mux into", "Ghép thành")} {muxOutFmt.toUpperCase()}</span>
                  )}
                </button>
              </div>

              {muxError && <div className="dl-error-banner">{muxError}</div>}
              {muxOutput && <OutputFileBanner path={muxOutput} language={language} />}
            </form>

            {/* 2B: Concat / Merge 2+ Videos */}
            <form className="media-tool-card" onSubmit={handleMerge}>
              <div className="idm-playlist-head">
                <div className="media-tool-card-title">
                  <Combine size={14} />
                  <span>{L("Concat / Merge Multiple Videos", "Nối nhiều tệp Video")}</span>
                </div>
                <div className="idm-standalone-footer-right">
                  <button
                    type="button"
                    className="idm-mini-btn"
                    onClick={async () => {
                      const picked = await pickMultipleFiles(VIDEO_FILTERS);
                      if (picked.length > 0) {
                        setMergePaths((prev) => [...prev, ...picked]);
                        setMergeError(null);
                      }
                    }}
                  >
                    <Plus size={13} /> {L("Add Clips", "Thêm video")}
                  </button>
                  <select
                    className="idm-standalone-input"
                    style={{ width: 82 }}
                    value={mergeFmt}
                    onChange={(e) => setMergeFmt(e.target.value as "mp4" | "mkv")}
                  >
                    <option value="mp4">MP4</option>
                    <option value="mkv">MKV</option>
                  </select>
                  <button
                    type="submit"
                    className="idm-mini-btn primary"
                    disabled={merging || mergePaths.length < 2}
                  >
                    {merging ? <Loader2 size={13} className="spin" /> : L("Merge Videos", "Nối Video")}
                  </button>
                </div>
              </div>

              {mergePaths.length > 0 && (
                <div className="media-file-list">
                  {mergePaths.map((p, idx) => (
                    <div key={`${p}-${idx}`} className="media-file-row">
                      <span className="tnum" style={{ minWidth: 20 }}>
                        {idx + 1}.
                      </span>
                      <span className="kv-mono media-file-name" title={p}>
                        {p.split(/[\\/]/).pop() || p}
                      </span>
                      <button
                        type="button"
                        className="idm-prog-close"
                        disabled={idx === 0}
                        onClick={() => moveMergeItem(idx, -1)}
                        aria-label="Move up"
                      >
                        <ArrowUp size={12} />
                      </button>
                      <button
                        type="button"
                        className="idm-prog-close"
                        disabled={idx === mergePaths.length - 1}
                        onClick={() => moveMergeItem(idx, 1)}
                        aria-label="Move down"
                      >
                        <ArrowDown size={12} />
                      </button>
                      <button
                        type="button"
                        className="idm-prog-close"
                        onClick={() =>
                          setMergePaths((prev) => prev.filter((_, i) => i !== idx))
                        }
                        aria-label={t("actionDelete")}
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  ))}
                </div>
              )}

              {mergeError && <div className="dl-error-banner">{mergeError}</div>}
              {mergeOutput && <OutputFileBanner path={mergeOutput} language={language} />}
            </form>

            {/* 2C: Smart Compress */}
            <form className="media-tool-card" onSubmit={handleCompress}>
              <div className="media-tool-card-title">
                <Minimize2 size={14} />
                <span>{L("Smart Video Compressor (Target MB / CRF)", "Nén Video thông minh (Dung lượng MB / CRF)")}</span>
              </div>

              <div className="input-with-btn">
                <input
                  type="text"
                  className="idm-standalone-input"
                  value={compressInput}
                  onChange={(e) => setCompressInput(e.target.value)}
                  placeholder={L("Pick a video to compress…", "Chọn tệp video cần nén…")}
                />
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={async () => {
                    const p = await pickFile(VIDEO_FILTERS);
                    if (p) setCompressInput(p);
                  }}
                >
                  <FolderOpen size={13} /> {t("browse")}
                </button>
              </div>

              <div className="media-chip-row">
                <button
                  type="button"
                  className={`filter-chip ${
                    compressMode === "target" && targetMb === 8 ? "active" : ""
                  }`}
                  onClick={() => {
                    setCompressMode("target");
                    setTargetMb(8);
                  }}
                >
                  8 MB (Discord)
                </button>
                <button
                  type="button"
                  className={`filter-chip ${
                    compressMode === "target" && targetMb === 25 ? "active" : ""
                  }`}
                  onClick={() => {
                    setCompressMode("target");
                    setTargetMb(25);
                  }}
                >
                  25 MB (Mail)
                </button>
                <button
                  type="button"
                  className={`filter-chip ${
                    compressMode === "target" && targetMb === 50 ? "active" : ""
                  }`}
                  onClick={() => {
                    setCompressMode("target");
                    setTargetMb(50);
                  }}
                >
                  50 MB
                </button>
                <button
                  type="button"
                  className={`filter-chip ${compressMode === "crf" ? "active" : ""}`}
                  onClick={() => setCompressMode("crf")}
                >
                  {L("CRF Quality", "Chất lượng CRF")}
                </button>
              </div>

              <div className="idm-media-inline-row">
                <div className="idm-trim-group">
                  {compressMode === "target" ? (
                    <>
                      <span className="idm-confirm-label">{L("Target MB", "Đích (MB)")}</span>
                      <input
                        type="number"
                        min={1}
                        step={1}
                        className="idm-standalone-input idm-trim-input tnum"
                        value={targetMb}
                        onChange={(e) => setTargetMb(Number(e.target.value) || 10)}
                      />
                    </>
                  ) : (
                    <>
                      <span className="idm-confirm-label">CRF (18–36)</span>
                      <input
                        type="number"
                        min={18}
                        max={36}
                        className="idm-standalone-input idm-trim-input tnum"
                        value={crf}
                        onChange={(e) => setCrf(Number(e.target.value) || 26)}
                      />
                    </>
                  )}
                  <select
                    className="idm-standalone-input"
                    style={{ width: 115 }}
                    value={compressRes}
                    onChange={(e) => setCompressRes(e.target.value)}
                  >
                    <option value="">{L("Original Res", "Độ phân giải gốc")}</option>
                    <option value="1080">1080p</option>
                    <option value="720">720p</option>
                    <option value="480">480p</option>
                  </select>
                </div>

                <button
                  type="submit"
                  className="idm-mini-btn primary"
                  disabled={compressing || !compressInput.trim()}
                >
                  {compressing ? (
                    <>
                      <Loader2 size={13} className="spin" /> {L("Compressing…", "Đang nén…")}
                    </>
                  ) : (
                    <span>{L("Compress", "Nén Video")}</span>
                  )}
                </button>
              </div>

              {compressError && <div className="dl-error-banner">{compressError}</div>}
              {compressOutput && <OutputFileBanner path={compressOutput} language={language} />}
            </form>

            {/* 2D: Transform / 9:16 Shorts */}
            <form className="media-tool-card" onSubmit={handleTransform}>
              <div className="media-tool-card-title">
                <RotateCw size={14} />
                <span>{L("Video Transform & 9:16 Vertical Shorts Crop", "Xoay / Tốc độ / Cắt dọc 9:16 Shorts")}</span>
              </div>

              <div className="input-with-btn">
                <input
                  type="text"
                  className="idm-standalone-input"
                  value={transformInput}
                  onChange={(e) => setTransformInput(e.target.value)}
                  placeholder={L("Pick a video to change speed, rotate, or crop 9:16…", "Chọn video để đổi tốc độ, xoay hoặc cắt dọc 9:16…")}
                />
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={async () => {
                    const p = await pickFile(VIDEO_FILTERS);
                    if (p) setTransformInput(p);
                  }}
                >
                  <FolderOpen size={13} /> {t("browse")}
                </button>
              </div>

              <div className="idm-media-inline-row">
                <div className="idm-trim-group">
                  <span className="idm-confirm-label">{L("Speed", "Tốc độ")}</span>
                  <select
                    className="idm-standalone-input tnum"
                    style={{ width: 78 }}
                    value={transformSpeed}
                    onChange={(e) => setTransformSpeed(Number(e.target.value))}
                  >
                    <option value={0.5}>0.5x</option>
                    <option value={0.75}>0.75x</option>
                    <option value={1.0}>1.0x</option>
                    <option value={1.25}>1.25x</option>
                    <option value={1.5}>1.5x</option>
                    <option value={2.0}>2.0x</option>
                  </select>

                  <span className="idm-confirm-label" style={{ marginLeft: 6 }}>
                    {L("Rotate", "Xoay")}
                  </span>
                  <select
                    className="idm-standalone-input"
                    style={{ width: 108 }}
                    value={transformRotate}
                    onChange={(e) => setTransformRotate(e.target.value)}
                  >
                    <option value="">{t("optNone")}</option>
                    <option value="90cw">90° CW</option>
                    <option value="90ccw">90° CCW</option>
                    <option value="180">180°</option>
                    <option value="hflip">{L("Flip H", "Lật ngang")}</option>
                  </select>

                  <label className="idm-check-row" style={{ marginLeft: 6 }}>
                    <input
                      type="checkbox"
                      checked={transformCropVertical}
                      onChange={(e) => setTransformCropVertical(e.target.checked)}
                    />
                    <span>{L("Crop 9:16 Shorts", "Cắt dọc 9:16")}</span>
                  </label>
                </div>

                <button
                  type="submit"
                  className="idm-mini-btn primary"
                  disabled={transforming || !transformInput.trim()}
                >
                  {transforming ? (
                    <>
                      <Loader2 size={13} className="spin" /> {L("Transforming…", "Đang xử lý…")}
                    </>
                  ) : (
                    <span>{L("Apply Transform", "Áp dụng")}</span>
                  )}
                </button>
              </div>

              {transformError && <div className="dl-error-banner">{transformError}</div>}
              {transformOutput && <OutputFileBanner path={transformOutput} language={language} />}
            </form>
          </div>
        )}

        {/* TAB 3: AUDIO & TTS */}
        {tab === "audio" && (
          <AudioTtsTab defaultSaveDir={defaultSaveDir} language={language} onNotify={onNotify} />
        )}

        {/* TAB 4: SUBTITLES & HARDSUB */}
        {tab === "subtitles" && (
          <SubtitlesStudioTab
            defaultSaveDir={defaultSaveDir}
            cookieSource={cookieSource}
            language={language}
            onNotify={onNotify}
          />
        )}

        {/* TAB 5: CHANNEL / PLAYLIST */}
        {tab === "channel" && (
          <ChannelPlaylistTab
            defaultSaveDir={defaultSaveDir}
            defaultConnections={defaultConnections}
            cookieSource={cookieSource}
            language={language}
            onQueueRequests={onQueueRequests}
          />
        )}

        {/* TAB 6: INSPECTOR & FRAME */}
        {tab === "inspector" && <InspectorFrameTab language={language} onNotify={onNotify} />}
      </div>
    </section>
  );
};
