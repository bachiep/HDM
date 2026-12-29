use crate::engine::{safe_redirect_policy, sanitize_filename, validate_url, ControlSignal};
use crate::models::{MediaFormatOption, MediaProbeResult, MediaSubtitleOption, PlaylistEntry};
use futures_util::StreamExt;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct YtdlpProgressUpdate {
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: Option<u64>,
    pub eta_seconds: Option<u64>,
    pub final_filepath: Option<String>,
}

/// A yt-dlp output file that was verified to exist on disk with a non-zero size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedOutput {
    pub path: PathBuf,
    pub size: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum YtdlpOutcome {
    Completed(VerifiedOutput),
    Paused,
    Cancelled,
}

#[derive(Debug, Clone, Default)]
pub struct YtdlpOptions {
    pub media_format_id: Option<String>,
    pub audio_only: bool,
    pub audio_format: Option<String>,
    pub subtitle_lang: Option<String>,
    pub trim_start: Option<String>,
    pub trim_end: Option<String>,
    pub cookie_source: Option<String>,
    pub ffmpeg_location: Option<PathBuf>,
    pub proxy_url: Option<String>,
    pub embed_metadata: bool,
    pub embed_thumbnail: bool,
    pub sponsorblock: bool,
    pub connections: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CookieArg {
    Browser(String),
    File(PathBuf),
}

const ZERO_BYTE_ERROR: &str = "yt-dlp did not produce a valid video file (0 bytes)";
const FFMPEG_ZIP_URL: &str = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";
const MAX_PLAYLIST_ENTRIES: usize = 200;
const MAX_YTDLP_BIN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FFMPEG_ZIP_BYTES: u64 = 250 * 1024 * 1024;

/// Hosts where a bare homepage (no video id) is never a downloadable video.
const VIDEO_SITE_HOSTS: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "facebook.com",
    "fb.watch",
    "tiktok.com",
    "douyin.com",
    "instagram.com",
    "twitter.com",
    "x.com",
    "vimeo.com",
    "twitch.tv",
    "bilibili.com",
    "dailymotion.com",
    "soundcloud.com",
    "vk.com",
    "ok.ru",
    "wetv.vip",
    "v.qq.com",
    "pinterest.com",
    "threads.net",
    "xiaohongshu.com",
];

/// Returns true when the URL points to YouTube (`youtube.com`, `youtu.be`, `youtube-nocookie.com`).
pub fn is_youtube_host(raw_url: &str) -> bool {
    if let Ok(u) = url::Url::parse(raw_url.trim()) {
        if let Some(host) = u.host_str() {
            let h = host.to_ascii_lowercase();
            return h == "youtube.com"
                || h.ends_with(".youtube.com")
                || h == "youtu.be"
                || h == "youtube-nocookie.com"
                || h.ends_with(".youtube-nocookie.com");
        }
    }
    false
}

/// Returns true only when forwarding browser headers (`Referer`, `User-Agent`, `Cookie`) to `yt-dlp`
/// is safe: direct `.m3u8`/`.mpd` manifests or generic non-extractor sites. Known video extractor
/// hosts (`VIDEO_SITE_HOSTS`) use `yt-dlp`'s internal client headers (`visionos`/`tv`/`ios`) and
/// break with HTTP 403 if browser `Edg/`/`Sec-Fetch-*` headers are injected via `--add-header`.
pub fn should_forward_browser_headers_to_ytdlp(url: &url::Url) -> bool {
    let lower = url.as_str().to_ascii_lowercase();
    if lower.contains(".m3u8") || lower.contains(".mpd") {
        return true;
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    !VIDEO_SITE_HOSTS
        .iter()
        .any(|p| host == *p || host.ends_with(&format!(".{}", p)))
}

fn is_disallowed_ytdlp_header(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    k.is_empty()
        || k.starts_with("sec-fetch-")
        || k.starts_with("sec-ch-ua")
        || matches!(
            k.as_str(),
            "accept" | "upgrade-insecure-requests" | "host" | "connection" | "accept-encoding"
        )
}

/// Returns true for XGetter-supported video/media platforms and HLS/DASH manifests.
pub fn is_ytdlp_url(raw_url: &str) -> bool {
    let lower = raw_url.to_ascii_lowercase();
    if lower.contains(".m3u8") || lower.contains(".mpd") {
        return true;
    }
    if let Ok(u) = url::Url::parse(raw_url) {
        if let Some(host) = u.host_str() {
            let h = host.to_ascii_lowercase();
            return VIDEO_SITE_HOSTS
                .iter()
                .any(|p| h == *p || h.ends_with(&format!(".{}", p)))
                || h.ends_with("reddit.com")
                || h == "redd.it"
                || h.ends_with("b23.tv")
                || h.ends_with("rumble.com")
                || h.ends_with("kick.com")
                || h.ends_with("loom.com")
                || h.ends_with("streamable.com")
                || h.ends_with("ted.com")
                || h.ends_with("bandcamp.com")
                || h.ends_with("mixcloud.com")
                || h.ends_with("nicovideo.jp")
                || h.ends_with("crunchyroll.com")
                || h.ends_with("iqiyi.com")
                || h.ends_with("youku.com")
                || h.ends_with("weibo.com");
        }
    }
    false
}

/// Rejects site homepages (e.g. `https://www.youtube.com/`) that yt-dlp would accept with
/// exit code 0 while downloading nothing.
pub fn validate_media_target(url: &url::Url) -> Result<(), String> {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let is_video_site = VIDEO_SITE_HOSTS
        .iter()
        .any(|h| host == *h || host.ends_with(&format!(".{}", h)));
    if !is_video_site {
        return Ok(());
    }

    let path = url.path().trim_matches('/');
    let has_video_param = url.query_pairs().any(|(k, v)| {
        matches!(k.as_ref(), "v" | "list" | "video_id" | "story_fbid" | "modal_id")
            && !v.is_empty()
    });

    // `youtube.com/watch` without `?v=` and any bare root are not videos.
    let bare = path.is_empty() || (path == "watch" && !has_video_param);
    if bare && !has_video_param {
        return Err(format!(
            "{} is a site homepage, not a video link. Open the video page and try again.",
            url.host_str().unwrap_or("This site")
        ));
    }
    Ok(())
}

/// Validates browser cookie source against strict allowlist (`edge|chrome|firefox|brave|opera|vivaldi|chromium`)
/// or an existing cookie file path.
pub fn validate_cookie_source(raw: &str) -> Result<Option<CookieArg>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    if trimmed.starts_with('-') || trimmed.chars().any(|c| c.is_control()) {
        return Err("Invalid cookie source".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "edge" | "chrome" | "firefox" | "brave" | "opera" | "vivaldi" | "chromium"
    ) {
        return Ok(Some(CookieArg::Browser(lower)));
    }
    let path_str = trimmed
        .strip_prefix("file:")
        .or_else(|| trimmed.strip_prefix("FILE:"))
        .unwrap_or(trimmed)
        .trim();
    if path_str.is_empty() || path_str.starts_with('-') {
        return Err("Invalid cookie file path".to_string());
    }
    let p = PathBuf::from(path_str);
    if p.is_file() {
        return Ok(Some(CookieArg::File(p)));
    }
    Err(format!("Unsupported or missing cookie source '{}'", trimmed))
}

/// Validates a Netscape `cookies.txt` file and returns the number of cookie entries.
pub fn validate_netscape_cookies_file(path: &Path) -> Result<usize, String> {
    let meta = std::fs::metadata(path)
        .map_err(|_| format!("Cookies file not found: {}", path.display()))?;
    if !meta.is_file() || meta.len() > 5 * 1024 * 1024 {
        return Err("Cookies file is invalid or exceeds 5 MiB".to_string());
    }
    let content = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed reading cookies file: {}", e))?;
    let mut count = 0usize;
    for line in content.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = l.split('\t').collect();
        if cols.len() >= 7 && !cols[0].is_empty() && !cols[5].is_empty() {
            count += 1;
        }
    }
    if count == 0 {
        return Err(
            "File has no valid Netscape cookie rows (export using 'Get cookies.txt LOCALLY')"
                .to_string(),
        );
    }
    Ok(count)
}

/// Tests a cookie source (`edge|chrome|firefox|brave|opera` or `file:<path>`).
pub async fn test_cookie_source(cookie_source: &str) -> Result<String, String> {
    match validate_cookie_source(cookie_source)? {
        None => Ok("No cookie source configured".to_string()),
        Some(CookieArg::File(path)) => {
            let count = validate_netscape_cookies_file(&path)?;
            Ok(format!("Valid cookies.txt ({} cookie entries)", count))
        }
        Some(CookieArg::Browser(browser)) => {
            let mut cmd = Command::new(resolve_ytdlp_path());
            cmd.arg("--cookies-from-browser")
                .arg(&browser)
                .arg("--simulate")
                .arg("--no-warnings")
                .arg("--no-playlist")
                .arg("--socket-timeout")
                .arg("8")
                .arg("--")
                .arg("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
            cmd.stdout(Stdio::null())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            #[cfg(target_os = "windows")]
            {
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            let out = tokio::time::timeout(Duration::from_secs(12), cmd.output())
                .await
                .map_err(|_| "Cookie test timed out".to_string())?
                .map_err(|e| format!("Failed to run yt-dlp: {}", e))?;
            if out.status.success() {
                Ok(format!("Browser cookies '{}' verified OK", browser))
            } else {
                let err = String::from_utf8_lossy(&out.stderr);
                let err_lc = err.to_ascii_lowercase();
                if err_lc.contains("dpapi")
                    || err_lc.contains("decrypt")
                    || err_lc.contains("app-bound")
                    || err_lc.contains("could not copy")
                {
                    Err(format!(
                        "Chromium App-Bound Encryption blocked '{}' cookies. Export cookies.txt and select 'cookies.txt file...'",
                        browser
                    ))
                } else {
                    Err(format!("Cookie test failed: {}", err.trim()))
                }
            }
        }
    }
}

/// Guards against `yt-dlp` downloading unmerged split streams (`.f616.mp4` + `.f251.webm`)
/// or failing mid-way when FFmpeg is not installed.
pub fn resolve_safe_format_selector(
    requested_fmt: Option<&str>,
    audio_only: bool,
    audio_format: Option<&str>,
    has_ffmpeg: bool,
) -> Result<Option<String>, String> {
    if !has_ffmpeg {
        if audio_only {
            let af = audio_format
                .map(str::trim)
                .unwrap_or("m4a")
                .to_ascii_lowercase();
            if af != "m4a" {
                return Err(
                    "FFmpeg is required for this format — click 'Install FFmpeg' in Settings -> System"
                        .to_string(),
                );
            }
        }
        if let Some(fmt) = requested_fmt.map(str::trim).filter(|s| !s.is_empty()) {
            if fmt.contains('+') {
                // Fall back to single-file progressive MP4 so unmerged split files are never left behind.
                return Ok(Some("b[ext=mp4]/b".to_string()));
            }
        }
    }
    if has_ffmpeg && !audio_only {
        if let Some(fmt) = requested_fmt.map(str::trim).filter(|s| !s.is_empty()) {
            if fmt == "b[ext=mp4]/b" {
                return Ok(Some(
                    "bv*[ext=mp4]+ba[ext=m4a]/b[ext=mp4]/bv*+ba/b".to_string(),
                ));
            }
        }
    }
    Ok(requested_fmt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from))
}

/// Validates trim timestamp (`SS`, `MM:SS`, `HH:MM:SS`, optional `.ms`). Rejects any CLI-injection characters.
pub fn validate_trim_timestamp(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 16 {
        return Err("Trim timestamp must be 1-16 characters (e.g. 00:15 or 01:02:03)".to_string());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
    {
        return Err("Trim timestamp may only contain digits, ':', and '.'".to_string());
    }
    let (main_part, frac_part) = match trimmed.split_once('.') {
        Some((m, f)) => {
            if f.is_empty() || f.len() > 3 || !f.chars().all(|c| c.is_ascii_digit()) {
                return Err("Invalid millisecond suffix in trim timestamp".to_string());
            }
            (m, Some(f))
        }
        None => (trimmed, None),
    };
    let parts: Vec<&str> = main_part.split(':').collect();
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.is_empty() || p.len() > 3) {
        return Err("Invalid trim timestamp format (use SS, MM:SS, or HH:MM:SS)".to_string());
    }
    for (idx, p) in parts.iter().enumerate() {
        let val: u32 = p
            .parse()
            .map_err(|_| "Invalid number in trim timestamp".to_string())?;
        if idx > 0 && val >= 60 {
            return Err("Minutes/seconds in trim timestamp must be < 60".to_string());
        }
    }
    Ok(match frac_part {
        Some(f) => format!("{}.{}", main_part, f),
        None => main_part.to_string(),
    })
}

pub fn validate_media_format_id(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.starts_with('-') {
        return Err("Invalid format id".to_string());
    }
    if !trimmed.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '[' | ']' | '=' | '/' | '.' | ',' | '-')
    }) {
        return Err("Format id contains disallowed characters".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn validate_subtitle_lang(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 16 || trimmed.starts_with('-') {
        return Err("Invalid subtitle language".to_string());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("Subtitle language contains disallowed characters".to_string());
    }
    Ok(trimmed.to_string())
}

fn hdm_bin_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("HDM")
        .join("bin")
}

/// Locates `ffmpeg` in configured path, `%LOCALAPPDATA%\HDM\bin\ffmpeg.exe`, or `PATH`.
pub fn resolve_ffmpeg_path(configured: &str) -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    let cfg = configured.trim();
    if !cfg.is_empty() {
        let p = PathBuf::from(cfg);
        if p.is_file() {
            return Some(p);
        }
        let child = p.join(exe_name);
        if child.is_file() {
            return Some(child);
        }
    }

    let local_bin = hdm_bin_dir().join(exe_name);
    if local_bin.is_file() {
        return Some(local_bin);
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Locates `ffprobe` alongside `configured` ffmpeg, in `%LOCALAPPDATA%\HDM\bin\ffprobe.exe`, or `PATH`.
pub fn resolve_ffprobe_path(configured: &str) -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };

    let cfg = configured.trim();
    if !cfg.is_empty() {
        let p = PathBuf::from(cfg);
        if p.is_file() {
            if let Some(parent) = p.parent() {
                let sibling = parent.join(exe_name);
                if sibling.is_file() {
                    return Some(sibling);
                }
            }
        } else {
            let child = p.join(exe_name);
            if child.is_file() {
                return Some(child);
            }
        }
    }

    let local_bin = hdm_bin_dir().join(exe_name);
    if local_bin.is_file() {
        return Some(local_bin);
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Resolves `%LOCALAPPDATA%\HDM\bin\yt-dlp.exe` first, falling back to `"yt-dlp"` on `PATH`.
pub fn resolve_ytdlp_path() -> PathBuf {
    let exe_name = if cfg!(target_os = "windows") {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };
    let local = hdm_bin_dir().join(exe_name);
    if local.is_file() {
        return local;
    }
    PathBuf::from("yt-dlp")
}

pub fn get_ytdlp_version() -> Option<String> {
    let mut cmd = std::process::Command::new(resolve_ytdlp_path());
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if ver.is_empty() {
        None
    } else {
        Some(ver)
    }
}

/// Downloads the latest official `yt-dlp` binary into `%LOCALAPPDATA%\HDM\bin\`,
/// verifies `--version` exits 0, and returns the installed version string.
pub async fn update_ytdlp_tool() -> Result<String, String> {
    let bin_dir = hdm_bin_dir();
    tokio::fs::create_dir_all(&bin_dir)
        .await
        .map_err(|e| format!("Failed creating HDM bin dir {:?}: {}", bin_dir, e))?;

    let (url, exe_name) = if cfg!(target_os = "windows") {
        (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe",
            "yt-dlp.exe",
        )
    } else {
        (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp",
            "yt-dlp",
        )
    };

    let client = reqwest::Client::builder()
        .user_agent("HDM/2.4 (yt-dlp Updater)")
        .connect_timeout(Duration::from_secs(20))
        .redirect(safe_redirect_policy())
        .build()
        .map_err(|e| format!("Failed initializing HTTP client: {}", e))?;

    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Failed downloading yt-dlp: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("yt-dlp release server returned HTTP {}", resp.status()));
    }

    let tmp_path = bin_dir.join(format!("{}.tmp", exe_name));
    let final_path = bin_dir.join(exe_name);
    {
        let mut out = tokio::fs::File::create(&tmp_path)
            .await
            .map_err(|e| format!("Failed creating temp yt-dlp file: {}", e))?;
        let mut stream = resp.bytes_stream();
        let mut total_written = 0u64;
        while let Some(chunk) = stream.next().await {
            let bytes = match chunk {
                Ok(b) => b,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return Err(format!("Failed reading yt-dlp download stream: {}", e));
                }
            };
            total_written = total_written.saturating_add(bytes.len() as u64);
            if total_written > MAX_YTDLP_BIN_BYTES {
                drop(out);
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err("Downloaded yt-dlp binary exceeds 64 MiB safety limit".to_string());
            }
            if let Err(e) = out.write_all(&bytes).await {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(format!("Failed writing temp yt-dlp file: {}", e));
            }
        }
        if let Err(e) = out.flush().await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(format!("Failed flushing temp yt-dlp file: {}", e));
        }
    }

    let meta = tokio::fs::metadata(&tmp_path)
        .await
        .map_err(|_| "Downloaded yt-dlp file missing".to_string())?;
    if !meta.is_file() || meta.len() == 0 {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err("Downloaded yt-dlp file is empty".to_string());
    }

    let mut ver_cmd = Command::new(&tmp_path);
    ver_cmd
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        ver_cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let ver_out = tokio::time::timeout(Duration::from_secs(15), ver_cmd.output())
        .await
        .map_err(|_| {
            let _ = std::fs::remove_file(&tmp_path);
            "yt-dlp --version verification timed out".to_string()
        })?
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            format!("Failed executing downloaded yt-dlp: {}", e)
        })?;

    if !ver_out.status.success() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(format!(
            "Downloaded yt-dlp verification failed: {}",
            String::from_utf8_lossy(&ver_out.stderr).trim()
        ));
    }

    let version = String::from_utf8_lossy(&ver_out.stdout).trim().to_string();
    if version.is_empty() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err("Downloaded yt-dlp returned empty version".to_string());
    }

    if let Err(first_err) = tokio::fs::rename(&tmp_path, &final_path).await {
        if final_path.exists() {
            let _ = tokio::fs::remove_file(&final_path).await;
            if let Err(e) = tokio::fs::rename(&tmp_path, &final_path).await {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(format!(
                    "Failed installing yt-dlp binary (initial: {}): {}",
                    first_err, e
                ));
            }
        } else {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(format!("Failed installing yt-dlp binary: {}", first_err));
        }
    }

    Ok(version)
}

