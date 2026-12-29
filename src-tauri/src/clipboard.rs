//! Windows clipboard watcher: detects copied download URLs and notifies the UI.

use crate::engine::{extract_filename_from_url, validate_url};
use crate::media_parser::manifest_kind_from_url;
use crate::models::{AppSettings, ClipboardUrlEvent};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::RwLock;

const POLL_INTERVAL_MS: u64 = 1500;
const MAX_CLIPBOARD_CHARS: usize = 2048;

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn GetClipboardSequenceNumber() -> u32;
    }

    pub fn clipboard_sequence_number() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalLock(hmem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(hmem: *mut c_void) -> i32;
        fn GlobalSize(hmem: *mut c_void) -> usize;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn DragQueryFileW(hdrop: *mut c_void, i_file: u32, lpsz_file: *mut u16, cch: u32) -> u32;
    }

    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;

    /// Reads copied file/folder paths (CF_HDROP) from Windows Explorer Ctrl+C.
    pub fn read_clipboard_drop_files() -> Vec<String> {
        let mut paths = Vec::new();
        unsafe {
            if IsClipboardFormatAvailable(CF_HDROP) == 0 {
                return paths;
            }
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return paths;
            }
            let handle = GetClipboardData(CF_HDROP);
            if !handle.is_null() {
                let count = DragQueryFileW(handle, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
                for idx in 0..count.min(50_000) {
                    let len = DragQueryFileW(handle, idx, std::ptr::null_mut(), 0);
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; (len as usize) + 1];
                    let written = DragQueryFileW(handle, idx, buf.as_mut_ptr(), buf.len() as u32);
                    if written > 0 {
                        paths.push(String::from_utf16_lossy(&buf[..written as usize]));
                    }
                }
            }
            CloseClipboard();
        }
        paths
    }

    /// Reads UTF-16 text from the clipboard (capped to `max_chars`). Returns `None` when the
    /// clipboard is busy, empty, or holds non-text data.
    pub fn read_clipboard_text(max_chars: usize) -> Option<String> {
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
                return None;
            }
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let mut result: Option<String> = None;
            let handle = GetClipboardData(CF_UNICODETEXT);
            if !handle.is_null() {
                let size_bytes = GlobalSize(handle);
                let ptr = GlobalLock(handle) as *const u16;
                if !ptr.is_null() {
                    let max_units = (size_bytes / 2).min(max_chars + 1);
                    let slice = std::slice::from_raw_parts(ptr, max_units);
                    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                    result = Some(String::from_utf16_lossy(&slice[..len]));
                    GlobalUnlock(handle);
                }
            }
            CloseClipboard();
            result
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win {
    pub fn clipboard_sequence_number() -> u32 {
        0
    }
    pub fn read_clipboard_text(_max_chars: usize) -> Option<String> {
        None
    }
    pub fn read_clipboard_drop_files() -> Vec<String> {
        Vec::new()
    }
}

/// Public helper: returns file/folder paths copied in Windows Explorer (`Ctrl+C`).
pub fn read_clipboard_drop_files() -> Vec<String> {
    win::read_clipboard_drop_files()
}

const DOWNLOADABLE_EXTENSIONS: &[&str] = &[
    "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "iso", "cab", "exe", "msi", "dmg", "pkg",
    "deb", "rpm", "appimage", "apk", "msix", "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx",
    "epub", "mp4", "mkv", "webm", "avi", "mov", "flv", "wmv", "m4v", "mp3", "flac", "wav", "aac",
    "ogg", "m4a", "opus", "wma", "m3u8", "mpd", "torrent",
];

const MEDIA_HOSTS: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "vimeo.com",
    "twitch.tv",
    "tiktok.com",
    "dailymotion.com",
    "soundcloud.com",
];

