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
    /// True when downloaded natively as HLS/DASH segments (chunk 0 tracks segment progress).
    #[serde(default)]
    pub segmented: bool,
    /// Per-download speed cap in KB/s (`None` = follow only the global limit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_limit_kbps: Option<u64>,
    /// Resolved direct media stream URL (e.g. googlevideo.com) while `url` keeps the page URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_format_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle_lang: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim_start: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim_end: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embed_metadata: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embed_thumbnail: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sponsorblock: Option<bool>,
    #[serde(default = "default_queue_name")]
    pub queue_name: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub retry_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_detail: Option<String>,
    /// Set while the "Download File Info" dialog is still open: the download already runs in the
    /// background (IDM "start download immediately while showing the dialog") but stays hidden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefetch_prompt: Option<String>,
    /// Destination chosen in the dialog; the staging file is moved here when the download finishes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_path: Option<String>,
}

fn default_queue_name() -> String {
    "main".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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
    #[serde(default)]
    pub start_paused: Option<bool>,
    #[serde(default)]
    pub media_format_id: Option<String>,
    #[serde(default)]
    pub audio_only: Option<bool>,
    #[serde(default)]
    pub audio_format: Option<String>,
    #[serde(default)]
    pub subtitle_lang: Option<String>,
    #[serde(default)]
    pub trim_start: Option<String>,
    #[serde(default)]
    pub trim_end: Option<String>,
    #[serde(default)]
    pub cookie_source: Option<String>,
    #[serde(default)]
    pub queue_name: Option<String>,
    #[serde(default)]
    pub auth_username: Option<String>,
    #[serde(default)]
    pub auth_password: Option<String>,
    #[serde(default)]
    pub embed_metadata: Option<bool>,
    #[serde(default)]
    pub embed_thumbnail: Option<bool>,
    #[serde(default)]
    pub sponsorblock: Option<bool>,
    /// Adopt the background download started when the confirm dialog for this prompt opened.
    #[serde(default)]
    pub prefetch_prompt_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeUrlResult {
    pub url: String,
    pub filename: String,
    pub total_size: Option<u64>,
    pub resumable: bool,
    pub category: String,
    #[serde(default)]
    pub is_html_warning: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomingBrowserDownload {
    pub url: String,
    pub filename: Option<String>,
    pub headers: Option<HashMap<String, String>>,
    pub is_media: bool,
    #[serde(default)]
    pub file_size: Option<u64>,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub referer: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_start_time")]
    pub start_time: String,
    #[serde(default = "default_stop_time")]
    pub stop_time: String,
    /// "notify" | "none" | "sleep" | "shutdown"
    #[serde(default = "default_on_complete")]
    pub on_complete: String,
}

fn default_start_time() -> String {
    "01:00".to_string()
}

fn default_stop_time() -> String {
    "07:00".to_string()
}

fn default_on_complete() -> String {
    "notify".to_string()
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            start_time: default_start_time(),
            stop_time: default_stop_time(),
            on_complete: default_on_complete(),
        }
    }
}

fn default_false() -> bool {
    false
}

fn default_true() -> bool {
    true
}

fn default_max_retries() -> u32 {
    5
}

fn default_retry_delay_secs() -> u64 {
    3
}

fn default_duplicate_policy() -> String {
    "rename".to_string()
}

/// IDM-style download queue: each queue has its own "files at the same time" limit
/// and optional periodic synchronization (`ETag` / `Last-Modified` / `Content-Length` check).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QueueConfig {
    pub name: String,
    /// Files downloaded at the same time from this queue (0 = follow the global limit).
    #[serde(default)]
    pub max_concurrent: u8,
    /// When true, HDM periodically checks completed items in this queue for server changes.
    #[serde(default)]
    pub sync_enabled: bool,
    /// Interval in minutes for periodic synchronization (minimum 1 when enabled).
    #[serde(default)]
    pub sync_interval_mins: u32,
}

pub fn default_queues() -> Vec<QueueConfig> {
    vec![
        QueueConfig {
            name: "main".to_string(),
            max_concurrent: 0,
            sync_enabled: false,
            sync_interval_mins: 60,
        },
        QueueConfig {
            name: "secondary".to_string(),
            max_concurrent: 1,
            sync_enabled: false,
            sync_interval_mins: 60,
        },
    ]
}

fn default_quota_mb() -> u64 {
    1024
}

fn default_quota_hours() -> u32 {
    1
}

/// IDM "Download limits": download at most `megabytes` every `hours`, then resume automatically.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuotaConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_quota_mb")]
    pub megabytes: u64,
    #[serde(default = "default_quota_hours")]
    pub hours: u32,
}