/// Downloads official Windows FFmpeg static build over HTTPS and extracts `ffmpeg.exe` + `ffprobe.exe`
/// into `%LOCALAPPDATA%\HDM\bin\`, verifying `ffmpeg.exe -version` exits 0.
pub async fn install_ffmpeg_local() -> Result<String, String> {
    let bin_dir = hdm_bin_dir();
    tokio::fs::create_dir_all(&bin_dir)
        .await
        .map_err(|e| format!("Failed creating HDM bin dir {:?}: {}", bin_dir, e))?;

    let client = reqwest::Client::builder()
        .user_agent("HDM/2.1 (FFmpeg Installer)")
        .connect_timeout(Duration::from_secs(20))
        .redirect(safe_redirect_policy())
        .build()
        .map_err(|e| format!("Failed initializing HTTP client: {}", e))?;

    let resp = client
        .get(FFMPEG_ZIP_URL)
        .send()
        .await
        .map_err(|e| format!("Failed downloading FFmpeg: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("FFmpeg server returned HTTP {}", resp.status()));
    }

    let zip_path = bin_dir.join(format!("ffmpeg_tmp_{}.zip", uuid::Uuid::new_v4().simple()));
    {
        let mut out = tokio::fs::File::create(&zip_path)
            .await
            .map_err(|e| format!("Failed creating temp zip: {}", e))?;
        let mut stream = resp.bytes_stream();
        let mut total_written = 0u64;
        while let Some(chunk) = stream.next().await {
            let bytes = match chunk {
                Ok(b) => b,
                Err(e) => {
                    drop(out);
                    let _ = tokio::fs::remove_file(&zip_path).await;
                    return Err(format!("Download stream error: {}", e));
                }
            };
            total_written = total_written.saturating_add(bytes.len() as u64);
            if total_written > MAX_FFMPEG_ZIP_BYTES {
                drop(out);
                let _ = tokio::fs::remove_file(&zip_path).await;
                return Err("FFmpeg archive exceeds 250 MiB safety limit".to_string());
            }
            if let Err(e) = tokio::io::AsyncWriteExt::write_all(&mut out, &bytes).await {
                drop(out);
                let _ = tokio::fs::remove_file(&zip_path).await;
                return Err(format!("Write error: {}", e));
            }
        }
        if let Err(e) = tokio::io::AsyncWriteExt::flush(&mut out).await {
            drop(out);
            let _ = tokio::fs::remove_file(&zip_path).await;
            return Err(format!("Flush error: {}", e));
        }
    }

    let bin_dir_clone = bin_dir.clone();
    let zip_path_clone = zip_path.clone();
    let extracted_ffmpeg = tokio::task::spawn_blocking(move || -> Result<PathBuf, String> {
        let f = std::fs::File::open(&zip_path_clone)
            .map_err(|e| format!("Failed opening FFmpeg archive: {}", e))?;
        let mut archive = zip::ZipArchive::new(f)
            .map_err(|e| format!("Invalid FFmpeg zip archive: {}", e))?;

        let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut staged_ffmpeg_tmp: Option<PathBuf> = None;
        for i in 0..archive.len() {
            let mut entry = archive
                .by_index(i)
                .map_err(|e| format!("Zip entry error: {}", e))?;
            if entry.is_dir() {
                continue;
            }
            let file_name = Path::new(entry.name())
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if file_name == "ffmpeg.exe" || file_name == "ffprobe.exe" {
                let tmp_target = bin_dir_clone.join(format!("{}.tmp", file_name));
                let final_target = bin_dir_clone.join(&file_name);
                let mut out = std::fs::File::create(&tmp_target)
                    .map_err(|e| format!("Failed writing {:?}: {}", tmp_target, e))?;
                if let Err(e) = std::io::copy(&mut entry, &mut out) {
                    let _ = std::fs::remove_file(&tmp_target);
                    return Err(format!("Failed extracting {}: {}", file_name, e));
                }
                if file_name == "ffmpeg.exe" {
                    staged_ffmpeg_tmp = Some(tmp_target.clone());
                }
                staged.push((tmp_target, final_target));
            }
        }
        let _ = std::fs::remove_file(&zip_path_clone);

        let ffmpeg_tmp = match staged_ffmpeg_tmp {
            Some(p) => p,
            None => {
                for (tmp, _) in &staged {
                    let _ = std::fs::remove_file(tmp);
                }
                return Err("FFmpeg archive did not contain ffmpeg.exe".to_string());
            }
        };

        let has_staged_ffprobe = staged.iter().any(|(_, t)| {
            t.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("ffprobe.exe"))
        });
        if !has_staged_ffprobe {
            for (tmp, _) in &staged {
                let _ = std::fs::remove_file(tmp);
            }
            return Err("FFmpeg archive did not contain ffprobe.exe".to_string());
        }

        // Verify staged binary executes cleanly BEFORE replacing installed ffmpeg.exe
        let mut verify_cmd = std::process::Command::new(&ffmpeg_tmp);
        verify_cmd
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            verify_cmd.creation_flags(0x0800_0000);
        }
        let verified_ok = verify_cmd.status().map(|s| s.success()).unwrap_or(false);
        if !verified_ok {
            for (tmp, _) in &staged {
                let _ = std::fs::remove_file(tmp);
            }
            return Err("Staged ffmpeg.exe failed verification".to_string());
        }

        let mut installed_ffmpeg = bin_dir_clone.join("ffmpeg.exe");
        for (tmp, target) in staged {
            if let Err(first_err) = std::fs::rename(&tmp, &target) {
                if target.exists() {
                    let _ = std::fs::remove_file(&target);
                    if let Err(e) = std::fs::rename(&tmp, &target) {
                        let _ = std::fs::remove_file(&tmp);
                        return Err(format!(
                            "Failed installing {:?} (initial: {}): {}",
                            target, first_err, e
                        ));
                    }
                } else {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!("Failed installing {:?}: {}", target, first_err));
                }
            }
            if target
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("ffmpeg.exe"))
            {
                installed_ffmpeg = target;
            }
        }

        Ok(installed_ffmpeg)
    })
    .await
    .map_err(|e| format!("FFmpeg extraction panicked: {}", e))??;

    Ok(extracted_ffmpeg.to_string_lossy().to_string())
}

/// Confirms `path` exists, is a file, and is non-empty; returns its size.
pub fn verify_output_file(path: &Path) -> Result<VerifiedOutput, String> {
    let meta = std::fs::metadata(path).map_err(|_| {
        format!(
            "yt-dlp did not produce a valid video file (missing: {})",
            path.display()
        )
    })?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(ZERO_BYTE_ERROR.to_string());
    }
    Ok(VerifiedOutput {
        path: path.to_path_buf(),
        size: meta.len(),
    })
}

/// Fallback when yt-dlp reports no output path: newest non-empty, non-temp file in `dir`
/// modified since `since` (minus 2 s of clock slack).
pub fn find_recent_output(dir: &Path, since: SystemTime) -> Option<PathBuf> {
    let cutoff = since.checked_sub(Duration::from_secs(2)).unwrap_or(since);
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(
            ext.as_str(),
            "part" | "ytdl" | "tmp" | "temp" | "json" | "vtt" | "srt" | "description"
        ) {
            continue;
        }
        let Ok(modified) = meta.modified() else { continue };
        if modified < cutoff {
            continue;
        }
        if best.as_ref().is_none_or(|(t, _)| modified > *t) {
            best = Some((modified, path));
        }
    }
    best.map(|(_, p)| p)
}

fn sanitize_header_value(s: &str) -> String {
    s.chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect()
}

fn parse_opt_u64(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("NA")
        || trimmed.eq_ignore_ascii_case("None")
    {
        return None;
    }
    trimmed
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v as u64)
}

pub fn parse_progress_line(line: &str) -> Option<YtdlpProgressUpdate> {
    if let Some(rest) = line.strip_prefix("HDM_PROG|") {
        let parts: Vec<&str> = rest.split('|').collect();
        if parts.len() >= 5 {
            let downloaded_bytes = parse_opt_u64(parts[0]);
            let total_bytes = parse_opt_u64(parts[1]).or_else(|| parse_opt_u64(parts[2]));
            let speed_bytes_per_sec = parse_opt_u64(parts[3]);
            let eta_seconds = parse_opt_u64(parts[4]);
            return Some(YtdlpProgressUpdate {
                downloaded_bytes,
                total_bytes,
                speed_bytes_per_sec,
                eta_seconds,
                final_filepath: None,
            });
        }
    }

    if let Some(rest) = line.strip_prefix("HDM_FILE|") {
        let trimmed = rest.trim();
        if !trimmed.is_empty() {
            return Some(YtdlpProgressUpdate {
                downloaded_bytes: None,
                total_bytes: None,
                speed_bytes_per_sec: None,
                eta_seconds: None,
                final_filepath: Some(trimmed.to_string()),
            });
        }
    }

    None
}

