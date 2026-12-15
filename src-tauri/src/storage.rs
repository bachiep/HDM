use crate::models::{generate_ws_token, AppSettings, DownloadItem};
use std::fs;
use std::path::{Path, PathBuf};

/// Returns the application data directory: `%APPDATA%/HDM` on Windows,
/// or standard config/data dir on other platforms.
pub fn app_data_dir() -> PathBuf {
    let base = dirs::config_dir()
        .or_else(dirs::data_dir)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("HDM")
}

pub fn settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

pub fn state_path() -> PathBuf {
    app_data_dir().join("state.json")
}

/// Atomically write bytes to `path` by writing to a sibling `.tmp` file first,
/// flushing/syncing, and renaming into place.
fn atomic_write(path: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory {:?}: {}", parent, e))?;
    }

    let tmp_name = format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("hdm"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);

    {
        use std::io::Write;
        let mut file = fs::File::create(&tmp_path)
            .map_err(|e| format!("Failed to create temp file {:?}: {}", tmp_path, e))?;
        file.write_all(content)
            .map_err(|e| format!("Failed to write temp file {:?}: {}", tmp_path, e))?;
        file.sync_all()
            .map_err(|e| format!("Failed to sync temp file {:?}: {}", tmp_path, e))?;
    }

    // On Windows, `fs::rename` fails if the destination already exists on older APIs,
    // though std::fs::rename uses MoveFileExW(MOVEFILE_REPLACE_EXISTING) on modern Rust.
    // Still handle fallback gracefully if rename fails due to transient lock.
    if let Err(rename_err) = fs::rename(&tmp_path, path) {
        if path.exists() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp_path, path).map_err(|e| {
                let _ = fs::remove_file(&tmp_path);
                format!(
                    "Failed to replace {:?} (initial: {}): {}",
                    path, rename_err, e
                )
            })?;
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed to rename {:?} to {:?}: {}", tmp_path, path, rename_err));
        }
    }

    Ok(())
}

pub fn load_settings() -> AppSettings {
    let path = settings_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut parsed) = serde_json::from_str::<AppSettings>(&raw) {
            if parsed.ws_token.trim().is_empty() {
                parsed.ws_token = generate_ws_token();
                let _ = save_settings(&parsed);
            }
            if parsed.ws_port == 0 {
                parsed.ws_port = 45890;
            }
            if parsed.default_connections == 0 {
                parsed.default_connections = 8;
            }
            if parsed.max_concurrent_downloads == 0 {
                parsed.max_concurrent_downloads = 3;
            }
            return parsed;
        }
    }

    let defaults = AppSettings::default();
    let _ = save_settings(&defaults);
    defaults
}

pub fn save_settings(settings: &AppSettings) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(settings)
        .map_err(|e| format!("Failed to serialize settings: {}", e))?;
    atomic_write(&settings_path(), &json)
}

pub fn load_downloads() -> Vec<DownloadItem> {
    let path = state_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut items) = serde_json::from_str::<Vec<DownloadItem>>(&raw) {
            // Any download that was mid-flight when the app exited becomes paused so it can resume cleanly.
            for item in &mut items {
                if item.status == "downloading" || item.status == "verifying" {
                    item.status = "paused".to_string();
                    item.speed_bytes_per_sec = 0;
                    item.eta_seconds = None;
                    item.status_detail = None;
                    for chunk in &mut item.chunks {
                        if chunk.status == "active" {
                            chunk.status = "pending".to_string();
                        }
                    }
                }
            }
            return items;
        }
    }
    Vec::new()
}

pub fn save_downloads(downloads: &[DownloadItem]) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(downloads)
        .map_err(|e| format!("Failed to serialize downloads state: {}", e))?;
    atomic_write(&state_path(), &json)
}

#[cfg(test)]
mod tests {
    use crate::models::{AppSettings, IncomingBrowserDownload, ProbeUrlResult};

    #[test]
    fn test_legacy_settings_json_deserializes_with_defaults() {
        let legacy_json = r#"{
            "defaultSaveDir": "C:\\Downloads",
            "maxConcurrentDownloads": 3,
            "defaultConnections": 8,
            "speedLimitKbps": 0,
            "language": "vi",
            "theme": "light",
            "autoCategorize": true,
            "clipboardWatch": true,
            "wsPort": 45890,
            "wsToken": "abc123"
        }"#;
        let parsed: AppSettings = serde_json::from_str(legacy_json).unwrap();
        assert!(!parsed.close_progress_on_complete);
        assert!(parsed.launch_on_startup);
        assert_eq!(parsed.ws_port, 45890);
    }

    #[test]
    fn test_incoming_browser_download_and_probe_serde() {
        let json_in = r#"{
            "url": "https://example.com/archive.zip",
            "filename": "archive.zip",
            "headers": { "Cookie": "a=b" },
            "isMedia": false,
            "fileSize": 1048576,
            "contentType": "application/zip",
            "referer": "https://example.com/"
        }"#;
        let incoming: IncomingBrowserDownload = serde_json::from_str(json_in).unwrap();
        assert_eq!(incoming.file_size, Some(1_048_576));
        assert_eq!(incoming.content_type.as_deref(), Some("application/zip"));
        assert_eq!(incoming.referer.as_deref(), Some("https://example.com/"));

        let legacy_incoming: IncomingBrowserDownload =
            serde_json::from_str(r#"{"url":"https://example.com/a.bin","filename":null,"headers":null,"isMedia":false}"#)
                .unwrap();
        assert_eq!(legacy_incoming.file_size, None);
        assert_eq!(legacy_incoming.content_type, None);
        assert_eq!(legacy_incoming.referer, None);

        let probe = ProbeUrlResult {
            url: "https://example.com/a.zip".to_string(),
            filename: "a.zip".to_string(),
            total_size: None,
            resumable: false,
            category: "Archives".to_string(),
            is_html_warning: true,
        };
        let serialized = serde_json::to_string(&probe).unwrap();
        assert!(serialized.contains("\"isHtmlWarning\":true"));
    }
}
