import React, { useEffect, useState } from "react";
import {
  CheckCircle2,
  CheckSquare,
  Download,
  FileAudio,
  FileCode2,
  FolderOpen,
  ListVideo,
  Loader2,
  Scissors,
  Square,
  Subtitles,
  Wrench,
} from "lucide-react";
import type {
  AddDownloadRequest,
  MediaToolsStatus,
  PlaylistEntry,
} from "../types";
import { formatEta, isValidHttpUrl } from "../lib/format";
import {
  checkMediaTools,
  convertLocalMedia,
  convertSubtitleFile,
  downloadSubtitleOnly,
  installFfmpegLocal,
  pickDirectory,
  pickFile,
  probePlaylist,
} from "../lib/tauri";

interface MediaToolsPanelProps {
  defaultSaveDir: string;
  defaultConnections: number;
  cookieSource?: string;
  onQueueRequests: (requests: AddDownloadRequest[]) => Promise<void>;
  onNotify: (text: string, tone?: "info" | "success" | "warning" | "error") => void;
}

type MediaToolsTab = "converter" | "subtitles" | "channel";

const OUTPUT_FORMATS = [
  "mp4",
  "mkv",
  "webm",
  "mov",
  "mp3",
  "m4a",
  "wav",
  "flac",
  "ogg",
  "gif",
] as const;

type ChannelQuality = "best_mp4" | "1080p" | "720p" | "audio_m4a" | "audio_mp3";

