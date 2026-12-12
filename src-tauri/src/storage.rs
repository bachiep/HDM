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
