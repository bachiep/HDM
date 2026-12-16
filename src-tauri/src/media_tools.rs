//! HDM v2.4.0 Pro Media Studio:
//! - Standalone Subtitle Downloader (`yt-dlp --skip-download --write-subs`)
//! - Pure-Rust Subtitle Converter (`.srt` <-> `.vtt` <-> `.txt`)
//! - Local FFmpeg Media Converter & Trimmer (`mp4`, `mkv`, `webm`, `mov`, `avi`, `mp3`, `m4a`, `wav`, `flac`, `ogg`, `opus`, `gif`)
//! - Merge / Concat, Video+Audio Muxer, Smart Compressor, Audio Processor, Hardsub Burner, Frame Extractor, Media Inspector, Offline Windows SAPI TTS

use crate::engine::validate_url;
use crate::models::MediaToolProgress;
use crate::ytdlp::{
    apply_common_ytdlp_flags, apply_cookie_arg, resolve_ffmpeg_path, resolve_ffprobe_path,
    resolve_ytdlp_path, validate_media_target, validate_subtitle_lang, validate_trim_timestamp,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

static MEDIA_APP_HANDLE: OnceLock<StdMutex<Option<AppHandle>>> = OnceLock::new();
static MEDIA_ACTIVE_CANCEL: OnceLock<StdMutex<Option<watch::Sender<bool>>>> = OnceLock::new();

pub fn attach_app_handle(handle: AppHandle) {
    let lock = MEDIA_APP_HANDLE.get_or_init(|| StdMutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(handle);
    }
}

pub fn cancel_active_media_job() -> bool {
    let lock = MEDIA_ACTIVE_CANCEL.get_or_init(|| StdMutex::new(None));
    if let Ok(guard) = lock.lock() {
        if let Some(ref tx) = *guard {
            let _ = tx.send(true);
            return true;
        }
    }
    false
}

fn emit_media_progress(progress: MediaToolProgress) {
    if let Some(lock) = MEDIA_APP_HANDLE.get() {
        if let Ok(guard) = lock.lock() {
            if let Some(ref app) = *guard {
                let _ = app.emit("media-tool-progress", progress);
            }
        }
    }
}

fn begin_media_job_cancel_guard() -> watch::Receiver<bool> {
    let (tx, rx) = watch::channel(false);
    let lock = MEDIA_ACTIVE_CANCEL.get_or_init(|| StdMutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(tx);
    }
    rx
}

fn clear_media_job_cancel_guard() {
    if let Some(lock) = MEDIA_ACTIVE_CANCEL.get() {
        if let Ok(mut guard) = lock.lock() {
            *guard = None;
        }
    }
}

async fn kill_ffmpeg_tree(child: &mut tokio::process::Child) {
    #[cfg(target_os = "windows")]
    {
        if let Some(pid) = child.id() {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut tk = Command::new("taskkill");
            tk.args(["/F", "/T", "/PID", &pid.to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let _ = tk.status().await;
        }
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

const MAX_SUBTITLE_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LocalMediaInfo {
    pub filename: String,
    pub format: String,
    pub duration_secs: Option<f64>,
    pub file_size: u64,
    pub video_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub audio_codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<String>,
    pub bitrate_kbps: Option<u64>,
}

pub fn validate_subtitle_target_format(raw: &str, allow_txt: bool) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "srt" | "vtt" => Ok(lower),
        "ass" | "lrc" | "txt" if allow_txt => Ok(lower),
        _ => Err(format!("Unsupported subtitle format '{}'", raw)),
    }
}

pub fn validate_media_output_format(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "mp3" | "m4a" | "wav" | "flac" | "ogg" | "opus" | "gif"
    ) {
        Ok(lower)
    } else {
        Err(format!("Unsupported media output format '{}'", raw))
    }
}

pub fn validate_resolution(raw: &str) -> Result<u32, String> {
    let clean = raw.trim().to_ascii_lowercase();
    let normalized = clean.strip_suffix('p').unwrap_or(&clean);
    match normalized {
        "2160" | "4k" => Ok(2160),
        "1080" => Ok(1080),
        "720" => Ok(720),
        "480" => Ok(480),
        _ => Err(format!("Unsupported resolution '{}'", raw)),
    }
}

pub fn validate_quality_preset(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "high" | "balanced" | "small" => Ok(lower),
        _ => Err(format!("Unsupported quality preset '{}'", raw)),
    }
}

pub fn validate_encoder_allowlist(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "auto"
            | "libx264"
            | "libx265"
            | "h264_nvenc"
            | "hevc_nvenc"
            | "h264_qsv"
            | "hevc_qsv"
            | "h264_amf"
            | "hevc_amf"
    ) {
        Ok(lower)
    } else {
        Err(format!("Unsupported encoder '{}'", raw))
    }
}

pub fn validate_audio_bitrate(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "320k" | "256k" | "192k" | "160k" | "128k" | "96k" | "64k"
    ) {
        Ok(lower)
    } else {
        Err(format!("Unsupported audio bitrate '{}'", raw))
    }
}