export const MediaToolsPanel: React.FC<MediaToolsPanelProps> = ({
  defaultSaveDir,
  defaultConnections,
  cookieSource,
  onQueueRequests,
  onNotify,
}) => {
  const [tab, setTab] = useState<MediaToolsTab>("converter");
  const [toolsStatus, setToolsStatus] = useState<MediaToolsStatus | null>(null);
  const [installingFfmpeg, setInstallingFfmpeg] = useState(false);

  // Tab 1: Converter & Trim
  const [inputMediaPath, setInputMediaPath] = useState("");
  const [outputFormat, setOutputFormat] = useState<string>("mp3");
  const [audioBitrate, setAudioBitrate] = useState<string>("192k");
  const [trimStart, setTrimStart] = useState("");
  const [trimEnd, setTrimEnd] = useState("");
  const [converting, setConverting] = useState(false);
  const [convertResult, setConvertResult] = useState<string | null>(null);
  const [convertError, setConvertError] = useState<string | null>(null);

  // Tab 2: Subtitles
  const [subUrl, setSubUrl] = useState("");
  const [subLang, setSubLang] = useState("vi");
  const [subFormat, setSubFormat] = useState("srt");
  const [subSaveDir, setSubSaveDir] = useState(defaultSaveDir);
  const [subDownloading, setSubDownloading] = useState(false);
  const [subDownloadedFiles, setSubDownloadedFiles] = useState<string[]>([]);
  const [subError, setSubError] = useState<string | null>(null);

  const [localSubPath, setLocalSubPath] = useState("");
  const [localSubTarget, setLocalSubTarget] = useState("txt");
  const [localSubConverting, setLocalSubConverting] = useState(false);
  const [localSubOutput, setLocalSubOutput] = useState<string | null>(null);
  const [localSubError, setLocalSubError] = useState<string | null>(null);

  // Tab 3: Channel / Playlist
  const [channelUrl, setChannelUrl] = useState("");
  const [rangeStart, setRangeStart] = useState<number>(1);
  const [rangeEnd, setRangeEnd] = useState<number>(50);
  const [channelQuality, setChannelQuality] = useState<ChannelQuality>("best_mp4");
  const [fetchingChannel, setFetchingChannel] = useState(false);
  const [channelError, setChannelError] = useState<string | null>(null);
  const [entries, setEntries] = useState<PlaylistEntry[]>([]);
  const [selectedUrls, setSelectedUrls] = useState<Set<string>>(new Set());
  const [queueingChannel, setQueueingChannel] = useState(false);

  useEffect(() => {
    setSubSaveDir(defaultSaveDir);
  }, [defaultSaveDir]);

  useEffect(() => {
    void checkMediaTools()
      .then(setToolsStatus)
      .catch(() => {});
  }, []);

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
  const handlePickMediaFile = async () => {
    const picked = await pickFile([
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
          "aac",
        ],
      },
    ]);
    if (picked) {
      setInputMediaPath(picked);
      setConvertError(null);
      setConvertResult(null);
    }
  };

  const handleConvertMedia = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!inputMediaPath.trim()) {
      setConvertError("Please select an input media file.");
      return;
    }
    setConverting(true);
    setConvertError(null);
    setConvertResult(null);
    try {
      const outPath = await convertLocalMedia({
        inputPath: inputMediaPath.trim(),
        outputFormat,
        audioBitrate: audioBitrate || undefined,
        trimStart: trimStart.trim() || undefined,
        trimEnd: trimEnd.trim() || undefined,
      });
      setConvertResult(outPath);
      onNotify(`Converted: ${outPath}`, "success");
    } catch (err) {
      setConvertError(err instanceof Error ? err.message : String(err));
    } finally {
      setConverting(false);
    }
  };

  // --- Tab 2 handlers ---
  const handleDownloadSubtitles = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!isValidHttpUrl(subUrl)) {
      setSubError("Please enter a valid http:// or https:// video URL.");
      return;
    }
    setSubDownloading(true);
    setSubError(null);
    setSubDownloadedFiles([]);
    try {
      const files = await downloadSubtitleOnly({
        url: subUrl.trim(),
        lang: subLang.trim() || "en",
        format: subFormat,
        saveDir: subSaveDir.trim() || defaultSaveDir,
        cookieSource,
      });
      setSubDownloadedFiles(files);
      onNotify(`Downloaded ${files.length} subtitle file(s)`, "success");
    } catch (err) {
      setSubError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubDownloading(false);
    }
  };

  const handlePickSubtitleFile = async () => {
    const picked = await pickFile([
      { name: "Subtitles", extensions: ["srt", "vtt"] },
    ]);
    if (picked) {
      setLocalSubPath(picked);
      setLocalSubError(null);
      setLocalSubOutput(null);
    }
  };

  const handleConvertSubtitle = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!localSubPath.trim()) {
      setLocalSubError("Please select a .srt or .vtt subtitle file.");
      return;
    }
    setLocalSubConverting(true);
    setLocalSubError(null);
    setLocalSubOutput(null);
    try {
      const out = await convertSubtitleFile(localSubPath.trim(), localSubTarget);
      setLocalSubOutput(out);
      onNotify(`Subtitle converted: ${out}`, "success");
    } catch (err) {
      setLocalSubError(err instanceof Error ? err.message : String(err));
    } finally {
      setLocalSubConverting(false);
    }
  };

  // --- Tab 3 handlers ---
  const handleFetchChannel = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!isValidHttpUrl(channelUrl)) {
      setChannelError("Please enter a valid channel or playlist URL.");
      return;
    }
    setFetchingChannel(true);
    setChannelError(null);
    try {
      const s = Math.max(1, Math.floor(rangeStart || 1));
      const end = Math.max(s, Math.min(s + 199, Math.floor(rangeEnd || s + 49)));
      const list = await probePlaylist(channelUrl.trim(), cookieSource, s, end);
      setEntries(list);
      setSelectedUrls(new Set(list.map((item) => item.url)));
      if (list.length === 0) {
        setChannelError("No videos found in this range.");
      }
    } catch (err) {
      setChannelError(err instanceof Error ? err.message : String(err));
      setEntries([]);
      setSelectedUrls(new Set());
    } finally {
      setFetchingChannel(false);
    }
  };

  const toggleEntry = (url: string) => {
    setSelectedUrls((prev) => {
      const next = new Set(prev);
      if (next.has(url)) next.delete(url);
      else next.add(url);
      return next;
    });
  };

  const handleQueueChannel = async () => {
    const picked = entries.filter((e) => selectedUrls.has(e.url));
    if (picked.length === 0) return;
    setQueueingChannel(true);
    try {
      const isAudio = channelQuality === "audio_m4a" || channelQuality === "audio_mp3";
      const audioFormat =
        channelQuality === "audio_mp3"
          ? "mp3"
          : channelQuality === "audio_m4a"
            ? "m4a"
            : undefined;
      const mediaFormatId =
        channelQuality === "1080p"
          ? "bv*[height<=1080]+ba/b[height<=1080]/b"
          : channelQuality === "720p"
            ? "bv*[height<=720]+ba/b[height<=720]/b"
            : channelQuality === "audio_m4a"
              ? "ba[ext=m4a]/ba"
              : channelQuality === "audio_mp3"
                ? "ba/b"
                : undefined;

      const reqs: AddDownloadRequest[] = picked.map((entry) => ({
        url: entry.url,
        filename: entry.title
          ? `${entry.title.replace(/[<>:"/\\|?*]/g, "_").trim()}.${audioFormat ?? "mp4"}`
          : undefined,
        saveDir: defaultSaveDir || undefined,
        connections: defaultConnections,
        category: isAudio ? "Audio" : "Videos",
        useYtdlp: true,
        mediaFormatId,
        audioOnly: isAudio || undefined,
        audioFormat,
        cookieSource: cookieSource || undefined,
      }));
      await onQueueRequests(reqs);
    } finally {
      setQueueingChannel(false);
    }
  };

  return (
    <section className="media-tools-pane" aria-label="Media Tools">
      {/* Compact 3-Tab Header */}
      <div className="idm-tabs" role="tablist">
        <button
          type="button"
          role="tab"
          aria-selected={tab === "converter"}
          className={`idm-tab-btn ${tab === "converter" ? "active" : ""}`}
          onClick={() => setTab("converter")}
        >
          <Scissors size={13} style={{ verticalAlign: "-2px", marginRight: 5 }} />
          Converter &amp; Trim
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "subtitles"}
          className={`idm-tab-btn ${tab === "subtitles" ? "active" : ""}`}
          onClick={() => setTab("subtitles")}
        >
          <Subtitles size={13} style={{ verticalAlign: "-2px", marginRight: 5 }} />
          Subtitles
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={tab === "channel"}
          className={`idm-tab-btn ${tab === "channel" ? "active" : ""}`}
          onClick={() => setTab("channel")}
        >
          <ListVideo size={13} style={{ verticalAlign: "-2px", marginRight: 5 }} />
          Channel / Playlist
        </button>
      </div>

      <div className="media-tools-body">
        {/* FFmpeg missing banner on Converter tab */}
        {tab === "converter" && toolsStatus && !toolsStatus.ffmpegAvailable && (
          <div className="idm-ffmpeg-inline">
            <span>FFmpeg is required for local media conversion &amp; trimming.</span>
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

        {/* TAB 1: CONVERTER & TRIM */}
        {tab === "converter" && (
          <form className="media-tool-card" onSubmit={handleConvertMedia}>
            <div className="idm-confirm-row">
              <label className="idm-confirm-label" htmlFor="mt-input-file">
                Input Video / Audio File
              </label>
              <div className="input-with-btn">
                <input
                  id="mt-input-file"
                  type="text"
                  className="idm-standalone-input"
                  value={inputMediaPath}
                  onChange={(e) => setInputMediaPath(e.target.value)}
                  placeholder="Select a local .mp4, .mkv, .webm, .mp3, .wav file…"
                />
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={() => void handlePickMediaFile()}
                >
                  <FolderOpen size={13} /> Browse
                </button>
              </div>
            </div>

            <div className="idm-confirm-row-2">
              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="mt-output-fmt">
                  Output Format
                </label>
                <select
                  id="mt-output-fmt"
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
                <label className="idm-confirm-label" htmlFor="mt-bitrate">
                  Audio Bitrate
                </label>
                <select
                  id="mt-bitrate"
                  className="idm-standalone-input"
                  value={audioBitrate}
                  onChange={(e) => setAudioBitrate(e.target.value)}
                >
                  <option value="320k">320 kbps (Best)</option>
                  <option value="192k">192 kbps (Standard)</option>
                  <option value="128k">128 kbps (Compact)</option>
                  <option value="">Default</option>
                </select>
              </div>
            </div>

            <div className="idm-media-inline-row">
              <div className="idm-trim-group">
                <span className="idm-confirm-label">Trim (optional)</span>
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
                className="idm-mini-btn primary"
                disabled={converting}
              >
                {converting ? (
                  <>
                    <Loader2 size={13} className="spin" /> Converting…
                  </>
                ) : (
                  <>
                    <FileAudio size={13} /> Convert
                  </>
                )}
              </button>
            </div>

            {convertError && <div className="dl-error-banner">{convertError}</div>}
            {convertResult && (
              <div className="media-tool-success">
                <CheckCircle2 size={14} />
                <span className="kv-mono">{convertResult}</span>
              </div>
            )}
          </form>
        )}

        {/* TAB 2: SUBTITLES */}
        {tab === "subtitles" && (
          <div className="media-tools-stack">
            <form className="media-tool-card" onSubmit={handleDownloadSubtitles}>
              <div className="media-tool-card-title">
                <Subtitles size={14} />
                <span>Download Subtitles Only</span>
              </div>

              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="mt-sub-url">
                  Video URL
                </label>
                <input
                  id="mt-sub-url"
                  type="url"
                  className="idm-standalone-input"
                  value={subUrl}
                  onChange={(e) => setSubUrl(e.target.value)}
                  placeholder="https://www.youtube.com/watch?v=..."
                />
              </div>

              <div className="idm-confirm-row-2">
                <div className="idm-confirm-row">
                  <label className="idm-confirm-label" htmlFor="mt-sub-lang">
                    Language
                  </label>
                  <select
                    id="mt-sub-lang"
                    className="idm-standalone-input"
                    value={subLang}
                    onChange={(e) => setSubLang(e.target.value)}
                  >
                    <option value="vi">Vietnamese (vi)</option>
                    <option value="en">English (en)</option>
                    <option value="ja">Japanese (ja)</option>
                    <option value="ko">Korean (ko)</option>
                    <option value="zh">Chinese (zh)</option>
                  </select>
                </div>

                <div className="idm-confirm-row">
                  <label className="idm-confirm-label" htmlFor="mt-sub-fmt">
                    Format
                  </label>
                  <select
                    id="mt-sub-fmt"
                    className="idm-standalone-input"
                    value={subFormat}
                    onChange={(e) => setSubFormat(e.target.value)}
                  >
                    <option value="srt">SRT (.srt)</option>
                    <option value="vtt">WebVTT (.vtt)</option>
                  </select>
                </div>
              </div>

              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="mt-sub-dir">
                  Save Directory
                </label>
                <div className="input-with-btn">
                  <input
                    id="mt-sub-dir"
                    type="text"
                    className="idm-standalone-input"
                    value={subSaveDir}
                    onChange={(e) => setSubSaveDir(e.target.value)}
                  />
                  <button
                    type="button"
                    className="idm-mini-btn"
                    onClick={async () => {
                      const d = await pickDirectory(subSaveDir || undefined);
                      if (d) setSubSaveDir(d);
                    }}
                  >
                    <FolderOpen size={13} />
                  </button>
                  <button
                    type="submit"
                    className="idm-mini-btn primary"
                    disabled={subDownloading}
                  >
                    {subDownloading ? (
                      <>
                        <Loader2 size={13} className="spin" /> Downloading…
                      </>
                    ) : (
                      <>
                        <Download size={13} /> Download Subtitles
                      </>
                    )}
                  </button>
                </div>
              </div>

              {subError && <div className="dl-error-banner">{subError}</div>}
              {subDownloadedFiles.length > 0 && (
                <div className="media-tool-success">
                  <CheckCircle2 size={14} />
                  <span className="kv-mono">{subDownloadedFiles.join(", ")}</span>
                </div>
              )}
            </form>

            <form className="media-tool-card" onSubmit={handleConvertSubtitle}>
              <div className="media-tool-card-title">
                <FileCode2 size={14} />
                <span>Local Subtitle Converter (SRT / VTT / TXT)</span>
              </div>

              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="mt-local-sub">
                  Subtitle File (.srt / .vtt)
                </label>
                <div className="input-with-btn">
                  <input
                    id="mt-local-sub"
                    type="text"
                    className="idm-standalone-input"
                    value={localSubPath}
                    onChange={(e) => setLocalSubPath(e.target.value)}
                    placeholder="Pick a .srt or .vtt file…"
                  />
                  <button
                    type="button"
                    className="idm-mini-btn"
                    onClick={() => void handlePickSubtitleFile()}
                  >
                    <FolderOpen size={13} /> Browse
                  </button>
                </div>
              </div>

              <div className="idm-media-inline-row">
                <div className="idm-trim-group">
                  <label className="idm-confirm-label" htmlFor="mt-sub-target">
                    Target
                  </label>
                  <select
                    id="mt-sub-target"
                    className="idm-standalone-input"
                    style={{ width: 130 }}
                    value={localSubTarget}
                    onChange={(e) => setLocalSubTarget(e.target.value)}
                  >
                    <option value="srt">SRT (.srt)</option>
                    <option value="vtt">VTT (.vtt)</option>
                    <option value="txt">Plain Text (.txt)</option>
                  </select>
                </div>

                <button
                  type="submit"
                  className="idm-mini-btn primary"
                  disabled={localSubConverting}
                >
                  {localSubConverting ? (
                    <>
                      <Loader2 size={13} className="spin" /> Converting…
                    </>
                  ) : (
                    <span>Convert Subtitle</span>
                  )}
                </button>
              </div>

              {localSubError && <div className="dl-error-banner">{localSubError}</div>}
              {localSubOutput && (
                <div className="media-tool-success">
                  <CheckCircle2 size={14} />
                  <span className="kv-mono">{localSubOutput}</span>
                </div>
              )}
            </form>
          </div>
        )}

        {/* TAB 3: CHANNEL / PLAYLIST */}
        {tab === "channel" && (
          <div className="media-tool-card">
            <form onSubmit={handleFetchChannel} className="media-tools-stack">
              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="mt-ch-url">
                  Channel / Playlist URL (YouTube /@handle, Playlist, TikTok, Bilibili)
                </label>
                <div className="input-with-btn">
                  <input
                    id="mt-ch-url"
                    type="url"
                    className="idm-standalone-input"
                    value={channelUrl}
                    onChange={(e) => setChannelUrl(e.target.value)}
                    placeholder="https://www.youtube.com/@handle/videos"
                  />
                  <button
                    type="submit"
                    className="idm-mini-btn primary"
                    disabled={fetchingChannel}
                  >
                    {fetchingChannel ? (
                      <>
                        <Loader2 size={13} className="spin" /> Fetching…
                      </>
                    ) : (
                      <span>Fetch</span>
                    )}
                  </button>
                </div>
              </div>

              <div className="idm-media-inline-row">
                <div className="idm-trim-group">
                  <span className="idm-confirm-label">Range</span>
                  <input
                    type="number"
                    min={1}
                    className="idm-standalone-input idm-trim-input tnum"
                    value={rangeStart}
                    onChange={(e) => setRangeStart(Number(e.target.value) || 1)}
                    aria-label="Start index"
                  />
                  <span className="idm-trim-sep">–</span>
                  <input
                    type="number"
                    min={1}
                    className="idm-standalone-input idm-trim-input tnum"
                    value={rangeEnd}
                    onChange={(e) => setRangeEnd(Number(e.target.value) || 50)}
                    aria-label="End index"
                  />
                </div>

                <div className="idm-trim-group">
                  <label className="idm-confirm-label" htmlFor="mt-ch-quality">
                    Quality
                  </label>
                  <select
                    id="mt-ch-quality"
                    className="idm-standalone-input"
                    style={{ width: 145 }}
                    value={channelQuality}
                    onChange={(e) =>
                      setChannelQuality(e.target.value as ChannelQuality)
                    }
                  >
                    <option value="best_mp4">Best MP4</option>
                    <option value="1080p">1080p HD</option>
                    <option value="720p">720p</option>
                    <option value="audio_m4a">Audio M4A</option>
                    <option value="audio_mp3">Audio MP3</option>
                  </select>
                </div>
              </div>
            </form>

            {channelError && <div className="dl-error-banner">{channelError}</div>}

            {entries.length > 0 && (
              <>
                <div className="idm-playlist-head">
                  <span className="idm-confirm-label tnum">
                    {selectedUrls.size} / {entries.length} selected
                  </span>
                  <div className="idm-standalone-footer-right">
                    <button
                      type="button"
                      className="idm-mini-btn"
                      onClick={() =>
                        setSelectedUrls(new Set(entries.map((e) => e.url)))
                      }
                    >
                      All
                    </button>
                    <button
                      type="button"
                      className="idm-mini-btn"
                      onClick={() => setSelectedUrls(new Set())}
                    >
                      Clear
                    </button>
                    <button
                      type="button"
                      className="idm-mini-btn primary tnum"
                      disabled={selectedUrls.size === 0 || queueingChannel}
                      onClick={() => void handleQueueChannel()}
                    >
                      <Download size={13} /> Queue Selected ({selectedUrls.size})
                    </button>
                  </div>
                </div>

                <div className="media-channel-list">
                  {entries.map((entry) => {
                    const checked = selectedUrls.has(entry.url);
                    return (
                      <button
                        key={entry.url}
                        type="button"
                        className={`idm-playlist-row ${checked ? "selected" : ""}`}
                        onClick={() => toggleEntry(entry.url)}
                      >
                        {checked ? <CheckSquare size={14} /> : <Square size={14} />}
                        <span className="tnum" style={{ minWidth: 26 }}>
                          {entry.index}.
                        </span>
                        <span className="idm-playlist-title" style={{ flex: 1 }}>
                          {entry.title}
                        </span>
                        {entry.durationSecs ? (
                          <span className="tnum" style={{ opacity: 0.65 }}>
                            {formatEta(entry.durationSecs)}
                          </span>
                        ) : null}
                      </button>
                    );
                  })}
                </div>
              </>
            )}
          </div>
        )}
      </div>
    </section>
  );
};