/// Returns true when `name --version` (or `-version` for ffmpeg) runs successfully.
pub fn is_tool_available(name: &str) -> bool {
    if name == "ffmpeg" {
        return resolve_ffmpeg_path("").is_some() && resolve_ffprobe_path("").is_some();
    }
    let mut cmd = std::process::Command::new(name);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedStream {
    pub url: String,
    pub title: String,
    pub ext: String,
    pub filesize: Option<u64>,
    pub headers: HashMap<String, String>,
}

/// Parses `yt-dlp --dump-single-json` output and returns `Some(ResolvedStream)` only when
/// it resolves to a direct non-manifest HTTP(S) media file URL (e.g., `googlevideo.com/videoplayback`).
pub fn parse_dump_single_json(raw: &str) -> Result<Option<ResolvedStream>, String> {
    let val: serde_json::Value = serde_json::from_str(raw.trim())
        .map_err(|e| format!("Invalid yt-dlp JSON output: {}", e))?;

    let Some(stream_url) = val.get("url").and_then(|v| v.as_str()).map(str::trim) else {
        return Ok(None);
    };
    if stream_url.is_empty() {
        return Ok(None);
    }
    let Ok(parsed) = validate_url(stream_url) else {
        return Ok(None);
    };

    let path_lc = parsed.path().to_ascii_lowercase();
    let proto_lc = val
        .get("protocol")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if path_lc.ends_with(".m3u8")
        || path_lc.ends_with(".mpd")
        || proto_lc.contains("m3u8")
        || proto_lc.contains("dash")
        || proto_lc == "ism"
    {
        return Ok(None);
    }

    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("video")
        .to_string();

    let ext = val
        .get("ext")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 10 && s.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("mp4")
        .to_string();

    let filesize = val
        .get("filesize")
        .and_then(|v| v.as_u64())
        .or_else(|| val.get("filesize_approx").and_then(|v| v.as_u64()))
        .filter(|&sz| sz > 0);

    let mut headers = HashMap::new();
    if let Some(obj) = val.get("http_headers").and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(vs) = v.as_str() {
                let ck = sanitize_header_value(k);
                let cv = sanitize_header_value(vs);
                if !ck.trim().is_empty() {
                    headers.insert(ck.trim().to_string(), cv.trim().to_string());
                }
            }
        }
    }

    Ok(Some(ResolvedStream {
        url: parsed.to_string(),
        title,
        ext,
        filesize,
        headers,
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAdaptiveStreams {
    pub title: String,
    pub video: ResolvedStream,
    pub audio: Option<ResolvedStream>,
}

fn extract_stream_entry(
    val: &serde_json::Value,
    fallback_title: &str,
) -> Option<ResolvedStream> {
    let stream_url = val.get("url").and_then(|v| v.as_str()).map(str::trim)?;
    if stream_url.is_empty() {
        return None;
    }
    let parsed = validate_url(stream_url).ok()?;
    let path_lc = parsed.path().to_ascii_lowercase();
    let proto_lc = val
        .get("protocol")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if path_lc.ends_with(".m3u8")
        || path_lc.ends_with(".mpd")
        || proto_lc.contains("m3u8")
        || proto_lc.contains("dash")
        || proto_lc == "ism"
    {
        return None;
    }
    let ext = val
        .get("ext")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 10 && s.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("mp4")
        .to_string();
    let filesize = val
        .get("filesize")
        .and_then(|v| v.as_u64())
        .or_else(|| val.get("filesize_approx").and_then(|v| v.as_u64()))
        .filter(|&sz| sz > 0);
    let mut headers = HashMap::new();
    if let Some(obj) = val.get("http_headers").and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(vs) = v.as_str() {
                let ck = sanitize_header_value(k);
                let cv = sanitize_header_value(vs);
                if !ck.trim().is_empty() {
                    headers.insert(ck.trim().to_string(), cv.trim().to_string());
                }
            }
        }
    }
    Some(ResolvedStream {
        url: parsed.to_string(),
        title: fallback_title.to_string(),
        ext,
        filesize,
        headers,
    })
}

/// Converts a requested format selector into an HTTPS-direct-first selector so `yt-dlp`
/// prefers Range-capable direct HTTPS CDN URLs (enabling 8-connection downloads) over `m3u8_native`.
pub fn build_https_adaptive_selector(requested_fmt: Option<&str>, has_ffmpeg: bool) -> String {
    let raw = requested_fmt.map(str::trim).unwrap_or("");
    if !has_ffmpeg {
        return "b[protocol=https][ext=mp4]/b[protocol=https]/b[ext=mp4]/b".to_string();
    }
    // Extract height cap like `height<=1080` if user chose a specific quality preset.
    if let Some(idx) = raw.find("height<=") {
        let rest = &raw[idx + "height<=".len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(h) = digits.parse::<u32>() {
            return format!(
                "bv*[protocol=https][height<={}]+ba[protocol=https]/b[protocol=https][height<={}]/b[ext=mp4]/b",
                h, h
            );
        }
    }
    if raw.is_empty() || raw == "b[ext=mp4]/b" || raw == "best" {
        return "bv*[protocol=https][height<=1080]+ba[protocol=https]/b[protocol=https][ext=mp4]/b[protocol=https]".to_string();
    }
    format!(
        "bv*[protocol=https]+ba[protocol=https]/b[protocol=https]/{}",
        raw
    )
}

/// Parses `yt-dlp --dump-single-json` output into either a single direct progressive HTTPS stream
/// or a pair of direct HTTPS adaptive `(video, audio)` streams ready for 8-connection HTTP Range download.
pub fn parse_adaptive_streams_json(raw: &str) -> Result<Option<ResolvedAdaptiveStreams>, String> {
    let val: serde_json::Value = serde_json::from_str(raw.trim())
        .map_err(|e| format!("Invalid yt-dlp JSON output: {}", e))?;

    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("video")
        .to_string();

    if let Some(arr) = val.get("requested_formats").and_then(|v| v.as_array()) {
        if arr.len() >= 2 {
            if let (Some(v), Some(a)) = (
                extract_stream_entry(&arr[0], &title),
                extract_stream_entry(&arr[1], &title),
            ) {
                return Ok(Some(ResolvedAdaptiveStreams {
                    title,
                    video: v,
                    audio: Some(a),
                }));
            }
        } else if arr.len() == 1 {
            if let Some(v) = extract_stream_entry(&arr[0], &title) {
                return Ok(Some(ResolvedAdaptiveStreams {
                    title,
                    video: v,
                    audio: None,
                }));
            }
        }
    }

    if let Some(single) = extract_stream_entry(&val, &title) {
        return Ok(Some(ResolvedAdaptiveStreams {
            title,
            video: single,
            audio: None,
        }));
    }

    Ok(None)
}

/// Resolves direct Range-capable HTTPS video (and optional audio) streams for multi-connection download.
pub async fn resolve_adaptive_streams(
    url: &str,
    requested_fmt: Option<&str>,
    has_ffmpeg: bool,
    headers: Option<&HashMap<String, String>>,
    cookie_source: Option<&str>,
) -> Result<Option<ResolvedAdaptiveStreams>, String> {
    let validated_url = validate_url(url)?;
    validate_media_target(&validated_url)?;

    if is_douyin_url(&validated_url) && cookie_source.map_or(true, |c| c.trim().is_empty()) {
        if let Some(tk) = resolve_douyin_share(&validated_url).await {
            let use_sd = requested_fmt
                .map(str::trim)
                .is_some_and(|f| f.eq_ignore_ascii_case("best"));
            if let Some(stream) = short_video_stream(tk, use_sd) {
                return Ok(Some(ResolvedAdaptiveStreams {
                    title: stream.title.clone(),
                    video: stream,
                    audio: None,
                }));
            }
        }
    }

    let selector = build_https_adaptive_selector(requested_fmt, has_ffmpeg);
    let mut cmd = Command::new(resolve_ytdlp_path());
    cmd.arg("--dump-single-json")
        .arg("--no-warnings")
        .arg("--no-playlist")
        .arg("-f")
        .arg(&selector);
    apply_common_ytdlp_flags(&mut cmd);
    apply_cookie_arg(&mut cmd, cookie_source);

    let _ = headers; // Let yt-dlp sign CDN URLs with its own clean client headers (avoids 403 from mismatched browser Referer/Cookie)
    cmd.arg("--").arg(validated_url.as_str());
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|_| "Adaptive stream resolution timed out".to_string())?
        .map_err(|e| format!("Failed to spawn yt-dlp: {}", e))?;

    if !output.status.success() {
        if is_tiktok_or_douyin_url(&validated_url) {
            if let Some(tk) = resolve_tikwm_fallback(&validated_url).await {
                let use_sd = requested_fmt
                    .map(str::trim)
                    .is_some_and(|f| f.eq_ignore_ascii_case("best"));
                let picked = if use_sd {
                    tk.sd_url.or(tk.hd_url)
                } else {
                    tk.hd_url.or(tk.sd_url)
                };
                if let Some(direct_url) = picked {
                    let clean_title = sanitize_filename(&tk.title);
                    return Ok(Some(ResolvedAdaptiveStreams {
                        title: clean_title.clone(),
                        video: ResolvedStream {
                            title: clean_title,
                            ext: "mp4".to_string(),
                            url: direct_url,
                            filesize: None,
                            headers: HashMap::new(),
                        },
                        audio: None,
                    }));
                }
            }
        }
        return Ok(None);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed = parse_adaptive_streams_json(&stdout)?;
    if parsed.is_none() && is_tiktok_or_douyin_url(&validated_url) {
        if let Some(tk) = resolve_tikwm_fallback(&validated_url).await {
            if let Some(direct_url) = tk.hd_url.or(tk.sd_url) {
                let clean_title = sanitize_filename(&tk.title);
                return Ok(Some(ResolvedAdaptiveStreams {
                    title: clean_title.clone(),
                    video: ResolvedStream {
                        title: clean_title,
                        ext: "mp4".to_string(),
                        url: direct_url,
                        filesize: None,
                        headers: HashMap::new(),
                    },
                    audio: None,
                }));
            }
        }
    }
    Ok(parsed)
}

pub fn apply_cookie_arg(cmd: &mut Command, cookie_source: Option<&str>) {
    if let Some(raw) = cookie_source {
        if let Ok(Some(cookie)) = validate_cookie_source(raw) {
            match cookie {
                CookieArg::Browser(b) => {
                    cmd.arg("--cookies-from-browser").arg(b);
                }
                CookieArg::File(p) => {
                    cmd.arg("--cookies").arg(p);
                }
            }
        }
    }
}

/// Resolves a directory containing `node.exe` if `node` is not already on `PATH`
/// (e.g. when `hdm.exe` is cold-spawned by Edge Native Messaging with a minimal `PATH`).
pub fn resolve_node_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut candidates = Vec::new();
        if let Some(nvm) = std::env::var_os("NVM_SYMLINK") {
            candidates.push(PathBuf::from(nvm).join("node.exe"));
        }
        candidates.push(PathBuf::from(r"C:\Program Files\nodejs\node.exe"));
        if let Some(local) = dirs::data_local_dir() {
            candidates.push(local.join("Programs").join("nodejs").join("node.exe"));
        }
        for exe in candidates {
            if exe.is_file() {
                return exe.parent().map(Path::to_path_buf);
            }
        }
    }
    None
}

/// Detects `node` on `PATH` (or standard Windows install dirs) so `yt-dlp` can use
/// `--js-runtimes node --remote-components ejs:github` for YouTube EJS 4K/8K & anti-throttle.
/// Result is cached in a process-wide `OnceLock` to avoid blocking Tokio workers repeatedly.
pub fn is_node_available() -> bool {
    static NODE_AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *NODE_AVAILABLE.get_or_init(|| {
        let mut cmd = std::process::Command::new("node");
        cmd.arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        if cmd.status().map(|s| s.success()).unwrap_or(false) {
            return true;
        }
        if let Some(dir) = resolve_node_dir() {
            let exe = if cfg!(target_os = "windows") {
                dir.join("node.exe")
            } else {
                dir.join("node")
            };
            let mut fallback = std::process::Command::new(exe);
            fallback
                .arg("--version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                fallback.creation_flags(0x0800_0000);
            }
            return fallback.status().map(|s| s.success()).unwrap_or(false);
        }
        false
    })
}

pub fn build_common_ytdlp_args(node_available: bool) -> Vec<&'static str> {
    let mut args = vec!["--trim-filenames", "150", "--socket-timeout", "15"];
    if node_available {
        args.push("--js-runtimes");
        args.push("node");
        args.push("--remote-components");
        args.push("ejs:github");
    }
    args
}

pub fn apply_common_ytdlp_flags(cmd: &mut Command) {
    let has_node = is_node_available();
    for a in build_common_ytdlp_args(has_node) {
        cmd.arg(a);
    }
    if has_node {
        if let Some(node_dir) = resolve_node_dir() {
            let current_path = std::env::var_os("PATH").unwrap_or_default();
            let already_present = std::env::split_paths(&current_path)
                .any(|p| p.as_os_str().eq_ignore_ascii_case(node_dir.as_os_str()));
            if !already_present {
                let mut paths = vec![node_dir];
                paths.extend(std::env::split_paths(&current_path));
                if let Ok(joined) = std::env::join_paths(paths) {
                    cmd.env("PATH", joined);
                }
            }
        }
    }
}

/// Lightweight flags for `yt-dlp --dump-single-json` metadata probes: skips the slow
/// `--remote-components ejs:github` network check (~3.7s overhead) that is only needed
/// when solving JS challenges during a full `yt-dlp` download.
fn apply_probe_ytdlp_flags(cmd: &mut Command) {
    cmd.arg("--trim-filenames")
        .arg("150")
        .arg("--socket-timeout")
        .arg("15");
}

// ── Fast Pure-Rust YouTube Innertube Resolver (ANDROID_VR, ~150-200ms vs 7.2s yt-dlp) ───────────

const YT_ANDROID_VR_UA: &str =
    "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip";
const YT_ANDROID_VR_VERSION: &str = "1.65.10";
const YT_VISITOR_TTL: Duration = Duration::from_secs(30 * 60);
const YT_CACHE_TTL: Duration = Duration::from_secs(12 * 60);
const MEDIA_PROBE_CACHE_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone)]
pub struct YoutubeInnertubeFormat {
    pub itag: u64,
    pub url: String,
    pub mime_type: String,
    pub ext: String,
    pub height: u64,
    pub bitrate: u64,
    pub filesize: Option<u64>,
    pub is_video: bool,
    pub is_audio: bool,
    pub has_audio: bool,
}

#[derive(Debug, Clone)]
pub struct CachedYoutubeInnertube {
    pub fetched_at: Instant,
    pub title: String,
    pub probe: MediaProbeResult,
    pub formats: Vec<YoutubeInnertubeFormat>,
}

static YT_VISITOR_CACHE: OnceLock<Mutex<Option<(Instant, String)>>> = OnceLock::new();
static YT_INNERTUBE_CACHE: OnceLock<Mutex<HashMap<String, CachedYoutubeInnertube>>> = OnceLock::new();
static MEDIA_PROBE_CACHE: OnceLock<Mutex<HashMap<String, (Instant, MediaProbeResult)>>> = OnceLock::new();
static YT_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn youtube_http_client() -> &'static reqwest::Client {
    YT_HTTP_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(8)
            .tcp_nodelay(true)
            .redirect(safe_redirect_policy())
            .build()
            .expect("Failed creating YouTube Innertube HTTP client")
    })
}

/// Extracts the 11-char (or valid) YouTube video id from `/watch?v=`, `/shorts/`, `/live/`, `/embed/`, `youtu.be/`.
pub fn extract_youtube_video_id(url: &url::Url) -> Option<String> {
    let host = url.host_str()?.to_ascii_lowercase();
    if host == "youtu.be" {
        let seg = url.path().trim_matches('/').split('/').next()?;
        return is_valid_youtube_video_id(seg).then(|| seg.to_string());
    }
    if !(host == "youtube.com"
        || host.ends_with(".youtube.com")
        || host == "youtube-nocookie.com"
        || host.ends_with(".youtube-nocookie.com"))
    {
        return None;
    }
    for (k, v) in url.query_pairs() {
        if k == "v" && is_valid_youtube_video_id(&v) {
            return Some(v.to_string());
        }
    }
    let segs: Vec<&str> = url.path().trim_matches('/').split('/').collect();
    if segs.len() >= 2 && matches!(segs[0], "shorts" | "live" | "embed" | "v") {
        if is_valid_youtube_video_id(segs[1]) {
            return Some(segs[1].to_string());
        }
    }
    None
}

/// Parses `visitorData` from YouTube's `/sw.js_data` JSON payload (prefixed with `)]}'`).
pub fn parse_sw_js_visitor_data(body: &str) -> Option<String> {
    let trimmed = body.trim_start();
    let json_str = trimmed
        .strip_prefix(")]}'")
        .map(str::trim_start)
        .unwrap_or(trimmed);
    let val: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let candidate = val
        .get(0)?
        .get(2)?
        .get(0)?
        .get(0)?
        .get(13)?
        .as_str()?
        .trim();
    if candidate.len() >= 12 && candidate.len() <= 1024 && !candidate.chars().any(|c| c.is_control()) {
        Some(candidate.to_string())
    } else {
        None
    }
}

async fn fetch_youtube_visitor_data() -> Option<String> {
    let cache = YT_VISITOR_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((ts, ref v)) = *guard {
            if ts.elapsed() < YT_VISITOR_TTL && !v.is_empty() {
                return Some(v.clone());
            }
        }
    }
    let resp = youtube_http_client()
        .get("https://www.youtube.com/sw.js_data")
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
        )
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.text().await.ok()?;
    let visitor = parse_sw_js_visitor_data(&body)?;
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), visitor.clone()));
    }
    Some(visitor)
}

/// Background warm-up called at app startup so the very first YouTube click resolves in ~150ms.
pub async fn prewarm_youtube_visitor_data() {
    let _ = fetch_youtube_visitor_data().await;
}