impl Default for QuotaConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            megabytes: default_quota_mb(),
            hours: default_quota_hours(),
        }
    }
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
    #[serde(default)]
    pub scheduler: SchedulerConfig,
    #[serde(default = "default_false")]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub cookie_source: String,
    #[serde(default)]
    pub ffmpeg_path: String,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default = "default_retry_delay_secs")]
    pub retry_delay_secs: u64,
    #[serde(default = "default_duplicate_policy")]
    pub duplicate_policy: String,
    #[serde(default)]
    pub proxy_url: String,
    #[serde(default)]
    pub custom_user_agent: String,
    #[serde(default = "default_true")]
    pub embed_metadata: bool,
    #[serde(default = "default_true")]
    pub embed_thumbnail: bool,
    #[serde(default)]
    pub sponsorblock: bool,
    #[serde(default = "default_false")]
    pub close_progress_on_complete: bool,
    #[serde(default = "default_false")]
    pub open_file_on_complete: bool,
    #[serde(default = "default_true")]
    pub launch_on_startup: bool,
    #[serde(default = "default_true")]
    pub preserve_server_timestamp: bool,
    #[serde(default = "default_false")]
    pub scan_with_defender: bool,
    #[serde(default)]
    pub category_dirs: HashMap<String, String>,
    /// IDM: "Start download immediately while showing Download File Info dialog".
    #[serde(default = "default_true")]
    pub prestart_while_confirm: bool,
    #[serde(default = "default_queues")]
    pub queues: Vec<QueueConfig>,
    /// IDM Options -> Connection -> exceptions: max connections per server (`host` or `*.domain`).
    #[serde(default)]
    pub host_connection_limits: HashMap<String, u8>,
    /// Limits HDM learned automatically when a server refused extra connections.
    #[serde(default)]
    pub learned_host_limits: HashMap<String, u8>,
    #[serde(default)]
    pub quota: QuotaConfig,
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
            language: "vi".to_string(),
            theme: "light".to_string(),
            auto_categorize: true,
            clipboard_watch: true,
            ws_port: 45890,
            ws_token: generate_ws_token(),
            scheduler: SchedulerConfig::default(),
            minimize_to_tray: false,
            cookie_source: String::new(),
            ffmpeg_path: String::new(),
            max_retries: default_max_retries(),
            retry_delay_secs: default_retry_delay_secs(),
            duplicate_policy: default_duplicate_policy(),
            proxy_url: String::new(),
            custom_user_agent: String::new(),
            embed_metadata: true,
            embed_thumbnail: true,
            sponsorblock: false,
            close_progress_on_complete: false,
            open_file_on_complete: false,
            launch_on_startup: true,
            preserve_server_timestamp: true,
            scan_with_defender: false,
            category_dirs: HashMap::new(),
            prestart_while_confirm: true,
            queues: default_queues(),
            host_connection_limits: HashMap::new(),
            learned_host_limits: HashMap::new(),
            quota: QuotaConfig::default(),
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolCapabilities {
    pub ytdlp_available: bool,
    pub ffmpeg_available: bool,
    pub explorer_menu_enabled: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrabberRequest {
    pub url: String,
    #[serde(default = "default_grabber_depth")]
    pub depth: u8,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default = "default_grabber_max_items")]
    pub max_items: usize,
    #[serde(default)]
    pub include_pattern: Option<String>,
    #[serde(default)]
    pub exclude_pattern: Option<String>,
    #[serde(default)]
    pub same_host_only: Option<bool>,
}

fn default_grabber_depth() -> u8 {
    1
}

fn default_grabber_max_items() -> usize {
    200
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrabbedResource {
    pub url: String,
    pub filename: String,
    pub resource_type: String,
    pub extension: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshUrlRequest {
    pub id: String,
    pub new_url: String,
    #[serde(default)]
    pub headers: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardUrlEvent {
    pub url: String,
    pub filename: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaFormatOption {
    pub format_id: String,
    pub label: String,
    pub resolution: String,
    pub ext: String,
    pub filesize: Option<u64>,
    pub audio_only: bool,
    pub needs_ffmpeg: bool,
    pub has_direct_url: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaSubtitleOption {
    pub lang: String,
    pub label: String,
    pub auto_generated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaProbeResult {
    pub title: String,
    pub uploader: Option<String>,
    pub duration_secs: Option<u64>,
    pub thumbnail: Option<String>,
    pub is_playlist: bool,
    pub playlist_count: Option<u64>,
    pub formats: Vec<MediaFormatOption>,
    pub subtitles: Vec<MediaSubtitleOption>,
    pub ffmpeg_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistEntry {
    pub index: usize,
    pub title: String,
    pub url: String,
    pub duration_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaToolsStatus {
    pub ytdlp_available: bool,
    pub ytdlp_version: Option<String>,
    pub ffmpeg_available: bool,
    pub ffmpeg_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaToolProgress {
    pub percent: Option<f64>,
    pub out_time_secs: f64,
    pub speed: Option<String>,
    pub label: String,
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ZipPreviewEntry {
    pub name: String,
    pub packed_size: u64,
    pub uncompressed_size: u64,
    pub modified: Option<String>,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ZipPreviewResult {
    pub total_entries: usize,
    pub total_unpacked_size: u64,
    pub entries: Vec<ZipPreviewEntry>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BatchLinkEntry {
    pub url: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct IncomingBatchLinks {
    #[serde(default)]
    pub page_url: Option<String>,
    #[serde(default)]
    pub page_title: Option<String>,
    pub links: Vec<BatchLinkEntry>,
    #[serde(default)]
    pub headers: Option<HashMap<String, String>>,
}