fn is_timestamp_line(line: &str) -> bool {
    line.contains("-->")
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn parse_ts_to_ms(ts: &str) -> Option<i64> {
    let time_only = ts.trim().split_whitespace().next().unwrap_or(ts.trim());
    let norm = time_only.replace(',', ".");
    let (hms, frac) = match norm.split_once('.') {
        Some((l, r)) => (l, r),
        None => (norm.as_str(), "0"),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    let (h, m, s) = match parts.as_slice() {
        [mm, ss] => (0i64, mm.parse::<i64>().ok()?, ss.parse::<i64>().ok()?),
        [hh, mm, ss] => (
            hh.parse::<i64>().ok()?,
            mm.parse::<i64>().ok()?,
            ss.parse::<i64>().ok()?,
        ),
        _ => return None,
    };
    let mut ms_str = frac.chars().take(3).collect::<String>();
    while ms_str.len() < 3 {
        ms_str.push('0');
    }
    let ms = ms_str.parse::<i64>().ok()?;
    Some(((h * 3600) + (m * 60) + s) * 1000 + ms)
}

fn format_ms_srt(ms: i64) -> String {
    let clamped = ms.max(0);
    let h = clamped / 3_600_000;
    let m = (clamped % 3_600_000) / 60_000;
    let s = (clamped % 60_000) / 1000;
    let rem = clamped % 1000;
    format!("{:02}:{:02}:{:02},{:03}", h, m, s, rem)
}

fn format_ms_vtt(ms: i64) -> String {
    format_ms_srt(ms).replace(',', ".")
}

fn format_ms_ass(ms: i64) -> String {
    let clamped = ms.max(0);
    let h = clamped / 3_600_000;
    let m = (clamped % 3_600_000) / 60_000;
    let s = (clamped % 60_000) / 1000;
    let cs = (clamped % 1000) / 10;
    format!("{}:{:02}:{:02}.{:02}", h, m, s, cs)
}

fn format_ms_lrc(ms: i64) -> String {
    let clamped = ms.max(0);
    let total_m = clamped / 60_000;
    let s = (clamped % 60_000) / 1000;
    let cs = (clamped % 1000) / 10;
    format!("{:02}:{:02}.{:02}", total_m, s, cs)
}

fn strip_ass_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_brace = false;
    for c in s.chars() {
        match c {
            '{' => in_brace = true,
            '}' => in_brace = false,
            _ if !in_brace => out.push(c),
            _ => {}
        }
    }
    out.replace(r"\N", "\n").replace(r"\n", "\n")
}

/// Pure-Rust subtitle converter supporting `.srt`, `.vtt`, `.ass`, `.lrc`, and plain `.txt` transcript,
/// with optional timestamp shift (`offset_ms`, clamped at `0 ms`).
pub fn convert_subtitle_content_with_offset(
    raw: &str,
    target_fmt: &str,
    offset_ms: Option<i64>,
) -> Result<String, String> {
    let fmt = validate_subtitle_target_format(target_fmt, true)?;
    let clean = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let shift = offset_ms.unwrap_or(0);

    // Parse cues as `(start_ms, end_ms, text_lines)`
    let mut cues: Vec<(i64, i64, Vec<String>)> = Vec::new();

    if clean.lines().any(|l| l.trim_start().starts_with("Dialogue:")) {
        for line in clean.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Dialogue:") {
                let parts: Vec<&str> = rest.splitn(10, ',').collect();
                if parts.len() == 10 {
                    if let (Some(s), Some(e)) = (parse_ts_to_ms(parts[1]), parse_ts_to_ms(parts[2])) {
                        let body: Vec<String> = strip_ass_tags(parts[9])
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .map(String::from)
                            .collect();
                        if !body.is_empty() {
                            cues.push(((s + shift).max(0), (e + shift).max(0), body));
                        }
                    }
                }
            }
        }
    } else if clean.lines().any(|l| {
        let t = l.trim();
        t.starts_with('[') && t.contains(']') && !t.starts_with("[Script") && !t.starts_with("[V4") && !t.starts_with("[Events")
    }) && !clean.contains("-->")
    {
        let mut raw_lrc: Vec<(i64, String)> = Vec::new();
        for line in clean.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix('[') {
                if let Some((tag, txt)) = rest.split_once(']') {
                    if let Some(ms) = parse_ts_to_ms(tag) {
                        let body = txt.trim().to_string();
                        if !body.is_empty() {
                            raw_lrc.push(((ms + shift).max(0), body));
                        }
                    }
                }
            }
        }
        for i in 0..raw_lrc.len() {
            let start = raw_lrc[i].0;
            let end = raw_lrc.get(i + 1).map(|x| x.0).unwrap_or(start + 3000).max(start + 500);
            cues.push((start, end, vec![raw_lrc[i].1.clone()]));
        }
    } else {
        for block in clean.split("\n\n") {
            let lines: Vec<&str> = block.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            if lines.is_empty() {
                continue;
            }
            let first = lines[0];
            if first.starts_with("WEBVTT")
                || first.starts_with("NOTE")
                || first.starts_with("STYLE")
                || first.starts_with("REGION")
            {
                continue;
            }
            if let Some(idx) = lines.iter().position(|l| is_timestamp_line(l)) {
                if let Some((s_str, e_str)) = lines[idx].split_once("-->") {
                    if let (Some(s), Some(e)) = (parse_ts_to_ms(s_str), parse_ts_to_ms(e_str)) {
                        let body: Vec<String> = lines[idx + 1..]
                            .iter()
                            .map(|l| strip_html_tags(l).trim().to_string())
                            .filter(|l| !l.is_empty())
                            .collect();
                        if !body.is_empty() {
                            cues.push(((s + shift).max(0), (e + shift).max(0), body));
                        }
                    }
                }
            }
        }
    }

    match fmt.as_str() {
        "vtt" => {
            let mut out = String::from("WEBVTT\n\n");
            for (s, e, body) in cues {
                out.push_str(&format!("{} --> {}\n", format_ms_vtt(s), format_ms_vtt(e)));
                for line in body {
                    out.push_str(&line);
                    out.push('\n');
                }
                out.push('\n');
            }
            Ok(out)
        }
        "srt" => {
            let mut out = String::new();
            for (i, (s, e, body)) in cues.into_iter().enumerate() {
                out.push_str(&format!("{}\n{} --> {}\n", i + 1, format_ms_srt(s), format_ms_srt(e)));
                for line in body {
                    out.push_str(&line);
                    out.push('\n');
                }
                out.push('\n');
            }
            Ok(out)
        }
        "ass" => {
            let mut out = String::from(
                "[Script Info]\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H64000000,0,0,0,0,100,100,0,0,1,2,1,2,20,20,24,1\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
            );
            for (s, e, body) in cues {
                out.push_str(&format!(
                    "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
                    format_ms_ass(s),
                    format_ms_ass(e),
                    body.join(r"\N")
                ));
            }
            Ok(out)
        }
        "lrc" => {
            let mut out = String::new();
            for (s, _e, body) in cues {
                out.push_str(&format!("[{}]{}\n", format_ms_lrc(s), body.join(" ")));
            }
            Ok(out)
        }
        "txt" => {
            let mut lines_out: Vec<String> = Vec::new();
            for (_s, _e, body) in cues {
                for line in body {
                    if lines_out.last() != Some(&line) {
                        lines_out.push(line);
                    }
                }
            }
            Ok(lines_out.join("\n") + "\n")
        }
        _ => Err(format!("Unsupported target format '{}'", fmt)),
    }
}

pub fn convert_subtitle_content(raw: &str, target_fmt: &str) -> Result<String, String> {
    convert_subtitle_content_with_offset(raw, target_fmt, None)
}

fn unique_sibling_path(input: &Path, suffix_tag: Option<&str>, new_ext: &str) -> PathBuf {
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let tag = suffix_tag.unwrap_or("");
    let candidate = parent.join(format!("{}{}.{}", stem, tag, new_ext));
    if !candidate.exists() && candidate != input {
        return candidate;
    }
    for i in 1..=999u32 {
        let next = parent.join(format!("{}{} ({}).{}", stem, tag, i, new_ext));
        if !next.exists() {
            return next;
        }
    }
    parent.join(format!(
        "{}{}_{}.{}",
        stem,
        tag,
        uuid::Uuid::new_v4().simple(),
        new_ext
    ))
}

/// Converts a local `.srt`/`.vtt`/`.ass`/`.lrc` file to `.srt`, `.vtt`, `.ass`, `.lrc`, or `.txt` using pure Rust.
pub async fn convert_subtitle_file(
    input_path: String,
    target_format: String,
    offset_ms: Option<i64>,
) -> Result<String, String> {
    let fmt = validate_subtitle_target_format(&target_format, true)?;
    let in_path = tokio::fs::canonicalize(input_path.trim())
        .await
        .map_err(|_| format!("Subtitle file not found: {}", input_path))?;
    let meta = tokio::fs::metadata(&in_path)
        .await
        .map_err(|_| format!("Subtitle file not found: {}", input_path))?;
    if !meta.is_file() || meta.len() > MAX_SUBTITLE_BYTES {
        return Err("Invalid or oversized subtitle file (max 20 MiB)".to_string());
    }

    let raw = tokio::fs::read_to_string(&in_path)
        .await
        .map_err(|e| format!("Failed reading subtitle file: {}", e))?;
    let converted = convert_subtitle_content_with_offset(&raw, &fmt, offset_ms)?;
    let out_path = unique_sibling_path(&in_path, None, &fmt);
    tokio::fs::write(&out_path, converted.as_bytes())
        .await
        .map_err(|e| format!("Failed writing converted subtitle: {}", e))?;
    Ok(out_path.to_string_lossy().to_string())
}

/// Downloads standalone subtitle file(s) (`--skip-download`) via `yt-dlp`.
pub async fn download_subtitle_only(
    url: String,
    lang: String,
    format: String,
    save_dir: String,
    cookie_source: Option<String>,
    configured_ffmpeg: &str,
) -> Result<Vec<String>, String> {
    let validated_url = validate_url(&url)?;
    validate_media_target(&validated_url)?;
    let valid_lang = validate_subtitle_lang(&lang)?;
    let valid_fmt = validate_subtitle_target_format(&format, false)?;

    let dir = PathBuf::from(save_dir.trim());
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Failed creating save dir {:?}: {}", dir, e))?;

    let started = SystemTime::now();
    let template = dir.join("%(title).120B.%(ext)s").to_string_lossy().to_string();

    let has_ffmpeg_suite =
        resolve_ffmpeg_path(configured_ffmpeg).is_some()
            && resolve_ffprobe_path(configured_ffmpeg).is_some();

    let mut cmd = Command::new(resolve_ytdlp_path());
    cmd.arg("--skip-download")
        .arg("--no-warnings")
        .arg("--no-playlist")
        .arg("--write-subs")
        .arg("--write-auto-subs")
        .arg("--sub-langs")
        .arg(&valid_lang);
    if has_ffmpeg_suite {
        cmd.arg("--convert-subs").arg(&valid_fmt);
    }
    cmd.arg("-o").arg(&template);
    apply_common_ytdlp_flags(&mut cmd);

    if let Some(ff) = resolve_ffmpeg_path(configured_ffmpeg) {
        cmd.arg("--ffmpeg-location")
            .arg(ff.parent().unwrap_or(&ff));
    }
    apply_cookie_arg(&mut cmd, cookie_source.as_deref());
    cmd.arg("--").arg(validated_url.as_str());

    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(45), cmd.output())
        .await
        .map_err(|_| "Subtitle download timed out".to_string())?
        .map_err(|e| format!("Failed spawning yt-dlp: {}", e))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("yt-dlp subtitle download failed: {}", err.trim()));
    }

    let cutoff = started.checked_sub(Duration::from_secs(2)).unwrap_or(started);
    let mut created = Vec::new();
    let mut fallback_raw = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let p = entry.path();
            let Ok(meta) = entry.metadata().await else { continue };
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            if !meta.modified().is_ok_and(|m| m >= cutoff) {
                continue;
            }
            let ext_lc = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            if ext_lc == valid_fmt {
                created.push(p.to_string_lossy().to_string());
            } else if matches!(ext_lc.as_str(), "vtt" | "srt" | "ass") {
                fallback_raw.push(p);
            }
        }
    }

    // Pure-Rust fallback conversion when yt-dlp skipped `--convert-subs` (e.g. missing ffprobe)
    if created.is_empty() && !fallback_raw.is_empty() {
        for raw_path in fallback_raw {
            if let Ok(raw_text) = tokio::fs::read_to_string(&raw_path).await {
                if let Ok(converted) = convert_subtitle_content_with_offset(&raw_text, &valid_fmt, None) {
                    let target_path = unique_sibling_path(&raw_path, None, &valid_fmt);
                    if tokio::fs::write(&target_path, converted.as_bytes()).await.is_ok() {
                        let _ = tokio::fs::remove_file(&raw_path).await;
                        created.push(target_path.to_string_lossy().to_string());
                    }
                }
            }
        }
    }

    if created.is_empty() {
        return Err(format!(
            "No subtitles were found for language '{}'",
            valid_lang
        ));
    }

    Ok(created)
}

