import React, { useEffect, useMemo, useState } from "react";
import {
  Camera,
  CheckCircle2,
  CheckSquare,
  Download,
  FileCode2,
  Film,
  FolderOpen,
  Info,
  Loader2,
  Mic,
  Search,
  Square,
  Subtitles,
  Volume2,
  VolumeX,
} from "lucide-react";
import type {
  AddDownloadRequest,
  Language,
  LocalMediaInfo,
  PlaylistEntry,
} from "../../types";
import { formatBytes, formatEta, isValidHttpUrl } from "../../lib/format";
import {
  burnSubtitles,
  convertSubtitleFile,
  downloadSubtitleOnly,
  extractVideoFrame,
  inspectLocalMedia,
  listTtsVoices,
  openFileFolder,
  pickDirectory,
  pickFile,
  probePlaylist,
  processAudioTool,
  textToSpeechFile,
} from "../../lib/tauri";

const VIDEO_FILTERS = [
  { name: "Video Files", extensions: ["mp4", "mkv", "webm", "mov", "avi", "flv", "ts"] },
];
const MEDIA_FILTERS = [
  {
    name: "Media Files",
    extensions: [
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
      "aac",
    ],
  },
];

export const OutputFileBanner: React.FC<{ path: string; language?: Language }> = ({
  path,
  language,
}) => (
  <div className="media-tool-success">
    <CheckCircle2 size={14} style={{ flexShrink: 0 }} />
    <span className="kv-mono" style={{ flex: 1 }}>
      {path}
    </span>
    <button
      type="button"
      className="idm-mini-btn"
      onClick={() => void openFileFolder(path)}
    >
      <FolderOpen size={12} /> {language === "vi" ? "Mở thư mục" : "Open Folder"}
    </button>
  </div>
);

// ── TAB 3: AUDIO & TTS ─────────────────────────────────────────────────────