/// Parses an Innertube `/youtubei/v1/player` JSON response into `MediaProbeResult` + direct streams.
pub fn parse_youtube_innertube_response(
    raw: &str,
    has_list_param: bool,
    ffmpeg_available: bool,
) -> Result<(MediaProbeResult, Vec<YoutubeInnertubeFormat>), String> {
    let val: serde_json::Value = serde_json::from_str(raw.trim())
        .map_err(|e| format!("Invalid Innertube JSON: {}", e))?;

    let status = val
        .get("playabilityStatus")
        .and_then(|p| p.get("status"))
        .and_then(|s| s.as_str())
        .unwrap_or("");
    if status != "OK" {
        return Err(format!("Innertube playabilityStatus={}", status));
    }

    let vd = val.get("videoDetails");
    let title = vd
        .and_then(|v| v.get("title"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("YouTube Video")
        .to_string();
    let uploader = vd
        .and_then(|v| v.get("author"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let duration_secs = vd
        .and_then(|v| v.get("lengthSeconds"))
        .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64()));
    let thumbnail = vd
        .and_then(|v| v.get("thumbnail"))
        .and_then(|t| t.get("thumbnails"))
        .and_then(|a| a.as_array())
        .and_then(|a| a.last())
        .and_then(|t| t.get("url"))
        .and_then(|u| u.as_str())
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(String::from);

    let mut direct_formats: Vec<YoutubeInnertubeFormat> = Vec::new();
    let streaming = val
        .get("streamingData")
        .ok_or_else(|| "Innertube response missing streamingData".to_string())?;

    let mut collect_arr = |field: &str, progressive: bool| {
        let Some(arr) = streaming.get(field).and_then(|v| v.as_array()) else {
            return;
        };
        for f in arr {
            let Some(f_url) = f.get("url").and_then(|v| v.as_str()).map(str::trim) else {
                continue;
            };
            let Ok(parsed_url) = validate_url(f_url) else {
                continue;
            };
            if crate::engine::is_internal_or_private_url(&parsed_url) {
                continue;
            }
            let mime = f
                .get("mimeType")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mime_lc = mime.to_ascii_lowercase();
            let is_video = mime_lc.starts_with("video/");
            let is_audio = mime_lc.starts_with("audio/");
            if !is_video && !is_audio {
                continue;
            }
            let ext = if mime_lc.starts_with("video/mp4") {
                "mp4"
            } else if mime_lc.starts_with("video/webm") {
                "webm"
            } else if mime_lc.starts_with("audio/mp4") {
                "m4a"
            } else if mime_lc.starts_with("audio/webm") {
                "webm"
            } else if is_audio {
                "m4a"
            } else {
                "mp4"
            }
            .to_string();
            let itag = f.get("itag").and_then(|v| v.as_u64()).unwrap_or(0);
            let height = f.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
            let bitrate = f
                .get("bitrate")
                .or_else(|| f.get("averageBitrate"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let filesize = f
                .get("contentLength")
                .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64()))
                .filter(|&sz| sz > 0);
            direct_formats.push(YoutubeInnertubeFormat {
                itag,
                url: parsed_url.to_string(),
                mime_type: mime,
                ext,
                height,
                bitrate,
                filesize,
                is_video,
                is_audio,
                has_audio: progressive || is_audio,
            });
        }
    };

    collect_arr("formats", true);
    collect_arr("adaptiveFormats", false);

    if direct_formats.is_empty() {
        return Err("Innertube returned 0 direct stream URLs".to_string());
    }

    let best_audio_size = direct_formats
        .iter()
        .filter(|f| f.is_audio)
        .max_by_key(|f| (f.ext == "m4a", f.bitrate))
        .and_then(|f| f.filesize);

    let best_prog = direct_formats
        .iter()
        .filter(|f| f.is_video && f.has_audio)
        .max_by_key(|f| (f.ext == "mp4", f.height, f.bitrate));

    let best_1080 = direct_formats
        .iter()
        .filter(|f| f.is_video && f.height > 0 && f.height <= 1080)
        .max_by_key(|f| (f.height, f.ext == "mp4", f.bitrate));

    let mut formats_out: Vec<MediaFormatOption> = Vec::new();
    let (default_res, default_sz) = if ffmpeg_available {
        if let Some(v) = best_1080 {
            let combined = v.filesize.map(|vs| vs.saturating_add(best_audio_size.unwrap_or(0)));
            (format!("{}p", v.height), combined)
        } else if let Some(p) = best_prog {
            (format!("{}p", p.height), p.filesize)
        } else {
            ("Best".to_string(), None)
        }
    } else if let Some(p) = best_prog {
        (format!("{}p", p.height), p.filesize)
    } else {
        ("Best".to_string(), None)
    };

    formats_out.push(MediaFormatOption {
        format_id: "b[ext=mp4]/b".to_string(),
        label: format!("Best MP4 ({}) — 8-Conn Direct", default_res),
        resolution: default_res,
        ext: "mp4".to_string(),
        filesize: default_sz,
        audio_only: false,
        needs_ffmpeg: false,
        has_direct_url: true,
    });

    for (bucket_h, label_prefix) in [
        (4320u64, "8K 4320p"),
        (2160u64, "4K 2160p"),
        (1440u64, "2K 1440p"),
        (1080u64, "1080p HD"),
        (720u64, "720p HD"),
        (480u64, "480p"),
        (360u64, "360p"),
    ] {
        if let Some(best_v) = direct_formats
            .iter()
            .filter(|f| f.is_video && f.height >= bucket_h.saturating_sub(40) && f.height <= bucket_h + 80)
            .max_by_key(|f| {
                let prefer_mp4 = if bucket_h <= 1080 { f.ext == "mp4" } else { false };
                (prefer_mp4, f.height, f.bitrate)
            })
        {
            let needs_ff = !best_v.has_audio;
            let combined = best_v.filesize.map(|vs| {
                if needs_ff {
                    vs.saturating_add(best_audio_size.unwrap_or(0))
                } else {
                    vs
                }
            });
            formats_out.push(MediaFormatOption {
                format_id: format!("bv*[height<={}]+ba/b[height<={}]", best_v.height, best_v.height),
                label: label_prefix.to_string(),
                resolution: format!("{}p", best_v.height),
                ext: "mp4".to_string(),
                filesize: combined,
                audio_only: false,
                needs_ffmpeg: needs_ff,
                has_direct_url: true,
            });
        }
    }

    formats_out.push(MediaFormatOption {
        format_id: "ba[ext=m4a]/ba".to_string(),
        label: "Audio Only (M4A)".to_string(),
        resolution: "Audio".to_string(),
        ext: "m4a".to_string(),
        filesize: best_audio_size,
        audio_only: true,
        needs_ffmpeg: false,
        has_direct_url: true,
    });
    formats_out.push(MediaFormatOption {
        format_id: "ba/b".to_string(),
        label: "Audio Only (MP3)".to_string(),
        resolution: "Audio".to_string(),
        ext: "mp3".to_string(),
        filesize: best_audio_size,
        audio_only: true,
        needs_ffmpeg: true,
        has_direct_url: false,
    });

    let mut subtitles_out: Vec<MediaSubtitleOption> = Vec::new();
    let mut seen_langs: HashSet<String> = HashSet::new();
    if let Some(tracks) = val
        .get("captions")
        .and_then(|c| c.get("playerCaptionsTracklistRenderer"))
        .and_then(|r| r.get("captionTracks"))
        .and_then(|t| t.as_array())
    {
        for tr in tracks {
            if subtitles_out.len() >= 25 {
                break;
            }
            let Some(lang) = tr.get("languageCode").and_then(|v| v.as_str()) else {
                continue;
            };
            if validate_subtitle_lang(lang).is_err() || !seen_langs.insert(lang.to_string()) {
                continue;
            }
            let auto_gen = tr
                .get("kind")
                .and_then(|v| v.as_str())
                .is_some_and(|k| k == "asr");
            subtitles_out.push(MediaSubtitleOption {
                lang: lang.to_string(),
                label: if auto_gen {
                    format!("{} (Auto)", lang)
                } else {
                    lang.to_string()
                },
                auto_generated: auto_gen,
            });
        }
    }

    let probe = MediaProbeResult {
        title,
        uploader,
        duration_secs,
        thumbnail,
        is_playlist: has_list_param,
        playlist_count: None,
        formats: formats_out,
        subtitles: subtitles_out,
        ffmpeg_available,
    };

    Ok((probe, direct_formats))
}

async fn probe_youtube_innertube(
    validated_url: &url::Url,
    configured_ffmpeg: &str,
) -> Result<CachedYoutubeInnertube, String> {
    let video_id = extract_youtube_video_id(validated_url)
        .ok_or_else(|| "Not a single YouTube video URL".to_string())?;

    let cache = YT_INNERTUBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&video_id) {
            if hit.fetched_at.elapsed() < YT_CACHE_TTL {
                return Ok(hit.clone());
            }
        }
    }

    let visitor = fetch_youtube_visitor_data()
        .await
        .ok_or_else(|| "Failed to fetch YouTube visitorData".to_string())?;

    let body = serde_json::json!({
        "videoId": video_id,
        "context": {
            "client": {
                "clientName": "ANDROID_VR",
                "clientVersion": YT_ANDROID_VR_VERSION,
                "androidSdkVersion": 32,
                "deviceMake": "Oculus",
                "deviceModel": "Quest 3",
                "osName": "Android",
                "osVersion": "12L",
                "hl": "en",
                "gl": "US"
            }
        },
        "contentCheckOk": true,
        "racyCheckOk": true
    });

    let resp = youtube_http_client()
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .header("Content-Type", "application/json")
        .header("User-Agent", YT_ANDROID_VR_UA)
        .header("X-Goog-Visitor-Id", &visitor)
        .header("X-YouTube-Client-Name", "28")
        .header("X-YouTube-Client-Version", YT_ANDROID_VR_VERSION)
        .body(body.to_string())
        .send()
        .await
        .map_err(|e| format!("Innertube request failed: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!("Innertube returned HTTP {}", resp.status()));
    }
    let text = resp
        .text()
        .await
        .map_err(|e| format!("Innertube read failed: {}", e))?;

    let has_list_param = validated_url.query_pairs().any(|(k, v)| k == "list" && !v.is_empty());
    let ffmpeg_avail = resolve_ffmpeg_path(configured_ffmpeg).is_some()
        && resolve_ffprobe_path(configured_ffmpeg).is_some();

    let (probe, formats) = parse_youtube_innertube_response(&text, has_list_param, ffmpeg_avail)?;
    let entry = CachedYoutubeInnertube {
        fetched_at: Instant::now(),
        title: probe.title.clone(),
        probe,
        formats,
    };

    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 64 {
            guard.retain(|_, v| v.fetched_at.elapsed() < YT_CACHE_TTL);
            if guard.len() >= 64 {
                if let Some(oldest_k) = guard
                    .iter()
                    .min_by_key(|(_, v)| v.fetched_at)
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest_k);
                }
            }
        }
        guard.insert(video_id, entry.clone());
    }

    Ok(entry)
}