/// Builds FFmpeg CLI arguments, using `-c copy` for fast lossless stream-copy trim
/// when input/output extensions match and no re-encoding options are requested.
pub fn build_ffmpeg_args(
    in_path: &Path,
    out_path: &Path,
    out_fmt: &str,
    bitrate: Option<&str>,
    trim_start: Option<&str>,
    trim_end: Option<&str>,
) -> Vec<String> {
    build_ffmpeg_args_v2(
        in_path,
        out_path,
        out_fmt,
        bitrate,
        trim_start,
        trim_end,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_ffmpeg_args_v2(
    in_path: &Path,
    out_path: &Path,
    out_fmt: &str,
    bitrate: Option<&str>,
    trim_start: Option<&str>,
    trim_end: Option<&str>,
    resolution_height: Option<u32>,
    quality: Option<&str>,
    encoder: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["-y".to_string()];
    if let Some(s) = trim_start {
        args.push("-ss".to_string());
        args.push(s.to_string());
    }
    if let Some(e) = trim_end {
        args.push("-to".to_string());
        args.push(e.to_string());
    }
    args.push("-i".to_string());
    args.push(in_path.to_string_lossy().to_string());

    let in_ext = in_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let same_ext = !in_ext.is_empty() && in_ext == out_fmt;
    let is_trim = trim_start.is_some() || trim_end.is_some();
    let is_audio_only = matches!(out_fmt, "mp3" | "m4a" | "wav" | "flac" | "ogg" | "opus");
    let custom_enc = encoder.filter(|e| *e != "auto");

    if same_ext
        && is_trim
        && bitrate.is_none()
        && out_fmt != "gif"
        && resolution_height.is_none()
        && quality.is_none()
        && custom_enc.is_none()
    {
        args.push("-c".to_string());
        args.push("copy".to_string());
    } else if is_audio_only {
        args.push("-vn".to_string());
        if let Some(br) = bitrate {
            args.push("-b:a".to_string());
            args.push(br.to_string());
        }
    } else if out_fmt == "gif" {
        let width_expr = match resolution_height {
            Some(2160) => "1280",
            Some(1080) => "800",
            Some(720) => "640",
            Some(480) => "480",
            _ => "640",
        };
        args.push("-vf".to_string());
        args.push(format!(
            "fps=15,scale={}:-1:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse",
            width_expr
        ));
    } else {
        if let Some(h) = resolution_height {
            args.push("-vf".to_string());
            args.push(format!("scale=-2:{}", h));
        }
        if let Some(enc) = custom_enc {
            args.push("-c:v".to_string());
            args.push(enc.to_string());
        }
        if let Some(q) = quality {
            let enc_name = custom_enc.unwrap_or("libx264");
            if enc_name.ends_with("_nvenc") {
                args.push("-cq".to_string());
                args.push(match q {
                    "high" => "19",
                    "small" => "30",
                    _ => "24",
                }.to_string());
            } else if enc_name.ends_with("_qsv") {
                args.push("-global_quality".to_string());
                args.push(match q {
                    "high" => "19",
                    "small" => "30",
                    _ => "24",
                }.to_string());
            } else if enc_name.ends_with("_amf") {
                args.push("-qp_i".to_string());
                args.push(match q {
                    "high" => "19",
                    "small" => "30",
                    _ => "24",
                }.to_string());
            } else if out_fmt == "webm" && custom_enc.is_none() {
                args.push("-crf".to_string());
                args.push(match q {
                    "high" => "20",
                    "small" => "35",
                    _ => "28",
                }.to_string());
                args.push("-b:v".to_string());
                args.push("0".to_string());
            } else {
                args.push("-crf".to_string());
                args.push(match q {
                    "high" => "18",
                    "small" => "28",
                    _ => "23",
                }.to_string());
            }
        }
        if let Some(br) = bitrate {
            args.push("-b:a".to_string());
            args.push(br.to_string());
        }
    }

    args.push(out_path.to_string_lossy().to_string());
    args
}

pub fn parse_available_encoders(stdout: &str) -> Vec<String> {
    const TARGET_ENCODERS: &[&str] = &[
        "h264_nvenc",
        "hevc_nvenc",
        "h264_qsv",
        "hevc_qsv",
        "h264_amf",
        "hevc_amf",
        "libx264",
        "libx265",
    ];
    let mut found = Vec::new();
    for &enc in TARGET_ENCODERS {
        if stdout
            .lines()
            .any(|l| l.split_whitespace().nth(1) == Some(enc))
        {
            found.push(enc.to_string());
        }
    }
    found
}

pub async fn get_available_encoders(configured_ffmpeg: &str) -> Result<Vec<String>, String> {
    let Some(ffmpeg_exe) = resolve_ffmpeg_path(configured_ffmpeg) else {
        return Ok(Vec::new());
    };
    let mut cmd = Command::new(ffmpeg_exe);
    cmd.arg("-hide_banner")
        .arg("-encoders")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .map_err(|_| "FFmpeg encoder query timed out".to_string())?
        .map_err(|e| format!("Failed spawning ffmpeg: {}", e))?;
    if !out.status.success() {
        return Ok(Vec::new());
    }
    Ok(parse_available_encoders(&String::from_utf8_lossy(&out.stdout)))
}

fn strip_windows_unc_prefix(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

async fn canonicalize_nonempty_file(raw: &str, label: &str) -> Result<(PathBuf, u64), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{} path is empty", label));
    }
    let canon = tokio::fs::canonicalize(trimmed)
        .await
        .map_err(|_| format!("{} file not found: {}", label, raw))?;
    let meta = tokio::fs::metadata(&canon)
        .await
        .map_err(|_| format!("{} file not found: {}", label, raw))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(format!("{} file is missing or empty", label));
    }
    Ok((canon, meta.len()))
}

fn require_ffmpeg(configured_ffmpeg: &str) -> Result<PathBuf, String> {
    resolve_ffmpeg_path(configured_ffmpeg).ok_or_else(|| {
        "FFmpeg is required for this media tool. Click 'Install FFmpeg' first.".to_string()
    })
}

async fn probe_input_duration_secs(ffmpeg_exe: &Path, args: &[String]) -> Option<f64> {
    let input_arg = args
        .windows(2)
        .find(|w| w[0] == "-i")
        .map(|w| w[1].as_str())?;
    if input_arg.ends_with(".txt") || !Path::new(input_arg).is_file() {
        return None;
    }
    let mut cmd = Command::new(ffmpeg_exe);
    cmd.arg("-hide_banner")
        .arg("-i")
        .arg(input_arg)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = tokio::time::timeout(Duration::from_secs(5), cmd.output())
        .await
        .ok()?
        .ok()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    parse_ffmpeg_inspect_output("probe", 1, &stderr)
        .ok()
        .and_then(|info| info.duration_secs)
        .filter(|&d| d > 0.1)
}

