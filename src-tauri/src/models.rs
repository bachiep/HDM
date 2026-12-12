use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChunkProgress {
    pub id: u8,
    pub start: u64,
    pub end: u64,
    pub downloaded: u64,
    /// "pending" | "active" | "done" | "error"
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    pub id: String,
    pub url: String,
    pub filename: String,
    pub save_path: String,
    pub category: String,
    /// "queued" | "downloading" | "paused" | "completed" | "error" | "verifying"
    pub status: String,
    pub total_size: Option<u64>,
    pub downloaded_size: u64,
    pub speed_bytes_per_sec: u64,
    pub eta_seconds: Option<u64>,
    pub connections: u8,
    pub resumable: bool,
    pub is_media: bool,
    pub chunks: Vec<ChunkProgress>,
    pub expected_hash: Option<String>,
    pub sha256: Option<String>,
    pub md5: Option<String>,
    pub hash_matched: Option<bool>,
    pub error: Option<String>,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddDownloadRequest {
    pub url: String,
    pub filename: Option<String>,
    pub save_dir: Option<String>,
    pub connections: Option<u8>,
    pub category: Option<String>,
    pub expected_hash: Option<String>,
    pub use_ytdlp: Option<bool>,
    pub headers: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub default_save_dir: String,
    pub max_concurrent_downloads: u8,
    pub default_connections: u8,
    pub speed_limit_kbps: u64,
    pub language: String,
    pub theme: String,
    pub auto_categorize: bool,
    pub clipboard_watch: bool,
    pub ws_port: u16,
    pub ws_token: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        let default_dir = dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .to_string_lossy()
            .to_string();

        Self {
            default_save_dir: default_dir,
            max_concurrent_downloads: 3,
            default_connections: 8,
            speed_limit_kbps: 0,
            language: "en".to_string(),
            theme: "dark".to_string(),
            auto_categorize: true,
            clipboard_watch: true,
            ws_port: 45890,
            ws_token: generate_ws_token(),
        }
    }
}

pub fn generate_ws_token() -> String {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    format!("{}{}", a.simple(), b.simple())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HashResult {
    pub sha256: String,
    pub md5: String,
    pub matched: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BridgeStatus {
    pub port: u16,
    pub token: String,
    pub connected_clients: usize,
}