export const AudioTtsTab: React.FC<{
  defaultSaveDir: string;
  language?: Language;
  onNotify: (text: string, tone?: "info" | "success" | "warning" | "error") => void;
}> = ({ defaultSaveDir, language, onNotify }) => {
  const L = (en: string, vi: string) => (language === "vi" ? vi : en);
  const [audioInput, setAudioInput] = useState("");
  const [audioAction, setAudioAction] = useState<"normalize" | "gain" | "mute_video">(
    "normalize"
  );
  const [gainDb, setGainDb] = useState<number>(3);
  const [audioOutFmt, setAudioOutFmt] = useState<string>("");
  const [processingAudio, setProcessingAudio] = useState(false);
  const [audioOutPath, setAudioOutPath] = useState<string | null>(null);
  const [audioError, setAudioError] = useState<string | null>(null);

  const [voices, setVoices] = useState<string[]>([]);
  const [ttsText, setTtsText] = useState("");
  const [ttsVoice, setTtsVoice] = useState("");
  const [ttsRate, setTtsRate] = useState<number>(0);
  const [ttsFormat, setTtsFormat] = useState<string>("mp3");
  const [ttsSaveDir, setTtsSaveDir] = useState(defaultSaveDir);
  const [generatingTts, setGeneratingTts] = useState(false);
  const [ttsOutPath, setTtsOutPath] = useState<string | null>(null);
  const [ttsError, setTtsError] = useState<string | null>(null);

  useEffect(() => {
    setTtsSaveDir(defaultSaveDir);
  }, [defaultSaveDir]);

  useEffect(() => {
    void listTtsVoices()
      .then((list) => {
        setVoices(list);
        if (list.length > 0) setTtsVoice(list[0]);
      })
      .catch(() => {});
  }, []);

  const handleProcessAudio = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!audioInput.trim()) {
      setAudioError("Please select an input media file.");
      return;
    }
    setProcessingAudio(true);
    setAudioError(null);
    setAudioOutPath(null);
    try {
      const out = await processAudioTool({
        inputPath: audioInput.trim(),
        action: audioAction,
        gainDb: audioAction === "gain" ? gainDb : undefined,
        outputFormat: audioOutFmt || undefined,
      });
      setAudioOutPath(out);
      onNotify("Audio processing completed", "success");
    } catch (err) {
      setAudioError(err instanceof Error ? err.message : String(err));
    } finally {
      setProcessingAudio(false);
    }
  };

  const handleGenerateTts = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!ttsText.trim()) {
      setTtsError("Please enter text to synthesize.");
      return;
    }
    setGeneratingTts(true);
    setTtsError(null);
    setTtsOutPath(null);
    try {
      const out = await textToSpeechFile({
        text: ttsText.trim(),
        voice: ttsVoice || undefined,
        rate: ttsRate,
        outputFormat: ttsFormat,
        saveDir: ttsSaveDir.trim() || defaultSaveDir,
      });
      setTtsOutPath(out);
      onNotify("Speech audio generated", "success");
    } catch (err) {
      setTtsError(err instanceof Error ? err.message : String(err));
    } finally {
      setGeneratingTts(false);
    }
  };

  return (
    <div className="media-tools-stack">
      {/* Audio Processor */}
      <form className="media-tool-card" onSubmit={handleProcessAudio}>
        <div className="media-tool-card-title">
          <Volume2 size={14} />
          <span>{L("Audio Processor (Normalize / Gain / Mute Video)", "Xử lý âm thanh (Chuẩn hóa / Tăng giảm dB / Tắt tiếng Video)")}</span>
        </div>

        <div className="idm-confirm-row">
          <label className="idm-confirm-label" htmlFor="mt-aud-in">
            Input Audio / Video File
          </label>
          <div className="input-with-btn">
            <input
              id="mt-aud-in"
              type="text"
              className="idm-standalone-input"
              value={audioInput}
              onChange={(e) => setAudioInput(e.target.value)}
              placeholder="Select a local audio or video file…"
            />
            <button
              type="button"
              className="idm-mini-btn"
              onClick={async () => {
                const p = await pickFile(MEDIA_FILTERS);
                if (p) setAudioInput(p);
              }}
            >
              <FolderOpen size={13} /> Browse
            </button>
          </div>
        </div>

        <div className="media-chip-row">
          <button
            type="button"
            className={`filter-chip ${audioAction === "normalize" ? "active" : ""}`}
            onClick={() => setAudioAction("normalize")}
          >
            Normalize Loudness (EBU R128)
          </button>
          <button
            type="button"
            className={`filter-chip ${audioAction === "gain" ? "active" : ""}`}
            onClick={() => setAudioAction("gain")}
          >
            Adjust Volume (dB)
          </button>
          <button
            type="button"
            className={`filter-chip ${audioAction === "mute_video" ? "active" : ""}`}
            onClick={() => setAudioAction("mute_video")}
          >
            <VolumeX size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} />
            Mute Video (-an)
          </button>
        </div>

        {audioAction === "gain" && (
          <div className="media-range-row">
            <span className="idm-confirm-label">Volume Gain</span>
            <input
              type="range"
              min={-12}
              max={12}
              step={1}
              value={gainDb}
              onChange={(e) => setGainDb(Number(e.target.value))}
              className="range-input"
              style={{ maxWidth: 220 }}
            />
            <strong className="tnum" style={{ minWidth: 46 }}>
              {gainDb > 0 ? `+${gainDb}` : gainDb} dB
            </strong>
          </div>
        )}

        <div className="idm-media-inline-row">
          <div className="idm-trim-group">
            <label className="idm-confirm-label" htmlFor="mt-aud-fmt">
              Output
            </label>
            <select
              id="mt-aud-fmt"
              className="idm-standalone-input"
              style={{ width: 130 }}
              value={audioOutFmt}
              onChange={(e) => setAudioOutFmt(e.target.value)}
              disabled={audioAction === "mute_video"}
            >
              <option value="">Same / Auto</option>
              <option value="mp3">MP3</option>
              <option value="m4a">M4A</option>
              <option value="wav">WAV</option>
              <option value="flac">FLAC</option>
              <option value="mp4">MP4</option>
            </select>
          </div>

          <button
            type="submit"
            className="idm-mini-btn primary"
            disabled={processingAudio}
          >
            {processingAudio ? (
              <>
                <Loader2 size={13} className="spin" /> Processing…
              </>
            ) : (
              <span>Run Audio Tool</span>
            )}
          </button>
        </div>

        {audioError && <div className="dl-error-banner">{audioError}</div>}
        {audioOutPath && <OutputFileBanner path={audioOutPath} />}
      </form>

      {/* Offline Windows SAPI TTS */}
      <form className="media-tool-card" onSubmit={handleGenerateTts}>
        <div className="media-tool-card-title">
          <Mic size={14} />
          <span>{L("Offline Text-to-Speech (Windows SAPI)", "Chuyển văn bản thành giọng nói (Windows TTS)")}</span>
        </div>

        <div className="idm-confirm-row">
          <label className="idm-confirm-label" htmlFor="mt-tts-text">
            Text to Speak
          </label>
          <textarea
            id="mt-tts-text"
            className="form-textarea"
            style={{ minHeight: 74, fontFamily: "inherit" }}
            value={ttsText}
            onChange={(e) => setTtsText(e.target.value)}
            placeholder="Type or paste script to generate offline narration audio…"
          />
        </div>

        <div className="idm-confirm-row-2">
          <div className="idm-confirm-row">
            <label className="idm-confirm-label" htmlFor="mt-tts-voice">
              Voice
            </label>
            <select
              id="mt-tts-voice"
              className="idm-standalone-input"
              value={ttsVoice}
              onChange={(e) => setTtsVoice(e.target.value)}
            >
              {voices.length === 0 ? (
                <option value="">System Default Voice</option>
              ) : (
                voices.map((v) => (
                  <option key={v} value={v}>
                    {v}
                  </option>
                ))
              )}
            </select>
          </div>

          <div className="idm-confirm-row">
            <label className="idm-confirm-label" htmlFor="mt-tts-fmt">
              Output Format
            </label>
            <select
              id="mt-tts-fmt"
              className="idm-standalone-input"
              value={ttsFormat}
              onChange={(e) => setTtsFormat(e.target.value)}
            >
              <option value="mp3">MP3 (.mp3)</option>
              <option value="wav">WAV (.wav)</option>
              <option value="m4a">M4A (.m4a)</option>
            </select>
          </div>
        </div>

        <div className="idm-media-inline-row">
          <div className="media-range-row">
            <span className="idm-confirm-label">Speed</span>
            <input
              type="range"
              min={-5}
              max={5}
              step={1}
              value={ttsRate}
              onChange={(e) => setTtsRate(Number(e.target.value))}
              className="range-input"
              style={{ width: 120 }}
            />
            <strong className="tnum" style={{ minWidth: 26 }}>
              {ttsRate > 0 ? `+${ttsRate}` : ttsRate}
            </strong>
          </div>

          <div className="idm-standalone-footer-right">
            <button
              type="button"
              className="idm-mini-btn"
              onClick={async () => {
                const d = await pickDirectory(ttsSaveDir || undefined);
                if (d) setTtsSaveDir(d);
              }}
              title={ttsSaveDir}
            >
              <FolderOpen size={13} /> Folder
            </button>
            <button
              type="submit"
              className="idm-mini-btn primary"
              disabled={generatingTts}
            >
              {generatingTts ? (
                <>
                  <Loader2 size={13} className="spin" /> Generating…
                </>
              ) : (
                <>
                  <Mic size={13} /> Generate Speech Audio
                </>
              )}
            </button>
          </div>
        </div>

        {ttsError && <div className="dl-error-banner">{ttsError}</div>}
        {ttsOutPath && <OutputFileBanner path={ttsOutPath} />}
      </form>
    </div>
  );
};