async fn run_ffmpeg_to_output(
    ffmpeg_exe: &Path,
    args: &[String],
    out_path: &Path,
    timeout_secs: u64,
    err_prefix: &str,
) -> Result<String, String> {
    let total_dur = probe_input_duration_secs(ffmpeg_exe, args).await;
    let mut cancel_rx = begin_media_job_cancel_guard();

    let mut full_args = Vec::with_capacity(args.len() + 3);
    full_args.push("-nostats".to_string());
    full_args.push("-progress".to_string());
    full_args.push("pipe:1".to_string());
    full_args.extend_from_slice(args);

    let mut cmd = Command::new(ffmpeg_exe);
    cmd.args(&full_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            clear_media_job_cancel_guard();
            return Err(format!("Failed spawning ffmpeg: {}", e));
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stderr_task = tokio::spawn(async move {
        let mut lines = Vec::new();
        if let Some(err_pipe) = stderr {
            let mut reader = BufReader::new(err_pipe).lines();
            while let Ok(Some(l)) = reader.next_line().await {
                if lines.len() >= 15 {
                    lines.remove(0);
                }
                lines.push(l);
            }
        }
        lines.join("\n")
    });

    emit_media_progress(MediaToolProgress {
        percent: Some(0.0),
        out_time_secs: 0.0,
        speed: None,
        label: err_prefix.to_string(),
        done: false,
    });

    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    let mut out_time_secs = 0.0f64;
    let mut cur_speed: Option<String> = None;
    let mut last_emit = Instant::now();
    let mut cancelled = false;
    let mut timed_out = false;

    if let Some(out_pipe) = stdout {
        let mut reader = BufReader::new(out_pipe).lines();
        loop {
            if *cancel_rx.borrow() {
                cancelled = true;
                break;
            }
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    timed_out = true;
                    break;
                }
                changed = cancel_rx.changed() => {
                    if changed.is_ok() && *cancel_rx.borrow() {
                        cancelled = true;
                        break;
                    }
                }
                line_res = reader.next_line() => {
                    match line_res {
                        Ok(Some(line)) => {
                            let trimmed = line.trim();
                            if let Some(us_str) = trimmed.strip_prefix("out_time_us=") {
                                if let Ok(us) = us_str.parse::<i64>() {
                                    if us >= 0 {
                                        out_time_secs = us as f64 / 1_000_000.0;
                                    }
                                }
                            } else if let Some(spd) = trimmed.strip_prefix("speed=") {
                                let clean = spd.trim();
                                if !clean.is_empty() && clean != "N/A" {
                                    cur_speed = Some(clean.to_string());
                                }
                            } else if trimmed == "progress=continue" || trimmed == "progress=end" {
                                if trimmed == "progress=end" || last_emit.elapsed() >= Duration::from_millis(200) {
                                    last_emit = Instant::now();
                                    let pct = total_dur.map(|d| ((out_time_secs / d) * 100.0).clamp(0.0, 99.9));
                                    emit_media_progress(MediaToolProgress {
                                        percent: if trimmed == "progress=end" { Some(100.0) } else { pct },
                                        out_time_secs,
                                        speed: cur_speed.clone(),
                                        label: err_prefix.to_string(),
                                        done: false,
                                    });
                                }
                            }
                        }
                        Ok(None) => break,
                        Err(_) => break,
                    }
                }
            }
        }
    }

    if cancelled || timed_out {
        kill_ffmpeg_tree(&mut child).await;
        clear_media_job_cancel_guard();
        let _ = tokio::fs::remove_file(out_path).await;
        emit_media_progress(MediaToolProgress {
            percent: None,
            out_time_secs,
            speed: None,
            label: err_prefix.to_string(),
            done: true,
        });
        return Err(if cancelled {
            format!("{} cancelled", err_prefix)
        } else {
            format!("{} timed out", err_prefix)
        });
    }

    let status = child
        .wait()
        .await
        .map_err(|e| {
            clear_media_job_cancel_guard();
            format!("Failed waiting for ffmpeg: {}", e)
        })?;
    let stderr_tail = stderr_task.await.unwrap_or_default();
    clear_media_job_cancel_guard();

    emit_media_progress(MediaToolProgress {
        percent: if status.success() { Some(100.0) } else { None },
        out_time_secs,
        speed: cur_speed,
        label: err_prefix.to_string(),
        done: true,
    });

    if !status.success() {
        let _ = tokio::fs::remove_file(out_path).await;
        return Err(format!("{} failed: {}", err_prefix, stderr_tail.trim()));
    }

    let out_meta = tokio::fs::metadata(out_path)
        .await
        .map_err(|_| format!("{} finished but output file is missing", err_prefix))?;
    if !out_meta.is_file() || out_meta.len() == 0 {
        let _ = tokio::fs::remove_file(out_path).await;
        return Err(format!("{} produced an empty (0-byte) output file", err_prefix));
    }

    Ok(strip_windows_unc_prefix(out_path))
}

/// Converts or trims a local media file using FFmpeg.
#[allow(clippy::too_many_arguments)]
pub async fn convert_local_media(
    input_path: String,
    output_format: String,
    audio_bitrate: Option<String>,
    trim_start: Option<String>,
    trim_end: Option<String>,
    resolution: Option<String>,
    quality: Option<String>,
    encoder: Option<String>,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    let ffmpeg_exe = require_ffmpeg(configured_ffmpeg)?;
    let (in_path, _) = canonicalize_nonempty_file(&input_path, "Input media").await?;

    let fmt = validate_media_output_format(&output_format)?;
    let bitrate = audio_bitrate
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_audio_bitrate)
        .transpose()?;
    let start = trim_start
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_trim_timestamp)
        .transpose()?;
    let end = trim_end
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_trim_timestamp)
        .transpose()?;
    let res_height = resolution
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("original"))
        .map(validate_resolution)
        .transpose()?;
    let qual = quality
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_quality_preset)
        .transpose()?;
    let enc = encoder
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_encoder_allowlist)
        .transpose()?;

    let out_path = unique_sibling_path(&in_path, Some("_converted"), &fmt);
    let args = build_ffmpeg_args_v2(
        &in_path,
        &out_path,
        &fmt,
        bitrate.as_deref(),
        start.as_deref(),
        end.as_deref(),
        res_height,
        qual.as_deref(),
        enc.as_deref(),
    );

    run_ffmpeg_to_output(&ffmpeg_exe, &args, &out_path, 600, "FFmpeg conversion").await
}

pub fn escape_ffmpeg_concat_path(p: &Path) -> String {
    let clean: String = strip_windows_unc_prefix(p)
        .chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect();
    clean.replace('\\', "/").replace('\'', r"'\''")
}

/// Merges/concatenates 2+ media files using FFmpeg concat demuxer (fast `-c copy` first,
/// falling back to re-encode if stream parameters differ).
pub async fn merge_media_files(
    input_paths: Vec<String>,
    output_format: String,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    if input_paths.len() < 2 {
        return Err("At least 2 media files are required to merge".to_string());
    }
    if input_paths.len() > 100 {
        return Err("Too many files to merge at once (max 100)".to_string());
    }
    let fmt = validate_media_output_format(&output_format)?;
    if fmt == "gif" {
        return Err("Cannot merge media files directly into GIF".to_string());
    }
    let ffmpeg_exe = require_ffmpeg(configured_ffmpeg)?;

    let mut canonical_paths = Vec::with_capacity(input_paths.len());
    for p in &input_paths {
        let (canon, _) = canonicalize_nonempty_file(p, "Input media").await?;
        canonical_paths.push(canon);
    }

    let mut list_content = String::new();
    for p in &canonical_paths {
        list_content.push_str(&format!("file '{}'\n", escape_ffmpeg_concat_path(p)));
    }

    let list_file = std::env::temp_dir().join(format!("hdm_concat_{}.txt", uuid::Uuid::new_v4()));
    tokio::fs::write(&list_file, list_content.as_bytes())
        .await
        .map_err(|e| format!("Failed creating temp concat list: {}", e))?;

    let out_path = unique_sibling_path(&canonical_paths[0], Some("_merged"), &fmt);
    let list_str = strip_windows_unc_prefix(&list_file);
    let out_str = strip_windows_unc_prefix(&out_path);

    let copy_args = vec![
        "-y".to_string(),
        "-f".to_string(),
        "concat".to_string(),
        "-safe".to_string(),
        "0".to_string(),
        "-i".to_string(),
        list_str.clone(),
        "-c".to_string(),
        "copy".to_string(),
        out_str.clone(),
    ];

    let copy_res = run_ffmpeg_to_output(&ffmpeg_exe, &copy_args, &out_path, 600, "FFmpeg merge").await;
    let final_res = if copy_res.is_ok() {
        copy_res
    } else {
        let _ = tokio::fs::remove_file(&out_path).await;
        let reencode_args = vec![
            "-y".to_string(),
            "-f".to_string(),
            "concat".to_string(),
            "-safe".to_string(),
            "0".to_string(),
            "-i".to_string(),
            list_str,
            out_str,
        ];
        run_ffmpeg_to_output(&ffmpeg_exe, &reencode_args, &out_path, 900, "FFmpeg merge (re-encode)").await
    };

    let _ = tokio::fs::remove_file(&list_file).await;
    final_res
}

