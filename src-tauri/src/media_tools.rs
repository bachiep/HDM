//! HDM v2.2.0 Media Tools:
//! - Standalone Subtitle Downloader (`yt-dlp --skip-download --write-subs`)
//! - Pure-Rust Subtitle Converter (`.srt` <-> `.vtt` <-> `.txt`)
//! - Local FFmpeg Media Converter & Trimmer (`mp4`, `mkv`, `webm`, `mov`, `mp3`, `m4a`, `wav`, `flac`, `ogg`, `gif`)

use crate::engine::validate_url;
use crate::ytdlp::{
    apply_common_ytdlp_flags, apply_cookie_arg, resolve_ffmpeg_path, validate_media_target,
    validate_subtitle_lang, validate_trim_timestamp,
};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};
use tokio::process::Command;

const MAX_SUBTITLE_BYTES: u64 = 20 * 1024 * 1024;

pub fn validate_subtitle_target_format(raw: &str, allow_txt: bool) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "srt" | "vtt" => Ok(lower),
        "txt" if allow_txt => Ok(lower),
        _ => Err(format!("Unsupported subtitle format '{}'", raw)),
    }
}

pub fn validate_media_output_format(raw: &str) -> Result<String, String> {
    let lower = raw.trim().to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "mp4" | "mkv" | "webm" | "mov" | "mp3" | "m4a" | "wav" | "flac" | "ogg" | "gif"
    ) {
        Ok(lower)
    } else {
        Err(format!("Unsupported media output format '{}'", raw))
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

fn normalize_vtt_timestamp_to_srt(ts: &str) -> String {
    let trimmed = ts.trim();
    // Drop trailing VTT cue settings (e.g. `align:start position:0%`)
    let time_only = trimmed.split_whitespace().next().unwrap_or(trimmed);
    let parts: Vec<&str> = time_only.split(':').collect();
    let with_hours = if parts.len() == 2 {
        format!("00:{}", time_only)
    } else {
        time_only.to_string()
    };
    with_hours.replace('.', ",")
}

fn normalize_srt_timestamp_to_vtt(ts: &str) -> String {
    let trimmed = ts.trim();
    let time_only = trimmed.split_whitespace().next().unwrap_or(trimmed);
    time_only.replace(',', ".")
}

/// Pure-Rust subtitle converter supporting `.srt`, `.vtt`, and plain `.txt` transcript.
pub fn convert_subtitle_content(raw: &str, target_fmt: &str) -> Result<String, String> {
    let fmt = validate_subtitle_target_format(target_fmt, true)?;
    let clean = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");

    // Parse cues as `(start_and_end_line, text_lines)`
    let mut cues: Vec<(String, Vec<String>)> = Vec::new();
    let mut blocks = clean.split("\n\n");
    for block in &mut blocks {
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
        let ts_idx = lines.iter().position(|l| is_timestamp_line(l));
        if let Some(idx) = ts_idx {
            let ts_line = lines[idx].to_string();
            let body: Vec<String> = lines[idx + 1..]
                .iter()
                .map(|l| strip_html_tags(l).trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            if !body.is_empty() {
                cues.push((ts_line, body));
            }
        }
    }

    match fmt.as_str() {
        "vtt" => {
            let mut out = String::from("WEBVTT\n\n");
            for (ts, body) in cues {
                if let Some((s, e)) = ts.split_once("-->") {
                    out.push_str(&format!(
                        "{} --> {}\n",
                        normalize_srt_timestamp_to_vtt(s),
                        normalize_srt_timestamp_to_vtt(e)
                    ));
                    for line in body {
                        out.push_str(&line);
                        out.push('\n');
                    }
                    out.push('\n');
                }
            }
            Ok(out)
        }
        "srt" => {
            let mut out = String::new();
            for (i, (ts, body)) in cues.into_iter().enumerate() {
                if let Some((s, e)) = ts.split_once("-->") {
                    out.push_str(&format!(
                        "{}\n{} --> {}\n",
                        i + 1,
                        normalize_vtt_timestamp_to_srt(s),
                        normalize_vtt_timestamp_to_srt(e)
                    ));
                    for line in body {
                        out.push_str(&line);
                        out.push('\n');
                    }
                    out.push('\n');
                }
            }
            Ok(out)
        }
        "txt" => {
            let mut lines_out: Vec<String> = Vec::new();
            for (_ts, body) in cues {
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

/// Converts a local `.srt`/`.vtt` file to `.srt`, `.vtt`, or `.txt` using pure Rust.
pub async fn convert_subtitle_file(
    input_path: String,
    target_format: String,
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
    let converted = convert_subtitle_content(&raw, &fmt)?;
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

    let mut cmd = Command::new("yt-dlp");
    cmd.arg("--skip-download")
        .arg("--no-warnings")
        .arg("--no-playlist")
        .arg("--write-subs")
        .arg("--write-auto-subs")
        .arg("--sub-langs")
        .arg(&valid_lang)
        .arg("--convert-subs")
        .arg(&valid_fmt)
        .arg("-o")
        .arg(&template);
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
    if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let p = entry.path();
            let Ok(meta) = entry.metadata().await else { continue };
            if !meta.is_file() || meta.len() == 0 {
                continue;
            }
            let ext_ok = p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(&valid_fmt));
            if !ext_ok {
                continue;
            }
            if meta.modified().is_ok_and(|m| m >= cutoff) {
                created.push(p.to_string_lossy().to_string());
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
/// when input/output extensions match and no audio bitrate re-encode is requested.
pub fn build_ffmpeg_args(
    in_path: &Path,
    out_path: &Path,
    out_fmt: &str,
    bitrate: Option<&str>,
    trim_start: Option<&str>,
    trim_end: Option<&str>,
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
    let is_audio_only = matches!(out_fmt, "mp3" | "m4a" | "wav" | "flac" | "ogg");

    if same_ext && is_trim && bitrate.is_none() && out_fmt != "gif" {
        args.push("-c".to_string());
        args.push("copy".to_string());
    } else if is_audio_only {
        args.push("-vn".to_string());
        if let Some(br) = bitrate {
            args.push("-b:a".to_string());
            args.push(br.to_string());
        }
    } else if out_fmt == "gif" {
        args.push("-vf".to_string());
        args.push("fps=15,scale=640:-1:flags=lanczos".to_string());
    } else if let Some(br) = bitrate {
        args.push("-b:a".to_string());
        args.push(br.to_string());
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

/// Converts or trims a local media file using FFmpeg.
pub async fn convert_local_media(
    input_path: String,
    output_format: String,
    audio_bitrate: Option<String>,
    trim_start: Option<String>,
    trim_end: Option<String>,
    configured_ffmpeg: &str,
) -> Result<String, String> {
    let ffmpeg_exe = resolve_ffmpeg_path(configured_ffmpeg).ok_or_else(|| {
        "FFmpeg is required for local media conversion. Click 'Install FFmpeg' first.".to_string()
    })?;
    let in_path = tokio::fs::canonicalize(input_path.trim())
        .await
        .map_err(|_| format!("Input media file not found: {}", input_path))?;
    let meta = tokio::fs::metadata(&in_path)
        .await
        .map_err(|_| format!("Input media file not found: {}", input_path))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("Input media file is missing or empty".to_string());
    }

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

    let out_path = unique_sibling_path(&in_path, Some("_converted"), &fmt);
    let args = build_ffmpeg_args(
        &in_path,
        &out_path,
        &fmt,
        bitrate.as_deref(),
        start.as_deref(),
        end.as_deref(),
    );

    let mut cmd = Command::new(&ffmpeg_exe);
    cmd.args(&args);
    cmd.stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(600), cmd.output())
        .await
        .map_err(|_| "FFmpeg conversion timed out".to_string())?
        .map_err(|e| format!("Failed spawning ffmpeg: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = tokio::fs::remove_file(&out_path).await;
        return Err(format!("FFmpeg conversion failed: {}", stderr.trim()));
    }

    let out_meta = tokio::fs::metadata(&out_path)
        .await
        .map_err(|_| "FFmpeg finished but output file is missing".to_string())?;
    if !out_meta.is_file() || out_meta.len() == 0 {
        let _ = tokio::fs::remove_file(&out_path).await;
        return Err("FFmpeg produced an empty (0-byte) output file".to_string());
    }

    Ok(out_path.to_string_lossy().to_string())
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

        let out_vtt = convert_subtitle_file(src.to_string_lossy().to_string(), "vtt".to_string())
            .await
            .unwrap();
        assert!(out_vtt.ends_with(".vtt"));
        let content = std::fs::read_to_string(&out_vtt).unwrap();
        assert!(content.starts_with("WEBVTT"));
        assert!(content.contains("Hello World"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