// ── TAB 4: SUBTITLES & HARDSUB ─────────────────────────────────────────────

export const SubtitlesStudioTab: React.FC<{
  defaultSaveDir: string;
  cookieSource?: string;
  language?: Language;
  onNotify: (text: string, tone?: "info" | "success" | "warning" | "error") => void;
}> = ({ defaultSaveDir, cookieSource, language, onNotify }) => {
  const L = (en: string, vi: string) => (language === "vi" ? vi : en);
  const [subUrl, setSubUrl] = useState("");
  const [subLang, setSubLang] = useState("vi");
  const [subFormat, setSubFormat] = useState("srt");
  const [subSaveDir, setSubSaveDir] = useState(defaultSaveDir);
  const [subDownloading, setSubDownloading] = useState(false);
  const [subDownloadedFiles, setSubDownloadedFiles] = useState<string[]>([]);
  const [subError, setSubError] = useState<string | null>(null);

  const [localSubPath, setLocalSubPath] = useState("");
  const [localSubTarget, setLocalSubTarget] = useState("txt");
  const [localSubOffsetMs, setLocalSubOffsetMs] = useState<number>(0);
  const [localSubConverting, setLocalSubConverting] = useState(false);
  const [localSubOutput, setLocalSubOutput] = useState<string | null>(null);
  const [localSubError, setLocalSubError] = useState<string | null>(null);

  const [burnVideoPath, setBurnVideoPath] = useState("");
  const [burnSubPath, setBurnSubPath] = useState("");
  const [burning, setBurning] = useState(false);
  const [burnOutPath, setBurnOutPath] = useState<string | null>(null);
  const [burnError, setBurnError] = useState<string | null>(null);

  useEffect(() => {
    setSubSaveDir(defaultSaveDir);
  }, [defaultSaveDir]);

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
      const out = await convertSubtitleFile(
        localSubPath.trim(),
        localSubTarget,
        localSubOffsetMs !== 0 ? localSubOffsetMs : undefined
      );
      setLocalSubOutput(out);
      onNotify("Subtitle converted", "success");
    } catch (err) {
      setLocalSubError(err instanceof Error ? err.message : String(err));
    } finally {
      setLocalSubConverting(false);
    }
  };

  const handleBurnSubtitles = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!burnVideoPath.trim() || !burnSubPath.trim()) {
      setBurnError("Please select both a video file and a .srt/.vtt subtitle file.");
      return;
    }
    setBurning(true);
    setBurnError(null);
    setBurnOutPath(null);
    try {
      const out = await burnSubtitles(burnVideoPath.trim(), burnSubPath.trim());
      setBurnOutPath(out);
      onNotify("Subtitles burned into MP4", "success");
    } catch (err) {
      setBurnError(err instanceof Error ? err.message : String(err));
    } finally {
      setBurning(false);
    }
  };

  return (
    <div className="media-tools-stack">
      <form className="media-tool-card" onSubmit={handleDownloadSubtitles}>
        <div className="media-tool-card-title">
          <Subtitles size={14} />
          <span>{L("Download Subtitles Only", "Tải phụ đề rời")}</span>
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

        <div className="input-with-btn">
          <input
            type="text"
            className="idm-standalone-input"
            value={subSaveDir}
            onChange={(e) => setSubSaveDir(e.target.value)}
            aria-label="Save directory"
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

        {subError && <div className="dl-error-banner">{subError}</div>}
        {subDownloadedFiles.length > 0 && (
          <OutputFileBanner path={subDownloadedFiles[0]} />
        )}
      </form>

      <form className="media-tool-card" onSubmit={handleConvertSubtitle}>
        <div className="media-tool-card-title">
          <FileCode2 size={14} />
          <span>{L("Instant Subtitle Converter (SRT / VTT / ASS / LRC / TXT)", "Chuyển đổi phụ đề (SRT / VTT / ASS / LRC / TXT)")}</span>
        </div>

        <div className="input-with-btn">
          <input
            type="text"
            className="idm-standalone-input"
            value={localSubPath}
            onChange={(e) => setLocalSubPath(e.target.value)}
            placeholder="Pick a .srt, .vtt, .ass, or .lrc file…"
          />
          <button
            type="button"
            className="idm-mini-btn"
            onClick={async () => {
              const p = await pickFile([
                { name: "Subtitles", extensions: ["srt", "vtt", "ass", "lrc"] },
              ]);
              if (p) setLocalSubPath(p);
            }}
          >
            <FolderOpen size={13} /> Browse
          </button>
          <select
            className="idm-standalone-input"
            style={{ width: 96 }}
            value={localSubTarget}
            onChange={(e) => setLocalSubTarget(e.target.value)}
          >
            <option value="srt">SRT</option>
            <option value="vtt">VTT</option>
            <option value="ass">ASS</option>
            <option value="lrc">LRC</option>
            <option value="txt">TXT</option>
          </select>
          <button
            type="submit"
            className="idm-mini-btn primary"
            disabled={localSubConverting}
          >
            {localSubConverting ? <Loader2 size={13} className="spin" /> : "Convert"}
          </button>
        </div>

        <div className="idm-media-inline-row">
          <div className="idm-trim-group">
            <label className="idm-confirm-label" htmlFor="mt-sub-offset">
              {L("Time Offset (ms)", "Độ lệch thời gian (ms)")}
            </label>
            <input
              id="mt-sub-offset"
              type="number"
              step={100}
              className="idm-standalone-input idm-trim-input tnum"
              style={{ width: 92 }}
              value={localSubOffsetMs}
              onChange={(e) => setLocalSubOffsetMs(Number(e.target.value) || 0)}
            />
            <button
              type="button"
              className="idm-mini-btn tnum"
              onClick={() => setLocalSubOffsetMs((v) => v - 500)}
            >
              -500ms
            </button>
            <button
              type="button"
              className="idm-mini-btn tnum"
              onClick={() => setLocalSubOffsetMs((v) => v + 500)}
            >
              +500ms
            </button>
          </div>
        </div>

        {localSubError && <div className="dl-error-banner">{localSubError}</div>}
        {localSubOutput && <OutputFileBanner path={localSubOutput} />}
      </form>

      <form className="media-tool-card" onSubmit={handleBurnSubtitles}>
        <div className="media-tool-card-title">
          <Film size={14} />
          <span>{L("Burn Subtitles into Video (Hardsub MP4)", "Gắn cứng phụ đề vào Video (Hardsub MP4)")}</span>
        </div>

        <div className="idm-confirm-row-2">
          <div className="input-with-btn">
            <input
              type="text"
              className="idm-standalone-input"
              value={burnVideoPath}
              onChange={(e) => setBurnVideoPath(e.target.value)}
              placeholder="Select video (.mp4/.mkv)…"
            />
            <button
              type="button"
              className="idm-mini-btn"
              onClick={async () => {
                const p = await pickFile(VIDEO_FILTERS);
                if (p) setBurnVideoPath(p);
              }}
            >
              <FolderOpen size={13} />
            </button>
          </div>

          <div className="input-with-btn">
            <input
              type="text"
              className="idm-standalone-input"
              value={burnSubPath}
              onChange={(e) => setBurnSubPath(e.target.value)}
              placeholder="Select subtitle (.srt/.vtt)…"
            />
            <button
              type="button"
              className="idm-mini-btn"
              onClick={async () => {
                const p = await pickFile([{ name: "Subtitles", extensions: ["srt", "vtt"] }]);
                if (p) setBurnSubPath(p);
              }}
            >
              <FolderOpen size={13} />
            </button>
          </div>
        </div>

        <div style={{ display: "flex", justifyContent: "flex-end" }}>
          <button type="submit" className="idm-mini-btn primary" disabled={burning}>
            {burning ? (
              <>
                <Loader2 size={13} className="spin" /> Burning…
              </>
            ) : (
              <span>Burn into MP4</span>
            )}
          </button>
        </div>

        {burnError && <div className="dl-error-banner">{burnError}</div>}
        {burnOutPath && <OutputFileBanner path={burnOutPath} />}
      </form>
    </div>
  );
};