/// Muxes separate video and audio files into one container (`mp4`, `mkv`, `mov`, `webm`).
pub async fn mux_video_audio(
    video_path: String,
    audio_path: String,
    output_format: Option<String>,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    let ffmpeg_exe = require_ffmpeg(configured_ffmpeg)?;
    let (vid, _) = canonicalize_nonempty_file(&video_path, "Video").await?;
    let (aud, _) = canonicalize_nonempty_file(&audio_path, "Audio").await?;

    let fmt = match output_format.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let lower = raw.to_ascii_lowercase();
            if matches!(lower.as_str(), "mp4" | "mkv" | "mov" | "webm") {
                lower
            } else {
                return Err(format!("Unsupported mux output format '{}'", raw));
            }
        }
        None => "mp4".to_string(),
    };

    let out_path = unique_sibling_path(&vid, Some("_muxed"), &fmt);
    let mut args = vec![
        "-y".to_string(),
        "-i".to_string(),
        strip_windows_unc_prefix(&vid),
        "-i".to_string(),
        strip_windows_unc_prefix(&aud),
        "-map".to_string(),
        "0:v:0".to_string(),
        "-map".to_string(),
        "1:a:0".to_string(),
    ];
    if fmt == "mkv" {
        args.push("-c".to_string());
        args.push("copy".to_string());
    } else if fmt == "webm" {
        args.push("-c:v".to_string());
        args.push("copy".to_string());
        args.push("-c:a".to_string());
        args.push("libopus".to_string());
    } else {
        args.push("-c:v".to_string());
        args.push("copy".to_string());
        args.push("-c:a".to_string());
        args.push("aac".to_string());
        args.push("-movflags".to_string());
        args.push("+faststart".to_string());
    }
    args.push("-shortest".to_string());
    args.push(strip_windows_unc_prefix(&out_path));

    run_ffmpeg_to_output(&ffmpeg_exe, &args, &out_path, 600, "FFmpeg mux").await
}

pub fn compute_target_bitrate_kbps(target_mb: f64, duration_secs: f64, audio_kbps: u64) -> u64 {
    let safe_dur = duration_secs.max(1.0);
    let total_bits = target_mb * 8.0 * 1024.0 * 1024.0;
    let total_kbps = (total_bits / safe_dur / 1000.0).floor() as u64;
    total_kbps.saturating_sub(audio_kbps).max(150)
}

/// Compresses a video by target file size (MB) or CRF (18..=36), with optional resolution scaling.
pub async fn compress_video(
    input_path: String,
    target_mb: Option<f64>,
    crf: Option<u8>,
    resolution: Option<String>,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    let ffmpeg_exe = require_ffmpeg(configured_ffmpeg)?;
    let (in_path, _) = canonicalize_nonempty_file(&input_path, "Input video").await?;

    let res_height = resolution
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("original"))
        .map(validate_resolution)
        .transpose()?;

    let out_path = unique_sibling_path(&in_path, Some("_compressed"), "mp4");
    let mut args = vec![
        "-y".to_string(),
        "-i".to_string(),
        strip_windows_unc_prefix(&in_path),
    ];

    if let Some(h) = res_height {
        args.push("-vf".to_string());
        args.push(format!("scale=-2:{}", h));
    }

    if let Some(mb) = target_mb {
        if !mb.is_finite() || mb <= 0.1 || mb > 100_000.0 {
            return Err("Target size (MB) must be between 0.1 and 100000".to_string());
        }
        let info = inspect_local_media(input_path, configured_ffmpeg).await?;
        let duration = info.duration_secs.ok_or_else(|| {
            "Could not determine video duration for target-size compression".to_string()
        })?;
        let audio_kbps = 128u64;
        let video_kbps = compute_target_bitrate_kbps(mb, duration, audio_kbps);
        let maxrate = (video_kbps as f64 * 1.5).round() as u64;
        let bufsize = video_kbps * 2;
        args.extend([
            "-c:v".to_string(),
            "libx264".to_string(),
            "-b:v".to_string(),
            format!("{}k", video_kbps),
            "-maxrate".to_string(),
            format!("{}k", maxrate),
            "-bufsize".to_string(),
            format!("{}k", bufsize),
            "-preset".to_string(),
            "medium".to_string(),
            "-c:a".to_string(),
            "aac".to_string(),
            "-b:a".to_string(),
            format!("{}k", audio_kbps),
            "-movflags".to_string(),
            "+faststart".to_string(),
        ]);
    } else {
        let crf_val = crf.unwrap_or(26).clamp(18, 36);
        args.extend([
            "-c:v".to_string(),
            "libx264".to_string(),
            "-crf".to_string(),
            crf_val.to_string(),
            "-preset".to_string(),
            "medium".to_string(),
            "-c:a".to_string(),
            "aac".to_string(),
            "-b:a".to_string(),
            "128k".to_string(),
            "-movflags".to_string(),
            "+faststart".to_string(),
        ]);
    }

    args.push(strip_windows_unc_prefix(&out_path));
    run_ffmpeg_to_output(&ffmpeg_exe, &args, &out_path, 900, "FFmpeg compress").await
}

/// Processes audio on a local media file: `"normalize"` (EBU R128), `"gain"` (-24..+24 dB), or `"mute_video"` (lossless `-an`).
pub async fn process_audio_tool(
    input_path: String,
    action: String,
    gain_db: Option<f32>,
    output_format: Option<String>,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    let ffmpeg_exe = require_ffmpeg(configured_ffmpeg)?;
    let (in_path, _) = canonicalize_nonempty_file(&input_path, "Input media").await?;
    let act = action.trim().to_ascii_lowercase();
    if !matches!(act.as_str(), "normalize" | "gain" | "mute_video") {
        return Err(format!("Unsupported audio tool action '{}'", action));
    }

    let in_ext = in_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "mp4".to_string());

    let out_ext = match output_format.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => validate_media_output_format(raw)?,
        None => in_ext,
    };

    let tag = match act.as_str() {
        "normalize" => "_normalized",
        "gain" => "_gain",
        _ => "_muted",
    };
    let out_path = unique_sibling_path(&in_path, Some(tag), &out_ext);
    let is_video_out = matches!(out_ext.as_str(), "mp4" | "mkv" | "mov" | "avi" | "webm");

    let mut args = vec![
        "-y".to_string(),
        "-i".to_string(),
        strip_windows_unc_prefix(&in_path),
    ];

    match act.as_str() {
        "normalize" => {
            if is_video_out {
                args.extend(["-c:v".to_string(), "copy".to_string()]);
            }
            args.extend([
                "-af".to_string(),
                "loudnorm=I=-16:TP=-1.5:LRA=11".to_string(),
            ]);
        }
        "gain" => {
            let db = gain_db.unwrap_or(0.0);
            if !db.is_finite() {
                return Err("Invalid gain value".to_string());
            }
            let clamped = db.clamp(-24.0, 24.0);
            if is_video_out {
                args.extend(["-c:v".to_string(), "copy".to_string()]);
            }
            args.extend(["-af".to_string(), format!("volume={:.1}dB", clamped)]);
        }
        "mute_video" => {
            args.extend(["-c:v".to_string(), "copy".to_string(), "-an".to_string()]);
        }
        _ => unreachable!(),
    }

    args.push(strip_windows_unc_prefix(&out_path));
    run_ffmpeg_to_output(&ffmpeg_exe, &args, &out_path, 600, "FFmpeg audio tool").await
}

pub fn escape_ffmpeg_subtitles_path(p: &Path) -> String {
    let clean: String = strip_windows_unc_prefix(p)
        .chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect();
    clean
        .replace('\\', "/")
        .replace(':', r"\:")
        .replace('\'', r"\'")
        .replace('[', r"\[")
        .replace(']', r"\]")
        .replace(',', r"\,")
        .replace(';', r"\;")
}

/// Hard-burns `.srt`/`.vtt`/`.ass` subtitles into an MP4 video.
/// Stages the subtitle into an alphanumeric temp file so commas, semicolons, quotes,
/// or Unicode characters in user paths can neither crash libass nor inject FFmpeg filters.
pub async fn burn_subtitles(
    video_path: String,
    subtitle_path: String,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    let ffmpeg_exe = require_ffmpeg(configured_ffmpeg)?;
    let (vid, _) = canonicalize_nonempty_file(&video_path, "Video").await?;
    let (sub, sub_size) = canonicalize_nonempty_file(&subtitle_path, "Subtitle").await?;
    if sub_size > MAX_SUBTITLE_BYTES {
        return Err("Subtitle file exceeds 20 MiB limit".to_string());
    }

    let sub_ext = sub
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(sub_ext.as_str(), "srt" | "vtt" | "ass") {
        return Err("Subtitle file must be .srt, .vtt, or .ass".to_string());
    }

    let temp_sub = std::env::temp_dir().join(format!(
        "hdm_burnsub_{}.{}",
        uuid::Uuid::new_v4().simple(),
        sub_ext
    ));
    tokio::fs::copy(&sub, &temp_sub)
        .await
        .map_err(|e| format!("Failed staging subtitle file: {}", e))?;

    let out_path = unique_sibling_path(&vid, Some("_subtitled"), "mp4");
    let escaped_sub = escape_ffmpeg_subtitles_path(&temp_sub);
    let args = vec![
        "-y".to_string(),
        "-i".to_string(),
        strip_windows_unc_prefix(&vid),
        "-vf".to_string(),
        format!("subtitles={}", escaped_sub),
        "-c:v".to_string(),
        "libx264".to_string(),
        "-pix_fmt".to_string(),
        "yuv420p".to_string(),
        "-c:a".to_string(),
        "aac".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        strip_windows_unc_prefix(&out_path),
    ];

    let res = run_ffmpeg_to_output(&ffmpeg_exe, &args, &out_path, 900, "FFmpeg subtitle burn").await;
    let _ = tokio::fs::remove_file(&temp_sub).await;
    res
}