/// Decides whether clipboard text is a single http(s) URL worth offering to download.
pub fn extract_download_url(text: &str) -> Option<ClipboardUrlEvent> {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_CLIPBOARD_CHARS
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let parsed = validate_url(trimmed).ok()?;

    let ext = parsed
        .path_segments()
        .and_then(|mut s| s.next_back())
        .and_then(|seg| seg.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();

    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let is_media_host = MEDIA_HOSTS
        .iter()
        .any(|h| host == *h || host.ends_with(&format!(".{}", h)));

    let downloadable = DOWNLOADABLE_EXTENSIONS.contains(&ext.as_str())
        || manifest_kind_from_url(trimmed).is_some()
        || (is_media_host && parsed.path().len() > 1);
    if !downloadable {
        return None;
    }

    let filename = extract_filename_from_url(&parsed)
        .unwrap_or_else(|| format!("{}.download", host.replace('.', "_")));
    Some(ClipboardUrlEvent {
        url: parsed.to_string(),
        filename,
    })
}

/// Returns `Some(url)` when clipboard text is a single valid `http(s)://` URL.
pub fn parse_clipboard_url(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_CLIPBOARD_CHARS
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    validate_url(trimmed).ok().map(|u| u.to_string())
}

/// Reads the system clipboard and returns a single valid `http(s)://` URL if present.
pub async fn get_clipboard_url() -> Result<Option<String>, String> {
    let raw = tokio::task::spawn_blocking(|| win::read_clipboard_text(MAX_CLIPBOARD_CHARS))
        .await
        .map_err(|e| format!("Clipboard task failed: {}", e))?;
    Ok(raw.and_then(|t| parse_clipboard_url(&t)))
}

/// Spawns the background clipboard watcher.
/// Uses Win32 `GetClipboardSequenceNumber()` (~50ns, zero `OpenClipboard` / zero `spawn_blocking`
/// / zero allocations when the clipboard hasn't changed, and zero work while `clipboard_watch` is off
/// or while the main window is closed in background tray mode).
pub fn start_clipboard_watcher(app: AppHandle, settings: Arc<RwLock<AppSettings>>) {
    tauri::async_runtime::spawn(async move {
        let mut last_seq: u32 = win::clipboard_sequence_number();
        let mut last_text: Option<String> = None;

        let mut tick = tokio::time::interval(Duration::from_millis(POLL_INTERVAL_MS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let watch_enabled = settings.read().await.clipboard_watch;
            if !watch_enabled || app.get_webview_window("main").is_none() {
                // Keep sequence synced cheaply without touching OpenClipboard
                last_seq = win::clipboard_sequence_number();
                continue;
            }
            let seq = win::clipboard_sequence_number();
            if seq == last_seq {
                continue;
            }
            last_seq = seq;

            let current =
                match tokio::task::spawn_blocking(|| win::read_clipboard_text(MAX_CLIPBOARD_CHARS))
                    .await
                {
                    Ok(c) => c,
                    Err(_) => continue,
                };
            let Some(text) = current else { continue };
            if last_text.as_deref() == Some(text.as_str()) {
                continue;
            }
            last_text = Some(text.clone());
            if let Some(evt) = extract_download_url(&text) {
                let _ = app.emit("clipboard-url-detected", evt);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_download_url_accepts_downloadable() {
        let e = extract_download_url("  https://example.com/files/setup.EXE?x=1\r\n").unwrap();
        assert_eq!(e.filename, "setup.EXE");
        assert!(e.url.starts_with("https://example.com/files/setup.EXE"));
        assert!(extract_download_url("https://cdn.example.com/a/index.m3u8").is_some());
        assert!(extract_download_url("https://www.youtube.com/watch?v=abc").is_some());
        assert!(extract_download_url("http://host/archive.tar.gz").is_some());
    }

    #[test]
    fn test_extract_download_url_rejects_noise() {
        assert!(extract_download_url("hello world").is_none());
        assert!(extract_download_url("https://example.com/").is_none());
        assert!(extract_download_url("https://example.com/page.html").is_none());
        assert!(extract_download_url("ftp://example.com/a.zip").is_none());
        assert!(extract_download_url("file:///C:/a.zip").is_none());
        assert!(extract_download_url("https://example.com/a.zip https://x.com/b.zip").is_none());
        assert!(extract_download_url("--exec=calc https://a.com/a.zip").is_none());
        let long = format!("https://example.com/{}.zip", "a".repeat(3000));
        assert!(extract_download_url(&long).is_none());
        assert!(extract_download_url("").is_none());
    }

    #[test]
    fn test_parse_clipboard_url() {
        assert_eq!(
            parse_clipboard_url("  https://example.com/file?id=42\r\n"),
            Some("https://example.com/file?id=42".to_string())
        );
        assert_eq!(parse_clipboard_url("ftp://example.com/a.zip"), None);
        assert_eq!(parse_clipboard_url("not a url"), None);
        assert_eq!(
            parse_clipboard_url("https://a.com https://b.com"),
            None
        );
    }
}