// ── TAB 5: CHANNEL / PLAYLIST ──────────────────────────────────────────────

type ChannelQuality = "4k" | "1080p" | "720p" | "best_mp4" | "audio_m4a" | "audio_mp3";

export const ChannelPlaylistTab: React.FC<{
  defaultSaveDir: string;
  defaultConnections: number;
  cookieSource?: string;
  language?: Language;
  onQueueRequests: (requests: AddDownloadRequest[]) => Promise<void>;
}> = ({ defaultSaveDir, defaultConnections, cookieSource, language, onQueueRequests }) => {
  void language;
  const [channelUrl, setChannelUrl] = useState("");
  const [rangeStart, setRangeStart] = useState<number>(1);
  const [rangeEnd, setRangeEnd] = useState<number>(50);
  const [channelQuality, setChannelQuality] = useState<ChannelQuality>("best_mp4");
  const [titleFilter, setTitleFilter] = useState("");
  const [fetchingChannel, setFetchingChannel] = useState(false);
  const [channelError, setChannelError] = useState<string | null>(null);
  const [entries, setEntries] = useState<PlaylistEntry[]>([]);
  const [selectedUrls, setSelectedUrls] = useState<Set<string>>(new Set());
  const [queueingChannel, setQueueingChannel] = useState(false);

  const visibleEntries = useMemo(() => {
    const q = titleFilter.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter((e) => e.title.toLowerCase().includes(q));
  }, [entries, titleFilter]);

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
      if (list.length === 0) setChannelError("No videos found in this range.");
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
    const picked = visibleEntries.filter((e) => selectedUrls.has(e.url));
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
        channelQuality === "4k"
          ? "bv*[height<=2160]+ba/b[height<=2160]/b"
          : channelQuality === "1080p"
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
            />
            <span className="idm-trim-sep">–</span>
            <input
              type="number"
              min={1}
              className="idm-standalone-input idm-trim-input tnum"
              value={rangeEnd}
              onChange={(e) => setRangeEnd(Number(e.target.value) || 50)}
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
              onChange={(e) => setChannelQuality(e.target.value as ChannelQuality)}
            >
              <option value="best_mp4">Best MP4</option>
              <option value="4k">4K 2160p</option>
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
            <div className="idm-search-box" style={{ flex: 1, maxWidth: 260 }}>
              <Search size={13} />
              <input
                type="text"
                value={titleFilter}
                onChange={(e) => setTitleFilter(e.target.value)}
                placeholder="Filter by title…"
                style={{ width: "100%" }}
              />
            </div>

            <div className="idm-standalone-footer-right">
              <button
                type="button"
                className="idm-mini-btn"
                onClick={() =>
                  setSelectedUrls(new Set(visibleEntries.map((e) => e.url)))
                }
              >
                All
              </button>
              <button
                type="button"
                className="idm-mini-btn"
                onClick={() => setSelectedUrls(new Set())}
              >
                None
              </button>
              <button
                type="button"
                className="idm-mini-btn primary tnum"
                disabled={selectedUrls.size === 0 || queueingChannel}
                onClick={() => void handleQueueChannel()}
              >
                <Download size={13} /> Queue (
                {visibleEntries.filter((e) => selectedUrls.has(e.url)).length})
              </button>
            </div>
          </div>

          <div className="media-channel-list">
            {visibleEntries.map((entry) => {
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
  );
};

// ── TAB 6: INSPECTOR & FRAME EXTRACTOR ─────────────────────────────────────

export const InspectorFrameTab: React.FC<{
  language?: Language;
  onNotify: (text: string, tone?: "info" | "success" | "warning" | "error") => void;
}> = ({ language, onNotify }) => {
  const L = (en: string, vi: string) => (language === "vi" ? vi : en);
  const [filePath, setFilePath] = useState("");
  const [inspecting, setInspecting] = useState(false);
  const [info, setInfo] = useState<LocalMediaInfo | null>(null);
  const [inspectError, setInspectError] = useState<string | null>(null);

  const [timestamp, setTimestamp] = useState("00:00:05");
  const [frameFmt, setFrameFmt] = useState<"png" | "jpg">("png");
  const [extracting, setExtracting] = useState(false);
  const [frameOutPath, setFrameOutPath] = useState<string | null>(null);
  const [frameError, setFrameError] = useState<string | null>(null);

  const runInspect = async (target: string) => {
    if (!target.trim()) return;
    setInspecting(true);
    setInspectError(null);
    try {
      const data = await inspectLocalMedia(target.trim());
      setInfo(data);
    } catch (err) {
      setInspectError(err instanceof Error ? err.message : String(err));
      setInfo(null);
    } finally {
      setInspecting(false);
    }
  };

  const handleExtractFrame = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!filePath.trim()) {
      setFrameError("Please select a video file first.");
      return;
    }
    setExtracting(true);
    setFrameError(null);
    setFrameOutPath(null);
    try {
      const out = await extractVideoFrame(
        filePath.trim(),
        timestamp.trim() || "00:00:05",
        frameFmt
      );
      setFrameOutPath(out);
      onNotify("Thumbnail frame extracted", "success");
    } catch (err) {
      setFrameError(err instanceof Error ? err.message : String(err));
    } finally {
      setExtracting(false);
    }
  };

  return (
    <div className="media-tools-stack">
      <div className="media-tool-card">
        <div className="media-tool-card-title">
          <Info size={14} />
          <span>{L("Local Media Inspector", "Kiểm tra thông số tệp Media")}</span>
        </div>

        <div className="input-with-btn">
          <input
            type="text"
            className="idm-standalone-input"
            value={filePath}
            onChange={(e) => setFilePath(e.target.value)}
            placeholder="Pick any local video or audio file to inspect…"
          />
          <button
            type="button"
            className="idm-mini-btn"
            onClick={async () => {
              const p = await pickFile(MEDIA_FILTERS);
              if (p) {
                setFilePath(p);
                void runInspect(p);
              }
            }}
          >
            <FolderOpen size={13} /> Browse
          </button>
          <button
            type="button"
            className="idm-mini-btn primary"
            disabled={inspecting || !filePath.trim()}
            onClick={() => void runInspect(filePath)}
          >
            {inspecting ? <Loader2 size={13} className="spin" /> : "Inspect"}
          </button>
        </div>

        {inspectError && <div className="dl-error-banner">{inspectError}</div>}

        {info && (
          <div className="media-meta-grid tnum">
            <div className="media-meta-cell">
              <span className="k">File</span>
              <strong className="v" title={info.filename}>
                {info.filename}
              </strong>
            </div>
            <div className="media-meta-cell">
              <span className="k">Size</span>
              <strong className="v">{formatBytes(info.fileSize)}</strong>
            </div>
            <div className="media-meta-cell">
              <span className="k">Duration</span>
              <strong className="v">
                {info.durationSecs ? formatEta(info.durationSecs) : "—"}
              </strong>
            </div>
            <div className="media-meta-cell">
              <span className="k">Bitrate</span>
              <strong className="v">
                {info.bitrateKbps ? `${info.bitrateKbps.toLocaleString()} kbps` : "—"}
              </strong>
            </div>
            <div className="media-meta-cell">
              <span className="k">Video Codec</span>
              <strong className="v">{info.videoCodec || "—"}</strong>
            </div>
            <div className="media-meta-cell">
              <span className="k">Resolution / FPS</span>
              <strong className="v">
                {info.width && info.height
                  ? `${info.width}×${info.height}${info.fps ? ` @ ${info.fps} fps` : ""}`
                  : "—"}
              </strong>
            </div>
            <div className="media-meta-cell">
              <span className="k">Audio Codec</span>
              <strong className="v">{info.audioCodec || "—"}</strong>
            </div>
            <div className="media-meta-cell">
              <span className="k">Audio Spec</span>
              <strong className="v">
                {info.sampleRate
                  ? `${(info.sampleRate / 1000).toFixed(1)} kHz${
                      info.channels ? ` · ${info.channels}` : ""
                    }`
                  : info.channels || "—"}
              </strong>
            </div>
          </div>
        )}
      </div>

      <form className="media-tool-card" onSubmit={handleExtractFrame}>
        <div className="media-tool-card-title">
          <Camera size={14} />
          <span>{L("Extract Thumbnail Frame", "Trích xuất ảnh khung hình (Thumbnail)")}</span>
        </div>

        <div className="idm-media-inline-row">
          <div className="idm-trim-group">
            <span className="idm-confirm-label">Timestamp</span>
            <input
              type="text"
              className="idm-standalone-input idm-trim-input tnum"
              style={{ width: 94 }}
              value={timestamp}
              onChange={(e) => setTimestamp(e.target.value)}
              placeholder="00:00:05"
            />
            <select
              className="idm-standalone-input"
              style={{ width: 82 }}
              value={frameFmt}
              onChange={(e) => setFrameFmt(e.target.value as "png" | "jpg")}
            >
              <option value="png">PNG</option>
              <option value="jpg">JPG</option>
            </select>
          </div>

          <button
            type="submit"
            className="idm-mini-btn primary"
            disabled={extracting || !filePath.trim()}
          >
            {extracting ? (
              <>
                <Loader2 size={13} className="spin" /> Extracting…
              </>
            ) : (
              <>
                <Camera size={13} /> Extract Frame
              </>
            )}
          </button>
        </div>

        {frameError && <div className="dl-error-banner">{frameError}</div>}
        {frameOutPath && <OutputFileBanner path={frameOutPath} />}
      </form>
    </div>
  );
};