/// Selects the best direct Range-capable `(video, audio)` pair from cached Innertube formats.
pub fn select_youtube_innertube_streams(
    cached: &CachedYoutubeInnertube,
    requested_fmt: Option<&str>,
    audio_only: bool,
    audio_format: Option<&str>,
    has_ffmpeg: bool,
) -> Option<ResolvedAdaptiveStreams> {
    let mut vr_headers = HashMap::new();
    vr_headers.insert("User-Agent".to_string(), YT_ANDROID_VR_UA.to_string());

    let to_resolved = |f: &YoutubeInnertubeFormat| ResolvedStream {
        url: f.url.clone(),
        title: cached.title.clone(),
        ext: f.ext.clone(),
        filesize: f.filesize,
        headers: vr_headers.clone(),
    };

    if audio_only {
        let af = audio_format
            .map(str::trim)
            .unwrap_or("m4a")
            .to_ascii_lowercase();
        if af != "m4a" && !af.is_empty() {
            // MP3/OPUS transcode requires yt-dlp + FFmpeg postprocessor
            return None;
        }
        let best_a = cached
            .formats
            .iter()
            .filter(|f| f.is_audio && f.ext == "m4a")
            .max_by_key(|f| f.bitrate)?;
        return Some(ResolvedAdaptiveStreams {
            title: cached.title.clone(),
            video: to_resolved(best_a),
            audio: None,
        });
    }

    if !has_ffmpeg {
        let best_prog = cached
            .formats
            .iter()
            .filter(|f| f.is_video && f.has_audio)
            .max_by_key(|f| (f.ext == "mp4", f.height, f.bitrate))?;
        return Some(ResolvedAdaptiveStreams {
            title: cached.title.clone(),
            video: to_resolved(best_prog),
            audio: None,
        });
    }

    let raw = requested_fmt.map(str::trim).unwrap_or("");
    let height_cap: u64 = if let Some(idx) = raw.find("height<=") {
        let digits: String = raw[idx + "height<=".len()..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        digits.parse::<u64>().unwrap_or(1080)
    } else if raw.is_empty() || raw == "b[ext=mp4]/b" || raw == "best" {
        1080
    } else {
        4320
    };

    // Prefer MP4 (avc1/av01) for <=1080p so `-c:v copy -c:a copy` produces universal MP4 instantly.
    let best_v = cached
        .formats
        .iter()
        .filter(|f| f.is_video && f.height > 0 && f.height <= height_cap)
        .max_by_key(|f| {
            let mime_lc = f.mime_type.to_ascii_lowercase();
            let mp4_avc = mime_lc.starts_with("video/mp4") && mime_lc.contains("avc1");
            let mp4_any = f.ext == "mp4";
            let codec_rank: u8 = if height_cap <= 1080 {
                if mp4_avc { 3 } else if mp4_any { 2 } else { 1 }
            } else if mp4_any {
                2
            } else {
                1
            };
            (f.height, codec_rank, f.bitrate)
        })
        .or_else(|| {
            cached
                .formats
                .iter()
                .filter(|f| f.is_video)
                .max_by_key(|f| (f.height, f.bitrate))
        })?;

    if best_v.has_audio {
        return Some(ResolvedAdaptiveStreams {
            title: cached.title.clone(),
            video: to_resolved(best_v),
            audio: None,
        });
    }

    let best_a = cached
        .formats
        .iter()
        .filter(|f| f.is_audio)
        .max_by_key(|f| (f.ext == "m4a", f.bitrate))?;

    Some(ResolvedAdaptiveStreams {
        title: cached.title.clone(),
        video: to_resolved(best_v),
        audio: Some(to_resolved(best_a)),
    })
}

/// Fast-path resolver for YouTube downloads: hits the in-memory Innertube cache (0ms)
/// or fetches via pure-Rust Innertube (~170ms) so HDM starts 8-connection download immediately.
pub async fn resolve_youtube_innertube_streams(
    url: &str,
    requested_fmt: Option<&str>,
    audio_only: bool,
    audio_format: Option<&str>,
    has_ffmpeg: bool,
    cookie_source: Option<&str>,
) -> Option<ResolvedAdaptiveStreams> {
    if cookie_source.is_some_and(|c| !c.trim().is_empty()) {
        return None;
    }
    let validated_url = validate_url(url).ok()?;
    if !is_youtube_host(validated_url.as_str()) {
        return None;
    }
    let cached = probe_youtube_innertube(&validated_url, "").await.ok()?;
    select_youtube_innertube_streams(&cached, requested_fmt, audio_only, audio_format, has_ffmpeg)
}

pub fn build_playlist_range_args(start: Option<u32>, end: Option<u32>) -> (u32, u32) {
    let s = start.unwrap_or(1).max(1);
    let default_e = s.saturating_add(49);
    let e = end
        .unwrap_or(default_e)
        .max(s)
        .min(s.saturating_add(MAX_PLAYLIST_ENTRIES as u32 - 1));
    (s, e)
}

/// Resolves a video site URL (e.g., YouTube) to a direct HTTP(S) media stream via `yt-dlp --dump-single-json`.
pub fn is_tiktok_or_douyin_str(raw: &str) -> bool {
    url::Url::parse(raw.trim())
        .map(|u| is_tiktok_or_douyin_url(&u))
        .unwrap_or(false)
}

pub async fn resolve_tikwm_audio_url(raw: &str) -> Option<(String, String)> {
    let parsed = validate_url(raw).ok()?;
    if !is_tiktok_or_douyin_url(&parsed) {
        return None;
    }
    let tk = resolve_tikwm_fallback(&parsed).await?;
    let music = tk.music_url?;
    Some((sanitize_filename(&tk.title), music))
}

fn is_tiktok_or_douyin_url(url: &url::Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let h = host.to_ascii_lowercase();
    h == "tiktok.com"
        || h.ends_with(".tiktok.com")
        || h == "douyin.com"
        || h.ends_with(".douyin.com")
        || h == "iesdouyin.com"
        || h.ends_with(".iesdouyin.com")
}

#[derive(Debug, Clone)]
struct TikwmFallback {
    title: String,
    uploader: Option<String>,
    duration_secs: Option<u64>,
    thumbnail: Option<String>,
    hd_url: Option<String>,
    sd_url: Option<String>,
    music_url: Option<String>,
}

async fn resolve_tikwm_fallback(url: &url::Url) -> Option<TikwmFallback> {
    // Douyin: tikwm rejects douyin.com links, so resolve natively from the public share page first.
    if is_douyin_url(url) {
        if let Some(d) = resolve_douyin_share(url).await {
            return Some(d);
        }
    }
    let encoded: String = url::form_urlencoded::byte_serialize(url.as_str().as_bytes()).collect();
    let api_url = format!("https://www.tikwm.com/api/?url={}&hd=1", encoded);
    let client = reqwest::Client::builder()
        .user_agent("HDM/3.2 (TikTok Fallback)")
        .timeout(Duration::from_secs(10))
        .redirect(safe_redirect_policy())
        .build()
        .ok()?;
    let resp = client.get(&api_url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    const MAX_TIKWM_JSON_BYTES: usize = 512 * 1024;
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.ok()?;
        if buf.len().saturating_add(chunk.len()) > MAX_TIKWM_JSON_BYTES {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    let val: serde_json::Value = serde_json::from_slice(&buf).ok()?;
    let data = val.get("data")?;
    let pick_valid_url = |key: &str| -> Option<String> {
        let raw = data.get(key)?.as_str()?.trim();
        let parsed = validate_url(raw).ok()?;
        crate::engine::validate_subresource_url(url, &parsed).ok()?;
        if crate::engine::is_internal_or_private_url(&parsed) {
            return None;
        }
        Some(parsed.to_string())
    };
    let hd_url = pick_valid_url("hdplay");
    let sd_url = pick_valid_url("play");
    let music_url = pick_valid_url("music");
    if hd_url.is_none() && sd_url.is_none() {
        return None;
    }
    let title = data
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("TikTok Video")
        .to_string();
    let uploader = data
        .get("author")
        .and_then(|a| a.get("nickname"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let duration_secs = data.get("duration").and_then(|v| v.as_u64());
    let thumbnail = pick_valid_url("cover");

    Some(TikwmFallback {
        title,
        uploader,
        duration_secs,
        thumbnail,
        hd_url,
        sd_url,
        music_url,
    })
}

// ── Native Douyin resolver (no external signing service) ─────────────────────────────────────────
// yt-dlp's Douyin extractor needs fresh browser cookies and tikwm rejects douyin.com links.
// The public mobile share page (`iesdouyin.com/share/video/<id>/`) embeds the full item JSON in
// `window._ROUTER_DATA`; its `playwm` address becomes the watermark-free `play` address.

const DOUYIN_MOBILE_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";
const MAX_DOUYIN_SHARE_BYTES: usize = 3 * 1024 * 1024;

fn is_douyin_url(url: &url::Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let h = host.to_ascii_lowercase();
    h == "douyin.com" || h.ends_with(".douyin.com") || h == "iesdouyin.com" || h.ends_with(".iesdouyin.com")
}

/// Extracts the numeric aweme id from the many Douyin URL shapes
/// (`/video/<id>`, `/note/<id>`, `/share/video/<id>`, `?modal_id=`, `?aweme_id=`, `?vid=`, `?item_ids=`).
pub fn extract_douyin_aweme_id(raw: &str) -> Option<String> {
    fn digits_after(s: &str, marker: &str) -> Option<String> {
        let idx = s.find(marker)? + marker.len();
        let id: String = s[idx..].chars().take_while(|c| c.is_ascii_digit()).collect();
        (id.len() >= 15 && id.len() <= 25).then_some(id)
    }
    for marker in [
        "/video/",
        "/note/",
        "/slides/",
        "modal_id=",
        "aweme_id=",
        "item_ids=",
        "vid=",
        "video%2F",
    ] {
        if let Some(id) = digits_after(raw, marker) {
            return Some(id);
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct DouyinShareItem {
    pub aweme_id: String,
    pub title: String,
    pub author: Option<String>,
    pub duration_secs: Option<u64>,
    pub cover: Option<String>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    /// Watermark-free play address (720p as served).
    pub play_url: Option<String>,
    /// Watermark-free play address requesting the 1080p rendition.
    pub play_url_hd: Option<String>,
    /// Photo-carousel posts (`/note/`) expose their images instead of a video.
    pub images: Vec<String>,
}

/// Parses `window._ROUTER_DATA` from a Douyin share page into the first post.
pub fn parse_douyin_share_html(html: &str) -> Result<DouyinShareItem, String> {
    let marker = "_ROUTER_DATA = ";
    let start = html
        .find(marker)
        .ok_or_else(|| "Douyin share page has no _ROUTER_DATA".to_string())?
        + marker.len();
    let end = html[start..]
        .find("</script>")
        .map(|e| start + e)
        .ok_or_else(|| "Unterminated _ROUTER_DATA script".to_string())?;
    let raw = html[start..end].trim().trim_end_matches(';');
    let root: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("Invalid Douyin router JSON: {}", e))?;
    let loader = root
        .get("loaderData")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "Douyin router JSON has no loaderData".to_string())?;
    let page = loader
        .iter()
        .find(|(k, v)| k.ends_with("/page") && v.get("videoInfoRes").is_some())
        .map(|(_, v)| v)
        .ok_or_else(|| "Douyin router JSON has no video page".to_string())?;
    let info = &page["videoInfoRes"];
    let item = match info.get("item_list").and_then(|l| l.as_array()).and_then(|l| l.first()) {
        Some(it) => it,
        None => {
            let reason = info["filter_list"][0]["filter_reason"]
                .as_str()
                .unwrap_or("unavailable");
            return Err(format!("Douyin post is not available ({})", reason));
        }
    };

    let first_url = |v: &serde_json::Value| -> Option<String> {
        v.get("url_list")?
            .as_array()?
            .iter()
            .filter_map(|u| u.as_str())
            .map(str::trim)
            .find(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_string)
    };

    let video = &item["video"];
    let play_url = first_url(&video["play_addr"]).map(|u| u.replace("/playwm/", "/play/"));
    let play_url_hd = play_url.as_ref().map(|u| {
        if u.contains("ratio=") {
            let mut out = String::with_capacity(u.len());
            let mut rest = u.as_str();
            while let Some(pos) = rest.find("ratio=") {
                out.push_str(&rest[..pos]);
                out.push_str("ratio=1080p");
                let after = &rest[pos + "ratio=".len()..];
                let skip = after.find('&').unwrap_or(after.len());
                rest = &after[skip..];
            }
            out.push_str(rest);
            out
        } else {
            u.clone()
        }
    });

    let images: Vec<String> = item
        .get("images")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|img| first_url(img)).collect())
        .unwrap_or_default();

    let aweme_id = item["aweme_id"]
        .as_str()
        .map(str::to_string)
        .or_else(|| item["aweme_id"].as_u64().map(|n| n.to_string()))
        .unwrap_or_default();
    let title = item["desc"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Douyin {}", aweme_id));

    if play_url.is_none() && images.is_empty() {
        return Err("Douyin post has no playable video or images".to_string());
    }

    Ok(DouyinShareItem {
        aweme_id,
        title,
        author: item["author"]["nickname"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        duration_secs: video["duration"].as_u64().map(|ms| if ms > 10_000 { ms / 1000 } else { ms }),
        cover: first_url(&video["cover"]),
        width: video["width"].as_u64(),
        height: video["height"].as_u64(),
        play_url,
        play_url_hd,
        images,
    })
}

fn douyin_http_client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(DOUYIN_MOBILE_UA)
        .timeout(Duration::from_secs(15))
        .redirect(safe_redirect_policy())
        .build()
        .ok()
}

/// Resolves the aweme id, following `v.douyin.com` short links when needed.
async fn resolve_douyin_aweme_id(url: &url::Url) -> Option<String> {
    if let Some(id) = extract_douyin_aweme_id(url.as_str()) {
        return Some(id);
    }
    let client = douyin_http_client()?;
    let resp = client.get(url.as_str()).send().await.ok()?;
    let final_url = resp.url().clone();
    if crate::engine::is_internal_or_private_url(&final_url) {
        return None;
    }
    extract_douyin_aweme_id(final_url.as_str())
}

pub async fn fetch_douyin_share_item(url: &url::Url) -> Result<DouyinShareItem, String> {
    let id = resolve_douyin_aweme_id(url)
        .await
        .ok_or_else(|| "Could not find a Douyin video id in this link".to_string())?;
    let client = douyin_http_client().ok_or_else(|| "HTTP client init failed".to_string())?;
    let mut html = Vec::new();
    for kind in ["video", "note"] {
        let share = format!("https://www.iesdouyin.com/share/{}/{}/", kind, id);
        let resp = client
            .get(&share)
            .header("Referer", "https://www.douyin.com/")
            .send()
            .await
            .map_err(|e| format!("Douyin share request failed: {}", e))?;
        if !resp.status().is_success() {
            continue;
        }
        html.clear();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("Douyin share read failed: {}", e))?;
            if html.len().saturating_add(chunk.len()) > MAX_DOUYIN_SHARE_BYTES {
                return Err("Douyin share page too large".to_string());
            }
            html.extend_from_slice(&chunk);
        }
        match parse_douyin_share_html(&String::from_utf8_lossy(&html)) {
            Ok(item) => return Ok(item),
            Err(e) if kind == "note" => return Err(e),
            Err(_) => continue,
        }
    }
    Err("Douyin share page unavailable".to_string())
}

fn douyin_item_to_fallback(item: DouyinShareItem) -> Option<TikwmFallback> {
    let checked = |raw: Option<String>| -> Option<String> {
        let parsed = validate_url(raw?.as_str()).ok()?;
        if crate::engine::is_internal_or_private_url(&parsed) {
            return None;
        }
        Some(parsed.to_string())
    };
    let hd_url = checked(item.play_url_hd.clone());
    let sd_url = checked(item.play_url.clone());
    if hd_url.is_none() && sd_url.is_none() {
        return None;
    }
    Some(TikwmFallback {
        title: item.title,
        uploader: item.author,
        duration_secs: item.duration_secs,
        thumbnail: checked(item.cover),
        hd_url,
        sd_url,
        music_url: None,
    })
}

async fn resolve_douyin_share(url: &url::Url) -> Option<TikwmFallback> {
    let item = fetch_douyin_share_item(url).await.ok()?;
    douyin_item_to_fallback(item)
}

pub fn douyin_item_to_playlist_entries(item: &DouyinShareItem) -> Vec<PlaylistEntry> {
    let base_title = sanitize_filename(&item.title);
    if !item.images.is_empty() {
        return item
            .images
            .iter()
            .filter_map(|raw| {
                let parsed = validate_url(raw).ok()?;
                if crate::engine::is_internal_or_private_url(&parsed) {
                    return None;
                }
                Some(parsed.to_string())
            })
            .enumerate()
            .map(|(idx, img_url)| PlaylistEntry {
                index: idx + 1,
                title: format!("{}_{:02}", base_title, idx + 1),
                url: img_url,
                duration_secs: None,
            })
            .collect();
    }
    if let Some(video_url) = item.play_url_hd.as_ref().or(item.play_url.as_ref()) {
        if let Ok(parsed) = validate_url(video_url) {
            if !crate::engine::is_internal_or_private_url(&parsed) {
                return vec![PlaylistEntry {
                    index: 1,
                    title: base_title,
                    url: parsed.to_string(),
                    duration_secs: item.duration_secs,
                }];
            }
        }
    }
    Vec::new()
}

pub async fn resolve_direct_stream(
    url: &str,
    headers: Option<&HashMap<String, String>>,
    cookie_source: Option<&str>,
) -> Result<Option<ResolvedStream>, String> {
    let validated_url = validate_url(url)?;
    validate_media_target(&validated_url)?;

    if is_douyin_url(&validated_url) && cookie_source.map_or(true, |c| c.trim().is_empty()) {
        if let Some(tk) = resolve_douyin_share(&validated_url).await {
            if let Some(stream) = short_video_stream(tk, false) {
                return Ok(Some(stream));
            }
        }
    }

    let mut cmd = Command::new(resolve_ytdlp_path());
    cmd.arg("--dump-single-json")
        .arg("--no-warnings")
        .arg("--no-playlist")
        .arg("-f")
        .arg("b[ext=mp4]/b");
    apply_common_ytdlp_flags(&mut cmd);

    apply_cookie_arg(&mut cmd, cookie_source);

    if should_forward_browser_headers_to_ytdlp(&validated_url) {
        if let Some(hdrs) = headers {
            for (k, v) in hdrs {
                let clean_k = sanitize_header_value(k);
                let clean_v = sanitize_header_value(v);
                if !is_disallowed_ytdlp_header(&clean_k) {
                    cmd.arg("--add-header")
                        .arg(format!("{}: {}", clean_k.trim(), clean_v.trim()));
                }
            }
        }
    }

    cmd.arg("--").arg(validated_url.as_str());
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|_| "yt-dlp stream resolution timed out".to_string())?
        .map_err(|e| format!("Failed to spawn yt-dlp: {}", e))?;

    if !output.status.success() {
        if is_tiktok_or_douyin_url(&validated_url) {
            if let Some(tk) = resolve_tikwm_fallback(&validated_url).await {
                if let Some(direct_url) = tk.hd_url.or(tk.sd_url) {
                    return Ok(Some(ResolvedStream {
                        title: sanitize_filename(&tk.title),
                        ext: "mp4".to_string(),
                        url: direct_url,
                        filesize: None,
                        headers: HashMap::new(),
                    }));
                }
            }
        }
        return Ok(None);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed = parse_dump_single_json(&stdout)?;
    if parsed.is_none() && is_tiktok_or_douyin_url(&validated_url) {
        if let Some(tk) = resolve_tikwm_fallback(&validated_url).await {
            if let Some(direct_url) = tk.hd_url.or(tk.sd_url) {
                return Ok(Some(ResolvedStream {
                    title: sanitize_filename(&tk.title),
                    ext: "mp4".to_string(),
                    url: direct_url,
                    filesize: None,
                    headers: HashMap::new(),
                }));
            }
        }
    }
    Ok(parsed)
}

/// Parses `yt-dlp --dump-single-json` into clean deduplicated quality options & subtitles.
pub fn parse_media_probe_json(raw: &str, ffmpeg_available: bool) -> Result<MediaProbeResult, String> {
    let val: serde_json::Value = serde_json::from_str(raw.trim())
        .map_err(|e| format!("Invalid yt-dlp probe JSON: {}", e))?;

    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Media Video")
        .to_string();

    let uploader = val
        .get("uploader")
        .or_else(|| val.get("channel"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let duration_secs = val
        .get("duration")
        .and_then(|v| v.as_f64())
        .filter(|d| d.is_finite() && *d >= 0.0)
        .map(|d| d.round() as u64);

    let thumbnail = val
        .get("thumbnail")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(String::from);

    let is_playlist = val.get("_type").and_then(|v| v.as_str()) == Some("playlist")
        || val.get("entries").is_some();
    let playlist_count = val
        .get("playlist_count")
        .and_then(|v| v.as_u64())
        .or_else(|| val.get("entries").and_then(|e| e.as_array()).map(|a| a.len() as u64));

    let mut formats_out: Vec<MediaFormatOption> = Vec::new();
    let mut best_prog_size: Option<u64> = None;
    let mut best_prog_res = String::from("Best");
    let mut has_prog = false;

    // Collect best size/codec info per height bucket from `formats`
    let mut height_best: HashMap<u64, (u64, bool, bool)> = HashMap::new(); // height -> (size, has_audio, is_direct)
    let mut best_audio_size: Option<u64> = None;

    if let Some(arr) = val.get("formats").and_then(|v| v.as_array()) {
        for f in arr {
            let vcodec = f.get("vcodec").and_then(|v| v.as_str()).unwrap_or("none");
            let acodec = f.get("acodec").and_then(|v| v.as_str()).unwrap_or("none");
            let ext = f.get("ext").and_then(|v| v.as_str()).unwrap_or("");
            let proto = f.get("protocol").and_then(|v| v.as_str()).unwrap_or("");
            let f_url = f.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let is_direct = (f_url.starts_with("http://") || f_url.starts_with("https://"))
                && !proto.contains("m3u8")
                && !proto.contains("dash");
            let sz = f
                .get("filesize")
                .and_then(|v| v.as_u64())
                .or_else(|| f.get("filesize_approx").and_then(|v| v.as_u64()))
                .unwrap_or(0);

            if vcodec == "none" && acodec != "none" {
                if sz > 0 && best_audio_size.is_none_or(|b| sz > b) {
                    best_audio_size = Some(sz);
                }
                continue;
            }

            if vcodec != "none" {
                let h = f.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
                let has_audio = acodec != "none";
                if has_audio && is_direct && (ext == "mp4" || !has_prog) {
                    has_prog = true;
                    if sz > 0 {
                        best_prog_size = Some(sz);
                    }
                    if h > 0 {
                        best_prog_res = format!("{}p", h);
                    }
                }
                if h >= 240 {
                    let entry = height_best.entry(h).or_insert((0, false, false));
                    if sz > entry.0 {
                        entry.0 = sz;
                    }
                    entry.1 |= has_audio;
                    entry.2 |= is_direct && has_audio;
                }
            }
        }
    }

    formats_out.push(MediaFormatOption {
        format_id: "b[ext=mp4]/b".to_string(),
        label: if has_prog {
            format!("Best MP4 ({}) — 8-Conn Direct", best_prog_res)
        } else {
            "Best MP4 — Auto".to_string()
        },
        resolution: best_prog_res,
        ext: "mp4".to_string(),
        filesize: best_prog_size,
        audio_only: false,
        needs_ffmpeg: false,
        has_direct_url: true,
    });

    for (bucket_h, label_prefix) in [
        (4320u64, "8K 4320p"),
        (2160u64, "4K 2160p"),
        (1440u64, "2K 1440p"),
        (1080u64, "1080p HD"),
        (720u64, "720p HD"),
        (480u64, "480p"),
        (360u64, "360p"),
    ] {
        // Match exact height or closest within bucket
        if let Some((h, (sz, has_audio, is_direct))) = height_best
            .iter()
            .filter(|(&h, _)| h >= bucket_h.saturating_sub(40) && h <= bucket_h + 80)
            .max_by_key(|(&h, _)| h)
        {
            let needs_ff = !*has_audio || *h >= 1080;
            formats_out.push(MediaFormatOption {
                format_id: format!("bv*[height<={}]+ba/b[height<={}]", h, h),
                label: label_prefix.to_string(),
                resolution: format!("{}p", h),
                ext: "mp4".to_string(),
                filesize: if *sz > 0 { Some(*sz) } else { None },
                audio_only: false,
                needs_ffmpeg: needs_ff,
                has_direct_url: *is_direct && !needs_ff,
            });
        }
    }

    formats_out.push(MediaFormatOption {
        format_id: "ba[ext=m4a]/ba".to_string(),
        label: "Audio Only (M4A)".to_string(),
        resolution: "Audio".to_string(),
        ext: "m4a".to_string(),
        filesize: best_audio_size,
        audio_only: true,
        needs_ffmpeg: false,
        has_direct_url: false,
    });
    formats_out.push(MediaFormatOption {
        format_id: "ba/b".to_string(),
        label: "Audio Only (MP3)".to_string(),
        resolution: "Audio".to_string(),
        ext: "mp3".to_string(),
        filesize: best_audio_size,
        audio_only: true,
        needs_ffmpeg: true,
        has_direct_url: false,
    });

    // Subtitles (manual first, then auto-captions, prioritizing common languages)
    let mut subtitles_out: Vec<MediaSubtitleOption> = Vec::new();
    let mut seen_langs: HashSet<String> = HashSet::new();
    let priority_langs = ["vi", "en", "ja", "zh", "zh-Hans", "ko", "es", "fr", "de"];

    for (field, auto_gen) in [("subtitles", false), ("automatic_captions", true)] {
        if let Some(obj) = val.get(field).and_then(|v| v.as_object()) {
            for &pl in &priority_langs {
                if obj.contains_key(pl) && seen_langs.insert(pl.to_string()) {
                    subtitles_out.push(MediaSubtitleOption {
                        lang: pl.to_string(),
                        label: if auto_gen {
                            format!("{} (Auto)", pl)
                        } else {
                            pl.to_string()
                        },
                        auto_generated: auto_gen,
                    });
                }
            }
            for k in obj.keys() {
                if subtitles_out.len() >= 25 {
                    break;
                }
                if validate_subtitle_lang(k).is_ok() && seen_langs.insert(k.clone()) {
                    subtitles_out.push(MediaSubtitleOption {
                        lang: k.clone(),
                        label: if auto_gen {
                            format!("{} (Auto)", k)
                        } else {
                            k.clone()
                        },
                        auto_generated: auto_gen,
                    });
                }
            }
        }
    }

    Ok(MediaProbeResult {
        title,
        uploader,
        duration_secs,
        thumbnail,
        is_playlist,
        playlist_count,
        formats: formats_out,
        subtitles: subtitles_out,
        ffmpeg_available,
    })
}

pub async fn probe_media_info(
    url: &str,
    cookie_source: Option<&str>,
    configured_ffmpeg: &str,
) -> Result<MediaProbeResult, String> {
    let validated_url = validate_url(url)?;
    validate_media_target(&validated_url)?;

    let cache_key = format!(
        "{}|{}",
        validated_url.as_str(),
        cookie_source.unwrap_or("").trim()
    );
    let probe_cache = MEDIA_PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = probe_cache.lock() {
        if let Some((ts, cached)) = guard.get(&cache_key) {
            if ts.elapsed() < MEDIA_PROBE_CACHE_TTL {
                return Ok(cached.clone());
            }
        }
    }

    // Fast path for YouTube: pure-Rust Innertube ANDROID_VR (~170ms vs ~7,200ms yt-dlp + EJS)
    if is_youtube_host(validated_url.as_str())
        && cookie_source.map_or(true, |c| c.trim().is_empty())
        && extract_youtube_video_id(&validated_url).is_some()
    {
        if let Ok(yt) = probe_youtube_innertube(&validated_url, configured_ffmpeg).await {
            if let Ok(mut guard) = probe_cache.lock() {
                if guard.len() >= 64 {
                    guard.retain(|_, (ts, _)| ts.elapsed() < MEDIA_PROBE_CACHE_TTL);
                }
                guard.insert(cache_key, (Instant::now(), yt.probe.clone()));
            }
            return Ok(yt.probe);
        }
    }

    if is_douyin_url(&validated_url) && cookie_source.map_or(true, |c| c.trim().is_empty()) {
        if let Ok(item) = fetch_douyin_share_item(&validated_url).await {
            if !item.images.is_empty() {
                let ffmpeg_avail = resolve_ffmpeg_path(configured_ffmpeg).is_some()
                    && resolve_ffprobe_path(configured_ffmpeg).is_some();
                let res = MediaProbeResult {
                    title: item.title,
                    uploader: item.author,
                    duration_secs: None,
                    thumbnail: item.images.first().cloned().or(item.cover),
                    is_playlist: true,
                    playlist_count: Some(item.images.len() as u64),
                    formats: vec![MediaFormatOption {
                        format_id: "best".to_string(),
                        label: format!("Images · {} photos", item.images.len()),
                        resolution: "original".to_string(),
                        ext: "jpg".to_string(),
                        filesize: None,
                        audio_only: false,
                        needs_ffmpeg: false,
                        has_direct_url: true,
                    }],
                    subtitles: Vec::new(),
                    ffmpeg_available: ffmpeg_avail,
                };
                if let Ok(mut guard) = probe_cache.lock() {
                    guard.insert(cache_key, (Instant::now(), res.clone()));
                }
                return Ok(res);
            }
            if let Some(tk) = douyin_item_to_fallback(item) {
                let res = short_video_probe_result(tk, configured_ffmpeg);
                if let Ok(mut guard) = probe_cache.lock() {
                    guard.insert(cache_key, (Instant::now(), res.clone()));
                }
                return Ok(res);
            }
        }
    }

    let mut cmd = Command::new(resolve_ytdlp_path());
    cmd.arg("--dump-single-json")
        .arg("--no-warnings")
        .arg("--no-playlist");
    apply_probe_ytdlp_flags(&mut cmd);
    apply_cookie_arg(&mut cmd, cookie_source);
    cmd.arg("--").arg(validated_url.as_str());
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(25), cmd.output())
        .await
        .map_err(|_| "Media probe timed out".to_string())?
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "yt-dlp executable not found in PATH".to_string()
            } else {
                format!("Failed to spawn yt-dlp: {}", e)
            }
        })?;

    if !output.status.success() {
        if is_tiktok_or_douyin_url(&validated_url) {
            if let Some(tk) = resolve_tikwm_fallback(&validated_url).await {
                let res = short_video_probe_result(tk, configured_ffmpeg);
                if let Ok(mut guard) = probe_cache.lock() {
                    guard.insert(cache_key, (Instant::now(), res.clone()));
                }
                return Ok(res);
            }
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Media probe failed: {}", stderr.trim()));
    }

    let ffmpeg_avail = resolve_ffmpeg_path(configured_ffmpeg).is_some()
        && resolve_ffprobe_path(configured_ffmpeg).is_some();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed = parse_media_probe_json(&stdout, ffmpeg_avail)?;
    if let Ok(mut guard) = probe_cache.lock() {
        if guard.len() >= 64 {
            guard.retain(|_, (ts, _)| ts.elapsed() < MEDIA_PROBE_CACHE_TTL);
        }
        guard.insert(cache_key, (Instant::now(), parsed.clone()));
    }
    Ok(parsed)
}

fn short_video_stream(tk: TikwmFallback, prefer_sd: bool) -> Option<ResolvedStream> {
    let picked = if prefer_sd {
        tk.sd_url.or(tk.hd_url)
    } else {
        tk.hd_url.or(tk.sd_url)
    }?;
    Some(ResolvedStream {
        title: sanitize_filename(&tk.title),
        ext: "mp4".to_string(),
        url: picked,
        filesize: None,
        headers: HashMap::new(),
    })
}

fn short_video_probe_result(tk: TikwmFallback, configured_ffmpeg: &str) -> MediaProbeResult {
    let mut formats = Vec::new();
    if tk.hd_url.is_some() {
        formats.push(MediaFormatOption {
            format_id: "bestvideo+bestaudio/best".to_string(),
            label: "MP4 · HD (No Watermark)".to_string(),
            resolution: "1080p".to_string(),
            ext: "mp4".to_string(),
            filesize: None,
            audio_only: false,
            needs_ffmpeg: false,
            has_direct_url: true,
        });
    }
    if tk.sd_url.is_some() {
        formats.push(MediaFormatOption {
            format_id: "best".to_string(),
            label: "MP4 · SD (No Watermark)".to_string(),
            resolution: "720p".to_string(),
            ext: "mp4".to_string(),
            filesize: None,
            audio_only: false,
            needs_ffmpeg: false,
            has_direct_url: true,
        });
    }
    if tk.music_url.is_some() {
        formats.push(MediaFormatOption {
            format_id: "bestaudio/best".to_string(),
            label: "M4A · Audio Only".to_string(),
            resolution: "audio".to_string(),
            ext: "m4a".to_string(),
            filesize: None,
            audio_only: true,
            needs_ffmpeg: false,
            has_direct_url: true,
        });
    }
    let ffmpeg_avail = resolve_ffmpeg_path(configured_ffmpeg).is_some()
        && resolve_ffprobe_path(configured_ffmpeg).is_some();
    MediaProbeResult {
        title: tk.title,
        uploader: tk.uploader,
        duration_secs: tk.duration_secs,
        thumbnail: tk.thumbnail,
        is_playlist: false,
        playlist_count: None,
        formats,
        subtitles: Vec::new(),
        ffmpeg_available: ffmpeg_avail,
    }
}

pub fn is_valid_youtube_video_id(id: &str) -> bool {
    let t = id.trim();
    !t.is_empty()
        && t.len() <= 32
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn parse_playlist_json(raw: &str) -> Result<Vec<PlaylistEntry>, String> {
    let val: serde_json::Value = serde_json::from_str(raw.trim())
        .map_err(|e| format!("Invalid playlist JSON: {}", e))?;

    let mut entries_out = Vec::new();
    let Some(arr) = val.get("entries").and_then(|v| v.as_array()) else {
        return Ok(entries_out);
    };

    for (idx, item) in arr.iter().enumerate() {
        if entries_out.len() >= MAX_PLAYLIST_ENTRIES {
            break;
        }
        let raw_url = item
            .get("webpage_url")
            .or_else(|| item.get("url"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        let resolved_url = if raw_url.starts_with("http://") || raw_url.starts_with("https://") {
            raw_url.to_string()
        } else if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            let trimmed_id = id.trim();
            if is_valid_youtube_video_id(trimmed_id) {
                format!("https://www.youtube.com/watch?v={}", trimmed_id)
            } else {
                continue;
            }
        } else {
            continue;
        };

        if validate_url(&resolved_url).is_err() {
            continue;
        }

        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled Video")
            .to_string();

        let duration_secs = item
            .get("duration")
            .and_then(|v| v.as_f64())
            .filter(|d| d.is_finite() && *d >= 0.0)
            .map(|d| d.round() as u64);

        entries_out.push(PlaylistEntry {
            index: idx + 1,
            title,
            url: resolved_url,
            duration_secs,
        });
    }

    Ok(entries_out)
}

pub async fn probe_playlist(
    url: &str,
    cookie_source: Option<&str>,
    start: Option<u32>,
    end: Option<u32>,
) -> Result<Vec<PlaylistEntry>, String> {
    let validated_url = validate_url(url)?;
    validate_media_target(&validated_url)?;

    if is_douyin_url(&validated_url) && cookie_source.map_or(true, |c| c.trim().is_empty()) {
        if let Ok(item) = fetch_douyin_share_item(&validated_url).await {
            let entries = douyin_item_to_playlist_entries(&item);
            if !entries.is_empty() {
                return Ok(entries);
            }
        }
    }

    let (p_start, p_end) = build_playlist_range_args(start, end);
    let mut cmd = Command::new(resolve_ytdlp_path());
    cmd.arg("--flat-playlist")
        .arg("--dump-single-json")
        .arg("--no-warnings")
        .arg("--playlist-start")
        .arg(p_start.to_string())
        .arg("--playlist-end")
        .arg(p_end.to_string());
    apply_common_ytdlp_flags(&mut cmd);
    apply_cookie_arg(&mut cmd, cookie_source);
    cmd.arg("--").arg(validated_url.as_str());
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = tokio::time::timeout(Duration::from_secs(30), cmd.output())
        .await
        .map_err(|_| "Playlist probe timed out".to_string())?
        .map_err(|e| format!("Failed to spawn yt-dlp: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Playlist probe failed: {}", stderr.trim()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_playlist_json(&stdout)
}

pub fn format_ytdlp_output_template(save_dir: &Path, desired_filename: Option<&str>) -> String {
    match desired_filename
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(name) => {
            // Escape '%' as '%%' so user-supplied filenames cannot trigger yt-dlp template expansion.
            let safe = sanitize_filename(name).replace('%', "%%");
            // Strip any known trailing media container extension and substitute `.%(ext)s` so
            // yt-dlp never creates double extensions like `Title.mp4.mkv`.
            let lower = safe.to_ascii_lowercase();
            let stem = [
                ".mp4", ".mkv", ".webm", ".mov", ".avi", ".flv", ".ts",
                ".m4a", ".mp3", ".opus", ".ogg", ".flac", ".wav",
            ]
            .iter()
            .find_map(|ext| lower.ends_with(ext).then(|| &safe[..safe.len() - ext.len()]))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(safe.as_str());
            let final_tpl = format!("{}.%(ext)s", stem);
            save_dir.join(final_tpl).to_string_lossy().to_string()
        }
        None => save_dir
            .join("%(title).180B.%(ext)s")
            .to_string_lossy()
            .to_string(),
    }
}

pub fn build_ytdlp_embed_args(options: &YtdlpOptions, has_ffmpeg_suite: bool) -> Vec<String> {
    if !has_ffmpeg_suite {
        return Vec::new();
    }
    let mut args = Vec::new();
    if options.embed_metadata {
        args.push("--embed-metadata".to_string());
        args.push("--embed-chapters".to_string());
    }
    if options.embed_thumbnail {
        args.push("--embed-thumbnail".to_string());
    }
    if options.sponsorblock {
        args.push("--sponsorblock-remove".to_string());
        args.push("sponsor".to_string());
    }
    args
}

/// Detects unmerged yt-dlp split stream filenames like `Video.f616.mp4` or `Audio.f251.webm`.
pub fn is_unmerged_split_filename(path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    if let Some((_, tag)) = stem.rsplit_once(".f") {
        return !tag.is_empty() && tag.len() <= 5 && tag.chars().all(|c| c.is_ascii_digit());
    }
    false
}

async fn kill_child_tree(child: &mut tokio::process::Child) {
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

/// Safely runs `yt-dlp` directly (no shell) with `--` separating options from the URL.
pub async fn run_ytdlp_download<F>(
    url: &str,
    save_dir: &Path,
    desired_filename: Option<&str>,
    headers: Option<&HashMap<String, String>>,
    speed_limit_kbps: u64,
    options: &YtdlpOptions,
    mut control_rx: watch::Receiver<ControlSignal>,
    mut on_progress: F,
) -> Result<YtdlpOutcome, String>
where
    F: FnMut(YtdlpProgressUpdate),
{
    let validated_url = validate_url(url)?;
    validate_media_target(&validated_url)?;
    let started_at = SystemTime::now();
    let mut reported_path: Option<String> = None;

    tokio::fs::create_dir_all(save_dir)
        .await
        .map_err(|e| format!("Failed to create save directory {:?}: {}", save_dir, e))?;

    let output_template = format_ytdlp_output_template(save_dir, desired_filename);
    let concurrent_frags = if options.connections == 0 {
        8
    } else {
        options.connections.clamp(1, 16)
    };

    let mut cmd = Command::new(resolve_ytdlp_path());
    cmd.arg("--newline")
        .arg("--no-colors")
        .arg("--no-playlist")
        .arg("--concurrent-fragments")
        .arg(concurrent_frags.to_string())
        .arg("--continue")
        .arg("--progress")
        .arg("--progress-template")
        .arg("download:HDM_PROG|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s")
        .arg("--print")
        .arg("after_move:HDM_FILE|%(filepath)s")
        .arg("-o")
        .arg(&output_template);
    apply_common_ytdlp_flags(&mut cmd);

    if let Some(ref ff) = options.ffmpeg_location {
        let loc = ff.parent().unwrap_or(ff);
        cmd.arg("--ffmpeg-location").arg(loc);
    }
    if let Some(ref proxy) = options.proxy_url {
        let trimmed = proxy.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('-') {
            cmd.arg("--proxy").arg(trimmed);
        }
    }

    let has_ffmpeg = options.ffmpeg_location.is_some();
    let has_ffprobe = options
        .ffmpeg_location
        .as_ref()
        .and_then(|p| resolve_ffprobe_path(&p.to_string_lossy()))
        .is_some()
        || resolve_ffprobe_path("").is_some();
    let has_ffmpeg_suite = has_ffmpeg && has_ffprobe;
    let safe_fmt = resolve_safe_format_selector(
        options.media_format_id.as_deref(),
        options.audio_only,
        options.audio_format.as_deref(),
        has_ffmpeg,
    )?;

    if options.audio_only {
        let fmt = options
            .audio_format
            .as_deref()
            .map(str::trim)
            .filter(|f| matches!(f.to_ascii_lowercase().as_str(), "mp3" | "m4a" | "flac" | "opus" | "wav"))
            .unwrap_or("m4a");
        cmd.arg("-x").arg("--audio-format").arg(fmt.to_ascii_lowercase());
    } else if let Some(ref fmt_id) = safe_fmt {
        if let Ok(valid_fmt) = validate_media_format_id(fmt_id) {
            cmd.arg("-f").arg(valid_fmt);
            if has_ffmpeg {
                cmd.arg("--merge-output-format").arg("mp4");
            }
        }
    }

    if let Some(ref lang) = options.subtitle_lang {
        if let Ok(valid_lang) = validate_subtitle_lang(lang) {
            cmd.arg("--write-subs")
                .arg("--write-auto-subs")
                .arg("--sub-langs")
                .arg(valid_lang);
            if has_ffmpeg_suite {
                cmd.arg("--convert-subs").arg("srt");
            }
        }
    }

    if options.trim_start.is_some() || options.trim_end.is_some() {
        let start = options
            .trim_start
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(validate_trim_timestamp)
            .transpose()?
            .unwrap_or_else(|| "0".to_string());
        let end = options
            .trim_end
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(validate_trim_timestamp)
            .transpose()?
            .unwrap_or_else(|| "inf".to_string());
        cmd.arg("--download-sections")
            .arg(format!("*{}-{}", start, end));
    }

    apply_cookie_arg(&mut cmd, options.cookie_source.as_deref());
    cmd.args(build_ytdlp_embed_args(&options, has_ffmpeg_suite));

    if speed_limit_kbps > 0 {
        cmd.arg("--limit-rate").arg(format!("{}K", speed_limit_kbps));
    }

    if should_forward_browser_headers_to_ytdlp(&validated_url) {
        if let Some(hdrs) = headers {
            for (k, v) in hdrs {
                let clean_k = sanitize_header_value(k);
                let clean_v = sanitize_header_value(v);
                if !is_disallowed_ytdlp_header(&clean_k) {
                    cmd.arg("--add-header")
                        .arg(format!("{}: {}", clean_k.trim(), clean_v.trim()));
                }
            }
        }
    }

    // Strict `--` argument separator prevents URL from ever being parsed as a CLI flag.
    cmd.arg("--").arg(validated_url.as_str());

    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "yt-dlp executable not found in PATH. Please install yt-dlp to download media streams."
                .to_string()
        } else {
            format!("Failed to spawn yt-dlp: {}", e)
        }
    })?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture yt-dlp stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to capture yt-dlp stderr".to_string())?;

    let stderr_handle = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        let mut error_lines = Vec::new();
        let mut last_lines = Vec::new();
        while let Ok(Some(line)) = reader.next_line().await {
            if line.trim_start().starts_with("ERROR:") {
                if error_lines.len() >= 4 {
                    error_lines.remove(0);
                }
                error_lines.push(line.clone());
            }
            if last_lines.len() >= 10 {
                last_lines.remove(0);
            }
            last_lines.push(line);
        }
        if !error_lines.is_empty() {
            error_lines.join("\n")
        } else {
            last_lines.join("\n")
        }
    });

    let mut stdout_lines = BufReader::new(stdout).lines();

    loop {
        if *control_rx.borrow() != ControlSignal::Run {
            let sig = *control_rx.borrow();
            kill_child_tree(&mut child).await;
            return Ok(if sig == ControlSignal::Pause {
                YtdlpOutcome::Paused
            } else {
                YtdlpOutcome::Cancelled
            });
        }

        tokio::select! {
            changed = control_rx.changed() => {
                if changed.is_ok() {
                    let sig = *control_rx.borrow();
                    if sig != ControlSignal::Run {
                        kill_child_tree(&mut child).await;
                        return Ok(if sig == ControlSignal::Pause {
                            YtdlpOutcome::Paused
                        } else {
                            YtdlpOutcome::Cancelled
                        });
                    }
                }
            }
            line_res = stdout_lines.next_line() => {
                match line_res {
                    Ok(Some(line)) => {
                        if let Some(update) = parse_progress_line(&line) {
                            if let Some(fp) = &update.final_filepath {
                                reported_path = Some(fp.clone());
                            }
                            on_progress(update);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        kill_child_tree(&mut child).await;
                        return Err(format!("Error reading yt-dlp output: {}", e));
                    }
                }
            }
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| format!("Failed waiting for yt-dlp exit: {}", e))?;
    let stderr_tail = stderr_handle.await.unwrap_or_default();

    if status.success() {
        // Exit code 0 is not proof of a download: verify a real, non-empty file exists.
        let candidate = match reported_path {
            Some(p) => PathBuf::from(p),
            None => find_recent_output(save_dir, started_at)
                .ok_or_else(|| ZERO_BYTE_ERROR.to_string())?,
        };
        let verified = verify_output_file(&candidate)?;
        Ok(YtdlpOutcome::Completed(verified))
    } else {
        // Recovery safety net: if yt-dlp already produced a complete, non-split merged media
        // file and only failed in an optional post-processor (e.g., thumbnail/metadata embed),
        // return the verified media file rather than failing a 100%-downloaded video.
        if stderr_tail.contains("Postprocessing:") {
            if let Some(candidate) = reported_path
                .map(PathBuf::from)
                .or_else(|| find_recent_output(save_dir, started_at))
            {
                if !is_unmerged_split_filename(&candidate) {
                    if let Ok(verified) = verify_output_file(&candidate) {
                        return Ok(YtdlpOutcome::Completed(verified));
                    }
                }
            }
        }
        let detail = if stderr_tail.trim().is_empty() {
            format!("yt-dlp exited with status {}", status)
        } else {
            format!("yt-dlp failed ({}): {}", status, stderr_tail.trim())
        };
        Err(detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> url::Url {
        url::Url::parse(s).unwrap()
    }

    #[test]
    fn test_resolve_safe_format_selector_prevents_unmerged_splits() {
        // Without FFmpeg, '+' mux format cleanly falls back to single progressive MP4
        assert_eq!(
            resolve_safe_format_selector(Some("bv*[height<=2160]+ba/b[height<=2160]"), false, None, false)
                .unwrap()
                .as_deref(),
            Some("b[ext=mp4]/b")
        );
        // Without FFmpeg, MP3 conversion returns actionable error
        assert!(resolve_safe_format_selector(None, true, Some("mp3"), false).is_err());
        // Without FFmpeg, M4A audio-only is allowed
        assert!(resolve_safe_format_selector(None, true, Some("m4a"), false).is_ok());
        // With FFmpeg, '+' mux format and MP3 conversion are preserved
        assert_eq!(
            resolve_safe_format_selector(Some("bv*+ba"), false, None, true)
                .unwrap()
                .as_deref(),
            Some("bv*+ba")
        );
        assert!(resolve_safe_format_selector(None, true, Some("mp3"), true).is_ok());
    }

    #[test]
    fn test_netscape_cookies_file_and_file_prefix() {
        let dir = std::env::temp_dir().join(format!("hdm_cookie_test_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfile = dir.join("cookies.txt");
        std::fs::write(
            &cfile,
            "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t1800000000\tSID\tabc123\n.youtube.com\tTRUE\t/\tTRUE\t1800000000\tHSID\txyz789\n",
        )
        .unwrap();

        let prefixed = format!("file:{}", cfile.to_string_lossy());
        assert_eq!(
            validate_cookie_source(&prefixed).unwrap(),
            Some(CookieArg::File(cfile.clone()))
        );
        assert_eq!(validate_netscape_cookies_file(&cfile).unwrap(), 2);

        let empty_cfile = dir.join("empty_cookies.txt");
        std::fs::write(&empty_cfile, "# Netscape HTTP Cookie File\n").unwrap();
        assert!(validate_netscape_cookies_file(&empty_cfile).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_common_ytdlp_args_and_playlist_range() {
        let with_node = build_common_ytdlp_args(true);
        assert!(with_node.windows(2).any(|w| w == ["--js-runtimes", "node"]));
        assert!(with_node
            .windows(2)
            .any(|w| w == ["--remote-components", "ejs:github"]));
        assert!(with_node.windows(2).any(|w| w == ["--trim-filenames", "150"]));
        assert!(with_node.windows(2).any(|w| w == ["--socket-timeout", "15"]));

        let without_node = build_common_ytdlp_args(false);
        assert!(!without_node.contains(&"--js-runtimes"));
        assert!(!without_node.contains(&"--remote-components"));
        assert!(without_node.windows(2).any(|w| w == ["--trim-filenames", "150"]));

        assert_eq!(build_playlist_range_args(None, None), (1, 50));
        assert_eq!(build_playlist_range_args(Some(51), Some(100)), (51, 100));
        assert_eq!(build_playlist_range_args(Some(0), Some(10)), (1, 10));
        // Capped at 200 items per page
        assert_eq!(build_playlist_range_args(Some(10), Some(999)), (10, 209));
    }

    #[test]
    fn test_youtube_host_and_header_forwarding_guards() {
        assert!(is_youtube_host("https://www.youtube.com/watch?v=5GYQDQ5Dbko"));
        assert!(is_youtube_host("https://youtu.be/Fd43MmTyiGw"));
        assert!(is_youtube_host("https://music.youtube.com/watch?v=abc"));
        assert!(!is_youtube_host("https://vimeo.com/123456"));
        assert!(!is_youtube_host("https://cdn.example.com/stream.m3u8"));

        assert!(!should_forward_browser_headers_to_ytdlp(&u(
            "https://www.youtube.com/watch?v=5GYQDQ5Dbko"
        )));
        assert!(!should_forward_browser_headers_to_ytdlp(&u(
            "https://www.tiktok.com/@user/video/12345"
        )));
        assert!(should_forward_browser_headers_to_ytdlp(&u(
            "https://cdn.example.com/live/master.m3u8"
        )));
        assert!(should_forward_browser_headers_to_ytdlp(&u(
            "https://private.example.edu/video/lesson1"
        )));
    }

    #[test]
    fn test_expanded_is_ytdlp_url_platforms() {
        for site in [
            "https://www.youtube.com/watch?v=abc",
            "https://www.tiktok.com/@user/video/123",
            "https://www.douyin.com/video/7123456",
            "https://www.instagram.com/reel/Cxyz123/",
            "https://www.facebook.com/watch/?v=123",
            "https://x.com/user/status/12345",
            "https://www.bilibili.com/video/BV1xx411c7mD",
            "https://vk.com/video-12345_67890",
            "https://ok.ru/video/123456",
            "https://wetv.vip/en/play/abc",
            "https://www.xiaohongshu.com/explore/123",
            "https://cdn.example.com/hls/master.m3u8",
        ] {
            assert!(is_ytdlp_url(site), "Expected yt-dlp match for {}", site);
        }
        assert!(!is_ytdlp_url("https://example.com/archive.zip"));
    }

    #[test]
    fn test_validate_trim_timestamp_rejects_injection() {
        assert_eq!(validate_trim_timestamp("00:15").unwrap(), "00:15");
        assert_eq!(validate_trim_timestamp("01:02:03").unwrap(), "01:02:03");
        assert_eq!(validate_trim_timestamp("45.5").unwrap(), "45.5");

        assert!(validate_trim_timestamp("").is_err());
        assert!(validate_trim_timestamp("00:15; calc.exe").is_err());
        assert!(validate_trim_timestamp("--exec=calc").is_err());
        assert!(validate_trim_timestamp("00:65").is_err());
        assert!(validate_trim_timestamp("*0-10").is_err());
    }

    #[test]
    fn test_validate_cookie_source_allowlist() {
        assert_eq!(validate_cookie_source("").unwrap(), None);
        assert_eq!(validate_cookie_source("none").unwrap(), None);
        assert_eq!(
            validate_cookie_source("Edge").unwrap(),
            Some(CookieArg::Browser("edge".to_string()))
        );
        assert_eq!(
            validate_cookie_source("chrome").unwrap(),
            Some(CookieArg::Browser("chrome".to_string()))
        );
        assert!(validate_cookie_source("--exec=evil").is_err());
        assert!(validate_cookie_source("netscape_evil_browser").is_err());
    }

    #[test]
    fn test_parse_media_probe_json_formats_and_subtitles() {
        let json = r#"{
            "title": "4K Demo Video",
            "uploader": "TechChannel",
            "duration": 125.4,
            "thumbnail": "https://i.ytimg.com/vi/abc/maxresdefault.jpg",
            "formats": [
                {"format_id":"18","height":360,"ext":"mp4","vcodec":"avc1","acodec":"mp4a","protocol":"https","url":"https://rr1.googlevideo.com/v18","filesize":10000000},
                {"format_id":"22","height":720,"ext":"mp4","vcodec":"avc1","acodec":"mp4a","protocol":"https","url":"https://rr1.googlevideo.com/v22","filesize":30000000},
                {"format_id":"137","height":1080,"ext":"mp4","vcodec":"avc1","acodec":"none","protocol":"https","url":"https://rr1.googlevideo.com/v137","filesize":80000000},
                {"format_id":"313","height":2160,"ext":"webm","vcodec":"vp9","acodec":"none","protocol":"https","url":"https://rr1.googlevideo.com/v313","filesize":250000000},
                {"format_id":"140","ext":"m4a","vcodec":"none","acodec":"mp4a","protocol":"https","url":"https://rr1.googlevideo.com/a140","filesize":4000000}
            ],
            "subtitles": {"vi": [{"ext":"vtt"}], "en": [{"ext":"vtt"}]},
            "automatic_captions": {"ja": [{"ext":"vtt"}]}
        }"#;

        let res = parse_media_probe_json(json, false).unwrap();
        assert_eq!(res.title, "4K Demo Video");
        assert_eq!(res.duration_secs, Some(125));
        assert!(!res.ffmpeg_available);
        assert!(res.formats.iter().any(|f| f.has_direct_url && !f.needs_ffmpeg));
        assert!(res.formats.iter().any(|f| f.label.contains("4K 2160p") && f.needs_ffmpeg));
        assert!(res.formats.iter().any(|f| f.label.contains("1080p HD") && f.needs_ffmpeg));
        assert!(res.formats.iter().any(|f| f.audio_only && f.ext == "m4a" && !f.needs_ffmpeg));
        assert!(res.formats.iter().any(|f| f.audio_only && f.ext == "mp3" && f.needs_ffmpeg));
        assert_eq!(res.subtitles[0].lang, "vi");
        assert_eq!(res.subtitles[1].lang, "en");
        assert!(res.subtitles.iter().any(|s| s.lang == "ja" && s.auto_generated));
    }

    #[test]
    fn test_parse_playlist_json() {
        let json = r#"{
            "_type": "playlist",
            "title": "My Playlist",
            "entries": [
                {"id": "abc123", "title": "First", "duration": 60.0},
                {"id": "def456", "title": "Second", "webpage_url": "https://www.youtube.com/watch?v=def456", "duration": 120}
            ]
        }"#;
        let entries = parse_playlist_json(json).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].index, 1);
        assert_eq!(entries[0].url, "https://www.youtube.com/watch?v=abc123");
        assert_eq!(entries[1].url, "https://www.youtube.com/watch?v=def456");
    }

    #[test]
    fn test_bare_homepage_urls_are_rejected() {
        for bad in [
            "https://www.youtube.com/",
            "https://youtube.com",
            "https://m.youtube.com/",
            "https://www.youtube.com/watch",
            "https://www.facebook.com/",
            "https://www.tiktok.com/",
            "https://x.com/",
            "https://www.youtube.com/?feature=x",
        ] {
            assert!(validate_media_target(&u(bad)).is_err(), "{} must be rejected", bad);
        }
        for good in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/shorts/abc123",
            "https://youtu.be/dQw4w9WgXcQ",
            "https://www.facebook.com/watch/?v=1234567890",
            "https://fb.watch/abcDEF/",
            "https://vimeo.com/76979871",
            "https://example.com/",
            "https://cdn.example.com/stream/index.m3u8",
        ] {
            assert!(validate_media_target(&u(good)).is_ok(), "{} must be accepted", good);
        }
        let msg = validate_media_target(&u("https://www.youtube.com/")).unwrap_err();
        assert!(msg.contains("homepage"));
    }

    #[test]
    fn test_zero_byte_and_missing_output_guard() {
        let dir = std::env::temp_dir().join(format!("hdm_ytguard_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let empty = dir.join("empty.mp4");
        std::fs::write(&empty, b"").unwrap();
        let err = verify_output_file(&empty).unwrap_err();
        assert!(err.contains("0 bytes"), "got: {}", err);

        let missing = dir.join("nope.mp4");
        let err = verify_output_file(&missing).unwrap_err();
        assert!(err.contains("did not produce a valid video file"), "got: {}", err);

        let good = dir.join("ok.mp4");
        std::fs::write(&good, vec![1u8; 1234]).unwrap();
        let v = verify_output_file(&good).unwrap();
        assert_eq!(v.size, 1234);
        assert_eq!(v.path, good);

        // A directory is not a valid output either.
        assert!(verify_output_file(&dir).is_err());

        // Fallback discovery ignores empty/temp files and picks the real output.
        let before = SystemTime::now() - Duration::from_secs(60);
        std::fs::write(dir.join("x.mp4.part"), vec![1u8; 10]).unwrap();
        std::fs::write(dir.join("meta.json"), vec![1u8; 10]).unwrap();
        assert_eq!(find_recent_output(&dir, before), Some(good.clone()));
        let none_dir = dir.join("emptydir");
        std::fs::create_dir_all(&none_dir).unwrap();
        assert_eq!(find_recent_output(&none_dir, before), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_format_ytdlp_output_template_escapes_percent() {
        let dir = Path::new("C:\\Downloads");
        let tpl = format_ytdlp_output_template(dir, Some("%(title)s_100%.mp4"));
        assert!(tpl.ends_with("%%(title)s_100%%.%(ext)s"), "got: {}", tpl);

        // Non-media extensions stay intact; media extensions become .%(ext)s (prevents .mp4.mkv)
        let mkv_tpl = format_ytdlp_output_template(dir, Some("Movie.MKV"));
        assert!(mkv_tpl.ends_with("Movie.%(ext)s"), "got: {}", mkv_tpl);
        // Extensionless titles (e.g. clicking Start Download before mediaProbe finishes) still get .%(ext)s
        let bare_tpl = format_ytdlp_output_template(dir, Some("My Video Title"));
        assert!(bare_tpl.ends_with("My Video Title.%(ext)s"), "got: {}", bare_tpl);
        let default_tpl = format_ytdlp_output_template(dir, None);
        assert!(default_tpl.ends_with("%(title).180B.%(ext)s"));

        // Unmerged split detection
        assert!(is_unmerged_split_filename(Path::new("Video.f616.mp4")));
        assert!(is_unmerged_split_filename(Path::new("Video.f251.webm")));
        assert!(!is_unmerged_split_filename(Path::new("Video.mp4")));
    }

    #[test]
    fn test_parse_dump_single_json_direct_and_manifest() {
        let yt_json = r#"{
            "title": "Sample: Video/Title?",
            "ext": "mp4",
            "filesize": 285524000,
            "protocol": "https",
            "url": "https://rr3---sn-abc.googlevideo.com/videoplayback?expire=999&id=1",
            "http_headers": {
                "User-Agent": "Mozilla/5.0",
                "Accept": "*/*"
            }
        }"#;
        let stream = parse_dump_single_json(yt_json).unwrap().unwrap();
        assert_eq!(stream.title, "Sample: Video/Title?");
        assert_eq!(stream.ext, "mp4");
        assert_eq!(stream.filesize, Some(285_524_000));
        assert!(stream.url.contains("googlevideo.com/videoplayback"));
        assert_eq!(stream.headers.get("User-Agent").unwrap(), "Mozilla/5.0");

        // Rejects HLS/DASH manifests so caller falls back to yt-dlp/segmented
        let hls_json = r#"{"title":"Stream","ext":"mp4","protocol":"m3u8_native","url":"https://cdn.example.com/a/index.m3u8"}"#;
        assert!(parse_dump_single_json(hls_json).unwrap().is_none());

        // Rejects missing URL
        let no_url = r#"{"title":"NoURL","ext":"mp4"}"#;
        assert!(parse_dump_single_json(no_url).unwrap().is_none());
    }

    #[test]
    fn test_resolve_ytdlp_path_and_embed_args() {
        let p = resolve_ytdlp_path();
        assert!(!p.as_os_str().is_empty());

        let opts = YtdlpOptions {
            embed_metadata: true,
            embed_thumbnail: true,
            sponsorblock: true,
            ..Default::default()
        };
        let with_ff = build_ytdlp_embed_args(&opts, true);
        assert_eq!(
            with_ff,
            vec![
                "--embed-metadata",
                "--embed-chapters",
                "--embed-thumbnail",
                "--sponsorblock-remove",
                "sponsor",
            ]
        );

        let without_ff = build_ytdlp_embed_args(&opts, false);
        assert!(
            without_ff.is_empty(),
            "postprocessors requiring ffprobe must be skipped when ffmpeg/ffprobe suite is absent"
        );
    }

    #[test]
    fn test_bh13_valid_youtube_video_id_blocks_query_injection() {
        assert!(is_valid_youtube_video_id("5GYQDQ5Dbko"));
        assert!(is_valid_youtube_video_id("abc_123-XYZ"));
        assert!(!is_valid_youtube_video_id(""));
        assert!(!is_valid_youtube_video_id("abc&list=evil"));
        assert!(!is_valid_youtube_video_id("../admin"));
        assert!(!is_valid_youtube_video_id("id#fragment"));

        let playlist_json = r#"{"entries":[
            {"id":"5GYQDQ5Dbko","title":"Valid"},
            {"id":"bad&list=injected","title":"Injected"}
        ]}"#;
        let parsed = parse_playlist_json(playlist_json).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].url, "https://www.youtube.com/watch?v=5GYQDQ5Dbko");
    }

    #[test]
    fn test_v41_douyin_aweme_id_and_share_page_parser() {
        assert_eq!(
            extract_douyin_aweme_id("https://www.douyin.com/video/6961737553342991651").as_deref(),
            Some("6961737553342991651")
        );
        assert_eq!(
            extract_douyin_aweme_id("https://www.douyin.com/jingxuan?modal_id=7474811016195411238&x=1").as_deref(),
            Some("7474811016195411238")
        );
        assert_eq!(
            extract_douyin_aweme_id("https://www.iesdouyin.com/share/video/6982497745948921092/?region=CN").as_deref(),
            Some("6982497745948921092")
        );
        assert_eq!(extract_douyin_aweme_id("https://v.douyin.com/iRNBho6u/"), None);
        assert_eq!(extract_douyin_aweme_id("https://www.douyin.com/video/123"), None);

        // Trimmed real _ROUTER_DATA layout (captured from iesdouyin.com share page).
        let html = r##"<html><script>window._ROUTER_DATA = {"loaderData":{"video_layout":null,"video_(id)\u002Fpage":{"videoInfoRes":{"status_code":0,"item_list":[{"aweme_id":"6961737553342991651","desc":"#杨超越 小小水手","author":{"nickname":"杨超越"},"images":null,"video":{"play_addr":{"uri":"v0300","url_list":["https:\u002F\u002Faweme.snssdk.com\u002Faweme\u002Fv1\u002Fplaywm\u002F?video_id=v0300fg10000c2egtqtovkemgno0u7o0&ratio=720p&line=0"]},"cover":{"url_list":["https:\u002F\u002Fp5.douyinpic.com\u002Fcover.webp"]},"duration":19782,"width":1080,"height":1920}}]}}}};</script></html>"##;
        let item = parse_douyin_share_html(html).expect("must parse share page");
        assert_eq!(item.aweme_id, "6961737553342991651");
        assert_eq!(item.author.as_deref(), Some("杨超越"));
        assert_eq!(item.duration_secs, Some(19));
        assert_eq!(
            item.play_url.as_deref(),
            Some("https://aweme.snssdk.com/aweme/v1/play/?video_id=v0300fg10000c2egtqtovkemgno0u7o0&ratio=720p&line=0"),
            "playwm (watermarked) must become play (watermark-free)"
        );
        assert_eq!(
            item.play_url_hd.as_deref(),
            Some("https://aweme.snssdk.com/aweme/v1/play/?video_id=v0300fg10000c2egtqtovkemgno0u7o0&ratio=1080p&line=0")
        );

        let removed = r#"<script>window._ROUTER_DATA = {"loaderData":{"video_(id)/page":{"videoInfoRes":{"item_list":[],"filter_list":[{"filter_reason":"status_self_see"}]}}}};</script>"#;
        let err = parse_douyin_share_html(removed).unwrap_err();
        assert!(err.contains("status_self_see"), "{}", err);

        // Photo-carousel (/note/) post maps cleanly to PlaylistEntry items
        let carousel_html = r##"<script>window._ROUTER_DATA = {"loaderData":{"note_(id)/page":{"videoInfoRes":{"status_code":0,"item_list":[{"aweme_id":"7123456789012345678","desc":"Summer Album","author":{"nickname":"Tester"},"images":[{"url_list":["https://p3.douyinpic.com/img1.jpeg"]},{"url_list":["https://p3.douyinpic.com/img2.jpeg"]},{"url_list":["http://127.0.0.1/ssrf.jpg"]}],"video":{}}]}}}};</script>"##;
        let carousel = parse_douyin_share_html(carousel_html).expect("must parse note carousel");
        assert_eq!(carousel.images.len(), 3);
        let entries = douyin_item_to_playlist_entries(&carousel);
        assert_eq!(entries.len(), 2, "loopback SSRF image must be filtered out");
        assert_eq!(entries[0].title, "Summer Album_01");
        assert_eq!(entries[1].url, "https://p3.douyinpic.com/img2.jpeg");
    }

    /// Live network proof (run with `cargo test -- --ignored live_douyin`): a real Douyin link
    /// resolves through HDM's own code path (no yt-dlp cookies, no third-party API) to a
    /// watermark-free 1080p MP4 that the native engine downloads with multiple connections.
    #[tokio::test]
    #[ignore]
    async fn live_douyin_resolve_and_engine_download() {
        let stream = resolve_direct_stream("https://www.douyin.com/video/6961737553342991651", None, None)
            .await
            .expect("resolve must not error")
            .expect("Douyin must resolve without cookies");
        assert!(stream.url.contains("/aweme/v1/play/"), "watermark-free address: {}", stream.url);
        assert!(stream.url.contains("ratio=1080p"), "{}", stream.url);

        let dir = std::env::temp_dir().join(format!("hdm_live_douyin_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = crate::engine::DownloadEngine::new_for_test();
        let item = engine
            .add_download(crate::models::AddDownloadRequest {
                url: stream.url.clone(),
                filename: Some("douyin_live.mp4".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                use_ytdlp: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        let done = loop {
            let it = engine.get_downloads().await.into_iter().find(|d| d.id == item.id).unwrap();
            if it.status == "completed" || it.status == "error" {
                break it;
            }
            assert!(std::time::Instant::now() < deadline, "live download timed out");
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        assert_eq!(done.status, "completed", "{:?}", done.error);
        let bytes = std::fs::read(&done.save_path).unwrap();
        assert!(bytes.len() > 1_000_000, "size {}", bytes.len());
        assert_eq!(&bytes[4..8], b"ftyp", "must be a real MP4");
        println!(
            "LIVE DOUYIN OK: {} bytes, {} connections, title={}",
            bytes.len(),
            done.chunks.len(),
            stream.title
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_v44_youtube_innertube_parser_and_stream_selector() {
        let u1 = url::Url::parse("https://www.youtube.com/watch?v=41gwhFFPU0g&list=PL123").unwrap();
        let u2 = url::Url::parse("https://youtu.be/LXb3EKWsInQ").unwrap();
        let u3 = url::Url::parse("https://www.youtube.com/shorts/5GYQDQ5Dbko").unwrap();
        assert_eq!(extract_youtube_video_id(&u1).as_deref(), Some("41gwhFFPU0g"));
        assert_eq!(extract_youtube_video_id(&u2).as_deref(), Some("LXb3EKWsInQ"));
        assert_eq!(extract_youtube_video_id(&u3).as_deref(), Some("5GYQDQ5Dbko"));

        let sw = ")]}'\n\n[[\"yt.sw.adr\",null,[[[\"vi\",\"VN\",null,\"1.2.3.4\",null,null,null,null,null,null,null,\"\",\"\",\"CgtJYTVxbDRlMkxqYyix683ZBjIK\"]]]]]";
        assert_eq!(
            parse_sw_js_visitor_data(sw).as_deref(),
            Some("CgtJYTVxbDRlMkxqYyix683ZBjIK")
        );

        let sample = r#"{
            "playabilityStatus": { "status": "OK" },
            "videoDetails": {
                "title": "Test 4K Clip",
                "author": "HDM Channel",
                "lengthSeconds": "125",
                "thumbnail": { "thumbnails": [{ "url": "https://i.ytimg.com/vi/abc/hqdefault.jpg" }] }
            },
            "streamingData": {
                "formats": [
                    { "itag": 18, "url": "https://rr1.googlevideo.com/videoplayback?itag=18", "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"", "height": 360, "bitrate": 500000, "contentLength": "8000000" }
                ],
                "adaptiveFormats": [
                    { "itag": 137, "url": "https://rr1.googlevideo.com/videoplayback?itag=137", "mimeType": "video/mp4; codecs=\"avc1.640028\"", "height": 1080, "bitrate": 4500000, "contentLength": "70000000" },
                    { "itag": 313, "url": "https://rr1.googlevideo.com/videoplayback?itag=313", "mimeType": "video/webm; codecs=\"vp9\"", "height": 2160, "bitrate": 18000000, "contentLength": "250000000" },
                    { "itag": 140, "url": "https://rr1.googlevideo.com/videoplayback?itag=140", "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "bitrate": 130000, "contentLength": "2000000" },
                    { "itag": 251, "url": "https://rr1.googlevideo.com/videoplayback?itag=251", "mimeType": "audio/webm; codecs=\"opus\"", "bitrate": 145000, "contentLength": "2100000" },
                    { "itag": 999, "url": "http://127.0.0.1/ssrf.mp4", "mimeType": "video/mp4", "height": 4320, "bitrate": 99999999 }
                ]
            },
            "captions": {
                "playerCaptionsTracklistRenderer": {
                    "captionTracks": [
                        { "languageCode": "vi", "kind": "asr" },
                        { "languageCode": "en" }
                    ]
                }
            }
        }"#;

        let (probe, fmts) = parse_youtube_innertube_response(sample, true, true).unwrap();
        assert_eq!(probe.title, "Test 4K Clip");
        assert!(probe.is_playlist);
        assert_eq!(probe.duration_secs, Some(125));
        assert_eq!(probe.subtitles.len(), 2);
        assert!(!fmts.iter().any(|f| f.url.contains("127.0.0.1")), "SSRF loopback must be dropped");

        let cached = CachedYoutubeInnertube {
            fetched_at: Instant::now(),
            title: probe.title.clone(),
            probe,
            formats: fmts,
        };
        let sel_1080 = select_youtube_innertube_streams(&cached, Some("b[ext=mp4]/b"), false, None, true).unwrap();
        assert!(sel_1080.video.url.contains("itag=137"));
        assert_eq!(sel_1080.audio.as_ref().unwrap().ext, "m4a");
        assert!(sel_1080.audio.as_ref().unwrap().url.contains("itag=140"));

        let sel_4k = select_youtube_innertube_streams(&cached, Some("bv*[height<=2160]+ba/b[height<=2160]"), false, None, true).unwrap();
        assert!(sel_4k.video.url.contains("itag=313"));

        let sel_m4a = select_youtube_innertube_streams(&cached, Some("ba[ext=m4a]/ba"), true, Some("m4a"), true).unwrap();
        assert!(sel_m4a.audio.is_none());
        assert_eq!(sel_m4a.video.ext, "m4a");

        // MP3 requires transcode -> returns None so caller falls back to yt-dlp
        assert!(select_youtube_innertube_streams(&cached, Some("ba/b"), true, Some("mp3"), true).is_none());
    }
}