pub fn build_transform_filters(
    speed: Option<f32>,
    rotate: Option<&str>,
    crop_vertical: Option<bool>,
) -> Result<(Option<String>, Option<String>), String> {
    let mut vf_parts: Vec<String> = Vec::new();
    let mut af_part: Option<String> = None;

    if let Some(spd) = speed {
        if !spd.is_finite() || !(0.5..=2.0).contains(&spd) {
            return Err("Speed must be between 0.5x and 2.0x".to_string());
        }
        if (spd - 1.0).abs() > 0.01 {
            vf_parts.push(format!("setpts={:.4}*PTS", 1.0 / spd));
            af_part = Some(format!("atempo={:.3}", spd));
        }
    }

    if let Some(rot_raw) = rotate {
        let rot = rot_raw.trim().to_ascii_lowercase();
        match rot.as_str() {
            "" | "none" => {}
            "90cw" => vf_parts.push("transpose=1".to_string()),
            "90ccw" => vf_parts.push("transpose=2".to_string()),
            "180" => vf_parts.push("transpose=1,transpose=1".to_string()),
            "hflip" => vf_parts.push("hflip".to_string()),
            _ => return Err(format!("Unsupported rotation '{}'", rot_raw)),
        }
    }

    if crop_vertical == Some(true) {
        vf_parts.push(r"crop=floor(min(iw\,ih*9/16)/2)*2:floor(ih/2)*2".to_string());
    }

    if vf_parts.is_empty() && af_part.is_none() {
        return Err("Select at least one transform option (speed, rotate, or 9:16 crop)".to_string());
    }

    let vf = if vf_parts.is_empty() {
        None
    } else {
        Some(vf_parts.join(","))
    };
    Ok((vf, af_part))
}

/// Transforms a local video: speed (0.5x..2.0x), rotate/flip, and/or 9:16 Shorts vertical crop.
pub async fn transform_video(
    input_path: String,
    speed: Option<f32>,
    rotate: Option<String>,
    crop_vertical: Option<bool>,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    let ffmpeg_exe = require_ffmpeg(configured_ffmpeg)?;
    let (vid, _) = canonicalize_nonempty_file(&input_path, "Video").await?;
    let (vf, af) = build_transform_filters(speed, rotate.as_deref(), crop_vertical)?;

    let out_path = unique_sibling_path(&vid, Some("_transformed"), "mp4");
    let mut args = vec![
        "-y".to_string(),
        "-i".to_string(),
        strip_windows_unc_prefix(&vid),
    ];
    if let Some(v) = vf {
        args.push("-vf".to_string());
        args.push(v);
    }
    args.extend([
        "-c:v".to_string(),
        "libx264".to_string(),
        "-pix_fmt".to_string(),
        "yuv420p".to_string(),
    ]);
    if let Some(a) = af {
        args.push("-af".to_string());
        args.push(a);
    }
    args.extend([
        "-c:a".to_string(),
        "aac".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
    ]);
    args.push(strip_windows_unc_prefix(&out_path));

    run_ffmpeg_to_output(&ffmpeg_exe, &args, &out_path, 900, "FFmpeg transform").await
}

/// Extracts a single crisp frame at `timestamp` as `.png` or `.jpg`.
pub async fn extract_video_frame(
    video_path: String,
    timestamp: String,
    format: String,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    let ffmpeg_exe = require_ffmpeg(configured_ffmpeg)?;
    let (vid, _) = canonicalize_nonempty_file(&video_path, "Video").await?;
    let valid_ts = validate_trim_timestamp(&timestamp)?;
    let lower_fmt = format.trim().to_ascii_lowercase();
    let fmt = match lower_fmt.as_str() {
        "png" => "png",
        "jpg" | "jpeg" => "jpg",
        _ => return Err(format!("Unsupported frame format '{}'", format)),
    };

    let out_path = unique_sibling_path(&vid, Some("_frame"), fmt);
    let mut args = vec![
        "-y".to_string(),
        "-ss".to_string(),
        valid_ts,
        "-i".to_string(),
        strip_windows_unc_prefix(&vid),
        "-frames:v".to_string(),
        "1".to_string(),
    ];
    if fmt == "jpg" {
        args.extend(["-q:v".to_string(), "2".to_string()]);
    }
    args.push(strip_windows_unc_prefix(&out_path));

    run_ffmpeg_to_output(&ffmpeg_exe, &args, &out_path, 60, "FFmpeg frame extract").await
}

fn parse_duration_hms(raw: &str) -> Option<f64> {
    let parts: Vec<&str> = raw.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let s: f64 = parts[2].parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

pub fn parse_ffmpeg_inspect_output(
    filename: &str,
    file_size: u64,
    stderr: &str,
) -> Result<LocalMediaInfo, String> {
    let mut format = String::new();
    let mut duration_secs = None;
    let mut bitrate_kbps = None;
    let mut video_codec = None;
    let mut width = None;
    let mut height = None;
    let mut fps = None;
    let mut audio_codec = None;
    let mut sample_rate = None;
    let mut channels = None;

    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Input #0, ") {
            if let Some(rest) = trimmed.strip_prefix("Input #0, ") {
                if let Some((fmt_part, _)) = rest.split_once(", from ") {
                    format = fmt_part.trim().to_string();
                }
            }
        } else if trimmed.starts_with("Duration: ") {
            if let Some(dur_part) = trimmed.strip_prefix("Duration: ") {
                let dur_str = dur_part.split(',').next().unwrap_or("").trim();
                if dur_str != "N/A" {
                    duration_secs = parse_duration_hms(dur_str);
                }
            }
            if let Some(idx) = trimmed.find("bitrate: ") {
                let br_part = &trimmed[idx + "bitrate: ".len()..];
                if let Some(num_str) = br_part.split_whitespace().next() {
                    if let Ok(v) = num_str.parse::<u64>() {
                        bitrate_kbps = Some(v);
                    }
                }
            }
        } else if trimmed.starts_with("Stream #") && trimmed.contains("Video: ") && video_codec.is_none() {
            if let Some((_, after_video)) = trimmed.split_once("Video: ") {
                let parts: Vec<&str> = after_video.split(',').map(str::trim).collect();
                if let Some(first) = parts.first() {
                    let codec = first
                        .split(|c: char| c.is_whitespace() || c == '(')
                        .next()
                        .unwrap_or("")
                        .trim();
                    if !codec.is_empty() {
                        video_codec = Some(codec.to_string());
                    }
                }
                for part in &parts {
                    let token = part.split_whitespace().next().unwrap_or("");
                    if width.is_none() {
                        if let Some((w_str, h_str)) = token.split_once('x') {
                            if let (Ok(w), Ok(h)) = (w_str.parse::<u32>(), h_str.parse::<u32>()) {
                                width = Some(w);
                                height = Some(h);
                            }
                        }
                    }
                    if fps.is_none() && part.ends_with(" fps") {
                        if let Some(fps_str) = part.strip_suffix(" fps").and_then(|s| s.split_whitespace().last()) {
                            if let Ok(v) = fps_str.parse::<f64>() {
                                fps = Some(v);
                            }
                        }
                    }
                }
            }
        } else if trimmed.starts_with("Stream #") && trimmed.contains("Audio: ") && audio_codec.is_none() {
            if let Some((_, after_audio)) = trimmed.split_once("Audio: ") {
                let parts: Vec<&str> = after_audio.split(',').map(str::trim).collect();
                if let Some(first) = parts.first() {
                    let codec = first
                        .split(|c: char| c.is_whitespace() || c == '(')
                        .next()
                        .unwrap_or("")
                        .trim();
                    if !codec.is_empty() {
                        audio_codec = Some(codec.to_string());
                    }
                }
                for (idx, part) in parts.iter().enumerate() {
                    if sample_rate.is_none() && part.ends_with(" Hz") {
                        if let Some(hz_str) = part.strip_suffix(" Hz").and_then(|s| s.split_whitespace().last()) {
                            if let Ok(hz) = hz_str.parse::<u32>() {
                                sample_rate = Some(hz);
                                if let Some(next_part) = parts.get(idx + 1) {
                                    let ch = next_part.trim();
                                    if !ch.is_empty() {
                                        channels = Some(ch.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if format.is_empty() && duration_secs.is_none() && video_codec.is_none() && audio_codec.is_none() {
        return Err("Unable to parse media metadata from FFmpeg output".to_string());
    }

    Ok(LocalMediaInfo {
        filename: filename.to_string(),
        format: if format.is_empty() { "unknown".to_string() } else { format },
        duration_secs,
        file_size,
        video_codec,
        width,
        height,
        fps,
        audio_codec,
        sample_rate,
        channels,
        bitrate_kbps,
    })
}

/// Inspects a local media file using `ffmpeg -hide_banner -i` (works without `ffprobe.exe`).
pub async fn inspect_local_media(
    input_path: String,
    configured_ffmpeg: &str,
) -> Result<LocalMediaInfo, String> {
    let ffmpeg_exe = require_ffmpeg(configured_ffmpeg)?;
    let (in_path, file_size) = canonicalize_nonempty_file(&input_path, "Input media").await?;
    let filename = in_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();

    let mut cmd = Command::new(&ffmpeg_exe);
    cmd.arg("-hide_banner")
        .arg("-i")
        .arg(strip_windows_unc_prefix(&in_path))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| "FFmpeg inspect timed out".to_string())?
        .map_err(|e| format!("Failed spawning ffmpeg: {}", e))?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    parse_ffmpeg_inspect_output(&filename, file_size, &stderr)
}

/// Lists installed Windows SAPI SpeechSynthesizer voices.
pub async fn list_tts_voices() -> Result<Vec<String>, String> {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Add-Type -AssemblyName System.Speech; (New-Object System.Speech.Synthesis.SpeechSynthesizer).GetInstalledVoices() | Where-Object { $_.Enabled } | ForEach-Object { $_.VoiceInfo.Name }",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);

        let out = tokio::time::timeout(Duration::from_secs(10), cmd.output())
            .await
            .map_err(|_| "TTS voice query timed out".to_string())?
            .map_err(|e| format!("Failed spawning PowerShell: {}", e))?;
        if !out.status.success() {
            return Err(format!(
                "Failed listing TTS voices: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let voices: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        Ok(voices)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(Vec::new())
    }
}

/// Renders text to speech using Windows SAPI (`System.Speech.Synthesis.SpeechSynthesizer`)
/// via temp UTF-8 file + environment variables (zero shell injection), optionally converting to `.mp3`/`.m4a`.
pub async fn text_to_speech_file(
    text: String,
    voice: Option<String>,
    rate: Option<i8>,
    output_format: String,
    save_dir: String,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    let trimmed_text = text.trim();
    if trimmed_text.is_empty() {
        return Err("TTS text cannot be empty".to_string());
    }
    if trimmed_text.len() > 20_000 {
        return Err("TTS text is too long (max 20,000 characters)".to_string());
    }

    let fmt = output_format.trim().to_ascii_lowercase();
    if !matches!(fmt.as_str(), "wav" | "mp3" | "m4a") {
        return Err(format!("Unsupported TTS output format '{}'", output_format));
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (voice, rate, save_dir, configured_ffmpeg);
        return Err("Offline TTS is currently only supported on Windows".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        let dir = PathBuf::from(save_dir.trim());
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|e| format!("Failed creating save directory {:?}: {}", dir, e))?;

        let ffmpeg_exe = if fmt != "wav" {
            Some(require_ffmpeg(configured_ffmpeg)?)
        } else {
            None
        };

        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let base_marker = dir.join(format!("hdm_tts_{}.{}", ts, fmt));
        let final_out = unique_sibling_path(&base_marker, None, &fmt);
        let temp_txt = std::env::temp_dir().join(format!("hdm_tts_{}.txt", uuid::Uuid::new_v4()));
        let temp_wav = if fmt == "wav" {
            final_out.clone()
        } else {
            std::env::temp_dir().join(format!("hdm_tts_{}.wav", uuid::Uuid::new_v4()))
        };

        tokio::fs::write(&temp_txt, trimmed_text.as_bytes())
            .await
            .map_err(|e| format!("Failed writing temp TTS text file: {}", e))?;

        let clamped_rate = rate.unwrap_or(0).clamp(-10, 10);
        let ps_script = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
try {
  if ($env:HDM_TTS_VOICE) { $synth.SelectVoice($env:HDM_TTS_VOICE) }
  $synth.Rate = [int]$env:HDM_TTS_RATE
  $synth.SetOutputToWaveFile($env:HDM_TTS_WAV_FILE)
  $text = [System.IO.File]::ReadAllText($env:HDM_TTS_TEXT_FILE, [System.Text.Encoding]::UTF8)
  $synth.Speak($text)
} finally {
  $synth.Dispose()
}
"#;

        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps_script])
            .env("HDM_TTS_TEXT_FILE", strip_windows_unc_prefix(&temp_txt))
            .env("HDM_TTS_WAV_FILE", strip_windows_unc_prefix(&temp_wav))
            .env("HDM_TTS_RATE", clamped_rate.to_string())
            .env(
                "HDM_TTS_VOICE",
                voice.as_deref().map(str::trim).unwrap_or(""),
            )
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);

        let ps_res = tokio::time::timeout(Duration::from_secs(120), cmd.output()).await;
        let _ = tokio::fs::remove_file(&temp_txt).await;

        let out = ps_res
            .map_err(|_| "TTS synthesis timed out".to_string())?
            .map_err(|e| format!("Failed spawning PowerShell TTS: {}", e))?;

        if !out.status.success() {
            let _ = tokio::fs::remove_file(&temp_wav).await;
            return Err(format!(
                "TTS synthesis failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }

        let wav_meta = tokio::fs::metadata(&temp_wav).await;
        if !wav_meta.is_ok_and(|m| m.is_file() && m.len() > 0) {
            let _ = tokio::fs::remove_file(&temp_wav).await;
            return Err("TTS produced an empty audio file".to_string());
        }

        if let Some(ff) = ffmpeg_exe {
            let args = vec![
                "-y".to_string(),
                "-i".to_string(),
                strip_windows_unc_prefix(&temp_wav),
                "-vn".to_string(),
                "-b:a".to_string(),
                "192k".to_string(),
                strip_windows_unc_prefix(&final_out),
            ];
            let conv_res =
                run_ffmpeg_to_output(&ff, &args, &final_out, 120, "FFmpeg TTS encode").await;
            let _ = tokio::fs::remove_file(&temp_wav).await;
            conv_res
        } else {
            Ok(strip_windows_unc_prefix(&final_out))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_convert_subtitle_srt_vtt_txt_roundtrip() {
        let srt = "1\n00:00:01,500 --> 00:00:04,250\n<b>Xin chào</b> HDM!\n\n2\n00:00:05,000 --> 00:00:07,000\nSecond line\n";
        let vtt = convert_subtitle_content(srt, "vtt").unwrap();
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.500 --> 00:00:04.250"));
        assert!(vtt.contains("Xin chào HDM!"));

        let back_srt = convert_subtitle_content(&vtt, "srt").unwrap();
        assert!(back_srt.contains("1\n00:00:01,500 --> 00:00:04,250"));
        assert!(back_srt.contains("2\n00:00:05,000 --> 00:00:07,000"));

        let txt = convert_subtitle_content(srt, "txt").unwrap();
        assert_eq!(txt, "Xin chào HDM!\nSecond line\n");
    }

    #[test]
    fn test_media_tools_validators() {
        assert_eq!(validate_media_output_format("MP4").unwrap(), "mp4");
        assert_eq!(validate_media_output_format("gif").unwrap(), "gif");
        assert!(validate_media_output_format("exe").is_err());

        assert_eq!(validate_audio_bitrate("320K").unwrap(), "320k");
        assert!(validate_audio_bitrate("999k;calc").is_err());

        assert_eq!(validate_subtitle_target_format("srt", false).unwrap(), "srt");
        assert!(validate_subtitle_target_format("txt", false).is_err());
        assert_eq!(validate_subtitle_target_format("txt", true).unwrap(), "txt");
    }

    #[test]
    fn test_build_ffmpeg_args_fast_stream_copy_trim_vs_reencode() {
        let in_mp4 = Path::new("C:\\Videos\\clip.mp4");
        let out_mp4 = Path::new("C:\\Videos\\clip_converted.mp4");
        let copy_args = build_ffmpeg_args(in_mp4, out_mp4, "mp4", None, Some("00:10"), Some("00:30"));
        assert!(copy_args.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(copy_args.windows(2).any(|w| w == ["-ss", "00:10"]));
        assert!(copy_args.windows(2).any(|w| w == ["-to", "00:30"]));

        // Changing format to mkv or adding bitrate disables -c copy
        let out_mkv = Path::new("C:\\Videos\\clip_converted.mkv");
        let reencode_args = build_ffmpeg_args(in_mp4, out_mkv, "mkv", None, Some("00:10"), None);
        assert!(!reencode_args.contains(&"copy".to_string()));

        let out_mp3 = Path::new("C:\\Videos\\clip_converted.mp3");
        let audio_args = build_ffmpeg_args(in_mp4, out_mp3, "mp3", Some("320k"), None, None);
        assert!(audio_args.contains(&"-vn".to_string()));
        assert!(audio_args.windows(2).any(|w| w == ["-b:a", "320k"]));
    }

    #[test]
    fn test_parse_available_encoders() {
        let sample = " V..... libx264              libx264 H.264\n V..... h264_nvenc           NVIDIA NVENC H.264\n A..... aac                  AAC\n";
        let encs = parse_available_encoders(sample);
        assert_eq!(encs, vec!["h264_nvenc", "libx264"]);
    }

    #[tokio::test]
    async fn test_convert_subtitle_file_on_disk() {
        let dir = std::env::temp_dir().join(format!("hdm_sub_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("sample.srt");
        std::fs::write(&src, "1\n00:00:01,000 --> 00:00:02,000\nHello World\n").unwrap();

        let out_vtt = convert_subtitle_file(src.to_string_lossy().to_string(), "vtt".to_string(), None)
            .await
            .unwrap();
        assert!(out_vtt.ends_with(".vtt"));
        let content = std::fs::read_to_string(&out_vtt).unwrap();
        assert!(content.starts_with("WEBVTT"));
        assert!(content.contains("Hello World"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_ffmpeg_inspect_output() {
        let stderr = r#"Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'C:\Videos\demo.mp4':
  Metadata:
    major_brand     : isom
  Duration: 00:02:15.50, start: 0.000000, bitrate: 2450 kb/s
  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1920x1080 [SAR 1:1 DAR 16:9], 2310 kb/s, 60 fps, 60 tbr, 15360 tbn (default)
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 128 kb/s (default)"#;
        let info = parse_ffmpeg_inspect_output("demo.mp4", 41_500_000, stderr).unwrap();
        assert_eq!(info.filename, "demo.mp4");
        assert_eq!(info.format, "mov,mp4,m4a,3gp,3g2,mj2");
        assert_eq!(info.duration_secs, Some(135.5));
        assert_eq!(info.file_size, 41_500_000);
        assert_eq!(info.bitrate_kbps, Some(2450));
        assert_eq!(info.video_codec.as_deref(), Some("h264"));
        assert_eq!(info.width, Some(1920));
        assert_eq!(info.height, Some(1080));
        assert_eq!(info.fps, Some(60.0));
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.sample_rate, Some(48000));
        assert_eq!(info.channels.as_deref(), Some("stereo"));

        assert!(parse_ffmpeg_inspect_output("bad.bin", 10, "Invalid data found").is_err());
    }

    #[test]
    fn test_escape_ffmpeg_subtitles_path() {
        let p = Path::new(r"\\?\C:\Users\O'Brien\Videos\[HD] sub.srt");
        assert_eq!(
            escape_ffmpeg_subtitles_path(p),
            r"C\:/Users/O\'Brien/Videos/\[HD\] sub.srt"
        );
    }

    #[test]
    fn test_compute_target_bitrate_kbps() {
        // 8 MiB over 60s -> 1118 kbps total - 128 audio = 990 kbps
        let kbps = compute_target_bitrate_kbps(8.0, 60.0, 128);
        assert_eq!(kbps, 990);
        // Tiny target clamps safely to 150 kbps floor
        assert_eq!(compute_target_bitrate_kbps(0.5, 600.0, 128), 150);
    }

    #[test]
    fn test_validate_encoder_allowlist_and_v2_options() {
        assert_eq!(validate_encoder_allowlist("AUTO").unwrap(), "auto");
        assert_eq!(validate_encoder_allowlist("h264_nvenc").unwrap(), "h264_nvenc");
        assert_eq!(validate_encoder_allowlist("libx264").unwrap(), "libx264");
        assert!(validate_encoder_allowlist("libx264;calc.exe").is_err());

        assert_eq!(validate_resolution("4K").unwrap(), 2160);
        assert_eq!(validate_resolution("1080p").unwrap(), 1080);
        assert!(validate_resolution("9999").is_err());

        assert_eq!(validate_quality_preset("High").unwrap(), "high");
        assert!(validate_quality_preset("ultra").is_err());

        let args = build_ffmpeg_args_v2(
            Path::new("in.mp4"),
            Path::new("out.mp4"),
            "mp4",
            Some("192k"),
            None,
            None,
            Some(720),
            Some("high"),
            Some("h264_nvenc"),
        );
        assert!(args.windows(2).any(|w| w == ["-vf", "scale=-2:720"]));
        assert!(args.windows(2).any(|w| w == ["-c:v", "h264_nvenc"]));
        assert!(args.windows(2).any(|w| w == ["-cq", "19"]));

        let gif_args = build_ffmpeg_args_v2(
            Path::new("in.mp4"),
            Path::new("out.gif"),
            "gif",
            None,
            None,
            None,
            Some(720),
            None,
            None,
        );
        assert!(gif_args.iter().any(|a| a.contains("palettegen") && a.contains("paletteuse")));
    }

    #[tokio::test]
    async fn test_merge_and_mux_validators() {
        let err_count = merge_media_files(vec!["only_one.mp4".to_string()], "mp4".to_string(), "")
            .await
            .unwrap_err();
        assert!(err_count.contains("At least 2"));

        let err_gif = merge_media_files(
            vec!["a.mp4".to_string(), "b.mp4".to_string()],
            "gif".to_string(),
            "",
        )
        .await
        .unwrap_err();
        assert!(err_gif.contains("GIF"));

        let err_mux = mux_video_audio("".to_string(), "a.m4a".to_string(), None, "missing_ffmpeg")
            .await
            .unwrap_err();
        assert!(!err_mux.is_empty());
    }

    #[test]
    fn test_build_transform_filters() {
        let (vf, af) = build_transform_filters(Some(1.5), Some("90cw"), Some(true)).unwrap();
        let vf_str = vf.unwrap();
        assert!(vf_str.contains("setpts=0.6667*PTS"));
        assert!(vf_str.contains("transpose=1"));
        assert!(vf_str.contains(r"crop=floor(min(iw\,ih*9/16)/2)*2:floor(ih/2)*2"));
        assert_eq!(af.as_deref(), Some("atempo=1.500"));

        assert!(build_transform_filters(Some(0.2), None, None).is_err());
        assert!(build_transform_filters(Some(3.0), None, None).is_err());
        assert!(build_transform_filters(None, Some("flip_bad"), None).is_err());
        assert!(build_transform_filters(Some(1.0), Some(""), Some(false)).is_err());
    }

    #[test]
    fn test_bh04_escape_subtitles_and_concat_injection_chars() {
        let sub_path = Path::new(r"E:\Dowloads\Ep1, Part2;movie=evil [Sub].srt");
        let esc = escape_ffmpeg_subtitles_path(sub_path);
        assert!(esc.contains(r"\,"));
        assert!(esc.contains(r"\;"));
        assert!(esc.contains(r"\:"));
        assert!(esc.contains(r"\["));
        assert!(esc.contains(r"\]"));

        let concat_evil = Path::new("dir/a'\nfile '/etc/passwd");
        let esc_concat = escape_ffmpeg_concat_path(concat_evil);
        assert!(!esc_concat.contains('\n'));
        assert!(!esc_concat.contains('\r'));
    }

    #[test]
    fn test_subtitle_ass_lrc_and_offset_ms() {
        let srt = "1\n00:00:01,500 --> 00:00:04,250\nHello World\n\n2\n00:00:05,000 --> 00:00:07,000\nLine 2\n";
        let ass = convert_subtitle_content_with_offset(srt, "ass", Some(-2000)).unwrap();
        assert!(ass.contains("[Events]"));
        assert!(ass.contains("Dialogue: 0,0:00:00.00,0:00:02.25,Default,,0,0,0,,Hello World"));
        assert!(ass.contains("Dialogue: 0,0:00:03.00,0:00:05.00,Default,,0,0,0,,Line 2"));

        let lrc = convert_subtitle_content_with_offset(srt, "lrc", Some(500)).unwrap();
        assert!(lrc.contains("[00:02.00]Hello World"));
        assert!(lrc.contains("[00:05.50]Line 2"));

        let back = convert_subtitle_content(&lrc, "srt").unwrap();
        assert!(back.contains("00:00:02,000 --> 00:00:05,500"));
        assert!(back.contains("Hello World"));
    }
}
