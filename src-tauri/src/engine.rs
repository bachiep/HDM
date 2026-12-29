use crate::gdrive;
use crate::hasher;
use crate::media_parser::{self, ManifestKind};
use crate::models::{
    AddDownloadRequest, AppSettings, ChunkProgress, DownloadItem, HashResult, ProbeUrlResult,
    RefreshUrlRequest, SchedulerConfig,
};
use crate::storage;
use crate::ytdlp::{self, YtdlpOutcome};
use chrono::Utc;
use futures_util::StreamExt;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH,
    CONTENT_RANGE, CONTENT_TYPE, LAST_MODIFIED, RANGE,
};
use reqwest::Client;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncSeekExt, AsyncWriteExt, BufWriter};
use tokio::sync::{watch, Mutex, RwLock};
use url::Url;
use uuid::Uuid;

const MIN_CHUNK_SIZE: u64 = 256 * 1024; // 256 KiB minimum per chunk
const MIN_STEAL_REMAINING: u64 = 512 * 1024; // 512 KiB minimum remaining bytes to split/steal
const MAX_DYNAMIC_CHUNKS: u8 = 64;
const CHUNK_WRITE_BUF_BYTES: usize = 256 * 1024; // 256 KiB disk write buffer per worker
const MAX_CONNECTIONS: u8 = 32;
const CHUNK_RETRY_LIMIT: u8 = 3;
/// A connection that delivers no bytes for this long is treated as dead and reconnected (IDM-style).
#[cfg(not(test))]
const STALL_TIMEOUT: Duration = Duration::from_secs(25);
#[cfg(test)]
const STALL_TIMEOUT: Duration = Duration::from_secs(2);
/// Max wait for response headers on a (re)connect before retrying.
const RESPONSE_HEADER_TIMEOUT: Duration = Duration::from_secs(30);
/// Batch per-connection progress into the shared download list (avoids global lock per packet).
const PROGRESS_FLUSH_BYTES: u64 = 1024 * 1024;
const PROGRESS_FLUSH_INTERVAL: Duration = Duration::from_millis(200);
/// Probe results are reused between the confirm dialog and the engine start.
const PROBE_CACHE_TTL: Duration = Duration::from_secs(90);
/// Recovery rounds for multi-connection downloads; stops early when a round makes no progress.
const MAX_RECOVERY_ROUNDS: u32 = 4;

/// Shared dynamic segmentation state (IDM-style work-stealing) for one active multi-chunk download.
struct StealBoard {
    /// chunk_id -> mutable end offset (inclusive)
    ends: std::sync::Mutex<HashMap<u8, Arc<AtomicU64>>>,
    next_id: AtomicU8,
    /// Extra connections the server refused (503/429 before any byte) -> learned per-host limit.
    rejected: AtomicU8,
}

impl StealBoard {
    fn from_chunks(chunks: &[ChunkProgress]) -> Arc<Self> {
        let mut map = HashMap::new();
        let mut max_id = 0u8;
        for c in chunks {
            map.insert(c.id, Arc::new(AtomicU64::new(c.end)));
            if c.id >= max_id {
                max_id = c.id.saturating_add(1);
            }
        }
        Arc::new(Self {
            ends: std::sync::Mutex::new(map),
            next_id: AtomicU8::new(max_id),
            rejected: AtomicU8::new(0),
        })
    }

    fn end_handle(&self, chunk_id: u8) -> Option<Arc<AtomicU64>> {
        self.ends.lock().unwrap().get(&chunk_id).cloned()
    }

    fn register(&self, chunk_id: u8, end: u64) -> Arc<AtomicU64> {
        let h = Arc::new(AtomicU64::new(end));
        self.ends.lock().unwrap().insert(chunk_id, Arc::clone(&h));
        h
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSignal {
    Run,
    Pause,
    Cancel,
}

#[derive(Debug, Clone)]
struct ProbeInfo {
    total_size: Option<u64>,
    resumable: bool,
    filename: Option<String>,
    manifest: Option<ManifestKind>,
    content_type: Option<String>,
    final_url: Option<String>,
    last_modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy)]
struct AdaptivePhase {
    base_offset: u64,
    combined_total: Option<u64>,
    other_track_estimate: Option<u64>,
}

const NON_HTML_DOWNLOAD_EXTS: &[&str] = &[
    "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "iso", "img", "cab", "exe", "msi",
    "dmg", "pkg", "deb", "rpm", "appimage", "apk", "msix", "pdf", "doc", "docx", "xls", "xlsx",
    "ppt", "pptx", "epub", "mp4", "mkv", "webm", "avi", "mov", "mp3", "flac", "wav", "torrent",
    "bin",
];

const LOGIN_REDIRECT_MARKERS: &[&str] = &[
    "/login",
    "/signin",
    "/auth",
    "/sso",
    "/oauth",
    "/saml",
    "/cas/login",
    "accounts.google.com",
    "login.microsoftonline.com",
];

fn has_non_html_download_extension(raw: &str) -> bool {
    let ext = Path::new(raw)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    NON_HTML_DOWNLOAD_EXTS.contains(&ext.as_str())
}

/// Detects HTML login-page / error-page traps when probing an expected binary/media download.
pub fn detect_html_warning(
    request_url: &str,
    final_url: Option<&str>,
    filename: Option<&str>,
    content_type: Option<&str>,
) -> bool {
    let Some(ct) = content_type.map(|s| s.to_ascii_lowercase()) else {
        return false;
    };
    let is_html = ct.contains("text/html") || ct.contains("application/xhtml+xml");
    if !is_html {
        return false;
    }

    let filename_has_ext = filename.is_some_and(has_non_html_download_extension);
    let url_has_ext = Url::parse(request_url)
        .ok()
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.rfind(|seg| !seg.is_empty()))
                .map(has_non_html_download_extension)
        })
        .unwrap_or(false);

    let login_redirect = final_url.is_some_and(|fu| {
        let fu_trim = fu.trim();
        if fu_trim.eq_ignore_ascii_case(request_url.trim()) {
            return false;
        }
        let fu_lc = fu_trim.to_ascii_lowercase();
        LOGIN_REDIRECT_MARKERS.iter().any(|m| fu_lc.contains(m))
    });

    filename_has_ext || url_has_ext || login_redirect
}

/// Selects the desired output filename when falling back to `yt-dlp`, ensuring `.hdm_<id>_*`
/// adaptive temp filenames never leak as the yt-dlp target filename.
pub(crate) fn select_ytdlp_fallback_name(save_path: &Path, item_filename: &str) -> Option<String> {
    let from_path = save_path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|n| !n.is_empty() && *n != "media_download.mp4" && !n.starts_with(".hdm_"))
        .map(String::from);
    if from_path.is_some() {
        return from_path;
    }
    let trimmed = item_filename.trim();
    if !trimmed.is_empty() && trimmed != "media_download.mp4" && !trimmed.starts_with(".hdm_") {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn normalize_ip(ip: std::net::IpAddr) -> std::net::IpAddr {
    match ip {
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                std::net::IpAddr::V4(v4)
            } else {
                std::net::IpAddr::V6(v6)
            }
        }
        v4 => v4,
    }
}

fn parse_url_ip(url: &Url) -> Option<std::net::IpAddr> {
    let host = url.host_str()?;
    let trimmed = host.trim_start_matches('[').trim_end_matches(']');
    trimmed.parse::<std::net::IpAddr>().ok().map(normalize_ip)
}

/// Returns true for cloud metadata / link-local / unspecified / broadcast addresses
/// (`169.254.0.0/16`, `0.0.0.0/8`, `fe80::/10`, `::`, `metadata.google.internal`) which must
/// NEVER be fetched by HDM from any context.
pub fn is_link_local_or_unspecified_url(url: &Url) -> bool {
    if let Some(host) = url.host_str() {
        let h = host.trim_end_matches('.').to_ascii_lowercase();
        if h == "metadata.google.internal" || h == "metadata" {
            return true;
        }
    }
    if let Some(ip) = parse_url_ip(url) {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_unspecified()
                    || v4.is_link_local()
                    || v4.is_broadcast()
                    || v4.octets()[0] == 0
            }
            std::net::IpAddr::V6(v6) => {
                v6.is_unspecified() || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
    }
    false
}

/// Returns true for loopback, RFC1918 private LAN, CGNAT, ULA, or link-local/metadata hosts.
/// Used to enforce cross-boundary SSRF protection (public URLs may never redirect to or reference
/// internal/private network addresses).
pub fn is_internal_or_private_url(url: &Url) -> bool {
    if is_link_local_or_unspecified_url(url) {
        return true;
    }
    if let Some(host) = url.host_str() {
        let h = host.trim_end_matches('.').to_ascii_lowercase();
        if h == "localhost" || h.ends_with(".localhost") {
            return true;
        }
    }
    if let Some(ip) = parse_url_ip(url) {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                let [a, b, _, _] = v4.octets();
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || (a == 100 && (64..=127).contains(&b))
            }
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
    }
    false
}

/// Strips sensitive authentication & session headers (`Cookie`, `Cookie2`, `Authorization`,
/// `Proxy-Authorization`) so credentials are never written in cleartext to `state.json`.
pub fn scrub_sensitive_headers(hdrs: &mut HashMap<String, String>) {
    hdrs.retain(|k, _| {
        !matches!(
            k.trim().to_ascii_lowercase().as_str(),
            "authorization" | "proxy-authorization" | "cookie" | "cookie2"
        )
    });
}

const SHARED_HOSTING_SUFFIXES: &[&str] = &[
    "github.io",
    "githubusercontent.com",
    "pages.dev",
    "workers.dev",
    "vercel.app",
    "netlify.app",
    "onrender.com",
    "web.app",
    "firebaseapp.com",
    "fly.dev",
    "railway.app",
    "r2.dev",
    "cloudfront.net",
    "amazonaws.com",
    "azurewebsites.net",
    "blogspot.com",
];

const CCTLD_SECOND_LEVELS: &[&str] = &[
    "com", "co", "net", "org", "edu", "gov", "ac", "mil", "or", "ne", "go",
];

/// Computes the registrable domain (eTLD+1) while respecting multi-label ccTLDs
/// (`.edu.vn`, `.com.vn`, `.co.uk`, `.co.jp`, ...) and multi-tenant shared hosting suffixes
/// (`github.io`, `workers.dev`, `pages.dev`, `vercel.app`, `r2.dev`, ...).
pub fn registrable_domain(url: &Url) -> Option<String> {
    if let Some(ip) = parse_url_ip(url) {
        return Some(ip.to_string());
    }
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let parts: Vec<&str> = host.split('.').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 2 {
        return Some(host);
    }
    let last_two = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
    if SHARED_HOSTING_SUFFIXES.contains(&last_two.as_str()) {
        return Some(format!(
            "{}.{}",
            parts[parts.len() - 3],
            last_two
        ));
    }
    let tld = parts[parts.len() - 1];
    let sld = parts[parts.len() - 2];
    if tld.len() == 2
        && tld.bytes().all(|b| b.is_ascii_alphabetic())
        && CCTLD_SECOND_LEVELS.contains(&sld)
    {
        return Some(format!(
            "{}.{}.{}",
            parts[parts.len() - 3],
            sld,
            tld
        ));
    }
    Some(last_two)
}

/// Returns true only when two URLs belong to the same registrable domain (or identical IP).
pub fn shares_same_registrable_domain(a: &Url, b: &Url) -> bool {
    if parse_url_ip(a).is_some() || parse_url_ip(b).is_some() {
        return parse_url_ip(a) == parse_url_ip(b);
    }
    match (registrable_domain(a), registrable_domain(b)) {
        (Some(da), Some(db)) => da == db,
        _ => false,
    }
}

/// Validates a sub-resource URL (such as an HLS master variant playlist or media segment)
/// against scheme, cloud-metadata/link-local, and cross-boundary SSRF rules.
pub fn validate_subresource_url(origin: &Url, target: &Url) -> Result<(), String> {
    if target.scheme() != "http" && target.scheme() != "https" {
        return Err(format!(
            "Blocked sub-resource with non-HTTP(S) scheme '{}'",
            target.scheme()
        ));
    }
    if is_link_local_or_unspecified_url(target) {
        return Err("Blocked sub-resource targeting cloud metadata or link-local address".to_string());
    }
    if !is_internal_or_private_url(origin) && is_internal_or_private_url(target) {
        return Err(
            "Blocked cross-boundary SSRF from public manifest to internal/private address"
                .to_string(),
        );
    }
    Ok(())
}

/// Clones `headers` and strips sensitive credentials (`Cookie`, `Cookie2`, `Authorization`,
/// `Proxy-Authorization`) whenever `target` does not share `origin`'s registrable domain.
pub fn sanitize_header_map_for_target(
    origin: &Url,
    target: &Url,
    headers: &HeaderMap,
) -> HeaderMap {
    let mut out = headers.clone();
    if !shares_same_registrable_domain(origin, target) {
        out.remove("cookie");
        out.remove("cookie2");
        out.remove(reqwest::header::AUTHORIZATION);
        out.remove(reqwest::header::PROXY_AUTHORIZATION);
    }
    out
}

/// Stamps Windows NTFS Mark-of-the-Web (`:Zone.Identifier`, `ZoneId=3`) on completed files
/// downloaded from external Internet URLs so Windows Defender SmartScreen and Office
/// Protected View remain active (matching Edge, Chrome, and IDM).
pub fn apply_mark_of_the_web(path: &Path, source_url: &str) {
    #[cfg(target_os = "windows")]
    {
        let Ok(parsed) = Url::parse(source_url.trim()) else {
            return;
        };
        if (parsed.scheme() != "http" && parsed.scheme() != "https")
            || is_internal_or_private_url(&parsed)
        {
            return;
        }
        if !path.is_file() {
            return;
        }
        let ads_path = format!("{}:Zone.Identifier", path.to_string_lossy());
        let _ = std::fs::write(&ads_path, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (path, source_url);
    }
}

pub fn parse_http_last_modified(raw: &str) -> Option<SystemTime> {
    chrono::DateTime::parse_from_rfc2822(raw.trim())
        .ok()
        .map(|dt| SystemTime::from(dt.with_timezone(&Utc)))
}

pub fn apply_server_timestamp(path: &Path, mtime: SystemTime) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(mtime);
    }
}

pub async fn scan_file_with_defender(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let prog_files = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        let mpcmd = prog_files.join("Windows Defender").join("MpCmdRun.exe");
        if !mpcmd.is_file() {
            return Ok(());
        }
        let mut cmd = tokio::process::Command::new(mpcmd);
        cmd.args(["-Scan", "-ScanType", "3", "-File"])
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);

        if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
            if out.status.code() == Some(2) {
                return Err("Windows Defender detected a threat in this file".to_string());
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        Ok(())
    }
}

/// Redirect policy shared by every HDM HTTP client: max 10 hops, http(s) only,
/// never downgrades from https to http, blocks cloud metadata / link-local targets,
/// and blocks cross-boundary redirects from public hosts to loopback/private LAN hosts.
pub fn safe_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("Too many HTTP redirects (max 10)");
        }
        let next_scheme = attempt.url().scheme();
        if next_scheme != "http" && next_scheme != "https" {
            return attempt.error("Blocked redirect to non-HTTP(S) scheme");
        }
        if is_link_local_or_unspecified_url(attempt.url()) {
            return attempt.error("Blocked redirect to cloud metadata or link-local address");
        }
        if let Some(first) = attempt.previous().first() {
            if !is_internal_or_private_url(first) && is_internal_or_private_url(attempt.url()) {
                return attempt.error(
                    "Blocked cross-boundary SSRF redirect from public URL to internal/private address",
                );
            }
        }
        let downgraded = attempt
            .previous()
            .iter()
            .any(|prev| prev.scheme() == "https")
            && next_scheme == "http";
        if downgraded {
            return attempt.error("Blocked HTTPS to HTTP redirect downgrade");
        }
        attempt.follow()
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerEvent {
    /// "window-opened" | "window-closed" | "completed"
    pub kind: String,
    pub action: String,
}

pub fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let h: u32 = h.trim().parse().ok()?;
    let m: u32 = m.trim().parse().ok()?;
    if h < 24 && m < 60 {
        Some(h * 60 + m)
    } else {
        None
    }
}

/// True when `now_min` (minutes since midnight) lies in `[start, stop)`, wrapping past midnight.
pub fn minutes_in_window(now_min: u32, start: u32, stop: u32) -> bool {
    if start == stop {
        true
    } else if start < stop {
        now_min >= start && now_min < stop
    } else {
        now_min >= start || now_min < stop
    }
}

pub fn scheduler_allows_at(cfg: &SchedulerConfig, now_min: u32) -> bool {
    if !cfg.enabled {
        return true;
    }
    match (parse_hhmm(&cfg.start_time), parse_hhmm(&cfg.stop_time)) {
        (Some(s), Some(e)) => minutes_in_window(now_min, s, e),
        _ => true,
    }
}

pub fn scheduler_allows_now(cfg: &SchedulerConfig) -> bool {
    use chrono::Timelike;
    let now = chrono::Local::now();
    scheduler_allows_at(cfg, now.hour() * 60 + now.minute())
}

/// Program + args for a post-completion system action (`None` for "notify"/"none").
pub fn completion_command(action: &str) -> Option<(&'static str, Vec<&'static str>)> {
    match action {
        "shutdown" => Some(("shutdown", vec!["/s", "/t", "60"])),
        "sleep" => Some(("rundll32.exe", vec!["powrprof.dll,SetSuspendState", "0,1,0"])),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
fn run_completion_action(action: &str) {
    use std::os::windows::process::CommandExt;
    if let Some((prog, args)) = completion_command(action) {
        let _ = std::process::Command::new(prog)
            .args(args)
            .creation_flags(0x0800_0000)
            .spawn();
    }
}

#[cfg(not(target_os = "windows"))]
fn run_completion_action(_action: &str) {}

struct RateLimiterState {
    tokens: f64,
    last_refill: Instant,
}

/// Classic token bucket. The refill rate is supplied per call so the same bucket type serves
/// the live-reloadable global limit and per-download overrides.
pub struct TokenBucket {
    state: Mutex<RateLimiterState>,
}

impl TokenBucket {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(RateLimiterState {
                tokens: 0.0,
                last_refill: Instant::now(),
            }),
        }
    }

    pub async fn take(&self, bytes: usize, rate_bps: f64) {
        if rate_bps <= 0.0 || bytes == 0 {
            return;
        }
        let max_burst = rate_bps.max(65_536.0);

        let sleep_dur = {
            let mut st = self.state.lock().await;
            let now = Instant::now();
            let elapsed = now.duration_since(st.last_refill).as_secs_f64();
            st.last_refill = now;
            st.tokens = (st.tokens + elapsed * rate_bps).min(max_burst);
            st.tokens -= bytes as f64;

            if st.tokens < 0.0 {
                let wait_secs = (-st.tokens) / rate_bps;
                Some(Duration::from_secs_f64(wait_secs.min(2.0)))
            } else {
                None
            }
        };

        if let Some(dur) = sleep_dur {
            tokio::time::sleep(dur).await;
        }
    }
}

pub struct RateLimiter {
    settings: Arc<RwLock<AppSettings>>,
    bucket: TokenBucket,
}

impl RateLimiter {
    pub fn new(settings: Arc<RwLock<AppSettings>>) -> Self {
        Self {
            settings,
            bucket: TokenBucket::new(),
        }
    }

    pub async fn acquire(&self, bytes: usize) {
        let limit_kbps = self.settings.read().await.speed_limit_kbps;
        if limit_kbps == 0 || bytes == 0 {
            return;
        }
        self.bucket.take(bytes, (limit_kbps as f64) * 1024.0).await;
    }
}

/// Sliding window used for instantaneous transfer speed (not a cumulative average).
pub const SPEED_WINDOW: Duration = Duration::from_millis(1500);

/// Records `(now, bytes)` and returns bytes/sec over the last `window` of samples.
pub fn sliding_window_speed(
    samples: &mut VecDeque<(Instant, u64)>,
    now: Instant,
    bytes: u64,
    window: Duration,
) -> u64 {
    samples.push_back((now, bytes));
    while samples.len() > 2 && now.duration_since(samples[0].0) > window {
        samples.pop_front();
    }
    let (t0, b0) = samples[0];
    let (t1, b1) = *samples.back().unwrap_or(&(now, bytes));
    let dt = t1.duration_since(t0).as_secs_f64();
    if dt < 0.05 {
        return 0;
    }
    (b1.saturating_sub(b0) as f64 / dt).round() as u64
}

/// Smaller non-zero of two optional KB/s limits (0 / None mean "unlimited").
pub fn effective_limit_kbps(global: u64, per_item: Option<u64>) -> u64 {
    match (global, per_item.unwrap_or(0)) {
        (0, i) => i,
        (g, 0) => g,
        (g, i) => g.min(i),
    }
}

/// Strictly validates that a URL uses `http://` or `https://` with a valid host.
pub fn validate_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("Invalid URL: {}", e))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "Unsupported URL scheme '{}': only http and https are allowed",
                other
            ));
        }
    }
    if parsed.host_str().is_none() {
        return Err("URL must include a valid host".to_string());
    }
    if is_link_local_or_unspecified_url(&parsed) {
        return Err("Blocked cloud metadata / link-local / unspecified address".to_string());
    }
    Ok(parsed)
}

/// Strips ASCII/Unicode control characters and Unicode BiDi override/isolate
/// characters (CVE-style RLO `U+202E` spoofing) from untrusted display/file names.
pub fn strip_bidi_and_controls(raw: &str) -> String {
    raw.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{200E}'
                        | '\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{061C}'
                        | '\u{FEFF}'
                )
        })
        .collect()
}

/// Sanitizes a filename against path traversal (`..`, `/`, `\`), control chars,
/// BiDi override characters, Windows forbidden characters, and reserved device names.
pub fn sanitize_filename(raw: &str) -> String {
    // Take only the last path component across both `/` and `\` separators.
    let candidate = raw
        .trim()
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("");

    let mut cleaned: String = strip_bidi_and_controls(candidate)
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ => c,
        })
        .collect();

    // Trim leading/trailing dots and spaces first (handles "...", "..", ".")
    cleaned = cleaned.trim_matches(|c: char| c == ' ' || c == '.').to_string();

    // Prevent any lingering traversal dots
    while cleaned.contains("..") {
        cleaned = cleaned.replace("..", "_");
    }

    // Trim again after replacement
    cleaned = cleaned.trim_matches(|c: char| c == ' ' || c == '.').to_string();

    if cleaned.is_empty() || cleaned.chars().all(|c| c == '_') {
        return "download.bin".to_string();
    }

    // Guard against Windows reserved device names (e.g. CON, NUL, COM1, LPT1, CON.txt)
    let stem = cleaned.split('.').next().unwrap_or("");
    let is_reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        cleaned = format!("_{}", cleaned);
    }

    // Truncate overly long names while preserving file extension
    if cleaned.len() > 200 {
        if let Some(dot_idx) = cleaned.rfind('.') {
            let ext = &cleaned[dot_idx..];
            if ext.len() <= 20 {
                let max_base = 200 - ext.len();
                let mut base_end = max_base.min(dot_idx);
                while !cleaned.is_char_boundary(base_end) {
                    base_end -= 1;
                }
                cleaned = format!("{}{}", &cleaned[..base_end], ext);
            } else {
                let mut end = 200;
                while !cleaned.is_char_boundary(end) {
                    end -= 1;
                }
                cleaned.truncate(end);
            }
        } else {
            let mut end = 200;
            while !cleaned.is_char_boundary(end) {
                end -= 1;
            }
            cleaned.truncate(end);
        }
    }

    if cleaned.is_empty() {
        "download.bin".to_string()
    } else {
        cleaned
    }
}

pub fn normalize_category(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "videos" | "video" => "Videos".to_string(),
        "audio" | "music" => "Audio".to_string(),
        "documents" | "document" | "docs" => "Documents".to_string(),
        "archives" | "archive" => "Archives".to_string(),
        "programs" | "program" | "apps" => "Programs".to_string(),
        _ => "Other".to_string(),
    }
}

pub fn categorize_filename(filename: &str) -> String {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "flv" | "wmv" | "m4v" | "ts" | "m3u8" | "mpd" => {
            "Videos".to_string()
        }
        "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "opus" | "wma" => "Audio".to_string(),
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" | "epub"
        | "rtf" => "Documents".to_string(),
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" => {
            "Archives".to_string()
        }
        "exe" | "msi" | "dmg" | "pkg" | "deb" | "rpm" | "appimage" | "apk" | "msix" => {
            "Programs".to_string()
        }
        _ => "Other".to_string(),
    }
}

pub fn is_media_url(raw_url: &str) -> bool {
    ytdlp::is_ytdlp_url(raw_url)
}

/// Splits `total_size` bytes into up to `connections` contiguous inclusive byte ranges `[start, end]`.
pub fn split_chunks(total_size: u64, connections: u8) -> Vec<ChunkProgress> {
    if total_size == 0 {
        return Vec::new();
    }

    let req_conns = connections.clamp(1, MAX_CONNECTIONS) as u64;
    let max_useful = (total_size / MIN_CHUNK_SIZE).max(1);
    let count = req_conns.min(max_useful).min(total_size) as u8;

    let base_len = total_size / (count as u64);
    let remainder = total_size % (count as u64);

    let mut chunks = Vec::with_capacity(count as usize);
    let mut offset = 0u64;

    for i in 0..count {
        let extra = if (i as u64) < remainder { 1 } else { 0 };
        let len = base_len + extra;
        let start = offset;
        let end = offset + len - 1;
        chunks.push(ChunkProgress {
            id: i,
            start,
            end,
            downloaded: 0,
            status: "pending".to_string(),
        });
        offset = end + 1;
    }

    chunks
}

pub fn parse_content_disposition_filename(header_val: &str) -> Option<String> {
    // Handle RFC 5987 `filename*=UTF-8''...` first
    for part in header_val.split(';') {
        let trimmed = part.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("filename*=") {
            let val = &trimmed["filename*=".len()..].trim();
            let raw = if let Some(idx) = val.find("''") {
                &val[idx + 2..]
            } else {
                val
            };
            let decoded = percent_decode(raw.trim_matches('"'));
            if !decoded.trim().is_empty() {
                return Some(sanitize_filename(&decoded));
            }
        }
    }

    // Fallback to standard `filename="..."`
    for part in header_val.split(';') {
        let trimmed = part.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("filename=") {
            let val = trimmed["filename=".len()..].trim().trim_matches('"');
            if !val.is_empty() {
                return Some(sanitize_filename(val));
            }
        }
    }

    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn is_placeholder_filename(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "" | "download" | "download.bin" | "uc" | "file" | "export"
    )
}

pub fn synthesize_media_chunks(
    downloaded: u64,
    total: Option<u64>,
    connections: u8,
    finished: bool,
) -> Vec<ChunkProgress> {
    if downloaded == 0 && total.is_none() && !finished {
        return Vec::new();
    }
    let n = connections.clamp(1, 16) as u64;
    let eff_total = total.unwrap_or_else(|| downloaded.max(n)).max(n);
    let base_len = eff_total / n;
    let rem_len = eff_total % n;
    let per_dl = downloaded / n;
    let rem_dl = downloaded % n;

    let mut chunks = Vec::with_capacity(n as usize);
    let mut offset = 0u64;
    for i in 0..n {
        let slot_len = base_len + if i < rem_len { 1 } else { 0 };
        let start = offset;
        let end = offset.saturating_add(slot_len).saturating_sub(1);
        let raw_dl = if finished {
            slot_len
        } else {
            (per_dl + if i < rem_dl { 1 } else { 0 }).min(slot_len)
        };
        let status = if finished || (total.is_some() && raw_dl >= slot_len) {
            "done"
        } else {
            "active"
        };
        chunks.push(ChunkProgress {
            id: i as u8,
            start,
            end,
            downloaded: raw_dl,
            status: status.to_string(),
        });
        offset = end.saturating_add(1);
    }
    chunks
}

/// Repairs persisted `state.json` entries on startup:
/// 1. Any orphaned `"downloading"` / `"verifying"` item has no live worker -> transition to `"paused"`.
/// 2. Any interrupted `.hdm_<id>_*` adaptive temp `save_path` or YouTube item with stale `direct_url`
///    is restored to its clean target `.mp4` path with `is_media = true` and `connections = 8`.
/// 3. Any `"completed"` item with `0` bytes and missing/empty file on disk is marked `"error"`.
pub fn sanitize_loaded_downloads(items: &mut [DownloadItem]) -> bool {
    let mut changed = false;
    for item in items.iter_mut() {
        if item.status == "downloading" || item.status == "verifying" {
            item.status = "paused".to_string();
            item.speed_bytes_per_sec = 0;
            item.eta_seconds = None;
            item.status_detail = None;
            for c in &mut item.chunks {
                if c.status == "active" {
                    c.status = "pending".to_string();
                }
            }
            changed = true;
        }

        let is_yt = ytdlp::is_youtube_host(&item.url);
        let save_path_buf = PathBuf::from(&item.save_path);
        let has_hdm_temp_name = save_path_buf
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(".hdm_"));

        if has_hdm_temp_name {
            if let Ok(meta) = std::fs::metadata(&save_path_buf) {
                if meta.is_file() && meta.len() == 0 {
                    let _ = std::fs::remove_file(&save_path_buf);
                }
            }
            let parent = save_path_buf
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            let clean_name = sanitize_filename(&item.filename);
            item.save_path = parent.join(&clean_name).to_string_lossy().to_string();
            item.is_media = true;
            item.direct_url = None;
            item.chunks.clear();
            item.downloaded_size = 0;
            item.status_detail = None;
            changed = true;
        }

        if is_yt && item.status != "completed" {
            if !item.is_media {
                item.is_media = true;
                changed = true;
            }
            if !item.resumable {
                item.resumable = true;
                changed = true;
            }
            if item.connections <= 1 {
                item.connections = 8;
                changed = true;
            }
            if item.direct_url.is_some() {
                item.direct_url = None;
                changed = true;
            }
        }

        if item.status == "completed" && item.downloaded_size == 0 {
            let file_ok = std::fs::metadata(&item.save_path)
                .map(|m| m.is_file() && m.len() > 0)
                .unwrap_or(false);
            if !file_ok {
                item.status = "error".to_string();
                item.error = Some("Download file is empty (0 bytes)".to_string());
                changed = true;
            }
        }
    }
    changed
}

pub fn extract_filename_from_url(url: &Url) -> Option<String> {
    for (k, v) in url.query_pairs() {
        if k.eq_ignore_ascii_case("response-content-disposition")
            || k.eq_ignore_ascii_case("rscd")
        {
            if let Some(name) = parse_content_disposition_filename(&v) {
                if !name.is_empty() && name != "download.bin" {
                    return Some(name);
                }
            }
        } else if k.eq_ignore_ascii_case("filename")
            || k.eq_ignore_ascii_case("file")
            || k.eq_ignore_ascii_case("name")
        {
            let base = v.rsplit(['/', '\\']).next().unwrap_or("").trim();
            if !base.is_empty() {
                let sanitized = sanitize_filename(base);
                if !sanitized.is_empty()
                    && sanitized != "download.bin"
                    && Path::new(&sanitized).extension().is_some()
                {
                    return Some(sanitized);
                }
            }
        }
    }

    let seg = url
        .path_segments()
        .and_then(|mut s| s.rfind(|part| !part.is_empty()))?;
    let decoded = percent_decode(seg);
    let sanitized = sanitize_filename(&decoded);
    if is_placeholder_filename(&sanitized) {
        None
    } else {
        Some(sanitized)
    }
}

pub fn build_header_map(headers: Option<&HashMap<String, String>>) -> HeaderMap {
    const FORBIDDEN_HEADERS: &[&str] = &[
        "host",
        "transfer-encoding",
        "content-length",
        "connection",
        "upgrade",
        "range",
        "te",
        "trailer",
        "keep-alive",
        "proxy-connection",
        "proxy-authenticate",
        "proxy-authorization",
    ];

    let mut map = HeaderMap::new();
    if let Some(hdrs) = headers {
        for (k, v) in hdrs {
            let trimmed_key = k.trim();
            if FORBIDDEN_HEADERS
                .iter()
                .any(|&f| trimmed_key.eq_ignore_ascii_case(f))
            {
                continue;
            }
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(trimmed_key.as_bytes()),
                HeaderValue::from_str(v.trim()),
            ) {
                map.insert(name, val);
            }
        }
    }
    map
}

fn parse_total_from_content_range(val: &str) -> Option<u64> {
    // e.g. "bytes 0-0/123456"
    let slash_idx = val.rfind('/')?;
    let total_str = val[slash_idx + 1..].trim();
    if total_str == "*" {
        return None;
    }
    total_str.parse::<u64>().ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestinationResolution {
    Write {
        filename: String,
        path: PathBuf,
        overwrite: bool,
    },
    Skip {
        filename: String,
        path: PathBuf,
    },
}

pub fn resolve_destination_path(
    dir: &Path,
    filename: &str,
    policy: &str,
    existing_paths: &[String],
) -> DestinationResolution {
    let safe_name = sanitize_filename(filename);
    let candidate = dir.join(&safe_name);
    let candidate_str = candidate.to_string_lossy().to_string();
    let already_exists =
        candidate.exists() || existing_paths.iter().any(|p| p.eq_ignore_ascii_case(&candidate_str));

    if !already_exists {
        return DestinationResolution::Write {
            filename: safe_name,
            path: candidate,
            overwrite: false,
        };
    }

    match policy.trim().to_ascii_lowercase().as_str() {
        "overwrite" => DestinationResolution::Write {
            filename: safe_name,
            path: candidate,
            overwrite: true,
        },
        "skip" => DestinationResolution::Skip {
            filename: safe_name,
            path: candidate,
        },
        _ => {
            let (unique_name, unique_path) = resolve_unique_save_path(dir, filename, existing_paths);
            DestinationResolution::Write {
                filename: unique_name,
                path: unique_path,
                overwrite: false,
            }
        }
    }
}

pub fn validate_proxy_url(raw: &str) -> Result<Option<String>, String> {
    if raw.chars().any(|c| c.is_control() && c != ' ' && c != '\t') {
        return Err("Invalid proxy URL".to_string());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.starts_with('-') {
        return Err("Invalid proxy URL".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("Invalid proxy URL: {}", e))?;
    match parsed.scheme() {
        "http" | "https" | "socks5" | "socks5h" => {}
        other => {
            return Err(format!(
                "Unsupported proxy scheme '{}': expected http, https, socks5, or socks5h",
                other
            ));
        }
    }
    if parsed.host_str().is_none_or(|h| h.is_empty()) {
        return Err("Proxy URL must include a host".to_string());
    }
    Ok(Some(trimmed.to_string()))
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = *chunk.get(1).unwrap_or(&0) as usize;
        let b2 = *chunk.get(2).unwrap_or(&0) as usize;
        out.push(TABLE[(b0 >> 2) & 0x3f] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | ((b1 >> 4) & 0x0f)] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((b1 & 0x0f) << 2) | ((b2 >> 6) & 0x03)] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[b2 & 0x3f] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn encode_basic_auth(username: &str, password: &str) -> String {
    let creds = format!("{}:{}", username, password);
    format!("Basic {}", base64_encode(creds.as_bytes()))
}

pub fn parse_ef2_and_txt_urls(content: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut urls = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line == "<"
            || line == ">"
            || line.starts_with('#')
            || line.starts_with("cookie:")
            || line.starts_with("referer:")
        {
            continue;
        }
        if let Ok(parsed) = validate_url(line) {
            let s = parsed.to_string();
            if seen.insert(s.clone()) {
                urls.push(s);
                if urls.len() >= 500 {
                    break;
                }
            }
        }
    }
    urls
}

fn build_http_client(proxy_url: &str, custom_user_agent: &str) -> Result<Client, String> {
    let ua = {
        let trimmed = custom_user_agent.trim();
        if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
            "HDM/2.8 (Hyper Download Manager)".to_string()
        } else {
            trimmed.to_string()
        }
    };
    let mut builder = Client::builder()
        .user_agent(ua)
        .connect_timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(32)
        .tcp_nodelay(true)
        .tcp_keepalive(Duration::from_secs(30))
        .http2_adaptive_window(true)
        .redirect(safe_redirect_policy());

    if let Some(proxy) = validate_proxy_url(proxy_url)? {
        let p = reqwest::Proxy::all(&proxy)
            .map_err(|e| format!("Failed configuring proxy '{}': {}", proxy, e))?;
        builder = builder.proxy(p);
    }

    builder
        .build()
        .map_err(|e| format!("Failed building HTTP client: {}", e))
}

pub fn is_retryable_http_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504)
}

pub fn compute_retry_backoff_ms(base_delay_secs: u64, attempt: u32) -> u64 {
    let base_ms = base_delay_secs.max(1).saturating_mul(1000);
    base_ms.saturating_mul(1u64 << attempt.min(5))
}

/// Checks whether the target volume has at least `required_bytes` of free space.
pub fn check_free_disk_space(dir: &Path, required_bytes: u64) -> Result<(), String> {
    if required_bytes == 0 {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(
                lpDirectoryName: *const u16,
                lpFreeBytesAvailableToCaller: *mut u64,
                lpTotalNumberOfBytes: *mut u64,
                lpTotalNumberOfFreeBytes: *mut u64,
            ) -> i32;
        }

        let mut probe_dir = dir.to_path_buf();
        while !probe_dir.exists() {
            let Some(parent) = probe_dir.parent() else {
                break;
            };
            probe_dir = parent.to_path_buf();
        }
        let wide: Vec<u16> = probe_dir
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free_avail: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_avail,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok != 0 && free_avail < required_bytes {
            let need_mb = required_bytes as f64 / (1024.0 * 1024.0);
            let avail_mb = free_avail as f64 / (1024.0 * 1024.0);
            return Err(format!(
                "Insufficient disk space on {:?}: need {:.1} MiB, only {:.1} MiB free",
                probe_dir, need_mb, avail_mb
            ));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dir;
    }
    Ok(())
}

fn resolve_unique_save_path(dir: &Path, filename: &str, existing_paths: &[String]) -> (String, PathBuf) {
    let safe_name = sanitize_filename(filename);
    let candidate = dir.join(&safe_name);
    let candidate_str = candidate.to_string_lossy().to_string();

    if !candidate.exists() && !existing_paths.iter().any(|p| p.eq_ignore_ascii_case(&candidate_str)) {
        return (safe_name, candidate);
    }

    let path_obj = Path::new(&safe_name);
    let stem = path_obj
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let ext = path_obj
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e))
        .unwrap_or_default();

    for idx in 1..=9999u32 {
        let next_name = format!("{} ({}){}", stem, idx, ext);
        let next_path = dir.join(&next_name);
        let next_str = next_path.to_string_lossy().to_string();
        if !next_path.exists() && !existing_paths.iter().any(|p| p.eq_ignore_ascii_case(&next_str)) {
            return (next_name, next_path);
        }
    }

    let fallback = format!("{}_{}{}", stem, Uuid::new_v4().simple(), ext);
    let fallback_path = dir.join(&fallback);
    (fallback, fallback_path)
}

const MAX_HLS_KEY_BYTES: usize = 64;
const MAX_SEGMENT_BYTES: usize = 128 * 1024 * 1024;

async fn fetch_segment(
    client: &Client,
    url: &str,
    headers: &HeaderMap,
    byte_range: Option<(u64, u64)>,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut last_err = String::new();
    let expected_cap = match byte_range {
        Some((start, end)) if end >= start => {
            ((end - start).saturating_add(1) as usize).min(max_bytes)
        }
        _ => max_bytes,
    };
    for attempt in 0..=CHUNK_RETRY_LIMIT {
        let mut req_headers = headers.clone();
        if let Some((start, end)) = byte_range {
            if let Ok(hv) = HeaderValue::from_str(&format!("bytes={}-{}", start, end)) {
                req_headers.insert(RANGE, hv);
            }
        }
        match client.get(url).headers(req_headers).send().await {
            Ok(resp) if resp.status().is_success() => {
                if byte_range.is_some() && resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                    return Err(format!(
                        "Expected HTTP 206 Partial Content for byte-range segment {}, got {}",
                        url,
                        resp.status()
                    ));
                }
                let mut stream = resp.bytes_stream();
                let mut out = Vec::with_capacity(expected_cap.min(64 * 1024));
                let mut overflow = false;
                let mut stream_err: Option<String> = None;
                while let Some(chunk_res) = stream.next().await {
                    match chunk_res {
                        Ok(chunk) => {
                            if out.len().saturating_add(chunk.len()) > expected_cap {
                                overflow = true;
                                break;
                            }
                            out.extend_from_slice(&chunk);
                        }
                        Err(e) => {
                            stream_err = Some(format!("Segment body error: {}", e));
                            break;
                        }
                    }
                }
                if overflow {
                    return Err(format!(
                        "Segment response exceeded {} byte cap for {}",
                        expected_cap, url
                    ));
                }
                if let Some(err) = stream_err {
                    last_err = err;
                } else {
                    return Ok(out);
                }
            }
            Ok(resp) => last_err = format!("Segment HTTP {} for {}", resp.status(), url),
            Err(e) => last_err = format!("Segment request error: {}", e),
        }
        if attempt < CHUNK_RETRY_LIMIT {
            tokio::time::sleep(Duration::from_millis(300 * (attempt as u64 + 1))).await;
        }
    }
    Err(last_err)
}

pub struct DownloadEngine {
    pub downloads: Arc<RwLock<Vec<DownloadItem>>>,
    pub settings: Arc<RwLock<AppSettings>>,
    controls: Arc<Mutex<HashMap<String, (u64, watch::Sender<ControlSignal>)>>>,
    next_worker_gen: std::sync::atomic::AtomicU64,
    client: std::sync::RwLock<Client>,
    ephemeral_auth: Arc<RwLock<HashMap<String, String>>>,
    rate_limiter: Arc<RateLimiter>,
    app_handle: Arc<RwLock<Option<AppHandle>>>,
    speed_tracker: Arc<Mutex<HashMap<String, VecDeque<(Instant, u64)>>>>,
    scheduler_paused: Arc<Mutex<HashSet<String>>>,
    /// Per-download KB/s overrides (0 / absent = follow the global limit only).
    item_limits: Arc<std::sync::RwLock<HashMap<String, u64>>>,
    item_buckets: Arc<Mutex<HashMap<String, Arc<TokenBucket>>>>,
    server_mtimes: Arc<RwLock<HashMap<String, SystemTime>>>,
    probe_cache: Arc<std::sync::Mutex<HashMap<String, (Instant, ProbeInfo)>>>,
    prefetch_slots: Arc<Mutex<HashMap<String, PrefetchSlot>>>,
    quota_state: Arc<Mutex<QuotaState>>,
    site_logins: Arc<RwLock<Vec<crate::site_logins::SiteLoginRecord>>>,
    metrics_notify: Arc<tokio::sync::Notify>,
    scheduler_notify: Arc<tokio::sync::Notify>,
    sync_notify: Arc<tokio::sync::Notify>,
    persist_to_disk: bool,
}

const QUOTA_DETAIL_PREFIX: &str = "Download limit reached — resumes in ";

/// Rolling per-second traffic log for the download quota window.
#[derive(Default)]
struct QuotaState {
    log: VecDeque<(Instant, u64)>,
    used: u64,
    waiting_until: Option<Instant>,
}

impl QuotaState {
    fn prune(&mut self, now: Instant, window: Duration) {
        while let Some((t, b)) = self.log.front().copied() {
            if now.duration_since(t) >= window {
                self.log.pop_front();
                self.used = self.used.saturating_sub(b);
            } else {
                break;
            }
        }
    }

    fn record(&mut self, now: Instant, bytes: u64) {
        match self.log.back_mut() {
            Some((t, b)) if now.duration_since(*t) < Duration::from_secs(1) => *b += bytes,
            _ => self.log.push_back((now, bytes)),
        }
        self.used = self.used.saturating_add(bytes);
    }
}

/// Lower-cased host without a leading `www.` (key for per-server limits).
pub fn host_key(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    Some(host.strip_prefix("www.").unwrap_or(&host).to_string())
}

/// Matches `host` against user limits: exact host, or `*.domain` (domain itself and subdomains).
pub fn lookup_host_limit(map: &HashMap<String, u8>, host: &str) -> Option<u8> {
    if let Some(v) = map.get(host) {
        return Some(*v);
    }
    map.iter()
        .filter_map(|(k, v)| {
            let suffix = k.strip_prefix("*.")?;
            (host == suffix || host.ends_with(&format!(".{}", suffix))).then_some((suffix.len(), *v))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, v)| v)
}

/// Keeps queue names unique/clean (with `main` always present) and host-limit keys normalized.
pub fn sanitize_queue_and_host_settings(s: &mut AppSettings) {
    let mut seen = HashSet::new();
    let mut queues = Vec::new();
    for mut q in std::mem::take(&mut s.queues) {
        let name: String = q
            .name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect();
        if name.is_empty() || !seen.insert(name.to_lowercase()) {
            continue;
        }
        q.name = name;
        q.max_concurrent = q.max_concurrent.min(32);
        if q.sync_enabled && q.sync_interval_mins == 0 {
            q.sync_interval_mins = 15;
        }
        queues.push(q);
    }
    if !seen.contains("main") {
        queues.insert(
            0,
            crate::models::QueueConfig {
                name: "main".to_string(),
                max_concurrent: 0,
                sync_enabled: false,
                sync_interval_mins: 60,
            },
        );
    }
    queues.truncate(20);
    s.queues = queues;

    let clean = |m: &HashMap<String, u8>| -> HashMap<String, u8> {
        m.iter()
            .filter_map(|(k, v)| {
                let mut key = k.trim().to_ascii_lowercase();
                if let Some(h) = host_key(&key) {
                    key = h; // a full URL was pasted
                }
                let key = key.strip_prefix("www.").map(str::to_string).unwrap_or(key);
                let valid = !key.is_empty()
                    && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '*' | ':'));
                valid.then(|| (key, (*v).clamp(1, MAX_CONNECTIONS)))
            })
            .collect()
    };
    s.host_connection_limits = clean(&s.host_connection_limits);
    s.learned_host_limits = clean(&s.learned_host_limits);
    if s.quota.hours == 0 {
        s.quota.hours = 1;
    }
}

#[derive(Debug, Clone)]
enum PrefetchSlot {
    Pending,
    Ready(String),
    Abandoned,
}

impl DownloadEngine {
    pub fn new() -> Arc<Self> {
        let loaded_settings = storage::load_settings();
        let client = build_http_client(&loaded_settings.proxy_url, &loaded_settings.custom_user_agent)
            .unwrap_or_else(|_| {
                build_http_client("", "").expect("Failed to initialize default reqwest HTTP client")
            });
        let settings = Arc::new(RwLock::new(loaded_settings));
        let mut initial_downloads = storage::load_downloads();
        // Hidden prefetches belong to confirm dialogs of a previous session: drop them and their staging files.
        let before = initial_downloads.len();
        initial_downloads.retain(|d| {
            if d.prefetch_prompt.is_some() {
                let _ = std::fs::remove_file(&d.save_path);
                false
            } else {
                true
            }
        });
        let dropped_prefetch = initial_downloads.len() != before;
        if sanitize_loaded_downloads(&mut initial_downloads) || dropped_prefetch {
            let _ = storage::save_downloads(&initial_downloads);
        }
        let downloads = Arc::new(RwLock::new(initial_downloads));
        let rate_limiter = Arc::new(RateLimiter::new(Arc::clone(&settings)));

        let item_limits: HashMap<String, u64> = downloads
            .try_read()
            .map(|l| {
                l.iter()
                    .filter_map(|d| d.speed_limit_kbps.filter(|k| *k > 0).map(|k| (d.id.clone(), k)))
                    .collect()
            })
            .unwrap_or_default();

        Arc::new(Self {
            downloads,
            settings,
            controls: Arc::new(Mutex::new(HashMap::new())),
            next_worker_gen: std::sync::atomic::AtomicU64::new(0),
            client: std::sync::RwLock::new(client),
            ephemeral_auth: Arc::new(RwLock::new(HashMap::new())),
            rate_limiter,
            app_handle: Arc::new(RwLock::new(None)),
            speed_tracker: Arc::new(Mutex::new(HashMap::new())),
            scheduler_paused: Arc::new(Mutex::new(HashSet::new())),
            item_limits: Arc::new(std::sync::RwLock::new(item_limits)),
            item_buckets: Arc::new(Mutex::new(HashMap::new())),
            server_mtimes: Arc::new(RwLock::new(HashMap::new())),
            probe_cache: Arc::new(std::sync::Mutex::new(HashMap::new())),
            prefetch_slots: Arc::new(Mutex::new(HashMap::new())),
            quota_state: Arc::new(Mutex::new(QuotaState::default())),
            site_logins: Arc::new(RwLock::new(crate::site_logins::load_records())),
            metrics_notify: Arc::new(tokio::sync::Notify::new()),
            scheduler_notify: Arc::new(tokio::sync::Notify::new()),
            sync_notify: Arc::new(tokio::sync::Notify::new()),
            persist_to_disk: true,
        })
    }

    #[cfg(test)]
    pub fn new_for_test() -> Arc<Self> {
        let loaded_settings = AppSettings::default();
        let client = build_http_client("", "")
            .expect("Failed to initialize default reqwest HTTP client");
        let settings = Arc::new(RwLock::new(loaded_settings));
        let downloads = Arc::new(RwLock::new(Vec::new()));
        let rate_limiter = Arc::new(RateLimiter::new(Arc::clone(&settings)));

        Arc::new(Self {
            downloads,
            settings,
            controls: Arc::new(Mutex::new(HashMap::new())),
            next_worker_gen: std::sync::atomic::AtomicU64::new(0),
            client: std::sync::RwLock::new(client),
            ephemeral_auth: Arc::new(RwLock::new(HashMap::new())),
            rate_limiter,
            app_handle: Arc::new(RwLock::new(None)),
            speed_tracker: Arc::new(Mutex::new(HashMap::new())),
            scheduler_paused: Arc::new(Mutex::new(HashSet::new())),
            item_limits: Arc::new(std::sync::RwLock::new(HashMap::new())),
            item_buckets: Arc::new(Mutex::new(HashMap::new())),
            server_mtimes: Arc::new(RwLock::new(HashMap::new())),
            probe_cache: Arc::new(std::sync::Mutex::new(HashMap::new())),
            prefetch_slots: Arc::new(Mutex::new(HashMap::new())),
            quota_state: Arc::new(Mutex::new(QuotaState::default())),
            site_logins: Arc::new(RwLock::new(Vec::new())),
            metrics_notify: Arc::new(tokio::sync::Notify::new()),
            scheduler_notify: Arc::new(tokio::sync::Notify::new()),
            sync_notify: Arc::new(tokio::sync::Notify::new()),
            persist_to_disk: false,
        })
    }

    pub(crate) fn http_client(&self) -> Client {
        self.client
            .read()
            .expect("HTTP client lock poisoned")
            .clone()
    }

    async fn headers_with_auth(
        &self,
        id: &str,
        url: &str,
        base: Option<&HashMap<String, String>>,
    ) -> Option<HashMap<String, String>> {
        let ephemeral = self.ephemeral_auth.read().await.get(id).cloned();
        let auth = match ephemeral {
            Some(a) => Some(a),
            None => {
                let records = self.site_logins.read().await;
                crate::site_logins::match_basic_auth_for_url(&records, url)
            }
        };
        match (base, auth) {
            (Some(b), None) => Some(b.clone()),
            (None, None) => None,
            (maybe_b, Some(auth_val)) => {
                let mut merged = maybe_b.cloned().unwrap_or_default();
                if !merged.keys().any(|k| k.eq_ignore_ascii_case("authorization")) {
                    merged.insert("Authorization".to_string(), auth_val);
                }
                Some(merged)
            }
        }
    }

    /// Global limit first, then the per-download override (both are enforced).
    async fn throttle(&self, id: &str, bytes: usize) {
        self.rate_limiter.acquire(bytes).await;
        self.quota_gate(bytes as u64).await;
        let limit = self
            .item_limits
            .read()
            .ok()
            .and_then(|m| m.get(id).copied())
            .filter(|k| *k > 0);
        if let Some(kbps) = limit {
            let bucket = {
                let mut m = self.item_buckets.lock().await;
                Arc::clone(
                    m.entry(id.to_string())
                        .or_insert_with(|| Arc::new(TokenBucket::new())),
                )
            };
            bucket.take(bytes, (kbps as f64) * 1024.0).await;
        }
    }

    /// Sets (or with `0` clears) a per-download speed cap in KB/s. HTTP/HLS/DASH downloads pick
    /// it up immediately; a running yt-dlp process applies it on its next (re)start.
    pub async fn set_download_speed_limit(
        self: &Arc<Self>,
        id: &str,
        speed_limit_kbps: u64,
    ) -> Result<(), String> {
        {
            let mut list = self.downloads.write().await;
            let item = list
                .iter_mut()
                .find(|d| d.id == id)
                .ok_or_else(|| format!("Download '{}' not found", id))?;
            item.speed_limit_kbps = if speed_limit_kbps > 0 {
                Some(speed_limit_kbps)
            } else {
                None
            };
        }
        if let Ok(mut m) = self.item_limits.write() {
            if speed_limit_kbps > 0 {
                m.insert(id.to_string(), speed_limit_kbps);
            } else {
                m.remove(id);
            }
        }
        self.item_buckets.lock().await.remove(id);
        self.persist_downloads().await;
        self.emit_downloads().await;
        Ok(())
    }

    pub async fn attach_app_handle(self: &Arc<Self>, handle: AppHandle) {
        {
            let mut slot = self.app_handle.write().await;
            *slot = Some(handle);
        }

        // Zero-wakeup idle design: sleeps completely on `metrics_notify` when 0 downloads are
        // active; only ticks at 250ms while at least one download is downloading/verifying.
        let engine = Arc::clone(self);
        engine.start_scheduler();
        engine.start_sync_queues_loop();
        tokio::spawn(async move {
            let mut ticks_since_save = 0u32;

            loop {
                let has_active = engine.update_live_metrics().await;
                if has_active {
                    engine.emit_downloads().await;
                    ticks_since_save += 1;
                    if ticks_since_save >= 8 {
                        ticks_since_save = 0;
                        engine.persist_downloads().await;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                } else {
                    ticks_since_save = 0;
                    engine.metrics_notify.notified().await;
                }
            }
        });
    }

    async fn update_live_metrics(&self) -> bool {
        let now = Instant::now();
        let quota_resume = self.quota_state.lock().await.waiting_until;
        let mut downloads = self.downloads.write().await;
        let mut tracker = self.speed_tracker.lock().await;
        let mut any_active = false;

        for item in downloads.iter_mut() {
            if item.status == "downloading" && !item.is_media {
                match quota_resume {
                    Some(until) if until > now => {
                        let mins = until.duration_since(now).as_secs().div_ceil(60);
                        item.status_detail = Some(format!("{}{} min", QUOTA_DETAIL_PREFIX, mins));
                    }
                    _ => {
                        if item
                            .status_detail
                            .as_deref()
                            .is_some_and(|d| d.starts_with(QUOTA_DETAIL_PREFIX))
                        {
                            item.status_detail = None;
                        }
                    }
                }
            }
            if item.status == "downloading" {
                any_active = true;
                if item.status_detail.as_deref() == Some("Muxing Video + Audio...") {
                    item.speed_bytes_per_sec = 0;
                    item.eta_seconds = None;
                } else if !item.is_media || item.direct_url.is_some() {
                    let samples = tracker.entry(item.id.clone()).or_default();
                    let bps =
                        sliding_window_speed(samples, now, item.downloaded_size, SPEED_WINDOW);
                    item.speed_bytes_per_sec = bps;
                    item.eta_seconds = match (item.total_size, bps) {
                        (Some(total), b) if b > 0 && total >= item.downloaded_size => {
                            Some((total - item.downloaded_size) / b)
                        }
                        _ => None,
                    };
                }
            } else if item.status == "verifying" {
                any_active = true;
                item.speed_bytes_per_sec = 0;
                item.eta_seconds = None;
            } else {
                tracker.remove(&item.id);
            }
        }

        any_active
    }

    pub async fn emit_downloads(&self) {
        let handle = self.app_handle.read().await.clone();
        if let Some(app) = handle {
            let snapshot: Vec<DownloadItem> = self
                .downloads
                .read()
                .await
                .iter()
                .filter(|d| d.prefetch_prompt.is_none())
                .cloned()
                .collect();
            let _ = app.emit("downloads-updated", snapshot);
        }
    }

    pub fn has_active_downloads_sync(&self) -> bool {
        match self.downloads.try_read() {
            Ok(list) => list
                .iter()
                .any(|d| d.status == "downloading" || d.status == "verifying"),
            Err(_) => true,
        }
    }

    pub async fn graceful_shutdown(&self) {
        {
            let controls = self.controls.lock().await;
            for (_, tx) in controls.values() {
                let _ = tx.send(ControlSignal::Pause);
            }
        }
        {
            let mut list = self.downloads.write().await;
            for item in list.iter_mut() {
                if item.status == "downloading" || item.status == "verifying" {
                    item.status = "paused".to_string();
                    item.speed_bytes_per_sec = 0;
                    item.eta_seconds = None;
                    item.status_detail = None;
                    for c in &mut item.chunks {
                        if c.status == "active" {
                            c.status = "pending".to_string();
                        }
                    }
                }
            }
        }
        self.persist_downloads().await;
    }

    pub async fn persist_downloads(&self) {
        if !self.persist_to_disk {
            return;
        }
        let mut snapshot = self.downloads.read().await.clone();
        // Security invariant: never persist Authorization or session Cookie credentials to state.json
        for item in &mut snapshot {
            if let Some(ref mut hdrs) = item.headers {
                scrub_sensitive_headers(hdrs);
            }
        }
        let _ = tokio::task::spawn_blocking(move || storage::save_downloads(&snapshot)).await;
    }

    pub async fn get_downloads(&self) -> Vec<DownloadItem> {
        self.downloads
            .read()
            .await
            .iter()
            .filter(|d| d.prefetch_prompt.is_none())
            .cloned()
            .collect()
    }

    // ── IDM "Download limits" (quota) ───────────────────────────────────────────────────────────────────

    /// Blocks transfers once `megabytes` were downloaded within the last `hours`, and lets them
    /// continue automatically as old traffic leaves the window (no user action needed).
    async fn quota_gate(&self, bytes: u64) {
        let quota = self.settings.read().await.quota.clone();
        if !quota.enabled || quota.megabytes == 0 || quota.hours == 0 {
            let mut st = self.quota_state.lock().await;
            st.waiting_until = None;
            return;
        }
        let window = Duration::from_secs(u64::from(quota.hours) * 3600);
        let limit = quota.megabytes.saturating_mul(1024 * 1024);
        loop {
            let wait = {
                let mut st = self.quota_state.lock().await;
                let now = Instant::now();
                st.prune(now, window);
                if st.used.saturating_add(bytes) <= limit || st.used == 0 {
                    st.record(now, bytes);
                    st.waiting_until = None;
                    None
                } else {
                    let until = st
                        .log
                        .front()
                        .map(|(t, _)| *t + window)
                        .unwrap_or(now + Duration::from_secs(1));
                    st.waiting_until = Some(until);
                    Some(until.saturating_duration_since(now))
                }
            };
            match wait {
                None => return,
                Some(d) => tokio::time::sleep(d.clamp(Duration::from_millis(50), Duration::from_secs(5))).await,
            }
        }
    }

    // ── Per-server connection limits (IDM Options -> Connection -> exceptions) ─────────────

    /// Connections to open for `url`: the user's per-server limit and the limit HDM learned when
    /// the server refused extra connections both cap the requested number.
    pub async fn effective_connections(&self, url: &str, requested: u8) -> u8 {
        let Some(host) = host_key(url) else {
            return requested.max(1);
        };
        let s = self.settings.read().await;
        let mut out = requested.max(1);
        if let Some(manual) = lookup_host_limit(&s.host_connection_limits, &host) {
            out = out.min(manual.max(1));
        }
        if let Some(learned) = s.learned_host_limits.get(&host).copied() {
            out = out.min(learned.max(1));
        }
        out
    }

    async fn learn_host_limit(&self, url: &str, allowed: u8) {
        let Some(host) = host_key(url) else {
            return;
        };
        let allowed = allowed.max(1);
        let snapshot = {
            let mut s = self.settings.write().await;
            let entry = s.learned_host_limits.entry(host).or_insert(allowed);
            if allowed < *entry {
                *entry = allowed;
            }
            s.clone()
        };
        if self.persist_to_disk {
            let _ = tokio::task::spawn_blocking(move || storage::save_settings(&snapshot)).await;
        }
    }

    // ── IDM "start download immediately while showing Download File Info dialog" ───────────

    /// Starts a hidden download for a confirm-dialog prompt. Returns the download id.
    pub async fn start_prefetch(
        self: &Arc<Self>,
        prompt_id: &str,
        url: &str,
        filename: Option<String>,
        headers: Option<HashMap<String, String>>,
    ) -> Result<String, String> {
        {
            let mut slots = self.prefetch_slots.lock().await;
            if slots.contains_key(prompt_id) {
                return Err("Prefetch already started for this prompt".to_string());
            }
            slots.insert(prompt_id.to_string(), PrefetchSlot::Pending);
        }
        let req = AddDownloadRequest {
            url: url.to_string(),
            filename,
            headers,
            use_ytdlp: Some(false),
            ..Default::default()
        };
        let created = self.add_download_impl(req, Some(prompt_id.to_string())).await;
        let mut slots = self.prefetch_slots.lock().await;
        match created {
            Ok(item) => {
                if matches!(slots.get(prompt_id), Some(PrefetchSlot::Abandoned)) {
                    // The dialog was confirmed/cancelled before we got here.
                    slots.remove(prompt_id);
                    drop(slots);
                    let _ = self.cancel_download(&item.id, true).await;
                    return Err("Prompt closed before prefetch started".to_string());
                }
                slots.insert(prompt_id.to_string(), PrefetchSlot::Ready(item.id.clone()));
                Ok(item.id)
            }
            Err(e) => {
                slots.remove(prompt_id);
                Err(e)
            }
        }
    }

    /// Cancels the hidden download of a prompt whose dialog was cancelled / closed.
    pub async fn cancel_prefetch(self: &Arc<Self>, prompt_id: &str) {
        let target = {
            let mut slots = self.prefetch_slots.lock().await;
            match slots.remove(prompt_id) {
                Some(PrefetchSlot::Ready(id)) => Some(id),
                Some(PrefetchSlot::Pending) => {
                    slots.insert(prompt_id.to_string(), PrefetchSlot::Abandoned);
                    None
                }
                _ => None,
            }
        };
        if let Some(id) = target {
            let still_hidden = self
                .downloads
                .read()
                .await
                .iter()
                .any(|d| d.id == id && d.prefetch_prompt.is_some());
            if still_hidden {
                let _ = self.cancel_download(&id, true).await;
            }
        }
    }

    /// Turns the hidden download into the user's download (chosen folder / name / category).
    /// Returns `None` when no prefetch exists, so the caller adds a normal download.
    async fn adopt_prefetch(
        self: &Arc<Self>,
        prompt_id: &str,
        req: &AddDownloadRequest,
    ) -> Result<Option<DownloadItem>, String> {
        let id = {
            let mut slots = self.prefetch_slots.lock().await;
            match slots.remove(prompt_id) {
                Some(PrefetchSlot::Ready(id)) => id,
                Some(PrefetchSlot::Pending) => {
                    slots.insert(prompt_id.to_string(), PrefetchSlot::Abandoned);
                    return Ok(None);
                }
                _ => return Ok(None),
            }
        };
        let Some(item) = self
            .downloads
            .read()
            .await
            .iter()
            .find(|d| d.id == id && d.prefetch_prompt.is_some())
            .cloned()
        else {
            return Ok(None);
        };
        if item.status == "error" || item.url != validate_url(&req.url)?.to_string() {
            let _ = self.cancel_download(&id, true).await;
            return Ok(None);
        }

        let settings = self.settings.read().await.clone();
        let staged_name = item
            .filename
            .clone();
        let filename = req
            .filename
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(sanitize_filename)
            .unwrap_or(staged_name);
        let category = req
            .category
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_category)
            .unwrap_or_else(|| categorize_filename(&filename));
        let target_dir = match req.save_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => PathBuf::from(explicit),
            None => match settings.category_dirs.get(&category).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                Some(dir) => PathBuf::from(dir),
                None => {
                    let base = PathBuf::from(&settings.default_save_dir);
                    if settings.auto_categorize {
                        base.join(&category)
                    } else {
                        base
                    }
                }
            },
        };
        tokio::fs::create_dir_all(&target_dir)
            .await
            .map_err(|e| format!("Failed to create target directory {:?}: {}", target_dir, e))?;

        let start_paused = req.start_paused.unwrap_or(false);
        let was_completed = {
            let mut list = self.downloads.write().await;
            let it = list
                .iter_mut()
                .find(|d| d.id == id)
                .ok_or_else(|| "Prefetched download vanished".to_string())?;
            it.prefetch_prompt = None;
            it.filename = filename.clone();
            it.category = category;
            it.final_path = Some(target_dir.join(&filename).to_string_lossy().to_string());
            if let Some(q) = req.queue_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                it.queue_name = q.to_string();
            }
            if let Some(h) = req.expected_hash.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                it.expected_hash = Some(h.to_string());
            }
            it.status == "completed"
        };
        if let Some(user) = req.auth_username.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            let auth_val = encode_basic_auth(user, req.auth_password.as_deref().unwrap_or(""));
            self.ephemeral_auth.write().await.insert(id.clone(), auth_val);
        }

        if was_completed {
            // Finished while the dialog was open: move it into place right now.
            self.finalize_final_path(&id).await?;
        } else if start_paused {
            let _ = self.pause_download(&id).await;
        }

        self.persist_downloads().await;
        self.emit_downloads().await;
        let out = self
            .downloads
            .read()
            .await
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .ok_or_else(|| "Prefetched download vanished".to_string())?;
        Ok(Some(out))
    }

    /// Moves a finished staging file to `final_path` (rename, or copy across volumes),
    /// never overwriting an existing file unless the duplicate policy is "overwrite".
    async fn finalize_final_path(&self, id: &str) -> Result<(), String> {
        let (src, dst, policy) = {
            let list = self.downloads.read().await;
            let Some(it) = list.iter().find(|d| d.id == id) else {
                return Ok(());
            };
            let Some(fp) = it.final_path.clone() else {
                return Ok(());
            };
            (
                PathBuf::from(&it.save_path),
                PathBuf::from(fp),
                self.settings.read().await.duplicate_policy.clone(),
            )
        };
        if src == dst {
            return Ok(());
        }
        let dir = dst.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
        let name = dst
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "download.bin".to_string());
        let existing: Vec<String> = self
            .downloads
            .read()
            .await
            .iter()
            .filter(|d| d.id != id)
            .map(|d| d.save_path.clone())
            .collect();
        let (final_name, final_path) = if policy == "overwrite" {
            let _ = tokio::fs::remove_file(&dst).await;
            (name, dst)
        } else {
            resolve_unique_save_path(&dir, &name, &existing)
        };
        let moved = match tokio::fs::rename(&src, &final_path).await {
            Ok(()) => Ok(()),
            Err(_) => match tokio::fs::copy(&src, &final_path).await {
                Ok(_) => {
                    let _ = tokio::fs::remove_file(&src).await;
                    Ok(())
                }
                Err(e) => Err(format!("Failed to move download into place: {}", e)),
            },
        };
        let mut list = self.downloads.write().await;
        if let Some(it) = list.iter_mut().find(|d| d.id == id) {
            match moved {
                Ok(()) => {
                    it.save_path = final_path.to_string_lossy().to_string();
                    it.filename = final_name;
                    it.final_path = None;
                }
                Err(ref e) => {
                    it.error = Some(e.clone());
                }
            }
        }
        moved
    }

    /// Starts a download immediately, bypassing the concurrency limit and scheduler window.
    async fn start_now(self: &Arc<Self>, id: &str) {
        let is_media = {
            let mut list = self.downloads.write().await;
            match list.iter_mut().find(|d| d.id == id) {
                Some(d) if d.status == "queued" || d.status == "paused" => {
                    d.status = "downloading".to_string();
                    d.error = None;
                    d.is_media
                }
                _ => return,
            }
        };
        let (tx, rx) = watch::channel(ControlSignal::Run);
        let gen = self
            .next_worker_gen
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        self.controls.lock().await.insert(id.to_string(), (gen, tx));
        self.metrics_notify.notify_one();
        self.spawn_download_worker(id.to_string(), is_media, gen, rx);
    }

    pub async fn get_settings(&self) -> AppSettings {
        self.settings.read().await.clone()
    }

    pub async fn update_settings(&self, mut new_settings: AppSettings) -> Result<AppSettings, String> {
        if new_settings.default_connections == 0 {
            new_settings.default_connections = 1;
        } else if new_settings.default_connections > MAX_CONNECTIONS {
            new_settings.default_connections = MAX_CONNECTIONS;
        }
        if new_settings.max_concurrent_downloads == 0 {
            new_settings.max_concurrent_downloads = 1;
        }
        if new_settings.ws_port == 0 {
            new_settings.ws_port = 45890;
        }
        if new_settings.ws_token.trim().is_empty() {
            new_settings.ws_token = self.settings.read().await.ws_token.clone();
        }
        if parse_hhmm(&new_settings.scheduler.start_time).is_none() {
            new_settings.scheduler.start_time = SchedulerConfig::default().start_time;
        }
        if parse_hhmm(&new_settings.scheduler.stop_time).is_none() {
            new_settings.scheduler.stop_time = SchedulerConfig::default().stop_time;
        }
        if !matches!(
            new_settings.scheduler.on_complete.as_str(),
            "notify" | "none" | "sleep" | "shutdown"
        ) {
            new_settings.scheduler.on_complete = "notify".to_string();
        }
        new_settings.proxy_url = validate_proxy_url(&new_settings.proxy_url)?.unwrap_or_default();
        if new_settings.custom_user_agent.chars().any(|c| c.is_control()) {
            return Err("Invalid Custom User-Agent".to_string());
        }
        new_settings.custom_user_agent = new_settings.custom_user_agent.trim().to_string();
        sanitize_queue_and_host_settings(&mut new_settings);
        let rebuilt_client = build_http_client(&new_settings.proxy_url, &new_settings.custom_user_agent)?;

        if self.persist_to_disk {
            storage::save_settings(&new_settings)?;
        }
        {
            let mut c = self.client.write().expect("HTTP client lock poisoned");
            *c = rebuilt_client;
        }
        {
            let mut slot = self.settings.write().await;
            *slot = new_settings.clone();
        }
        self.scheduler_notify.notify_one();
        self.sync_notify.notify_one();
        Ok(new_settings)
    }

    pub async fn add_download(
        self: &Arc<Self>,
        req: AddDownloadRequest,
    ) -> Result<DownloadItem, String> {
        if let Some(pid) = req
            .prefetch_prompt_id
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
        {
            if let Some(adopted) = self.adopt_prefetch(&pid, &req).await? {
                return Ok(adopted);
            }
        }
        self.add_download_impl(req, None).await
    }

    async fn add_download_impl(
        self: &Arc<Self>,
        req: AddDownloadRequest,
        hidden_prompt: Option<String>,
    ) -> Result<DownloadItem, String> {
        let parsed_url = validate_url(&req.url)?;
        let settings = self.settings.read().await.clone();

        let client = self.http_client();
        let req_header_map = build_header_map(req.headers.as_ref());
        // Resolve Google Drive share links to direct `drive.usercontent.google.com` URLs
        let (gdrive_direct, gdrive_name) = match gdrive::resolve_gdrive_download(
            &client,
            parsed_url.as_str(),
            Some(&req_header_map),
        )
        .await
        {
            Ok(Some((direct, name))) => (Some(direct), name),
            _ => (None, None),
        };

        let is_media = if gdrive_direct.is_some() {
            false
        } else {
            req.use_ytdlp
                .unwrap_or_else(|| is_media_url(parsed_url.as_str()))
        };
        if is_media {
            // Fail fast instead of creating a download that yt-dlp would "finish" with 0 bytes.
            ytdlp::validate_media_target(&parsed_url)?;
        }
        if let Some(ref ts) = req.trim_start {
            if !ts.trim().is_empty() {
                ytdlp::validate_trim_timestamp(ts)?;
            }
        }
        if let Some(ref te) = req.trim_end {
            if !te.trim().is_empty() {
                ytdlp::validate_trim_timestamp(te)?;
            }
        }
        if let Some(ref cs) = req.cookie_source {
            ytdlp::validate_cookie_source(cs)?;
        }
        let connections = req
            .connections
            .unwrap_or(settings.default_connections)
            .clamp(1, MAX_CONNECTIONS);

        let initial_filename = req
            .filename
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(sanitize_filename)
            .or(gdrive_name)
            .or_else(|| {
                if gdrive_direct.is_some() {
                    None
                } else {
                    extract_filename_from_url(&parsed_url)
                }
            })
            .unwrap_or_else(|| {
                if is_media {
                    "media_download.mp4".to_string()
                } else {
                    "download.bin".to_string()
                }
            });

        let category = req
            .category
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_category)
            .unwrap_or_else(|| {
                if is_media {
                    "Videos".to_string()
                } else {
                    categorize_filename(&initial_filename)
                }
            });

        let custom_req_dir = req
            .save_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let target_dir = if let Some(explicit) = custom_req_dir {
            PathBuf::from(explicit)
        } else if let Some(cat_dir) = settings
            .category_dirs
            .get(&category)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            PathBuf::from(cat_dir)
        } else {
            let base_dir = PathBuf::from(&settings.default_save_dir);
            if settings.auto_categorize {
                base_dir.join(&category)
            } else {
                base_dir
            }
        };

        tokio::fs::create_dir_all(&target_dir)
            .await
            .map_err(|e| format!("Failed to create target directory {:?}: {}", target_dir, e))?;

        let existing_paths: Vec<String> = self
            .downloads
            .read()
            .await
            .iter()
            .map(|d| d.save_path.clone())
            .collect();

        let (final_filename, save_path_buf) = match resolve_destination_path(
            &target_dir,
            &initial_filename,
            &settings.duplicate_policy,
            &existing_paths,
        ) {
            DestinationResolution::Write { filename, path, .. } => (filename, path),
            DestinationResolution::Skip { filename, path } => {
                return Err(format!(
                    "Skipped duplicate file '{}' (already exists at {})",
                    filename,
                    path.display()
                ));
            }
        };
        // A background (prefetch) download must never touch an existing file before the user
        // confirms: it writes to a unique `<name>.hdmpart` staging file instead.
        let save_path_buf = if hidden_prompt.is_some() {
            let staged = save_path_buf.with_file_name(format!("{}.hdmpart", final_filename));
            if staged.exists() {
                save_path_buf.with_file_name(format!("{}.{}.hdmpart", final_filename, Uuid::new_v4().simple()))
            } else {
                staged
            }
        } else {
            save_path_buf
        };

        let queue_name = req
            .queue_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("main")
            .to_string();

        let initial_status = if req.start_paused.unwrap_or(false) {
            "paused".to_string()
        } else {
            "queued".to_string()
        };

        let item = DownloadItem {
            id: Uuid::new_v4().to_string(),
            url: parsed_url.to_string(),
            filename: final_filename,
            save_path: save_path_buf.to_string_lossy().to_string(),
            category,
            status: initial_status,
            total_size: None,
            downloaded_size: 0,
            speed_bytes_per_sec: 0,
            eta_seconds: None,
            connections,
            resumable: is_media,
            is_media,
            chunks: Vec::new(),
            expected_hash: req
                .expected_hash
                .map(|h| h.trim().to_string())
                .filter(|h| !h.is_empty()),
            sha256: None,
            md5: None,
            hash_matched: None,
            error: None,
            created_at: Utc::now().to_rfc3339(),
            headers: req.headers,
            segmented: false,
            speed_limit_kbps: None,
            direct_url: gdrive_direct,
            media_format_id: req.media_format_id,
            audio_only: req.audio_only,
            audio_format: req.audio_format,
            subtitle_lang: req.subtitle_lang,
            trim_start: req.trim_start,
            trim_end: req.trim_end,
            cookie_source: req.cookie_source,
            embed_metadata: req.embed_metadata,
            embed_thumbnail: req.embed_thumbnail,
            sponsorblock: req.sponsorblock,
            queue_name,
            priority: 0,
            retry_count: 0,
            status_detail: None,
            prefetch_prompt: hidden_prompt.clone(),
            final_path: None,
        };

        let id = item.id.clone();
        if let Some(user) = req.auth_username.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            let pass = req.auth_password.as_deref().unwrap_or("");
            let auth_val = encode_basic_auth(user, pass);
            self.ephemeral_auth.write().await.insert(id.clone(), auth_val);
        }

        {
            let mut list = self.downloads.write().await;
            list.insert(0, item.clone());
        }

        if hidden_prompt.is_some() {
            // Start right away (not subject to the queue limit / scheduler window), like IDM.
            self.start_now(&id).await;
            return Ok(item);
        }

        self.emit_downloads().await;
        self.schedule_queue().await;
        {
            let eng = Arc::clone(self);
            tokio::spawn(async move {
                eng.persist_downloads().await;
            });
        }

        let updated = self
            .downloads
            .read()
            .await
            .iter()
            .find(|d| d.id == item.id)
            .cloned()
            .unwrap_or(item);
        Ok(updated)
    }

    pub async fn pause_download(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let mut found = false;
        {
            let mut list = self.downloads.write().await;
            if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                found = true;
                if item.status == "queued" {
                    item.status = "paused".to_string();
                    item.speed_bytes_per_sec = 0;
                    item.eta_seconds = None;
                } else if item.status == "downloading" {
                    item.status = "paused".to_string();
                    item.speed_bytes_per_sec = 0;
                    item.eta_seconds = None;
                }
            }
        }
        if !found {
            return Err(format!("Download '{}' not found", id));
        }

        if let Some((_, tx)) = self.controls.lock().await.get(id) {
            let _ = tx.send(ControlSignal::Pause);
        }

        self.persist_downloads().await;
        self.emit_downloads().await;
        self.schedule_queue().await;
        Ok(())
    }

    pub async fn resume_download(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let should_schedule = {
            let mut list = self.downloads.write().await;
            let item = list
                .iter_mut()
                .find(|d| d.id == id)
                .ok_or_else(|| format!("Download '{}' not found", id))?;

            if item.status == "downloading" || item.status == "completed" || item.status == "verifying" {
                return Ok(());
            }

            if item.is_media && item.status == "error" {
                item.chunks.clear();
                item.downloaded_size = 0;
                item.total_size = None;
                item.status_detail = None;
            }

            item.status = "queued".to_string();
            item.error = None;
            item.speed_bytes_per_sec = 0;
            item.eta_seconds = None;
            for c in &mut item.chunks {
                if c.status == "error" || c.status == "active" {
                    c.status = "pending".to_string();
                }
            }
            true
        };

        if should_schedule {
            self.persist_downloads().await;
            self.emit_downloads().await;
            self.schedule_queue().await;
        }
        Ok(())
    }

    pub async fn cancel_download(
        self: &Arc<Self>,
        id: &str,
        delete_file: bool,
    ) -> Result<(), String> {
        if let Some((_, tx)) = self.controls.lock().await.remove(id) {
            let _ = tx.send(ControlSignal::Cancel);
        }

        let removed = {
            let mut list = self.downloads.write().await;
            let pos = list
                .iter()
                .position(|d| d.id == id)
                .ok_or_else(|| format!("Download '{}' not found", id))?;
            list.remove(pos)
        };

        // Purge per-download in-memory credentials & rate-limit/tracking maps
        self.ephemeral_auth.write().await.remove(id);
        if let Ok(mut limits) = self.item_limits.write() {
            limits.remove(id);
        }
        self.item_buckets.lock().await.remove(id);
        self.speed_tracker.lock().await.remove(id);
        self.scheduler_paused.lock().await.remove(id);

        let id_prefix = format!(".hdm_{}_", id);
        let save_path_buf = PathBuf::from(&removed.save_path);
        let parent_dir = save_path_buf.parent().map(Path::to_path_buf);
        let clean_ytdlp_parts = delete_file || removed.status != "completed";
        let ytdlp_full_prefix = format!("{}.", removed.filename);
        let ytdlp_stem_prefix = Path::new(&removed.filename)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(|s| format!("{}.f", s));

        let is_ytdlp_temp = |fname: &str| -> bool {
            if !clean_ytdlp_parts {
                return false;
            }
            let matches_name = fname.starts_with(&ytdlp_full_prefix)
                || ytdlp_stem_prefix
                    .as_deref()
                    .is_some_and(|p| fname.starts_with(p));
            matches_name
                && (fname.ends_with(".part")
                    || fname.ends_with(".ytdl")
                    || fname.contains(".part-Frag"))
        };

        // Immediate best-effort cleanup of temp files (always) & target file (if delete_file).
        if delete_file && save_path_buf.exists() {
            let _ = tokio::fs::remove_file(&save_path_buf).await;
        }
        if let Some(ref parent) = parent_dir {
            if let Ok(mut entries) = tokio::fs::read_dir(parent).await {
                while let Ok(Some(entry)) = entries.next_entry().await {
                    let fname = entry.file_name().to_string_lossy().to_string();
                    if fname.starts_with(&id_prefix) || is_ytdlp_temp(&fname) {
                        let _ = tokio::fs::remove_file(entry.path()).await;
                    }
                }
            }
        }

        // Retry asynchronously on Windows in case worker handles take a moment to drop.
        if let Some(parent) = parent_dir {
            let path_to_del = if delete_file {
                Some(save_path_buf)
            } else {
                None
            };
            tokio::spawn(async move {
                for attempt in 0..5 {
                    let mut remaining = false;
                    if let Some(ref path) = path_to_del {
                        if path.exists() && tokio::fs::remove_file(path).await.is_err() {
                            remaining = true;
                        }
                    }
                    if let Ok(mut entries) = tokio::fs::read_dir(&parent).await {
                        while let Ok(Some(entry)) = entries.next_entry().await {
                            let fname = entry.file_name().to_string_lossy().to_string();
                            let matches_yt = clean_ytdlp_parts
                                && (fname.starts_with(&ytdlp_full_prefix)
                                    || ytdlp_stem_prefix
                                        .as_deref()
                                        .is_some_and(|p| fname.starts_with(p)))
                                && (fname.ends_with(".part")
                                    || fname.ends_with(".ytdl")
                                    || fname.contains(".part-Frag"));
                            if (fname.starts_with(&id_prefix) || matches_yt)
                                && tokio::fs::remove_file(entry.path()).await.is_err()
                            {
                                remaining = true;
                            }
                        }
                    }
                    if !remaining || attempt == 4 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
            });
        }

        self.persist_downloads().await;
        self.emit_downloads().await;
        self.schedule_queue().await;
        Ok(())
    }

    pub async fn verify_file_hash(self: &Arc<Self>, id: &str) -> Result<HashResult, String> {
        let (save_path, expected_hash, prev_status) = {
            let mut list = self.downloads.write().await;
            let item = list
                .iter_mut()
                .find(|d| d.id == id)
                .ok_or_else(|| format!("Download '{}' not found", id))?;

            let prev = item.status.clone();
            if prev == "downloading" {
                return Err("Cannot verify hash while download is still in progress".to_string());
            }
            item.status = "verifying".to_string();
            (item.save_path.clone(), item.expected_hash.clone(), prev)
        };

        self.metrics_notify.notify_one();
        self.emit_downloads().await;

        let result =
            hasher::compute_file_hashes(Path::new(&save_path), expected_hash.as_deref()).await;

        {
            let mut list = self.downloads.write().await;
            if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                item.status = prev_status;
                if let Ok(ref res) = result {
                    item.sha256 = Some(res.sha256.clone());
                    item.md5 = Some(res.md5.clone());
                    item.hash_matched = res.matched;
                }
            }
        }

        self.persist_downloads().await;
        self.emit_downloads().await;

        result
    }

    pub async fn schedule_queue(self: &Arc<Self>) {
        let (max_concurrent, sched, queue_limits) = {
            let s = self.settings.read().await;
            let limits: HashMap<String, usize> = s
                .queues
                .iter()
                .filter(|q| q.max_concurrent > 0)
                .map(|q| (q.name.to_lowercase(), q.max_concurrent as usize))
                .collect();
            (s.max_concurrent_downloads.max(1) as usize, s.scheduler.clone(), limits)
        };
        // When the scheduler is enabled, queued items only start inside the time window.
        if !scheduler_allows_now(&sched) {
            return;
        }
        let to_start: Vec<String> = {
            let mut list = self.downloads.write().await;
            let active_count = list
                .iter()
                .filter(|d| d.status == "downloading" || d.status == "verifying")
                .count();

            if active_count >= max_concurrent {
                return;
            }

            let mut slots = max_concurrent - active_count;
            let mut ids = Vec::new();
            // Per-queue "files at the same time" (IDM Scheduler -> Files in the queue).
            let mut active_per_queue: HashMap<String, usize> = HashMap::new();
            for d in list.iter().filter(|d| d.status == "downloading" || d.status == "verifying") {
                *active_per_queue.entry(d.queue_name.to_lowercase()).or_default() += 1;
            }
            // Pick highest priority first; for equal priority, start oldest queued item (highest index).
            let mut queued_candidates: Vec<(usize, i32)> = list
                .iter()
                .enumerate()
                .filter(|(_, item)| item.status == "queued")
                .map(|(idx, item)| (idx, item.priority))
                .collect();
            queued_candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));

            for (idx, _) in queued_candidates {
                if slots == 0 {
                    break;
                }
                let q = list[idx].queue_name.to_lowercase();
                if let Some(limit) = queue_limits.get(&q) {
                    if active_per_queue.get(&q).copied().unwrap_or(0) >= *limit {
                        continue;
                    }
                }
                let item = &mut list[idx];
                item.status = "downloading".to_string();
                item.error = None;
                ids.push(item.id.clone());
                *active_per_queue.entry(q).or_default() += 1;
                slots -= 1;
            }
            ids
        };

        if !to_start.is_empty() {
            self.emit_downloads().await;
            {
                let eng = Arc::clone(self);
                tokio::spawn(async move {
                    eng.persist_downloads().await;
                });
            }
            for id in to_start {
                let (tx, rx) = watch::channel(ControlSignal::Run);
                let gen = self
                    .next_worker_gen
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    + 1;
                self.controls.lock().await.insert(id.clone(), (gen, tx));

                // Re-check status after inserting control handle so an immediate pause/cancel
                // that raced before insertion is never lost.
                let is_media = {
                    let list = self.downloads.read().await;
                    match list.iter().find(|d| d.id == id) {
                        Some(d) if d.status == "downloading" => Some(d.is_media),
                        _ => None,
                    }
                };

                if let Some(media) = is_media {
                    self.metrics_notify.notify_one();
                    self.spawn_download_worker(id, media, gen, rx);
                } else {
                    let mut map = self.controls.lock().await;
                    if map.get(&id).is_some_and(|(g, _)| *g == gen) {
                        map.remove(&id);
                    }
                }
            }
        }
    }

    pub async fn find_duplicate_download(&self, url: &str) -> Option<DownloadItem> {
        let target = url.trim();
        if target.is_empty() {
            return None;
        }
        let list = self.downloads.read().await;
        list.iter()
            .find(|d| d.prefetch_prompt.is_none() && d.url.trim() == target)
            .cloned()
    }

    pub async fn start_queue(self: &Arc<Self>, queue_name: &str) -> Result<usize, String> {
        let target_q = {
            let trimmed = queue_name.trim();
            if trimmed.is_empty() { "main" } else { trimmed }
        };
        let mut resumed_count = 0usize;
        {
            let mut list = self.downloads.write().await;
            for item in list.iter_mut() {
                let item_q = if item.queue_name.trim().is_empty() {
                    "main"
                } else {
                    item.queue_name.trim()
                };
                if item_q.eq_ignore_ascii_case(target_q)
                    && matches!(item.status.as_str(), "paused" | "error")
                {
                    item.status = "queued".to_string();
                    item.error = None;
                    resumed_count += 1;
                }
            }
        }
        if resumed_count > 0 {
            self.persist_downloads().await;
            self.emit_downloads().await;
        }
        self.schedule_queue().await;
        Ok(resumed_count)
    }

    pub async fn set_download_queue(
        &self,
        id: &str,
        queue_name: &str,
    ) -> Result<(), String> {
        let clean: String = queue_name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect();
        let target_q = if clean.is_empty() {
            "main".to_string()
        } else {
            clean
        };
        {
            let mut list = self.downloads.write().await;
            let item = list
                .iter_mut()
                .find(|d| d.id == id)
                .ok_or_else(|| format!("Download '{}' not found", id))?;
            item.queue_name = target_q;
        }
        self.persist_downloads().await;
        self.emit_downloads().await;
        Ok(())
    }

    pub async fn stop_queue(self: &Arc<Self>, queue_name: &str) -> Result<usize, String> {
        let target_q = {
            let trimmed = queue_name.trim();
            if trimmed.is_empty() { "main" } else { trimmed }
        };
        let mut active_ids = Vec::new();
        let mut stopped_count = 0usize;
        {
            let mut list = self.downloads.write().await;
            for item in list.iter_mut() {
                let item_q = if item.queue_name.trim().is_empty() {
                    "main"
                } else {
                    item.queue_name.trim()
                };
                if item_q.eq_ignore_ascii_case(target_q)
                    && matches!(item.status.as_str(), "downloading" | "queued")
                {
                    if item.status == "downloading" {
                        active_ids.push(item.id.clone());
                    }
                    item.status = "paused".to_string();
                    item.speed_bytes_per_sec = 0;
                    item.eta_seconds = None;
                    stopped_count += 1;
                }
            }
        }
        if !active_ids.is_empty() {
            let controls = self.controls.lock().await;
            for id in &active_ids {
                if let Some((_, tx)) = controls.get(id) {
                    let _ = tx.send(ControlSignal::Pause);
                }
            }
        }
        if stopped_count > 0 {
            self.persist_downloads().await;
            self.emit_downloads().await;
        }
        Ok(stopped_count)
    }

    pub async fn move_download_priority(
        self: &Arc<Self>,
        id: &str,
        direction: &str,
    ) -> Result<(), String> {
        let dir = direction.trim().to_ascii_lowercase();
        if dir != "up" && dir != "down" {
            return Err(format!("Invalid priority direction '{}'", direction));
        }
        {
            let mut list = self.downloads.write().await;
            let idx = list
                .iter()
                .position(|d| d.id == id)
                .ok_or_else(|| "Download not found".to_string())?;
            if dir == "up" {
                list[idx].priority = list[idx].priority.saturating_add(1);
                if idx > 0 && list[idx - 1].status == "queued" {
                    list.swap(idx, idx - 1);
                }
            } else {
                list[idx].priority = list[idx].priority.saturating_sub(1);
                if idx + 1 < list.len() && list[idx + 1].status == "queued" {
                    list.swap(idx, idx + 1);
                }
            }
        }
        self.persist_downloads().await;
        self.emit_downloads().await;
        Ok(())
    }

    async fn increment_retry_count(&self, id: &str) {
        let mut list = self.downloads.write().await;
        if let Some(item) = list.iter_mut().find(|d| d.id == id) {
            item.retry_count = item.retry_count.saturating_add(1);
        }
    }

    pub async fn export_downloads_list(&self, path: String, format: String) -> Result<usize, String> {
        let fmt = format.trim().to_ascii_lowercase();
        if fmt != "txt" && fmt != "ef2" {
            return Err(format!("Unsupported export format '{}': expected 'txt' or 'ef2'", format));
        }
        let trimmed_path = path.trim();
        if trimmed_path.is_empty() {
            return Err("Export path cannot be empty".to_string());
        }
        let out_path = PathBuf::from(trimmed_path);
        let ext_matches = out_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(&fmt));
        if !ext_matches {
            return Err(format!("Export file path must end with .{}", fmt));
        }
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| format!("Failed creating export directory: {}", e))?;
            }
        }

        let urls: Vec<String> = {
            let list = self.downloads.read().await;
            list.iter().map(|d| d.url.clone()).collect()
        };
        let count = urls.len();
        let content = if fmt == "ef2" {
            let mut buf = String::new();
            for u in &urls {
                buf.push_str("<\n");
                buf.push_str(u);
                buf.push_str("\n>\n");
            }
            buf
        } else {
            let mut buf = urls.join("\n");
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf
        };

        tokio::fs::write(&out_path, content.as_bytes())
            .await
            .map_err(|e| format!("Failed writing export file: {}", e))?;
        Ok(count)
    }

    pub async fn parse_import_file(path: String) -> Result<Vec<String>, String> {
        let canon = tokio::fs::canonicalize(path.trim())
            .await
            .map_err(|_| format!("Import file not found: {}", path))?;
        let meta = tokio::fs::metadata(&canon)
            .await
            .map_err(|_| format!("Import file not found: {}", path))?;
        if !meta.is_file() || meta.len() > 5 * 1024 * 1024 {
            return Err("Invalid or oversized import file (max 5 MiB)".to_string());
        }
        let raw = tokio::fs::read_to_string(&canon)
            .await
            .map_err(|e| format!("Failed reading import file: {}", e))?;
        Ok(parse_ef2_and_txt_urls(&raw))
    }

    /// Removes all `"completed"` items from memory and `state.json` without deleting files on disk.
    pub async fn clear_completed_downloads(&self) -> Result<usize, String> {
        let removed = {
            let mut list = self.downloads.write().await;
            let before = list.len();
            list.retain(|d| d.status != "completed" || d.prefetch_prompt.is_some());
            before - list.len()
        };
        if removed > 0 {
            self.persist_downloads().await;
            self.emit_downloads().await;
        }
        Ok(removed)
    }

    pub async fn rename_download_file(
        &self,
        id: &str,
        new_filename: &str,
    ) -> Result<DownloadItem, String> {
        let safe_name = sanitize_filename(new_filename);
        if safe_name.trim().is_empty() {
            return Err("Filename cannot be empty".to_string());
        }

        let (old_path, new_path) = {
            let list = self.downloads.read().await;
            let item = list
                .iter()
                .find(|d| d.id == id)
                .ok_or_else(|| "Download not found".to_string())?;
            if item.status == "downloading" || item.status == "verifying" {
                return Err("Cannot rename an active download".to_string());
            }
            let old_p = PathBuf::from(&item.save_path);
            let parent = old_p.parent().unwrap_or_else(|| Path::new("."));
            let new_p = parent.join(&safe_name);
            (old_p, new_p)
        };

        let old_is_adaptive_tmp = old_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with(".hdm_"))
            .unwrap_or(false);
        let same_ci = old_path
            .to_string_lossy()
            .eq_ignore_ascii_case(&new_path.to_string_lossy());

        if new_path != old_path && !old_is_adaptive_tmp {
            if !same_ci && new_path.exists() {
                return Err(format!("A file named '{}' already exists", safe_name));
            }
            if old_path.exists() {
                tokio::fs::rename(&old_path, &new_path)
                    .await
                    .map_err(|e| format!("Failed renaming file on disk: {}", e))?;
            }
        }

        let updated = {
            let mut list = self.downloads.write().await;
            let item = list
                .iter_mut()
                .find(|d| d.id == id)
                .ok_or_else(|| "Download not found".to_string())?;
            item.filename = safe_name;
            if !old_is_adaptive_tmp {
                item.save_path = new_path.to_string_lossy().to_string();
            }
            item.category = categorize_filename(&item.filename);
            item.clone()
        };

        self.persist_downloads().await;
        self.emit_downloads().await;
        Ok(updated)
    }

    /// Removes `"completed"` items whose `save_path` no longer exists on disk.
    pub async fn cleanup_missing_downloads(&self) -> Result<usize, String> {
        let removed = {
            let mut list = self.downloads.write().await;
            let before = list.len();
            list.retain(|d| {
                d.status != "completed" || d.prefetch_prompt.is_some() || Path::new(&d.save_path).exists()
            });
            before - list.len()
        };
        if removed > 0 {
            self.persist_downloads().await;
            self.emit_downloads().await;
        }
        Ok(removed)
    }

    fn spawn_download_worker(
        self: &Arc<Self>,
        id: String,
        is_media: bool,
        worker_gen: u64,
        rx: watch::Receiver<ControlSignal>,
    ) {
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            let outcome = if is_media {
                engine.run_media_download(&id, rx).await
            } else {
                engine.run_http_download(&id, rx).await
            };

            let is_current_worker = {
                let mut map = engine.controls.lock().await;
                if map.get(&id).is_some_and(|(g, _)| *g == worker_gen) {
                    map.remove(&id);
                    true
                } else {
                    false
                }
            };
            if !is_current_worker {
                // Superseded by a newer resumed worker or cancelled; never clobber its state.
                return;
            }

            match outcome {
                Ok(ControlSignal::Run) => {
                    // Dialog-confirmed prefetch: move the staging file to the chosen destination.
                    let needs_move = engine
                        .downloads
                        .read()
                        .await
                        .iter()
                        .any(|d| d.id == id && d.final_path.is_some() && d.prefetch_prompt.is_none());
                    if needs_move {
                        let _ = engine.finalize_final_path(&id).await;
                    }
                    // Never trust "finished": the file must really exist and be non-empty.
                    let target_info = engine
                        .downloads
                        .read()
                        .await
                        .iter()
                        .find(|d| d.id == id)
                        .map(|d| (d.save_path.clone(), d.url.clone()));
                    let guard_err: Option<String> = match target_info.as_ref() {
                        Some((p, _)) => match tokio::fs::metadata(p).await {
                            Ok(m) if m.is_file() && m.len() > 0 => None,
                            Ok(m) if m.is_file() => {
                                Some("Download finished but the file is empty (0 bytes)".to_string())
                            }
                            Ok(_) => Some("Download target is not a regular file".to_string()),
                            Err(_) => {
                                Some("Download finished but the file is missing on disk".to_string())
                            }
                        },
                        None => None,
                    };

                    let (preserve_ts, scan_defender) = {
                        let s = engine.settings.read().await;
                        (s.preserve_server_timestamp, s.scan_with_defender)
                    };
                    let mtime = engine.server_mtimes.write().await.remove(&id);

                    if guard_err.is_none() {
                        if let Some((p, u)) = target_info.as_ref() {
                            apply_mark_of_the_web(Path::new(p), u);
                            if preserve_ts {
                                if let Some(ts) = mtime {
                                    let pb = PathBuf::from(p);
                                    let _ = tokio::task::spawn_blocking(move || {
                                        apply_server_timestamp(&pb, ts);
                                    })
                                    .await;
                                }
                            }
                        }
                    }

                    // Run auto-hash and optional Windows Defender scan BEFORE transitioning to
                    // "completed" so auto-open (openOnComplete) never launches an unscanned file.
                    let (auto_hash, needs_verifying) = {
                        let mut list = engine.downloads.write().await;
                        if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                            item.speed_bytes_per_sec = 0;
                            if let Some(msg) = &guard_err {
                                item.status = "error".to_string();
                                item.error = Some(msg.clone());
                                item.eta_seconds = None;
                                (None, false)
                            } else {
                                item.eta_seconds = Some(0);
                                let ah = if item.expected_hash.is_some() {
                                    Some((item.save_path.clone(), item.expected_hash.clone()))
                                } else {
                                    None
                                };
                                let verifying = ah.is_some() || scan_defender;
                                if verifying {
                                    item.status = "verifying".to_string();
                                } else {
                                    item.status = "completed".to_string();
                                    if let Some(ref mut hdrs) = item.headers {
                                        scrub_sensitive_headers(hdrs);
                                    }
                                }
                                (ah, verifying)
                            }
                        } else {
                            (None, false)
                        }
                    };

                    if guard_err.is_none() && needs_verifying {
                        engine.emit_downloads().await;

                        let mut hash_result: Option<Result<crate::models::HashResult, String>> = None;
                        if let Some((save_path, expected)) = auto_hash {
                            hash_result = Some(
                                hasher::compute_file_hashes(
                                    Path::new(&save_path),
                                    expected.as_deref(),
                                )
                                .await,
                            );
                        }

                        let defender_err: Option<String> = if scan_defender {
                            if let Some((save_path, _)) = target_info.as_ref() {
                                scan_file_with_defender(Path::new(save_path)).await.err()
                            } else {
                                None
                            }
                        } else {
                            None
                        };

                        let mut list = engine.downloads.write().await;
                        if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                            if let Some(hr_res) = hash_result {
                                match hr_res {
                                    Ok(hr) => {
                                        item.sha256 = Some(hr.sha256);
                                        item.md5 = Some(hr.md5);
                                        item.hash_matched = hr.matched;
                                    }
                                    Err(e) => {
                                        item.error =
                                            Some(format!("Hash verification failed: {}", e));
                                    }
                                }
                            }
                            if let Some(threat_msg) = defender_err {
                                item.status = "error".to_string();
                                item.error = Some(threat_msg);
                            } else {
                                item.status = "completed".to_string();
                            }
                            if let Some(ref mut hdrs) = item.headers {
                                scrub_sensitive_headers(hdrs);
                            }
                        }
                    }
                }
                Ok(ControlSignal::Pause) => {
                    let mut list = engine.downloads.write().await;
                    if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                        item.status = "paused".to_string();
                        item.speed_bytes_per_sec = 0;
                        item.eta_seconds = None;
                        for c in &mut item.chunks {
                            if c.status == "active" {
                                c.status = "pending".to_string();
                            }
                        }
                    }
                }
                Ok(ControlSignal::Cancel) => {
                    // Already removed by cancel_download
                }
                Err(err_msg) => {
                    let mut list = engine.downloads.write().await;
                    if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                        if item.status != "paused" {
                            item.status = "error".to_string();
                            item.error = Some(err_msg);
                            item.speed_bytes_per_sec = 0;
                            item.eta_seconds = None;
                        }
                    }
                }
            }

            engine.persist_downloads().await;
            engine.emit_downloads().await;
            engine.schedule_queue().await;
        });
    }

    async fn run_media_download(
        self: &Arc<Self>,
        id: &str,
        control_rx: watch::Receiver<ControlSignal>,
    ) -> Result<ControlSignal, String> {
        let (url, save_path, headers, speed_limit_kbps, ytdlp_opts) = {
            let list = self.downloads.read().await;
            let item = list
                .iter()
                .find(|d| d.id == id)
                .ok_or_else(|| "Download not found".to_string())?;
            let cfg = self.settings.read().await;
            let cookie = item
                .cookie_source
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| {
                    let s = cfg.cookie_source.trim();
                    if s.is_empty() { None } else { Some(s.to_string()) }
                });
            let item_connections = if item.connections == 0 {
                cfg.default_connections.clamp(1, 16)
            } else {
                item.connections.clamp(1, 16)
            };
            let opts = ytdlp::YtdlpOptions {
                media_format_id: item.media_format_id.clone(),
                audio_only: item.audio_only.unwrap_or(false),
                audio_format: item.audio_format.clone(),
                subtitle_lang: item.subtitle_lang.clone(),
                trim_start: item.trim_start.clone(),
                trim_end: item.trim_end.clone(),
                cookie_source: cookie,
                ffmpeg_location: ytdlp::resolve_ffmpeg_path(&cfg.ffmpeg_path),
                proxy_url: {
                    let p = cfg.proxy_url.trim();
                    if p.is_empty() { None } else { Some(p.to_string()) }
                },
                embed_metadata: item.embed_metadata.unwrap_or(cfg.embed_metadata),
                embed_thumbnail: item.embed_thumbnail.unwrap_or(cfg.embed_thumbnail),
                sponsorblock: item.sponsorblock.unwrap_or(cfg.sponsorblock),
                connections: item_connections,
            };
            (
                item.url.clone(),
                PathBuf::from(&item.save_path),
                item.headers.clone(),
                effective_limit_kbps(cfg.speed_limit_kbps, item.speed_limit_kbps),
                opts,
            )
        };

        let save_dir = save_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        // Native HLS/DASH fallback when yt-dlp is not installed.
        if media_parser::manifest_kind_from_url(&url).is_some() {
            let avail = tokio::task::spawn_blocking(|| ytdlp::is_tool_available("yt-dlp"))
                .await
                .unwrap_or(false);
            if !avail {
                return self.run_segmented_download(id, control_rx).await;
            }
        }

        let wants_direct_audio_m4a = ytdlp_opts.audio_only
            && ytdlp_opts
                .audio_format
                .as_deref()
                .map(str::trim)
                .is_none_or(|f| f.is_empty() || f.eq_ignore_ascii_case("m4a"))
            && ytdlp_opts.subtitle_lang.as_deref().is_none_or(|s| s.trim().is_empty())
            && ytdlp_opts.trim_start.as_deref().is_none_or(|s| s.trim().is_empty())
            && ytdlp_opts.trim_end.as_deref().is_none_or(|s| s.trim().is_empty())
            && !ytdlp_opts.sponsorblock;

        let wants_multi_conn = (!ytdlp_opts.audio_only || wants_direct_audio_m4a)
            && ytdlp_opts.subtitle_lang.as_deref().is_none_or(|s| s.trim().is_empty())
            && ytdlp_opts.trim_start.as_deref().is_none_or(|s| s.trim().is_empty())
            && ytdlp_opts.trim_end.as_deref().is_none_or(|s| s.trim().is_empty())
            && !ytdlp_opts.sponsorblock;

        // Fast-path:
        // - YouTube uses our cached pure-Rust Innertube ANDROID_VR direct Range streams (~0-170ms,
        //   no 7s yt-dlp cold boot/EJS overhead!), falling back cleanly to yt-dlp on any HTTP error.
        // - Non-YouTube sites resolve direct HTTPS streams via yt-dlp/native Douyin/TikTok resolvers.
        if wants_multi_conn && media_parser::manifest_kind_from_url(&url).is_none() {
            let has_ffmpeg = ytdlp_opts.ffmpeg_location.is_some();
            let resolved_opt = if ytdlp::is_youtube_host(&url) {
                ytdlp::resolve_youtube_innertube_streams(
                    &url,
                    ytdlp_opts.media_format_id.as_deref(),
                    ytdlp_opts.audio_only,
                    ytdlp_opts.audio_format.as_deref(),
                    has_ffmpeg,
                    ytdlp_opts.cookie_source.as_deref(),
                )
                .await
            } else if !ytdlp_opts.audio_only {
                ytdlp::resolve_adaptive_streams(
                    &url,
                    ytdlp_opts.media_format_id.as_deref(),
                    has_ffmpeg,
                    headers.as_ref(),
                    ytdlp_opts.cookie_source.as_deref(),
                )
                .await
                .ok()
                .flatten()
            } else {
                None
            };
            if let Some(resolved) = resolved_opt {
                let target_conns = self
                    .settings
                    .read()
                    .await
                    .default_connections
                    .clamp(1, MAX_CONNECTIONS);
                let existing_paths: Vec<String> = self
                    .downloads
                    .read()
                    .await
                    .iter()
                    .filter(|d| d.id != id)
                    .map(|d| d.save_path.clone())
                    .collect();

                if resolved.audio.is_none() {
                    // Single progressive direct HTTPS stream -> 8-connection HTTP Range directly!
                    // Use ONLY yt-dlp's exact signed stream headers (never mix mismatched browser Referer/Cookie!).
                    let stream = resolved.video;
                    let stream_headers = if stream.headers.is_empty() {
                        headers.clone()
                    } else {
                        Some(stream.headers)
                    };
                    let desired_filename =
                        sanitize_filename(&format!("{}.{}", resolved.title, stream.ext));
                    let (final_name, final_path) =
                        resolve_unique_save_path(&save_dir, &desired_filename, &existing_paths);

                    {
                        let mut list = self.downloads.write().await;
                        if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                            item.filename = final_name;
                            item.save_path = final_path.to_string_lossy().to_string();
                            item.connections = target_conns;
                            item.is_media = false;
                            item.direct_url = Some(stream.url.clone());
                            item.headers = stream_headers;
                        }
                    }
                    self.persist_downloads().await;
                    self.emit_downloads().await;
                    match self.run_http_download(id, control_rx.clone()).await {
                        Ok(sig) => return Ok(sig),
                        Err(_) => {
                            // Restore media state and fall back cleanly to yt-dlp
                            let _ = tokio::fs::remove_file(&final_path).await;
                            let mut list = self.downloads.write().await;
                            if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                item.is_media = true;
                                item.direct_url = None;
                                item.chunks.clear();
                                item.downloaded_size = 0;
                                item.headers = headers.clone();
                            }
                        }
                    }
                } else if let (Some(audio_stream), Some(ffmpeg_exe)) =
                    (resolved.audio, ytdlp_opts.ffmpeg_location.clone())
                {
                    // Adaptive 1080p/2K/4K/8K (Video + Audio):
                    // 1) Download Video stream via 8-connection HTTP Range engine
                    // 2) Download Audio stream via 8-connection HTTP Range engine
                    // 3) Fast mux Video + Audio -> final .mp4 via FFmpeg & clean up temp files!
                    // Use ONLY yt-dlp's exact signed http_headers (never mix browser Referer/Cookie -> avoids 403!).
                    let video_stream = resolved.video;
                    let desired_filename = sanitize_filename(&format!("{}.mp4", resolved.title));
                    let video_tmp = save_dir.join(format!(".hdm_{}_v.{}", id, video_stream.ext));
                    let audio_tmp = save_dir.join(format!(".hdm_{}_a.{}", id, audio_stream.ext));
                    let video_done_marker = save_dir.join(format!(".hdm_{}_v.done", id));

                    let (existing_save_path, existing_name) = {
                        let list = self.downloads.read().await;
                        list.iter()
                            .find(|d| d.id == id)
                            .map(|d| (d.save_path.clone(), d.filename.clone()))
                            .unwrap_or_default()
                    };
                    let already_in_adaptive = existing_save_path
                        == video_tmp.to_string_lossy().as_ref()
                        || existing_save_path == audio_tmp.to_string_lossy().as_ref();
                    let (final_name, final_path) = if already_in_adaptive && !existing_name.is_empty()
                    {
                        (existing_name.clone(), save_dir.join(&existing_name))
                    } else {
                        resolve_unique_save_path(&save_dir, &desired_filename, &existing_paths)
                    };

                    let v_headers = if video_stream.headers.is_empty() {
                        None
                    } else {
                        Some(video_stream.headers)
                    };

                    let video_already_done = video_done_marker.exists()
                        && tokio::fs::metadata(&video_tmp)
                            .await
                            .is_ok_and(|m| m.is_file() && m.len() > 0);

                    let v_outcome = if video_already_done {
                        Ok(ControlSignal::Run)
                    } else {
                        let combined_video_total = match (video_stream.filesize, audio_stream.filesize)
                        {
                            (Some(v), Some(a)) => Some(v.saturating_add(a)),
                            (Some(v), None) => Some(v),
                            _ => None,
                        };
                        {
                            let mut list = self.downloads.write().await;
                            if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                let resuming_video = item.save_path
                                    == video_tmp.to_string_lossy().as_ref()
                                    && item.resumable
                                    && !item.chunks.is_empty()
                                    && video_tmp.exists();
                                item.filename = final_name.clone();
                                item.connections = target_conns;
                                item.direct_url = Some(video_stream.url.clone());
                                item.headers = v_headers;
                                item.status_detail = None;
                                if !resuming_video {
                                    item.save_path = video_tmp.to_string_lossy().to_string();
                                    item.chunks.clear();
                                    item.downloaded_size = 0;
                                    item.total_size = combined_video_total;
                                    item.resumable = false;
                                }
                            }
                        }
                        self.persist_downloads().await;
                        self.emit_downloads().await;

                        self.run_http_download_with_phase(
                            id,
                            control_rx.clone(),
                            Some(AdaptivePhase {
                                base_offset: 0,
                                combined_total: combined_video_total,
                                other_track_estimate: audio_stream.filesize,
                            }),
                        )
                        .await
                    };

                    match v_outcome {
                        Ok(ControlSignal::Run) => {
                            if !video_already_done {
                                let _ = tokio::fs::write(&video_done_marker, b"done").await;
                            }
                            let v_actual = tokio::fs::metadata(&video_tmp)
                                .await
                                .map(|m| m.len())
                                .unwrap_or(0);
                            let combined_audio_total =
                                Some(v_actual.saturating_add(audio_stream.filesize.unwrap_or(0)));

                            // Download audio track via multi-connection HTTP Range, preserving partial audio on resume
                            let a_headers = if audio_stream.headers.is_empty() {
                                None
                            } else {
                                Some(audio_stream.headers)
                            };
                            {
                                let mut list = self.downloads.write().await;
                                if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                    let resuming_audio = item.save_path
                                        == audio_tmp.to_string_lossy().as_ref()
                                        && item.resumable
                                        && !item.chunks.is_empty()
                                        && audio_tmp.exists();
                                    item.filename = final_name.clone();
                                    item.connections = target_conns;
                                    item.direct_url = Some(audio_stream.url.clone());
                                    item.headers = a_headers;
                                    item.status_detail = None;
                                    if !resuming_audio {
                                        item.save_path = audio_tmp.to_string_lossy().to_string();
                                        item.chunks.clear();
                                        item.downloaded_size = v_actual;
                                        item.total_size = combined_audio_total;
                                        item.resumable = false;
                                    }
                                }
                            }
                            self.persist_downloads().await;
                            self.emit_downloads().await;

                            match self
                                .run_http_download_with_phase(
                                    id,
                                    control_rx.clone(),
                                    Some(AdaptivePhase {
                                        base_offset: v_actual,
                                        combined_total: combined_audio_total,
                                        other_track_estimate: None,
                                    }),
                                )
                                .await
                            {
                                Ok(ControlSignal::Run) => {
                                    // Signal FFmpeg muxing phase in UI
                                    {
                                        let mut list = self.downloads.write().await;
                                        if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                            item.status_detail =
                                                Some("Muxing Video + Audio...".to_string());
                                            item.speed_bytes_per_sec = 0;
                                            item.eta_seconds = None;
                                        }
                                    }
                                    self.emit_downloads().await;

                                    // Fast mux Video + Audio -> final container.
                                    // Stream-copy audio when already M4A/AAC (~50ms mux instead of multi-second re-encode).
                                    let audio_codec_arg = if audio_stream.ext.eq_ignore_ascii_case("m4a") {
                                        "copy"
                                    } else {
                                        "aac"
                                    };
                                    let mut ff = tokio::process::Command::new(&ffmpeg_exe);
                                    ff.arg("-y")
                                        .arg("-i")
                                        .arg(&video_tmp)
                                        .arg("-i")
                                        .arg(&audio_tmp)
                                        .arg("-map")
                                        .arg("0:v:0")
                                        .arg("-map")
                                        .arg("1:a:0")
                                        .arg("-c:v")
                                        .arg("copy")
                                        .arg("-c:a")
                                        .arg(audio_codec_arg)
                                        .arg("-movflags")
                                        .arg("+faststart")
                                        .arg("-shortest")
                                        .arg(&final_path)
                                        .stdin(std::process::Stdio::null())
                                        .stdout(std::process::Stdio::null())
                                        .stderr(std::process::Stdio::piped())
                                        .kill_on_drop(true);
                                    #[cfg(target_os = "windows")]
                                    {
                                        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                                        ff.creation_flags(CREATE_NO_WINDOW);
                                    }

                                    let ff_out = ff.output().await;
                                    let _ = tokio::fs::remove_file(&video_tmp).await;
                                    let _ = tokio::fs::remove_file(&audio_tmp).await;
                                    let _ = tokio::fs::remove_file(&video_done_marker).await;

                                    let ff_out = match ff_out {
                                        Ok(o) => o,
                                        Err(e) => {
                                            let mut list = self.downloads.write().await;
                                            if let Some(item) = list.iter_mut().find(|d| d.id == id)
                                            {
                                                item.status_detail = None;
                                            }
                                            return Err(format!("Failed spawning ffmpeg mux: {}", e));
                                        }
                                    };

                                    if !ff_out.status.success() {
                                        let _ = tokio::fs::remove_file(&final_path).await;
                                        let mut list = self.downloads.write().await;
                                        if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                            item.status_detail = None;
                                        }
                                        return Err(format!(
                                            "FFmpeg mux failed: {}",
                                            String::from_utf8_lossy(&ff_out.stderr).trim()
                                        ));
                                    }

                                    let final_len = tokio::fs::metadata(&final_path)
                                        .await
                                        .map(|m| m.len())
                                        .unwrap_or(0);
                                    if final_len == 0 {
                                        let mut list = self.downloads.write().await;
                                        if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                            item.status_detail = None;
                                        }
                                        return Err("Muxed output file is empty (0 bytes)".to_string());
                                    }

                                    {
                                        let mut list = self.downloads.write().await;
                                        if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                            item.filename = final_name;
                                            item.save_path = final_path.to_string_lossy().to_string();
                                            item.total_size = Some(final_len);
                                            item.downloaded_size = final_len;
                                            item.resumable = true;
                                            item.is_media = false;
                                            item.direct_url = None;
                                            item.status_detail = None;
                                        }
                                    }
                                    self.persist_downloads().await;
                                    self.emit_downloads().await;
                                    return Ok(ControlSignal::Run);
                                }
                                Ok(ControlSignal::Pause) => {
                                    // Preserve video_tmp, audio_tmp, and video_done_marker for seamless resume
                                    return Ok(ControlSignal::Pause);
                                }
                                Ok(sig) => {
                                    let _ = tokio::fs::remove_file(&video_tmp).await;
                                    let _ = tokio::fs::remove_file(&audio_tmp).await;
                                    let _ = tokio::fs::remove_file(&video_done_marker).await;
                                    return Ok(sig);
                                }
                                Err(_) => {
                                    let _ = tokio::fs::remove_file(&video_tmp).await;
                                    let _ = tokio::fs::remove_file(&audio_tmp).await;
                                    let _ = tokio::fs::remove_file(&video_done_marker).await;
                                    let mut list = self.downloads.write().await;
                                    if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                        item.save_path = final_path.to_string_lossy().to_string();
                                        item.direct_url = None;
                                        item.status_detail = None;
                                        item.chunks.clear();
                                        item.downloaded_size = 0;
                                        item.headers = headers.clone();
                                    }
                                }
                            }
                        }
                        Ok(ControlSignal::Pause) => {
                            // Preserve video_tmp for resume
                            return Ok(ControlSignal::Pause);
                        }
                        Ok(sig) => {
                            let _ = tokio::fs::remove_file(&video_tmp).await;
                            let _ = tokio::fs::remove_file(&audio_tmp).await;
                            let _ = tokio::fs::remove_file(&video_done_marker).await;
                            return Ok(sig);
                        }
                        Err(_) => {
                            // Direct HTTP rejected (e.g. expired/403 token) -> cleanly fall back to yt-dlp
                            let _ = tokio::fs::remove_file(&video_tmp).await;
                            let _ = tokio::fs::remove_file(&video_done_marker).await;
                            let mut list = self.downloads.write().await;
                            if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                item.save_path = final_path.to_string_lossy().to_string();
                                item.direct_url = None;
                                item.status_detail = None;
                                item.chunks.clear();
                                item.downloaded_size = 0;
                                item.headers = headers.clone();
                            }
                        }
                    }
                }
            }
        }

        let item_connections = ytdlp_opts.connections.clamp(1, 16);
        {
            let mut list = self.downloads.write().await;
            if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                item.resumable = true;
                item.connections = item_connections;
            }
        }
        self.emit_downloads().await;

        let desired_name = {
            let list = self.downloads.read().await;
            let (cur_save_path, cur_filename) = list
                .iter()
                .find(|d| d.id == id)
                .map(|d| (PathBuf::from(&d.save_path), d.filename.clone()))
                .unwrap_or_else(|| (save_path.clone(), String::new()));
            select_ytdlp_fallback_name(&cur_save_path, &cur_filename)
        };

        let downloads_ref = Arc::clone(&self.downloads);
        let id_owned = id.to_string();
        let mut completed_tracks_bytes: u64 = 0;
        let mut cur_track_dl: u64 = 0;
        let mut cur_track_tot: u64 = 0;

        let outcome = match ytdlp::run_ytdlp_download(
            &url,
            &save_dir,
            desired_name.as_deref(),
            headers.as_ref(),
            speed_limit_kbps,
            &ytdlp_opts,
            control_rx.clone(),
            move |upd| {
                if let Ok(mut list) = downloads_ref.try_write() {
                    if let Some(item) = list.iter_mut().find(|d| d.id == id_owned) {
                        if let Some(dl) = upd.downloaded_bytes {
                            if cur_track_dl > 0 && dl.saturating_add(65_536) < cur_track_dl {
                                completed_tracks_bytes = completed_tracks_bytes
                                    .saturating_add(cur_track_tot.max(cur_track_dl));
                                cur_track_tot = 0;
                            }
                            cur_track_dl = dl;
                            if let Some(tot) = upd.total_bytes {
                                cur_track_tot = tot.max(dl);
                            }
                            item.downloaded_size =
                                completed_tracks_bytes.saturating_add(cur_track_dl);
                            if cur_track_tot > 0 {
                                item.total_size =
                                    Some(completed_tracks_bytes.saturating_add(cur_track_tot));
                            }
                        } else if let Some(tot) = upd.total_bytes {
                            cur_track_tot = cur_track_tot.max(tot);
                            item.total_size =
                                Some(completed_tracks_bytes.saturating_add(cur_track_tot));
                        }
                        if let Some(spd) = upd.speed_bytes_per_sec {
                            item.speed_bytes_per_sec = spd;
                        }
                        if let Some(eta) = upd.eta_seconds {
                            item.eta_seconds = Some(eta);
                        }
                        item.resumable = true;
                        item.connections = item_connections;
                        if item.downloaded_size > 0 || item.total_size.is_some() {
                            item.chunks = synthesize_media_chunks(
                                item.downloaded_size,
                                item.total_size,
                                item_connections,
                                false,
                            );
                        }
                        if let Some(fp) = upd.final_filepath {
                            let p = Path::new(&fp);
                            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                                item.filename = name.to_string();
                            }
                            item.save_path = fp;
                        }
                    }
                }
            },
        )
        .await
        {
            Ok(out) => out,
            Err(yt_err) => {
                if ytdlp_opts.audio_only && ytdlp::is_tiktok_or_douyin_str(&url) {
                    if let Some((audio_url, _title)) = ytdlp::resolve_tikwm_audio_url(&url).await {
                        {
                            let mut list = self.downloads.write().await;
                            if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                                item.direct_url = Some(audio_url);
                                item.chunks.clear();
                                item.downloaded_size = 0;
                                item.error = None;
                                item.headers = None;
                                item.status_detail =
                                    Some("TikTok/Douyin audio fallback".to_string());
                            }
                        }
                        return self.run_http_download(id, control_rx).await;
                    }
                }
                return Err(yt_err);
            }
        };

        match outcome {
            YtdlpOutcome::Completed(verified) => {
                // Record the real, verified output (name/path/size) before reporting success.
                let mut list = self.downloads.write().await;
                if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                    if let Some(name) = verified.path.file_name().and_then(|n| n.to_str()) {
                        item.filename = name.to_string();
                    }
                    item.save_path = verified.path.to_string_lossy().to_string();
                    item.downloaded_size = verified.size;
                    item.total_size = Some(verified.size);
                    item.resumable = true;
                    item.connections = item_connections;
                    item.chunks = synthesize_media_chunks(
                        verified.size,
                        Some(verified.size),
                        item_connections,
                        true,
                    );
                }
                Ok(ControlSignal::Run)
            }
            YtdlpOutcome::Paused => Ok(ControlSignal::Pause),
            YtdlpOutcome::Cancelled => Ok(ControlSignal::Cancel),
        }
    }

    pub async fn pause_all_downloads(self: &Arc<Self>) -> Result<usize, String> {
        let ids: Vec<String> = self
            .downloads
            .read()
            .await
            .iter()
            .filter(|d| d.status == "downloading" || d.status == "queued")
            .map(|d| d.id.clone())
            .collect();
        let n = ids.len();
        for id in ids {
            let _ = self.pause_download(&id).await;
        }
        Ok(n)
    }

    pub async fn resume_all_downloads(self: &Arc<Self>) -> Result<usize, String> {
        let ids: Vec<String> = self
            .downloads
            .read()
            .await
            .iter()
            .filter(|d| d.status == "paused" || d.status == "error")
            .map(|d| d.id.clone())
            .collect();
        let n = ids.len();
        for id in ids {
            let _ = self.resume_download(&id).await;
        }
        Ok(n)
    }

    /// Replaces the URL/headers of a paused or failed download (expired link) while keeping
    /// every byte already on disk and all chunk progress, then re-queues it.
    pub async fn refresh_download_url(
        self: &Arc<Self>,
        req: RefreshUrlRequest,
    ) -> Result<DownloadItem, String> {
        let new_url = validate_url(&req.new_url)?;

        let (old_url, old_total, old_headers, status, is_media, segmented) = {
            let list = self.downloads.read().await;
            let it = list
                .iter()
                .find(|d| d.id == req.id)
                .ok_or_else(|| format!("Download '{}' not found", req.id))?;
            (
                it.url.clone(),
                it.total_size,
                it.headers.clone(),
                it.status.clone(),
                it.is_media,
                it.segmented,
            )
        };

        match status.as_str() {
            "downloading" | "verifying" => {
                return Err("Pause the download before refreshing its link".to_string())
            }
            "completed" => return Err("Download is already completed".to_string()),
            _ => {}
        }

        let headers = match req.headers.clone() {
            Some(explicit) => Some(explicit),
            None => old_headers.map(|mut inherited| {
                let same_site = Url::parse(&old_url)
                    .map(|old_u| shares_same_registrable_domain(&old_u, &new_url))
                    .unwrap_or(false);
                if !same_site {
                    scrub_sensitive_headers(&mut inherited);
                }
                inherited
            }),
        };

        // Guard against pointing a half-finished file at a different resource.
        if !is_media && !segmented {
            if let Ok(probe) = self.probe_url(new_url.as_str(), headers.as_ref()).await {
                if let (Some(old), Some(new)) = (old_total, probe.total_size) {
                    if old != new {
                        return Err(format!(
                            "New link points to a file of a different size ({} vs {} bytes)",
                            new, old
                        ));
                    }
                }
            }
        }

        {
            let mut list = self.downloads.write().await;
            let it = list
                .iter_mut()
                .find(|d| d.id == req.id)
                .ok_or_else(|| format!("Download '{}' not found", req.id))?;
            it.url = new_url.to_string();
            it.headers = headers;
            it.status = "queued".to_string();
            it.error = None;
            it.speed_bytes_per_sec = 0;
            it.eta_seconds = None;
            for c in &mut it.chunks {
                if c.status == "error" || c.status == "active" {
                    c.status = "pending".to_string();
                }
            }
        }

        self.persist_downloads().await;
        self.emit_downloads().await;
        self.schedule_queue().await;

        self.downloads
            .read()
            .await
            .iter()
            .find(|d| d.id == req.id)
            .cloned()
            .ok_or_else(|| format!("Download '{}' not found", req.id))
    }

    // ───────────────────────────── Scheduler ─────────────────────────────

    async fn emit_scheduler_event(&self, kind: &str, action: &str) {
        let handle = self.app_handle.read().await.clone();
        if let Some(app) = handle {
            let _ = app.emit(
                "scheduler-event",
                SchedulerEvent {
                    kind: kind.to_string(),
                    action: action.to_string(),
                },
            );
        }
    }

    /// Window opened: resume everything the scheduler paused, then start queued items.
    pub async fn scheduler_open_window(self: &Arc<Self>) {
        let ids: Vec<String> = self.scheduler_paused.lock().await.drain().collect();
        for id in ids {
            let _ = self.resume_download(&id).await;
        }
        self.schedule_queue().await;
        self.emit_scheduler_event("window-opened", "").await;
    }

    /// Window closed: pause all active downloads, remembering them for the next window.
    pub async fn scheduler_close_window(self: &Arc<Self>) {
        let ids: Vec<String> = self
            .downloads
            .read()
            .await
            .iter()
            .filter(|d| d.status == "downloading")
            .map(|d| d.id.clone())
            .collect();
        for id in ids {
            self.scheduler_paused.lock().await.insert(id.clone());
            let _ = self.pause_download(&id).await;
        }
        self.emit_scheduler_event("window-closed", "").await;
    }

    pub async fn reload_site_logins(&self) {
        let recs = tokio::task::spawn_blocking(crate::site_logins::load_records)
            .await
            .unwrap_or_default();
        *self.site_logins.write().await = recs;
    }

    /// Checks completed items in a Synchronization Queue (`sync_enabled == true`):
    /// if the server's `Content-Length` or `Last-Modified` changed, resets and re-queues them.
    pub async fn sync_queue_once(self: &Arc<Self>, queue_name: &str) -> usize {
        let candidates: Vec<(String, String, Option<HashMap<String, String>>, Option<u64>, String)> = {
            let list = self.downloads.read().await;
            list.iter()
                .filter(|d| {
                    d.status == "completed"
                        && !d.is_media
                        && d.queue_name.eq_ignore_ascii_case(queue_name)
                })
                .map(|d| (d.id.clone(), d.url.clone(), d.headers.clone(), d.total_size, d.save_path.clone()))
                .collect()
        };
        if candidates.is_empty() {
            return 0;
        }
        let client = self.http_client();
        let mut changed_ids = Vec::new();
        for (id, url, base_hdrs, prev_len, save_path) in candidates {
            let hdrs = self.headers_with_auth(&id, &url, base_hdrs.as_ref()).await;
            let hdr_map = build_header_map(hdrs.as_ref());
            let Ok(resp) = tokio::time::timeout(
                Duration::from_secs(12),
                client.head(&url).headers(hdr_map).send(),
            )
            .await
            else {
                continue;
            };
            let Ok(resp) = resp else { continue };
            if !resp.status().is_success() {
                continue;
            }
            let remote_len = resp
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());
            let remote_mtime = resp
                .headers()
                .get(LAST_MODIFIED)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_http_last_modified);

            let size_changed = matches!((prev_len, remote_len), (Some(a), Some(b)) if a != b);
            let mtime_changed = match (std::fs::metadata(&save_path).and_then(|m| m.modified()).ok(), remote_mtime) {
                (Some(local_mt), Some(rmt)) => rmt > local_mt + Duration::from_secs(2),
                _ => false,
            };
            if size_changed || mtime_changed {
                changed_ids.push(id);
            }
        }
        if changed_ids.is_empty() {
            return 0;
        }
        let count = changed_ids.len();
        {
            let mut list = self.downloads.write().await;
            for item in list.iter_mut() {
                if changed_ids.contains(&item.id) {
                    item.status = "queued".to_string();
                    item.downloaded_size = 0;
                    item.chunks.clear();
                    item.error = None;
                    item.sha256 = None;
                    item.md5 = None;
                    item.hash_matched = None;
                }
            }
        }
        self.persist_downloads().await;
        self.emit_downloads().await;
        self.schedule_queue().await;
        count
    }

    pub fn start_sync_queues_loop(self: &Arc<Self>) {
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            let mut last_run: HashMap<String, Instant> = HashMap::new();
            loop {
                let sync_queues = {
                    let s = engine.settings.read().await;
                    s.queues
                        .iter()
                        .filter(|q| q.sync_enabled)
                        .map(|q| (q.name.clone(), q.sync_interval_mins.max(1)))
                        .collect::<Vec<_>>()
                };
                if sync_queues.is_empty() {
                    // Zero-wakeup while no synchronization queue is enabled
                    engine.sync_notify.notified().await;
                    continue;
                }
                for (qname, mins) in sync_queues {
                    let due = last_run
                        .get(&qname)
                        .map_or(true, |t| t.elapsed() >= Duration::from_secs(u64::from(mins) * 60));
                    if due {
                        last_run.insert(qname.clone(), Instant::now());
                        let _ = engine.sync_queue_once(&qname).await;
                    }
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                    _ = engine.sync_notify.notified() => {}
                }
            }
        });
    }

    pub fn start_scheduler(self: &Arc<Self>) {
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            let mut prev_allowed: Option<bool> = None;
            let mut had_active = false;

            loop {
                let cfg = engine.settings.read().await.scheduler.clone();
                if !cfg.enabled {
                    prev_allowed = None;
                    had_active = false;
                    // Zero-wakeup while scheduler is disabled
                    engine.scheduler_notify.notified().await;
                    continue;
                }

                let allowed = scheduler_allows_now(&cfg);
                if prev_allowed != Some(allowed) {
                    if allowed {
                        engine.scheduler_open_window().await;
                    } else {
                        engine.scheduler_close_window().await;
                    }
                    prev_allowed = Some(allowed);
                }

                let (active, queued) = {
                    let list = engine.downloads.read().await;
                    (
                        list.iter()
                            .filter(|d| d.status == "downloading" || d.status == "verifying")
                            .count(),
                        list.iter().filter(|d| d.status == "queued").count(),
                    )
                };
                if active > 0 {
                    had_active = true;
                } else if had_active
                    && queued == 0
                    && engine.scheduler_paused.lock().await.is_empty()
                {
                    had_active = false;
                    engine.emit_scheduler_event("completed", &cfg.on_complete).await;
                    run_completion_action(&cfg.on_complete);
                }

                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                    _ = engine.scheduler_notify.notified() => {}
                }
            }
        });
    }

    // ───────────────────────── Native HLS / DASH ─────────────────────────

    async fn run_segmented_download(
        self: &Arc<Self>,
        id: &str,
        mut control_rx: watch::Receiver<ControlSignal>,
    ) -> Result<ControlSignal, String> {
        let snap = {
            self.downloads
                .read()
                .await
                .iter()
                .find(|d| d.id == id)
                .cloned()
                .ok_or_else(|| "Download not found".to_string())?
        };

        let header_map = build_header_map(snap.headers.as_ref());
        let hint = media_parser::manifest_kind_from_url(&snap.url);
        let client = self.http_client();
        let plan =
            media_parser::resolve_segment_plan(&client, &snap.url, &header_map, hint).await?;
        let urls = plan.all_urls();
        let origin_is_internal = Url::parse(&snap.url)
            .map(|u| is_internal_or_private_url(&u))
            .unwrap_or(false);
        if urls.iter().any(|u| {
            (u.scheme() != "http" && u.scheme() != "https")
                || is_link_local_or_unspecified_url(u)
                || (!origin_is_internal && is_internal_or_private_url(u))
        }) {
            return Err("Manifest references a disallowed or internal segment URL".to_string());
        }

        let mut tasks: Vec<media_parser::SegmentSpec> =
            Vec::with_capacity(plan.segment_specs.len() + 1);
        if let Some(init_url) = &plan.init {
            tasks.push(media_parser::SegmentSpec {
                url: init_url.clone(),
                byte_range: plan.init_byte_range,
                crypto: plan.init_crypto.clone(),
            });
        }
        tasks.extend(plan.segment_specs.iter().cloned());
        let total = tasks.len();

        let resume_ok = snap.segmented
            && snap.chunks.len() == 1
            && snap.chunks[0].end as usize + 1 == total
            && Path::new(&snap.save_path).exists();

        let mut done_segments: usize = 0;
        let mut written: u64 = 0;
        let save_path: PathBuf;

        if resume_ok {
            save_path = PathBuf::from(&snap.save_path);
            let file_len = tokio::fs::metadata(&save_path)
                .await
                .map(|m| m.len())
                .unwrap_or(0);
            if file_len >= snap.downloaded_size {
                done_segments = snap.chunks[0].downloaded as usize;
                written = snap.downloaded_size;
            }
        } else {
            let cur = PathBuf::from(&snap.save_path);
            let ext_lc = cur
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            let mut path = cur.clone();
            let mut fname = snap.filename.clone();
            if matches!(ext_lc.as_str(), "m3u8" | "mpd") {
                let stem = Path::new(&snap.filename)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("download")
                    .to_string();
                let parent = cur
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                let existing: Vec<String> = self
                    .downloads
                    .read()
                    .await
                    .iter()
                    .filter(|d| d.id != id)
                    .map(|d| d.save_path.clone())
                    .collect();
                let (n, p) = resolve_unique_save_path(
                    &parent,
                    &format!("{}.{}", stem, plan.ext),
                    &existing,
                );
                fname = n;
                path = p;
            }
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| format!("Failed to create directory {:?}: {}", parent, e))?;
            }
            tokio::fs::File::create(&path)
                .await
                .map_err(|e| format!("Failed to create {:?}: {}", path, e))?;
            save_path = path;

            {
                let mut list = self.downloads.write().await;
                if let Some(it) = list.iter_mut().find(|d| d.id == id) {
                    it.filename = fname;
                    it.save_path = save_path.to_string_lossy().to_string();
                }
            }
        }

        {
            let mut list = self.downloads.write().await;
            if let Some(it) = list.iter_mut().find(|d| d.id == id) {
                it.segmented = true;
                it.is_media = false;
                it.resumable = true;
                it.total_size = None;
                it.downloaded_size = written;
                it.chunks = vec![ChunkProgress {
                    id: 0,
                    start: 0,
                    end: total.saturating_sub(1) as u64,
                    downloaded: done_segments as u64,
                    status: "active".to_string(),
                }];
            }
        }
        self.persist_downloads().await;
        self.emit_downloads().await;

        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&save_path)
            .await
            .map_err(|e| format!("Failed to open {:?}: {}", save_path, e))?;
        file.set_len(written)
            .await
            .map_err(|e| format!("Failed to truncate {:?}: {}", save_path, e))?;
        file.seek(SeekFrom::Start(written))
            .await
            .map_err(|e| format!("Seek error: {}", e))?;

        let manifest_url = Url::parse(&snap.url).map_err(|e| format!("Invalid manifest URL: {}", e))?;
        let same_site_hdrs = Arc::new(header_map.clone());
        let mut cross_map = header_map;
        cross_map.remove("cookie");
        cross_map.remove("cookie2");
        cross_map.remove(reqwest::header::AUTHORIZATION);
        cross_map.remove(reqwest::header::PROXY_AUTHORIZATION);
        let cross_site_hdrs = Arc::new(cross_map);
        let client = self.http_client();

        // Fetch and cache any unique AES-128 decryption keys referenced by the playlist.
        let mut key_cache: HashMap<String, [u8; 16]> = HashMap::new();
        for task in &tasks {
            if let Some(c) = &task.crypto {
                let k_str = c.key_url.as_str().to_string();
                if !key_cache.contains_key(&k_str) {
                    let hdrs = if shares_same_registrable_domain(&manifest_url, &c.key_url) {
                        &same_site_hdrs
                    } else {
                        &cross_site_hdrs
                    };
                    let key_bytes =
                        fetch_segment(&client, &k_str, hdrs, None, MAX_HLS_KEY_BYTES).await?;
                    if key_bytes.len() != 16 {
                        return Err(format!(
                            "Invalid AES-128 key length ({} bytes) from {}",
                            key_bytes.len(),
                            k_str
                        ));
                    }
                    let mut arr = [0u8; 16];
                    arr.copy_from_slice(&key_bytes);
                    key_cache.insert(k_str, arr);
                }
            }
        }
        let key_cache = Arc::new(key_cache);
        let tasks = Arc::new(tasks);
        let workers = 6usize;

        let mut stream = Box::pin(
            futures_util::stream::iter(done_segments..total)
                .map(move |i| {
                    let client = client.clone();
                    let tasks = Arc::clone(&tasks);
                    let key_cache = Arc::clone(&key_cache);
                    let hdrs = if shares_same_registrable_domain(&manifest_url, &tasks[i].url) {
                        Arc::clone(&same_site_hdrs)
                    } else {
                        Arc::clone(&cross_site_hdrs)
                    };
                    async move {
                        let spec = &tasks[i];
                        let raw = fetch_segment(
                            &client,
                            spec.url.as_str(),
                            &hdrs,
                            spec.byte_range,
                            MAX_SEGMENT_BYTES,
                        )
                        .await?;
                        if let Some(c) = &spec.crypto {
                            let key = key_cache
                                .get(c.key_url.as_str())
                                .ok_or_else(|| "Missing cached AES-128 key".to_string())?;
                            let dec = media_parser::decrypt_aes128_cbc(&raw, key, &c.iv)?;
                            Ok((i, dec))
                        } else {
                            Ok((i, raw))
                        }
                    }
                })
                .buffered(workers),
        );

        loop {
            if *control_rx.borrow() != ControlSignal::Run {
                let _ = file.flush().await;
                return Ok(*control_rx.borrow());
            }

            tokio::select! {
                biased;
                changed = control_rx.changed() => {
                    if changed.is_ok() && *control_rx.borrow() != ControlSignal::Run {
                        let _ = file.flush().await;
                        return Ok(*control_rx.borrow());
                    }
                }
                next = stream.next() => {
                    match next {
                        Some(Ok((i, bytes))) => {
                            self.throttle(id, bytes.len()).await;
                            file.write_all(&bytes)
                                .await
                                .map_err(|e| format!("Segment write error: {}", e))?;
                            written += bytes.len() as u64;
                            done_segments = i + 1;
                            let mut list = self.downloads.write().await;
                            if let Some(it) = list.iter_mut().find(|d| d.id == id) {
                                it.downloaded_size = written;
                                if let Some(c) = it.chunks.first_mut() {
                                    c.downloaded = done_segments as u64;
                                    c.status = "active".to_string();
                                }
                            }
                        }
                        Some(Err(e)) => {
                            let _ = file.flush().await;
                            self.update_chunk_state(id, 0, done_segments as u64, "error").await;
                            return Err(e);
                        }
                        None => break,
                    }
                }
            }
        }

        file.flush()
            .await
            .map_err(|e| format!("Failed to flush output: {}", e))?;

        {
            let mut list = self.downloads.write().await;
            if let Some(it) = list.iter_mut().find(|d| d.id == id) {
                it.total_size = Some(written);
                it.downloaded_size = written;
                if let Some(c) = it.chunks.first_mut() {
                    c.downloaded = total as u64;
                    c.status = "done".to_string();
                }
            }
        }
        Ok(ControlSignal::Run)
    }

    async fn probe_url(
        &self,
        url: &str,
        headers: Option<&HashMap<String, String>>,
    ) -> Result<ProbeInfo, String> {
        // Reuse the result from the confirm dialog probe (same URL within TTL) so the
        // download starts immediately instead of paying the round-trips again.
        if let Ok(mut cache) = self.probe_cache.lock() {
            cache.retain(|_, (t, _)| t.elapsed() < PROBE_CACHE_TTL);
            if let Some((_, info)) = cache.get(url) {
                return Ok(info.clone());
            }
        }

        let header_map = build_header_map(headers);
        let client = self.http_client();

        let mut info = ProbeInfo {
            total_size: None,
            resumable: false,
            filename: None,
            manifest: None,
            content_type: None,
            final_url: None,
            last_modified: None,
        };

        fn absorb_common(info: &mut ProbeInfo, resp: &reqwest::Response) {
            info.final_url = Some(resp.url().to_string());
            let h = resp.headers();
            if info.last_modified.is_none() {
                if let Some(lm) = h.get(LAST_MODIFIED).and_then(|v| v.to_str().ok()) {
                    info.last_modified = parse_http_last_modified(lm);
                }
            }
            if let Some(ct) = h.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()) {
                info.content_type = Some(ct.to_string());
                if info.manifest.is_none() {
                    info.manifest = media_parser::manifest_kind_from_content_type(ct);
                }
            }
            if info.filename.is_none() {
                if let Some(cd) = h.get(CONTENT_DISPOSITION).and_then(|v| v.to_str().ok()) {
                    info.filename = parse_content_disposition_filename(cd);
                }
            }
        }

        // Step 1 (single round-trip, like IDM's first connection): GET Range: bytes=0-0.
        // A 206 answers size + resume support + filename at once; we never read the body.
        let mut range_headers = header_map.clone();
        range_headers.insert(RANGE, HeaderValue::from_static("bytes=0-0"));
        let get_res = tokio::time::timeout(
            RESPONSE_HEADER_TIMEOUT,
            client.get(url).headers(range_headers).send(),
        )
        .await;

        let mut got_answer = false;
        if let Ok(Ok(resp)) = get_res {
            let status = resp.status();
            if status == reqwest::StatusCode::PARTIAL_CONTENT {
                got_answer = true;
                info.resumable = true;
                info.total_size = resp
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_total_from_content_range);
                absorb_common(&mut info, &resp);
            } else if status.is_success() {
                // Server ignored Range: full body follows (dropped unread). Size from Content-Length.
                got_answer = true;
                info.total_size = resp
                    .headers()
                    .get(CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok());
                info.resumable = resp
                    .headers()
                    .get(ACCEPT_RANGES)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|ar| ar.to_ascii_lowercase().contains("bytes"));
                absorb_common(&mut info, &resp);
            }
        }

        // Step 2: HEAD fallback only when the ranged GET was rejected or lacked a size.
        let is_presigned_s3_or_r2 =
            url.contains("X-Amz-Signature=") || url.contains("X-Amz-Algorithm=");
        if (!got_answer || info.total_size.is_none()) && !is_presigned_s3_or_r2 {
            if let Ok(Ok(resp)) =
                tokio::time::timeout(RESPONSE_HEADER_TIMEOUT, client.head(url).headers(header_map).send()).await
            {
                if resp.status().is_success() {
                    got_answer = true;
                    if info.total_size.is_none() {
                        info.total_size = resp
                            .headers()
                            .get(CONTENT_LENGTH)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.parse::<u64>().ok());
                    }
                    if !info.resumable {
                        info.resumable = resp
                            .headers()
                            .get(ACCEPT_RANGES)
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|ar| ar.to_ascii_lowercase().contains("bytes"));
                    }
                    absorb_common(&mut info, &resp);
                }
            }
        }

        if got_answer {
            if let Ok(mut cache) = self.probe_cache.lock() {
                cache.insert(url.to_string(), (Instant::now(), info.clone()));
            }
        }
        Ok(info)
    }

    async fn run_http_download(
        self: &Arc<Self>,
        id: &str,
        control_rx: watch::Receiver<ControlSignal>,
    ) -> Result<ControlSignal, String> {
        self.run_http_download_with_phase(id, control_rx, None)
            .await
    }

    async fn run_http_download_with_phase(
        self: &Arc<Self>,
        id: &str,
        control_rx: watch::Receiver<ControlSignal>,
        adaptive: Option<AdaptivePhase>,
    ) -> Result<ControlSignal, String> {
        let item_snapshot = {
            self.downloads
                .read()
                .await
                .iter()
                .find(|d| d.id == id)
                .cloned()
                .ok_or_else(|| "Download not found".to_string())?
        };

        let expected_disk_len = item_snapshot
            .chunks
            .iter()
            .map(|c| c.end.saturating_add(1))
            .max()
            .unwrap_or(0);
        let is_resuming = item_snapshot.resumable
            && !item_snapshot.chunks.is_empty()
            && item_snapshot.total_size.is_some()
            && expected_disk_len > 0
            && std::fs::metadata(&item_snapshot.save_path)
                .map(|m| m.is_file() && m.len() == expected_disk_len)
                .unwrap_or(false);

        let effective_url = item_snapshot
            .direct_url
            .clone()
            .unwrap_or_else(|| item_snapshot.url.clone());

        // Native HLS/DASH path (previously segmented items resume here too).
        if item_snapshot.segmented || media_parser::manifest_kind_from_url(&effective_url).is_some() {
            return self.run_segmented_download(id, control_rx).await;
        }

        let effective_headers = self
            .headers_with_auth(id, &effective_url, item_snapshot.headers.as_ref())
            .await;

        let (save_path, total_size, resumable, chunks) = if is_resuming {
            let chunk_sum: u64 = item_snapshot.chunks.iter().map(|c| c.downloaded).sum();
            let base = adaptive.map_or(0, |p| p.base_offset);
            {
                let mut list = self.downloads.write().await;
                if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                    item.downloaded_size = base.saturating_add(chunk_sum);
                }
            }
            (
                PathBuf::from(&item_snapshot.save_path),
                item_snapshot.total_size,
                true,
                item_snapshot.chunks.clone(),
            )
        } else {
            // Fresh probe
            let probe = self
                .probe_url(&effective_url, effective_headers.as_ref())
                .await?;
            if let Some(lm) = probe.last_modified {
                self.server_mtimes.write().await.insert(id.to_string(), lm);
            }

            if probe.manifest.is_some() {
                return self.run_segmented_download(id, control_rx).await;
            }

            let mut updated_save_path = PathBuf::from(&item_snapshot.save_path);
            let mut updated_filename = item_snapshot.filename.clone();

            // If server returned a Content-Disposition filename and user had generic placeholder, adopt it
            // (never for a staged prefetch or an item whose destination the user already chose).
            let mut adopted_server_name = false;
            if adaptive.is_none()
                && item_snapshot.prefetch_prompt.is_none()
                && item_snapshot.final_path.is_none()
            {
                if let Some(server_name) = probe.filename {
                    if is_placeholder_filename(&item_snapshot.filename)
                        && !is_placeholder_filename(&server_name)
                    {
                        let parent = updated_save_path
                            .parent()
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|| PathBuf::from("."));
                        let existing_paths: Vec<String> = self
                            .downloads
                            .read()
                            .await
                            .iter()
                            .filter(|d| d.id != id)
                            .map(|d| d.save_path.clone())
                            .collect();
                        let (new_name, new_path) =
                            resolve_unique_save_path(&parent, &server_name, &existing_paths);
                        updated_filename = new_name;
                        updated_save_path = new_path;
                        adopted_server_name = true;
                    }
                }
            }

            if let Some(parent) = updated_save_path.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| format!("Failed to create directory {:?}: {}", parent, e))?;
                if let Some(sz) = probe.total_size {
                    if sz > 0 {
                        check_free_disk_space(parent, sz)?;
                    }
                }
            }

            let new_chunks = match (probe.resumable, probe.total_size) {
                (true, Some(sz)) if sz > 0 => {
                    // Pre-allocate target file to exact total_size
                    let prealloc_path = updated_save_path.clone();
                    tokio::task::spawn_blocking(move || -> Result<(), String> {
                        let f = std::fs::OpenOptions::new()
                            .create(true)
                            .write(true)
                            .truncate(true)
                            .open(&prealloc_path)
                            .map_err(|e| format!("Failed to create target file: {}", e))?;
                        f.set_len(sz)
                            .map_err(|e| format!("Failed to pre-allocate {} bytes: {}", sz, e))?;
                        Ok(())
                    })
                    .await
                    .map_err(|e| format!("Pre-allocation task panicked: {}", e))??;

                    split_chunks(sz, self.effective_connections(&effective_url, item_snapshot.connections).await)
                }
                (_, Some(sz)) => {
                    vec![ChunkProgress {
                        id: 0,
                        start: 0,
                        end: sz.saturating_sub(1),
                        downloaded: 0,
                        status: "pending".to_string(),
                    }]
                }
                (_, None) => {
                    vec![ChunkProgress {
                        id: 0,
                        start: 0,
                        end: 0,
                        downloaded: 0,
                        status: "pending".to_string(),
                    }]
                }
            };

            let effective_total = match adaptive {
                Some(phase) => match probe.total_size {
                    Some(track_sz) => Some(
                        phase
                            .base_offset
                            .saturating_add(track_sz)
                            .saturating_add(phase.other_track_estimate.unwrap_or(0)),
                    ),
                    None => phase.combined_total,
                },
                None => probe.total_size,
            };
            let base_offset = adaptive.map_or(0, |p| p.base_offset);

            {
                let mut list = self.downloads.write().await;
                if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                    item.filename = updated_filename.clone();
                    item.save_path = updated_save_path.to_string_lossy().to_string();
                    if adopted_server_name {
                        item.category = categorize_filename(&updated_filename);
                    }
                    item.total_size = effective_total;
                    item.resumable = probe.resumable && probe.total_size.is_some();
                    item.downloaded_size = base_offset;
                    item.chunks = new_chunks.clone();
                }
            }
            self.persist_downloads().await;
            self.emit_downloads().await;

            (
                updated_save_path,
                probe.total_size,
                probe.resumable && probe.total_size.is_some(),
                new_chunks,
            )
        };

        if resumable && total_size.is_some_and(|s| s > 0) && !chunks.is_empty() {
            self.run_multi_chunk_download(
                id,
                &effective_url,
                effective_headers.as_ref(),
                &save_path,
                chunks,
                control_rx,
            )
            .await
        } else {
            self.run_single_stream_download(
                id,
                &effective_url,
                effective_headers.as_ref(),
                &save_path,
                adaptive.map_or(0, |p| p.base_offset),
                control_rx,
            )
            .await
        }
    }

    /// Probes URL metadata (filename, total size, resume support, category) for the
    /// IDM-style "Download File Info" confirmation dialog.
    pub async fn probe_url_info(
        &self,
        url: &str,
        headers: Option<&HashMap<String, String>>,
    ) -> Result<ProbeUrlResult, String> {
        let parsed = validate_url(url)?;
        let client = self.http_client();
        let hdr_map = build_header_map(headers);
        let (target_url, gdrive_name) = match gdrive::resolve_gdrive_download(
            &client,
            parsed.as_str(),
            Some(&hdr_map),
        )
        .await
        {
            Ok(Some((direct, name))) => (direct, name),
            _ => (parsed.to_string(), None),
        };
        let probe = self.probe_url(&target_url, headers).await?;
        let is_gdrive = gdrive::extract_gdrive_file_id(parsed.as_str()).is_some();
        let probe_filename = probe.filename.map(|s| sanitize_filename(&s));
        let filename = probe_filename
            .clone()
            .or(gdrive_name.clone())
            .or_else(|| {
                if is_gdrive {
                    None
                } else {
                    extract_filename_from_url(&parsed)
                }
            })
            .unwrap_or_else(|| "download.bin".to_string());
        let category = categorize_filename(&filename);
        let warning_filename = probe_filename.as_deref().or(gdrive_name.as_deref());
        let is_html_warning = detect_html_warning(
            parsed.as_str(),
            probe.final_url.as_deref(),
            warning_filename,
            probe.content_type.as_deref(),
        ) || detect_html_warning(
            &target_url,
            probe.final_url.as_deref(),
            warning_filename,
            probe.content_type.as_deref(),
        );
        Ok(ProbeUrlResult {
            url: parsed.to_string(),
            filename,
            total_size: probe.total_size,
            resumable: probe.resumable,
            category,
            is_html_warning,
        })
    }

    async fn try_steal_chunk(
        self: &Arc<Self>,
        download_id: &str,
        board: &Arc<StealBoard>,
    ) -> Option<ChunkProgress> {
        let mut list = self.downloads.write().await;
        let item = list.iter_mut().find(|d| d.id == download_id)?;

        // 1) Adopt an orphaned range first: a connection that died ("error") leaves its
        //    remaining bytes behind. IDM hands that range to a healthy connection whole.
        if let Some(orphan) = item.chunks.iter_mut().find(|c| {
            c.status == "error" && c.start.saturating_add(c.downloaded) <= c.end
        }) {
            orphan.status = "active".to_string();
            if board.end_handle(orphan.id).is_none() {
                board.register(orphan.id, orphan.end);
            }
            return Some(orphan.clone());
        }

        if item.chunks.len() >= MAX_DYNAMIC_CHUNKS as usize {
            return None;
        }

        // Find active chunk with the largest remaining byte span (>= MIN_STEAL_REMAINING)
        let mut best_idx: Option<usize> = None;
        let mut best_rem: u64 = MIN_STEAL_REMAINING.saturating_sub(1);

        for (idx, c) in item.chunks.iter().enumerate() {
            if c.status != "active" && c.status != "pending" {
                continue;
            }
            let cur_pos = c.start.saturating_add(c.downloaded);
            if cur_pos >= c.end {
                continue;
            }
            let rem = c.end.saturating_sub(cur_pos) + 1;
            if rem > best_rem {
                best_rem = rem;
                best_idx = Some(idx);
            }
        }

        let idx = best_idx?;
        let new_id = board.next_id.fetch_add(1, Ordering::AcqRel);
        if new_id >= MAX_DYNAMIC_CHUNKS {
            return None;
        }

        let victim = &mut item.chunks[idx];
        let cur_pos = victim.start.saturating_add(victim.downloaded);
        let old_end = victim.end;
        let rem = old_end.saturating_sub(cur_pos) + 1;
        if rem < MIN_STEAL_REMAINING {
            return None;
        }

        let split_mid = cur_pos + (rem / 2) - 1;
        if split_mid < cur_pos || split_mid >= old_end {
            return None;
        }

        // Atomically shrink victim's end offset first so its worker stops cleanly at split_mid
        if let Some(end_atom) = board.end_handle(victim.id) {
            end_atom.store(split_mid, Ordering::Release);
        }
        victim.end = split_mid;

        let stolen = ChunkProgress {
            id: new_id,
            start: split_mid + 1,
            end: old_end,
            downloaded: 0,
            status: "active".to_string(),
        };
        board.register(new_id, old_end);
        item.chunks.push(stolen.clone());
        Some(stolen)
    }

    async fn run_multi_chunk_download(
        self: &Arc<Self>,
        id: &str,
        url: &str,
        headers: Option<&HashMap<String, String>>,
        save_path: &Path,
        chunks: Vec<ChunkProgress>,
        control_rx: watch::Receiver<ControlSignal>,
    ) -> Result<ControlSignal, String> {
        let board = StealBoard::from_chunks(&chunks);
        let mut round_chunks = chunks;
        let mut last_error: Option<String> = None;
        let mut initial_workers: Option<usize> = None;

        for _round in 0..MAX_RECOVERY_ROUNDS {
            let bytes_before = self.chunk_bytes_done(id).await;
            let mut handles = Vec::new();

            for chunk in round_chunks {
                if chunk.status == "done" {
                    continue;
                }
                let chunk_len = chunk.end.saturating_sub(chunk.start) + 1;
                if chunk.downloaded >= chunk_len {
                    continue;
                }

                let engine = Arc::clone(self);
                let board_c = Arc::clone(&board);
                let id_owned = id.to_string();
                let url_owned = url.to_string();
                let hdrs_owned = headers.cloned();
                let path_owned = save_path.to_path_buf();
                let rx = control_rx.clone();

                handles.push(tokio::spawn(async move {
                    let mut current = Some(chunk);
                    while let Some(c) = current {
                        // A failing connection is dropped (like IDM); its remaining range is
                        // left as "error" and adopted by the next healthy connection.
                        engine
                            .download_single_chunk(
                                &id_owned,
                                &url_owned,
                                hdrs_owned.as_ref(),
                                &path_owned,
                                c,
                                Arc::clone(&board_c),
                                rx.clone(),
                            )
                            .await?;
                        if *rx.borrow() != ControlSignal::Run {
                            break;
                        }
                        // Dynamic Work-Stealing: adopt orphaned ranges or split the largest active chunk.
                        current = engine.try_steal_chunk(&id_owned, &board_c).await;
                    }
                    Ok::<(), String>(())
                }));
            }

            let spawned = handles.len();
            for h in handles {
                match h.await {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => last_error = Some(e),
                    Err(join_err) => last_error = Some(format!("Chunk worker failed: {}", join_err)),
                }
            }

            if initial_workers.is_none() {
                initial_workers = Some(spawned);
                let rejected = board.rejected.load(Ordering::Acquire) as usize;
                if rejected > 0 && spawned > 1 {
                    let allowed = spawned.saturating_sub(rejected).max(1) as u8;
                    self.learn_host_limit(url, allowed).await;
                }
            }

            let sig = *control_rx.borrow();
            if sig != ControlSignal::Run {
                return Ok(sig);
            }

            // Collect ranges that are still incomplete after this round.
            let remaining: Vec<ChunkProgress> = {
                let list = self.downloads.read().await;
                list.iter()
                    .find(|d| d.id == id)
                    .map(|d| {
                        d.chunks
                            .iter()
                            .filter(|c| c.start.saturating_add(c.downloaded) <= c.end)
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default()
            };
            if remaining.is_empty() {
                return Ok(ControlSignal::Run);
            }

            // Stop only when a whole round produced zero bytes (server really dead / refusing).
            let bytes_after = self.chunk_bytes_done(id).await;
            if bytes_after <= bytes_before {
                break;
            }

            round_chunks = remaining
                .into_iter()
                .map(|mut c| {
                    c.status = "pending".to_string();
                    c
                })
                .collect();
            {
                let mut list = self.downloads.write().await;
                if let Some(item) = list.iter_mut().find(|d| d.id == id) {
                    for c in item.chunks.iter_mut() {
                        if c.status == "error" {
                            c.status = "pending".to_string();
                        }
                    }
                }
            }
        }

        Err(last_error.unwrap_or_else(|| "Download incomplete: all connections failed".to_string()))
    }

    async fn chunk_bytes_done(&self, id: &str) -> u64 {
        self.downloads
            .read()
            .await
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.chunks.iter().map(|c| c.downloaded).sum())
            .unwrap_or(0)
    }

    async fn download_single_chunk(
        self: &Arc<Self>,
        download_id: &str,
        url: &str,
        headers: Option<&HashMap<String, String>>,
        save_path: &Path,
        mut chunk: ChunkProgress,
        board: Arc<StealBoard>,
        mut control_rx: watch::Receiver<ControlSignal>,
    ) -> Result<(), String> {
        let (max_retries, retry_delay_secs) = {
            let s = self.settings.read().await;
            (s.max_retries, s.retry_delay_secs)
        };
        let chunk_id = chunk.id;
        let end_atom = board
            .end_handle(chunk_id)
            .unwrap_or_else(|| board.register(chunk_id, chunk.end));

        for attempt in 0..=max_retries {
            if *control_rx.borrow() != ControlSignal::Run {
                return Ok(());
            }

            let live_end = end_atom.load(Ordering::Acquire);
            let expected_len = live_end.saturating_sub(chunk.start) + 1;
            let current_pos = chunk.start + chunk.downloaded;
            if current_pos > live_end {
                self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "done")
                    .await;
                return Ok(());
            }

            self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "active")
                .await;

            let mut hdr_map = build_header_map(headers);
            let range_val = format!("bytes={}-{}", current_pos, live_end);
            hdr_map.insert(
                RANGE,
                HeaderValue::from_str(&range_val)
                    .map_err(|e| format!("Invalid range header: {}", e))?,
            );

            let client = self.http_client();
            let send_res = tokio::time::timeout(
                RESPONSE_HEADER_TIMEOUT,
                client.get(url).headers(hdr_map).send(),
            )
            .await
            .map_err(|_| "no response from server (timeout)".to_string())
            .and_then(|r| r.map_err(|e| e.to_string()));
            let resp = match send_res {
                Ok(r) if r.status() == reqwest::StatusCode::PARTIAL_CONTENT => r,
                Ok(r) if current_pos == 0 && r.status().is_success() => r,
                Ok(r) if current_pos > 0 && r.status().is_success() => {
                    let msg = format!(
                        "Chunk {} expected 206 Partial Content for offset {}, got HTTP {} (refusing to corrupt file)",
                        chunk_id, current_pos, r.status()
                    );
                    self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "error")
                        .await;
                    return Err(msg);
                }
                Ok(r) => {
                    let status = r.status();
                    let msg = format!("Chunk {} HTTP error {}", chunk_id, status);
                    // An extra connection refused before sending any byte means the server caps
                    // connections: drop it (its range is adopted by the others) instead of hammering.
                    if (status == reqwest::StatusCode::SERVICE_UNAVAILABLE
                        || status == reqwest::StatusCode::TOO_MANY_REQUESTS)
                        && chunk_id != 0
                        && chunk.downloaded == 0
                        && attempt == 0
                    {
                        board.rejected.fetch_add(1, Ordering::AcqRel);
                        self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "error")
                            .await;
                        return Err(format!(
                            "Chunk {} refused by server (HTTP {}): connection limit",
                            chunk_id, status
                        ));
                    }
                    if is_retryable_http_status(status) && attempt < max_retries {
                        self.increment_retry_count(download_id).await;
                        let delay = Duration::from_millis(compute_retry_backoff_ms(
                            retry_delay_secs,
                            attempt,
                        ));
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => {}
                            changed = control_rx.changed() => {
                                if changed.is_ok() && *control_rx.borrow() != ControlSignal::Run {
                                    return Ok(());
                                }
                            }
                        }
                        continue;
                    }
                    self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "error")
                        .await;
                    return Err(msg);
                }
                Err(e) => {
                    if attempt < max_retries {
                        self.increment_retry_count(download_id).await;
                        let delay = Duration::from_millis(compute_retry_backoff_ms(
                            retry_delay_secs,
                            attempt,
                        ));
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => {}
                            changed = control_rx.changed() => {
                                if changed.is_ok() && *control_rx.borrow() != ControlSignal::Run {
                                    return Ok(());
                                }
                            }
                        }
                        continue;
                    }
                    self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "error")
                        .await;
                    return Err(format!("Chunk {} request error: {}", chunk_id, e));
                }
            };

            let mut raw_file = tokio::fs::OpenOptions::new()
                .write(true)
                .open(save_path)
                .await
                .map_err(|e| format!("Chunk {} failed to open file: {}", chunk_id, e))?;

            raw_file
                .seek(SeekFrom::Start(current_pos))
                .await
                .map_err(|e| format!("Chunk {} seek error: {}", chunk_id, e))?;

            let mut file = BufWriter::with_capacity(CHUNK_WRITE_BUF_BYTES, raw_file);

            let mut stream = resp.bytes_stream();
            let mut stream_err: Option<String> = None;
            // Batched progress: publish to the shared list every 1 MiB / 200 ms instead of per packet.
            let mut pending_delta: u64 = 0;
            let mut last_flush = Instant::now();

            loop {
                if *control_rx.borrow() != ControlSignal::Run {
                    let _ = file.flush().await;
                    if pending_delta > 0 {
                        self.add_chunk_progress(download_id, chunk_id, chunk.downloaded, pending_delta).await;
                    }
                    self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "pending")
                        .await;
                    return Ok(());
                }

                tokio::select! {
                    biased;
                    changed = control_rx.changed() => {
                        if changed.is_ok() && *control_rx.borrow() != ControlSignal::Run {
                            let _ = file.flush().await;
                            if pending_delta > 0 {
                                self.add_chunk_progress(download_id, chunk_id, chunk.downloaded, pending_delta).await;
                            }
                            self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "pending").await;
                            return Ok(());
                        }
                    }
                    next_bytes = tokio::time::timeout(STALL_TIMEOUT, stream.next()) => {
                        match next_bytes {
                            Ok(Some(Ok(bytes))) => {
                                let cur_end = end_atom.load(Ordering::Acquire);
                                let cur_expected = cur_end.saturating_sub(chunk.start) + 1;
                                let remaining = cur_expected.saturating_sub(chunk.downloaded) as usize;
                                let to_write = bytes.len().min(remaining);
                                if to_write > 0 {
                                    self.throttle(download_id, to_write).await;
                                    file.write_all(&bytes[..to_write])
                                        .await
                                        .map_err(|e| format!("Chunk {} write error: {}", chunk_id, e))?;
                                    chunk.downloaded += to_write as u64;
                                    pending_delta += to_write as u64;
                                    if pending_delta >= PROGRESS_FLUSH_BYTES
                                        || last_flush.elapsed() >= PROGRESS_FLUSH_INTERVAL
                                    {
                                        self.add_chunk_progress(download_id, chunk_id, chunk.downloaded, pending_delta).await;
                                        pending_delta = 0;
                                        last_flush = Instant::now();
                                    }
                                }
                                if chunk.downloaded >= cur_expected {
                                    break;
                                }
                            }
                            Ok(Some(Err(e))) => {
                                stream_err = Some(format!("Chunk {} stream error: {}", chunk_id, e));
                                break;
                            }
                            Ok(None) => break,
                            Err(_) => {
                                // Dead/stalled connection: drop it and reconnect at the current offset.
                                stream_err = Some(format!(
                                    "Chunk {} stalled (no data for {}s)",
                                    chunk_id,
                                    STALL_TIMEOUT.as_secs()
                                ));
                                break;
                            }
                        }
                    }
                }
            }

            if pending_delta > 0 {
                self.add_chunk_progress(download_id, chunk_id, chunk.downloaded, pending_delta).await;
            }

            file.flush()
                .await
                .map_err(|e| format!("Chunk {} flush error: {}", chunk_id, e))?;

            let final_expected = end_atom.load(Ordering::Acquire).saturating_sub(chunk.start) + 1;
            if chunk.downloaded >= final_expected {
                self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "done")
                    .await;
                return Ok(());
            }

            if let Some(err) = stream_err {
                if attempt < max_retries {
                    self.increment_retry_count(download_id).await;
                    let delay = Duration::from_millis(compute_retry_backoff_ms(
                        retry_delay_secs,
                        attempt,
                    ));
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        changed = control_rx.changed() => {
                            if changed.is_ok() && *control_rx.borrow() != ControlSignal::Run {
                                return Ok(());
                            }
                        }
                    }
                    continue;
                }
                self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "error")
                    .await;
                return Err(err);
            }

            // Stream ended early without error: retry remaining range if attempts remain
            if attempt < max_retries {
                self.increment_retry_count(download_id).await;
                let delay = Duration::from_millis(compute_retry_backoff_ms(
                    retry_delay_secs,
                    attempt,
                ));
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    changed = control_rx.changed() => {
                        if changed.is_ok() && *control_rx.borrow() != ControlSignal::Run {
                            return Ok(());
                        }
                    }
                }
                continue;
            }
            self.update_chunk_state(download_id, chunk_id, chunk.downloaded, "error")
                .await;
            return Err(format!(
                "Chunk {} ended prematurely ({}/{})",
                chunk_id, chunk.downloaded, expected_len
            ));
        }

        Ok(())
    }

    async fn run_single_stream_download(
        self: &Arc<Self>,
        download_id: &str,
        url: &str,
        headers: Option<&HashMap<String, String>>,
        save_path: &Path,
        base_offset: u64,
        mut control_rx: watch::Receiver<ControlSignal>,
    ) -> Result<ControlSignal, String> {
        let (max_retries, retry_delay_secs) = {
            let s = self.settings.read().await;
            (s.max_retries, s.retry_delay_secs)
        };
        self.update_chunk_state(download_id, 0, 0, "active").await;

        // Bytes already on disk for this stream. On a drop we first try to continue with
        // Range: bytes=N- ; if the server refuses, we restart from 0 (IDM behaviour for
        // non-resumable links) instead of failing the whole download.
        let mut total_written = 0u64;
        let mut last_err = String::new();

        for attempt in 0..=max_retries {
            if *control_rx.borrow() != ControlSignal::Run {
                return Ok(*control_rx.borrow());
            }
            if attempt > 0 {
                self.increment_retry_count(download_id).await;
                let delay = Duration::from_millis(compute_retry_backoff_ms(retry_delay_secs, attempt - 1));
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    changed = control_rx.changed() => {
                        if changed.is_ok() && *control_rx.borrow() != ControlSignal::Run {
                            return Ok(*control_rx.borrow());
                        }
                    }
                }
            }

            let mut hdr_map = build_header_map(headers);
            if total_written > 0 {
                if let Ok(v) = HeaderValue::from_str(&format!("bytes={}-", total_written)) {
                    hdr_map.insert(RANGE, v);
                }
            }

            let send_res = tokio::time::timeout(
                RESPONSE_HEADER_TIMEOUT,
                self.http_client().get(url).headers(hdr_map).send(),
            )
            .await
            .map_err(|_| "no response from server (timeout)".to_string())
            .and_then(|r| r.map_err(|e| format!("HTTP request failed: {}", e)));

            let resp = match send_res {
                Ok(r) => r,
                Err(e) => {
                    last_err = e;
                    continue;
                }
            };

            let status = resp.status();
            if !status.is_success() {
                last_err = format!("Server returned HTTP {}", status);
                if is_retryable_http_status(status) || status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                        // Can't continue at offset: restart from scratch next attempt.
                        self.rewind_single_stream(download_id, total_written).await;
                        total_written = 0;
                    }
                    continue;
                }
                self.update_chunk_state(download_id, 0, total_written, "error").await;
                return Err(last_err);
            }

            let continuing = total_written > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
            if total_written > 0 && !continuing {
                // Server ignored Range (HTTP 200): the body restarts at byte 0.
                self.rewind_single_stream(download_id, total_written).await;
                total_written = 0;
            }
            // Exact end offset promised by this response (when the server declares a length).
            let expected_end = resp.content_length().map(|cl| total_written.saturating_add(cl));

            let mut file = if continuing {
                let mut f = tokio::fs::OpenOptions::new()
                    .write(true)
                    .open(save_path)
                    .await
                    .map_err(|e| format!("Failed to open file {:?}: {}", save_path, e))?;
                f.set_len(total_written)
                    .await
                    .map_err(|e| format!("Failed to trim file: {}", e))?;
                f.seek(SeekFrom::Start(total_written))
                    .await
                    .map_err(|e| format!("Seek error: {}", e))?;
                BufWriter::with_capacity(CHUNK_WRITE_BUF_BYTES, f)
            } else {
                let f = tokio::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(save_path)
                    .await
                    .map_err(|e| format!("Failed to create file {:?}: {}", save_path, e))?;
                BufWriter::with_capacity(CHUNK_WRITE_BUF_BYTES, f)
            };

            let mut stream = resp.bytes_stream();
            let mut pending_delta = 0u64;
            let mut last_flush = Instant::now();
            let mut stream_failed = false;

            loop {
                if *control_rx.borrow() != ControlSignal::Run {
                    let _ = file.flush().await;
                    if pending_delta > 0 {
                        self.add_chunk_progress(download_id, 0, total_written, pending_delta).await;
                    }
                    return Ok(*control_rx.borrow());
                }

                tokio::select! {
                    biased;
                    changed = control_rx.changed() => {
                        if changed.is_ok() && *control_rx.borrow() != ControlSignal::Run {
                            let _ = file.flush().await;
                            if pending_delta > 0 {
                                self.add_chunk_progress(download_id, 0, total_written, pending_delta).await;
                            }
                            return Ok(*control_rx.borrow());
                        }
                    }
                    next_bytes = tokio::time::timeout(STALL_TIMEOUT, stream.next()) => {
                        match next_bytes {
                            Ok(Some(Ok(bytes))) => {
                                self.throttle(download_id, bytes.len()).await;
                                file.write_all(&bytes)
                                    .await
                                    .map_err(|e| format!("File write error: {}", e))?;
                                total_written += bytes.len() as u64;
                                pending_delta += bytes.len() as u64;
                                if pending_delta >= PROGRESS_FLUSH_BYTES
                                    || last_flush.elapsed() >= PROGRESS_FLUSH_INTERVAL
                                {
                                    self.add_chunk_progress(download_id, 0, total_written, pending_delta).await;
                                    pending_delta = 0;
                                    last_flush = Instant::now();
                                }
                            }
                            Ok(Some(Err(e))) => {
                                last_err = format!("Stream error: {}", e);
                                stream_failed = true;
                                break;
                            }
                            Ok(None) => break,
                            Err(_) => {
                                last_err = format!("Connection stalled (no data for {}s)", STALL_TIMEOUT.as_secs());
                                stream_failed = true;
                                break;
                            }
                        }
                    }
                }
            }

            if pending_delta > 0 {
                self.add_chunk_progress(download_id, 0, total_written, pending_delta).await;
            }
            file.flush()
                .await
                .map_err(|e| format!("Failed to flush output file: {}", e))?;

            // Response that declared a length but ended short is a drop, not success.
            if !stream_failed {
                if let Some(exp) = expected_end {
                    if total_written < exp {
                        last_err = format!("Connection closed early ({}/{} bytes)", total_written, exp);
                        stream_failed = true;
                    }
                }
            }
            if stream_failed {
                continue;
            }

            {
                let mut list = self.downloads.write().await;
                if let Some(item) = list.iter_mut().find(|d| d.id == download_id) {
                    if item.total_size.is_none() {
                        item.total_size = Some(base_offset.saturating_add(total_written));
                    }
                    if let Some(c) = item.chunks.first_mut() {
                        c.end = total_written.saturating_sub(1);
                        c.downloaded = total_written;
                        c.status = "done".to_string();
                    }
                }
            }
            return Ok(ControlSignal::Run);
        }

        self.update_chunk_state(download_id, 0, total_written, "error").await;
        Err(last_err)
    }

    /// Discards `written` bytes from the progress counters when a single-stream download restarts at 0.
    async fn rewind_single_stream(&self, download_id: &str, written: u64) {
        if written == 0 {
            return;
        }
        let mut list = self.downloads.write().await;
        if let Some(item) = list.iter_mut().find(|d| d.id == download_id) {
            item.downloaded_size = item.downloaded_size.saturating_sub(written);
            if let Some(c) = item.chunks.first_mut() {
                c.downloaded = 0;
            }
        }
    }

    async fn update_chunk_state(
        &self,
        download_id: &str,
        chunk_id: u8,
        downloaded: u64,
        status: &str,
    ) {
        let mut list = self.downloads.write().await;
        if let Some(item) = list.iter_mut().find(|d| d.id == download_id) {
            if let Some(chunk) = item.chunks.iter_mut().find(|c| c.id == chunk_id) {
                chunk.downloaded = downloaded;
                chunk.status = status.to_string();
            }
        }
    }

    async fn add_chunk_progress(
        &self,
        download_id: &str,
        chunk_id: u8,
        chunk_downloaded: u64,
        delta: u64,
    ) {
        let mut list = self.downloads.write().await;
        if let Some(item) = list.iter_mut().find(|d| d.id == download_id) {
            if let Some(chunk) = item.chunks.iter_mut().find(|c| c.id == chunk_id) {
                chunk.downloaded = chunk_downloaded;
            }
            item.downloaded_size = item.downloaded_size.saturating_add(delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_url_security() {
        assert!(validate_url("https://example.com/file.zip").is_ok());
        assert!(validate_url("http://127.0.0.1:8080/test.iso").is_ok());

        // Reject dangerous / non-HTTP schemes
        assert!(validate_url("file:///C:/Windows/System32/cmd.exe").is_err());
        assert!(validate_url("javascript:alert(1)").is_err());
        assert!(validate_url("ftp://example.com/file.zip").is_err());
        assert!(validate_url("data:text/plain;base64,SGVsbG8=").is_err());
        assert!(validate_url("--exec=calc.exe").is_err());
        assert!(validate_url("").is_err());
    }

    #[test]
    fn test_sanitize_filename_traversal_and_reserved() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("..\\..\\Windows\\system32\\cmd.exe"), "cmd.exe");
        assert_eq!(sanitize_filename("normal_file-1.2.zip"), "normal_file-1.2.zip");
        assert_eq!(sanitize_filename("bad:name*with?chars<>.txt"), "bad_name_with_chars__.txt");
        assert_eq!(sanitize_filename("CON"), "_CON");
        assert_eq!(sanitize_filename("con.txt"), "_con.txt");
        assert_eq!(sanitize_filename("NUL.zip"), "_NUL.zip");
        assert_eq!(sanitize_filename("..."), "download.bin");
        assert_eq!(sanitize_filename("   \x00\x07  "), "download.bin");
    }

    #[test]
    fn test_split_chunks_coverage_and_bounds() {
        // Large file: 10 MiB split across 8 connections
        let total = 10 * 1024 * 1024 + 3;
        let chunks = split_chunks(total, 8);
        assert_eq!(chunks.len(), 8);
        assert_eq!(chunks.first().unwrap().start, 0);
        assert_eq!(chunks.last().unwrap().end, total - 1);

        let mut covered = 0u64;
        for i in 0..chunks.len() {
            if i > 0 {
                assert_eq!(chunks[i].start, chunks[i - 1].end + 1);
            }
            covered += chunks[i].end - chunks[i].start + 1;
        }
        assert_eq!(covered, total);

        // Small file (< MIN_CHUNK_SIZE) clamps to 1 chunk
        let small = split_chunks(1024, 16);
        assert_eq!(small.len(), 1);
        assert_eq!(small[0].start, 0);
        assert_eq!(small[0].end, 1023);

        // Zero-byte file produces empty chunk list
        assert!(split_chunks(0, 8).is_empty());
    }

    #[test]
    fn test_content_disposition_parsing() {
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=\"ubuntu-24.04.iso\""),
            Some("ubuntu-24.04.iso".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename("attachment; filename*=UTF-8''my%20video%20file.mp4"),
            Some("my video file.mp4".to_string())
        );
        assert_eq!(
            parse_content_disposition_filename("attachment; filename=\"../../evil.exe\""),
            Some("evil.exe".to_string())
        );
    }

    #[test]
    fn test_scheduler_window_math_and_completion_commands() {
        assert_eq!(parse_hhmm("01:00"), Some(60));
        assert_eq!(parse_hhmm("23:59"), Some(1439));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("7"), None);

        // Same-day window 01:00-07:00
        assert!(minutes_in_window(60, 60, 420));
        assert!(minutes_in_window(419, 60, 420));
        assert!(!minutes_in_window(420, 60, 420));
        assert!(!minutes_in_window(30, 60, 420));
        // Overnight window 22:00-06:00
        assert!(minutes_in_window(23 * 60, 22 * 60, 6 * 60));
        assert!(minutes_in_window(5 * 60, 22 * 60, 6 * 60));
        assert!(!minutes_in_window(12 * 60, 22 * 60, 6 * 60));
        // Degenerate start == stop => always on
        assert!(minutes_in_window(123, 100, 100));

        let mut cfg = SchedulerConfig::default();
        assert!(scheduler_allows_at(&cfg, 12 * 60)); // disabled => always allowed
        cfg.enabled = true;
        assert!(!scheduler_allows_at(&cfg, 12 * 60));
        assert!(scheduler_allows_at(&cfg, 2 * 60));
        cfg.start_time = "bogus".to_string();
        assert!(scheduler_allows_at(&cfg, 12 * 60)); // invalid config fails open

        assert_eq!(
            completion_command("shutdown"),
            Some(("shutdown", vec!["/s", "/t", "60"]))
        );
        assert!(completion_command("sleep").is_some());
        assert!(completion_command("notify").is_none());
        assert!(completion_command("none").is_none());
    }

    type StaticRoutes = HashMap<String, (String, Vec<u8>)>;

    async fn spawn_static_server(
        routes: StaticRoutes,
    ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let routes = Arc::new(routes);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let routes = Arc::clone(&routes);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("GET").to_string();
                    let path = parts.next().unwrap_or("/").to_string();
                    match routes.get(path.split('?').next().unwrap_or("/")) {
                        Some((ctype, body)) => {
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                ctype,
                                body.len()
                            );
                            let _ = socket.write_all(hdr.as_bytes()).await;
                            if method != "HEAD" {
                                let _ = socket.write_all(body).await;
                            }
                        }
                        None => {
                            let _ = socket
                                .write_all(
                                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                )
                                .await;
                        }
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });
        (addr, handle)
    }

    async fn wait_for_status(
        engine: &Arc<DownloadEngine>,
        id: &str,
        targets: &[&str],
        secs: u64,
    ) -> DownloadItem {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(it) = engine.get_downloads().await.into_iter().find(|d| d.id == id) {
                if targets.contains(&it.status.as_str()) {
                    return it;
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for {:?}", targets);
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    #[tokio::test]
    async fn test_native_hls_download_assembles_segments_in_order() {
        // 7 segments of distinct, differently-sized content, delivered via a master playlist
        // (picks the highest bandwidth variant) with relative URLs.
        let mut routes: StaticRoutes = HashMap::new();
        let mut expected: Vec<u8> = Vec::new();
        let mut media = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n");
        for i in 0..7usize {
            let seg: Vec<u8> = (0..(1500 + i * 311)).map(|k| ((k * 7 + i * 13) % 256) as u8).collect();
            expected.extend_from_slice(&seg);
            media.push_str(&format!("#EXTINF:4.0,\nseg{}.ts\n", i));
            routes.insert(format!("/hi/seg{}.ts", i), ("video/mp2t".to_string(), seg));
        }
        media.push_str("#EXT-X-ENDLIST\n");
        routes.insert("/hi/index.m3u8".to_string(), ("application/vnd.apple.mpegurl".to_string(), media.into_bytes()));
        routes.insert(
            "/low/index.m3u8".to_string(),
            ("application/vnd.apple.mpegurl".to_string(), b"#EXTM3U\n#EXTINF:4,\nnope.ts\n#EXT-X-ENDLIST\n".to_vec()),
        );
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=500000\nlow/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=4000000\nhi/index.m3u8\n";
        routes.insert("/master.m3u8".to_string(), ("application/vnd.apple.mpegurl".to_string(), master.as_bytes().to_vec()));

        let (addr, server) = spawn_static_server(routes).await;
        let temp_dir = std::env::temp_dir().join(format!("hdm_hls_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let engine = DownloadEngine::new_for_test();
        let added = engine
            .add_download(AddDownloadRequest {
                url: format!("http://{}/master.m3u8", addr),
                filename: None,
                save_dir: Some(temp_dir.to_string_lossy().to_string()),
                connections: None,
                category: None,
                expected_hash: None,
                use_ytdlp: Some(false),
                headers: None,
                start_paused: None,
            ..Default::default()
            })
            .await
            .unwrap();

        let item = wait_for_status(&engine, &added.id, &["completed", "error"], 15).await;
        assert_eq!(item.status, "completed", "error: {:?}", item.error);
        assert!(item.segmented);
        assert_eq!(item.filename, "master.ts");
        assert_eq!(item.chunks.len(), 1);
        assert_eq!(item.chunks[0].downloaded, 7);
        assert_eq!(item.downloaded_size, expected.len() as u64);
        let on_disk = std::fs::read(&item.save_path).unwrap();
        assert_eq!(on_disk, expected, "segments must be concatenated in playlist order");

        let _ = engine.cancel_download(&added.id, true).await;
        let _ = std::fs::remove_dir_all(&temp_dir);
        server.abort();
    }

    #[tokio::test]
    async fn test_native_dash_download_with_init_segment() {
        let mut routes: StaticRoutes = HashMap::new();
        let init: Vec<u8> = vec![0xAA; 400];
        let mut expected = init.clone();
        let mut mpd = String::from(
            "<?xml version=\"1.0\"?><MPD mediaPresentationDuration=\"PT9S\"><Period><AdaptationSet mimeType=\"video/mp4\"><Representation id=\"v\" bandwidth=\"900000\"><SegmentTemplate media=\"c$Number$.m4s\" initialization=\"init.mp4\" startNumber=\"1\" timescale=\"1\" duration=\"3\"/></Representation></AdaptationSet></Period></MPD>",
        );
        routes.insert("/init.mp4".to_string(), ("video/mp4".to_string(), init));
        for n in 1..=3usize {
            let seg: Vec<u8> = vec![n as u8; 700 * n];
            expected.extend_from_slice(&seg);
            routes.insert(format!("/c{}.m4s", n), ("video/iso.segment".to_string(), seg));
        }
        routes.insert("/stream.mpd".to_string(), ("application/dash+xml".to_string(), std::mem::take(&mut mpd).into_bytes()));

        let (addr, server) = spawn_static_server(routes).await;
        let temp_dir = std::env::temp_dir().join(format!("hdm_dash_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let engine = DownloadEngine::new_for_test();
        let added = engine
            .add_download(AddDownloadRequest {
                url: format!("http://{}/stream.mpd", addr),
                filename: None,
                save_dir: Some(temp_dir.to_string_lossy().to_string()),
                connections: None,
                category: None,
                expected_hash: None,
                use_ytdlp: Some(false),
                headers: None,
                start_paused: None,
            ..Default::default()
            })
            .await
            .unwrap();
        let item = wait_for_status(&engine, &added.id, &["completed", "error"], 15).await;
        assert_eq!(item.status, "completed", "error: {:?}", item.error);
        assert_eq!(item.filename, "stream.mp4");
        assert_eq!(std::fs::read(&item.save_path).unwrap(), expected);

        let _ = engine.cancel_download(&added.id, true).await;
        let _ = std::fs::remove_dir_all(&temp_dir);
        server.abort();
    }

    #[tokio::test]
    async fn test_refresh_download_url_preserves_downloaded_bytes() {
        use sha2::{Digest, Sha256};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let payload_len = 1_572_864usize;
        let payload: Arc<Vec<u8>> = Arc::new(
            (0..payload_len).map(|i| ((i * 29 + 3) % 249) as u8).collect(),
        );
        let expected_sha = hex::encode(Sha256::digest(&payload[..]));

        // Server that supports HEAD/Range; `throttle_ms` > 0 slows body delivery,
        // `fail_ranges` makes every ranged GET return 403 (simulating an expired link).
        async fn spawn_server(
            payload: Arc<Vec<u8>>,
            throttle_ms: u64,
            fail_ranges: bool,
        ) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let h = tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let data = Arc::clone(&payload);
                    tokio::spawn(async move {
                        let mut buf = [0u8; 4096];
                        let Ok(n) = socket.read(&mut buf).await else {
                            return;
                        };
                        let req = String::from_utf8_lossy(&buf[..n]).to_string();
                        let is_head = req.starts_with("HEAD ");
                        let range = req
                            .lines()
                            .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                            .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));
                        if is_head {
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                                data.len()
                            );
                            let _ = socket.write_all(resp.as_bytes()).await;
                        } else if fail_ranges {
                            let _ = socket
                                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                .await;
                        } else if let Some(r) = range {
                            let spec = r.trim_start_matches("bytes=");
                            let (s, e) = spec.split_once('-').unwrap_or(("0", ""));
                            let start: usize = s.parse().unwrap_or(0);
                            let end: usize = if e.is_empty() {
                                data.len() - 1
                            } else {
                                e.parse().unwrap_or(data.len() - 1).min(data.len() - 1)
                            };
                            let slice = &data[start..=end];
                            let hdr = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                start, end, data.len(), slice.len()
                            );
                            if socket.write_all(hdr.as_bytes()).await.is_err() {
                                return;
                            }
                            for c in slice.chunks(16 * 1024) {
                                if socket.write_all(c).await.is_err() {
                                    return;
                                }
                                if throttle_ms > 0 {
                                    tokio::time::sleep(Duration::from_millis(throttle_ms)).await;
                                }
                            }
                        }
                        let _ = socket.shutdown().await;
                    });
                }
            });
            (addr, h)
        }

        let (slow_addr, slow_srv) = spawn_server(Arc::clone(&payload), 8, false).await;
        let (fresh_addr, fresh_srv) = spawn_server(Arc::clone(&payload), 0, false).await;
        let (small_addr, small_srv) =
            spawn_server(Arc::new(vec![1u8; 1000]), 0, false).await;

        let temp_dir = std::env::temp_dir().join(format!("hdm_refresh_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let engine = DownloadEngine::new_for_test();
        let added = engine
            .add_download(AddDownloadRequest {
                url: format!("http://{}/file.bin?token=OLD", slow_addr),
                filename: Some("refresh.bin".to_string()),
                save_dir: Some(temp_dir.to_string_lossy().to_string()),
                connections: Some(4),
                category: Some("Other".to_string()),
                expected_hash: Some(expected_sha.clone()),
                use_ytdlp: Some(false),
                headers: None,
                start_paused: None,
            ..Default::default()
            })
            .await
            .unwrap();
        let id = added.id.clone();

        // Wait for partial progress, then pause ("link expired").
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let it = engine.get_downloads().await.into_iter().find(|d| d.id == id).unwrap();
            if it.downloaded_size >= 128 * 1024 {
                break;
            }
            assert!(Instant::now() < deadline, "no progress before pause");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        engine.pause_download(&id).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        let before = engine.get_downloads().await.into_iter().find(|d| d.id == id).unwrap();
        assert_eq!(before.status, "paused");
        assert!(before.downloaded_size > 0 && before.downloaded_size < payload_len as u64);
        let bytes_before = before.downloaded_size;

        // A link to a different-sized file is rejected and nothing changes.
        let bad = engine
            .refresh_download_url(RefreshUrlRequest {
                id: id.clone(),
                new_url: format!("http://{}/other.bin", small_addr),
                headers: None,
            })
            .await;
        assert!(bad.is_err(), "size mismatch must be rejected");
        assert!(engine.refresh_download_url(RefreshUrlRequest {
            id: id.clone(),
            new_url: "file:///etc/passwd".to_string(),
            headers: None,
        }).await.is_err());
        let still = engine.get_downloads().await.into_iter().find(|d| d.id == id).unwrap();
        assert_eq!(still.status, "paused");
        assert!(still.url.contains("token=OLD"));

        // Refresh with a fresh URL: bytes already on disk are kept, then it completes.
        let refreshed = engine
            .refresh_download_url(RefreshUrlRequest {
                id: id.clone(),
                new_url: format!("http://{}/file.bin?token=NEW", fresh_addr),
                headers: None,
            })
            .await
            .unwrap();
        assert!(refreshed.url.contains("token=NEW"));
        assert!(
            refreshed.downloaded_size >= bytes_before,
            "refresh must not discard progress ({} < {})",
            refreshed.downloaded_size,
            bytes_before
        );

        let done = wait_for_status(&engine, &id, &["completed", "error"], 20).await;
        assert_eq!(done.status, "completed", "error: {:?}", done.error);
        assert_eq!(done.sha256.as_deref(), Some(expected_sha.as_str()));
        assert_eq!(done.hash_matched, Some(true));

        let _ = engine.cancel_download(&id, true).await;
        let _ = std::fs::remove_dir_all(&temp_dir);
        slow_srv.abort();
        fresh_srv.abort();
        small_srv.abort();
    }

    #[tokio::test]
    async fn test_pause_all_and_resume_all() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body: Arc<Vec<u8>> = Arc::new(vec![7u8; 600_000]);
        let srv_body = Arc::clone(&body);
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&srv_body);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    if req.starts_with("HEAD ") {
                        let h = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n", data.len());
                        let _ = socket.write_all(h.as_bytes()).await;
                    } else {
                        let range = req
                            .lines()
                            .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                            .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));
                        let (start, end) = match range {
                            Some(r) => {
                                let spec = r.trim_start_matches("bytes=").to_string();
                                let (s, e) = spec.split_once('-').unwrap_or(("0", ""));
                                (
                                    s.parse::<usize>().unwrap_or(0),
                                    if e.is_empty() { data.len() - 1 } else { e.parse().unwrap_or(data.len() - 1).min(data.len() - 1) },
                                )
                            }
                            None => (0, data.len() - 1),
                        };
                        let slice = &data[start..=end];
                        let h = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", start, end, data.len(), slice.len());
                        if socket.write_all(h.as_bytes()).await.is_err() {
                            return;
                        }
                        for c in slice.chunks(8 * 1024) {
                            if socket.write_all(c).await.is_err() {
                                return;
                            }
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!("hdm_pauseall_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let engine = DownloadEngine::new_for_test();
        let mut ids = Vec::new();
        for n in 0..2 {
            let it = engine
                .add_download(AddDownloadRequest {
                    url: format!("http://{}/f{}.bin", addr, n),
                    filename: Some(format!("pa{}.bin", n)),
                    save_dir: Some(temp_dir.to_string_lossy().to_string()),
                    connections: Some(2),
                    category: Some("Other".to_string()),
                    expected_hash: None,
                    use_ytdlp: Some(false),
                    headers: None,
                    start_paused: None,
            ..Default::default()
                })
                .await
                .unwrap();
            ids.push(it.id);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;

        let paused = engine.pause_all_downloads().await.unwrap();
        assert!(paused >= 1);
        tokio::time::sleep(Duration::from_millis(150)).await;
        for it in engine.get_downloads().await.into_iter().filter(|d| ids.contains(&d.id)) {
            assert_eq!(it.status, "paused", "{} not paused", it.filename);
        }

        let resumed = engine.resume_all_downloads().await.unwrap();
        assert!(resumed >= 2);
        for id in &ids {
            let it = wait_for_status(&engine, id, &["completed", "error"], 25).await;
            assert_eq!(it.status, "completed", "error: {:?}", it.error);
            assert_eq!(it.downloaded_size, 600_000);
        }

        for id in &ids {
            let _ = engine.cancel_download(id, true).await;
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
        server.abort();
    }

    #[test]
    fn test_categorize_filename() {
        assert_eq!(categorize_filename("movie.mkv"), "Videos");
        assert_eq!(categorize_filename("track.flac"), "Audio");
        assert_eq!(categorize_filename("report.pdf"), "Documents");
        assert_eq!(categorize_filename("backup.tar.gz"), "Archives");
        assert_eq!(categorize_filename("installer.msi"), "Programs");
        assert_eq!(categorize_filename("unknown.xyz"), "Other");
        assert_eq!(normalize_category("../../Windows/System32"), "Other");
        assert_eq!(normalize_category("videos"), "Videos");
        assert_eq!(normalize_category("Archives"), "Archives");
    }

    #[tokio::test]
    async fn test_e2e_pause_and_resume_download() {
        use sha2::{Digest, Sha256};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let payload_len = 1_572_864usize; // 1.5 MiB (4 chunks)
        let payload: Arc<Vec<u8>> = Arc::new(
            (0..payload_len)
                .map(|i| ((i * 19 + 7) % 253) as u8)
                .collect(),
        );
        let expected_sha = hex::encode(Sha256::digest(&payload[..]));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_payload = Arc::clone(&payload);
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&srv_payload);
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut req_buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let is_head = first_line.starts_with("HEAD ");
                    let range_hdr = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));

                    if is_head {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else if let Some(r) = range_hdr {
                        let spec = r.trim_start_matches("bytes=");
                        let (s_str, e_str) = spec.split_once('-').unwrap_or(("0", ""));
                        let start: usize = s_str.parse().unwrap_or(0);
                        let end: usize = if e_str.is_empty() {
                            data.len() - 1
                        } else {
                            e_str.parse().unwrap_or(data.len() - 1).min(data.len() - 1)
                        };
                        let slice = &data[start..=end];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            start,
                            end,
                            data.len(),
                            slice.len()
                        );
                        if socket.write_all(header.as_bytes()).await.is_err() {
                            return;
                        }
                        // Throttle slightly so pause can reliably catch mid-transfer
                        for chunk in slice.chunks(16 * 1024) {
                            if socket.write_all(chunk).await.is_err() {
                                return;
                            }
                            tokio::time::sleep(Duration::from_millis(8)).await;
                        }
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!("hdm_pause_e2e_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let engine = DownloadEngine::new_for_test();
        let req = AddDownloadRequest {
            url: format!("http://{}/pause_resume.bin", addr),
            filename: Some("pause_resume.bin".to_string()),
            save_dir: Some(temp_dir.to_string_lossy().to_string()),
            connections: Some(4),
            category: Some("../../evil".to_string()), // Also verifies allowlist normalization
            expected_hash: Some(expected_sha.clone()),
            use_ytdlp: Some(false),
            headers: None,
            start_paused: None,
            ..Default::default()
        };

        let added = engine.add_download(req).await.unwrap();
        assert_eq!(added.category, "Other");
        let id = added.id.clone();

        // Wait until some bytes have been downloaded mid-flight
        let mid_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < mid_deadline {
            if let Some(it) = engine.get_downloads().await.into_iter().find(|d| d.id == id) {
                if it.downloaded_size >= 64 * 1024 && it.status == "downloading" {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // Pause mid-flight
        engine.pause_download(&id).await.unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;

        let paused_item = engine
            .get_downloads()
            .await
            .into_iter()
            .find(|d| d.id == id)
            .expect("Item missing after pause");
        assert_eq!(paused_item.status, "paused");
        assert!(paused_item.downloaded_size > 0);
        assert!(paused_item.downloaded_size < payload_len as u64);

        // Resume and wait for completion + SHA-256 verification
        engine.resume_download(&id).await.unwrap();

        let done_deadline = Instant::now() + Duration::from_secs(20);
        let mut final_item = None;
        while Instant::now() < done_deadline {
            if let Some(it) = engine.get_downloads().await.into_iter().find(|d| d.id == id) {
                if it.status == "completed" || it.status == "error" {
                    final_item = Some(it);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let item = final_item.expect("Resumed download did not finish in time");
        assert_eq!(item.status, "completed", "error: {:?}", item.error);
        assert_eq!(item.downloaded_size, payload_len as u64);
        assert_eq!(item.sha256.as_deref(), Some(expected_sha.as_str()));
        assert_eq!(item.hash_matched, Some(true));

        let _ = engine.cancel_download(&id, true).await;
        let _ = std::fs::remove_dir_all(&temp_dir);
        server_task.abort();
    }

    #[tokio::test]
    async fn test_e2e_multi_chunk_range_download_and_hash_verify() {
        use sha2::{Digest, Sha256};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // Generate 1.5 MiB deterministic payload so 4 chunks (>= 256 KiB each) are spawned
        let payload_len = 1_572_864usize;
        let payload: Arc<Vec<u8>> = Arc::new(
            (0..payload_len)
                .map(|i| ((i * 31 + 17) % 251) as u8)
                .collect(),
        );
        let expected_sha = hex::encode(Sha256::digest(&payload[..]));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_payload = Arc::clone(&payload);
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&srv_payload);
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut req_buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&req_buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let is_head = first_line.starts_with("HEAD ");
                    let range_hdr = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));

                    if is_head {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nContent-Disposition: attachment; filename=\"e2e_test.bin\"\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else if let Some(r) = range_hdr {
                        // Parse "bytes=start-end"
                        let spec = r.trim_start_matches("bytes=");
                        let (s_str, e_str) = spec.split_once('-').unwrap_or(("0", ""));
                        let start: usize = s_str.parse().unwrap_or(0);
                        let end: usize = if e_str.is_empty() {
                            data.len() - 1
                        } else {
                            e_str.parse().unwrap_or(data.len() - 1).min(data.len() - 1)
                        };
                        let slice = &data[start..=end];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            start,
                            end,
                            data.len(),
                            slice.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(slice).await;
                    } else {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(&data).await;
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!("hdm_e2e_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let engine = DownloadEngine::new_for_test();
        let req = AddDownloadRequest {
            url: format!("http://{}/e2e_test.bin", addr),
            filename: Some("e2e_test.bin".to_string()),
            save_dir: Some(temp_dir.to_string_lossy().to_string()),
            connections: Some(4),
            category: Some("Other".to_string()),
            expected_hash: Some(expected_sha.clone()),
            use_ytdlp: Some(false),
            headers: None,
            start_paused: None,
            ..Default::default()
        };

        let added = engine.add_download(req).await.unwrap();
        let id = added.id.clone();

        // Poll until completed (max 15s)
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut final_item = None;
        while Instant::now() < deadline {
            if let Some(it) = engine.get_downloads().await.into_iter().find(|d| d.id == id) {
                if it.status == "completed" || it.status == "error" {
                    final_item = Some(it);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let item = final_item.expect("Download did not finish before timeout");
        assert_eq!(item.status, "completed", "error: {:?}", item.error);
        assert_eq!(item.resumable, true);
        assert_eq!(item.chunks.len(), 4);
        assert_eq!(item.downloaded_size, payload_len as u64);
        assert_eq!(item.sha256.as_deref(), Some(expected_sha.as_str()));
        assert_eq!(item.hash_matched, Some(true));

        // Cleanup
        let _ = engine.cancel_download(&id, true).await;
        let _ = std::fs::remove_dir_all(&temp_dir);
        server_task.abort();
    }

    #[test]
    fn test_build_header_map_strips_forbidden_headers() {
        let mut hdrs = HashMap::new();
        hdrs.insert("Host".to_string(), "evil.com".to_string());
        hdrs.insert("Transfer-Encoding".to_string(), "chunked".to_string());
        hdrs.insert("Content-Length".to_string(), "999".to_string());
        hdrs.insert("Connection".to_string(), "keep-alive".to_string());
        hdrs.insert("Upgrade".to_string(), "websocket".to_string());
        hdrs.insert("Range".to_string(), "bytes=0-1".to_string());
        hdrs.insert("TE".to_string(), "trailers".to_string());
        hdrs.insert("Trailer".to_string(), "X-Check".to_string());
        hdrs.insert("Keep-Alive".to_string(), "timeout=5".to_string());
        hdrs.insert("Referer".to_string(), "https://trusted.example/".to_string());
        hdrs.insert("Cookie".to_string(), "sid=abc123".to_string());

        let map = build_header_map(Some(&hdrs));
        assert!(!map.contains_key("host"));
        assert!(!map.contains_key("transfer-encoding"));
        assert!(!map.contains_key("content-length"));
        assert!(!map.contains_key("connection"));
        assert!(!map.contains_key("upgrade"));
        assert!(!map.contains_key("range"));
        assert!(!map.contains_key("te"));
        assert!(!map.contains_key("trailer"));
        assert!(!map.contains_key("keep-alive"));
        assert_eq!(map.get("referer").unwrap(), "https://trusted.example/");
        assert_eq!(map.get("cookie").unwrap(), "sid=abc123");
    }

    #[tokio::test]
    async fn test_range_200_ok_on_nonzero_offset_rejected_without_corruption() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let is_head = req.starts_with("HEAD ");
                    let range_hdr = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .map(|l| l.to_string())
                        .unwrap_or_default();

                    if is_head {
                        let resp = "HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else if range_hdr.contains("bytes=0-") {
                        // Chunk 0 receives 206
                        let body = vec![0xAAu8; 524288];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-524287/1048576\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(hdr.as_bytes()).await;
                        let _ = socket.write_all(&body).await;
                    } else {
                        // Non-zero offset chunk erroneously gets 200 OK instead of 206!
                        let body = vec![0xBBu8; 524288];
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(hdr.as_bytes()).await;
                        let _ = socket.write_all(&body).await;
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!("hdm_200_corrupt_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let engine = DownloadEngine::new_for_test();
        let req = AddDownloadRequest {
            url: format!("http://{}/bad_range.bin", addr),
            filename: Some("bad_range.bin".to_string()),
            save_dir: Some(temp_dir.to_string_lossy().to_string()),
            connections: Some(2),
            category: Some("Other".to_string()),
            expected_hash: None,
            use_ytdlp: Some(false),
            headers: None,
            start_paused: None,
            ..Default::default()
        };

        let added = engine.add_download(req).await.unwrap();
        let id = added.id.clone();

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut final_item = None;
        while Instant::now() < deadline {
            if let Some(it) = engine.get_downloads().await.into_iter().find(|d| d.id == id) {
                if it.status == "error" || it.status == "completed" {
                    final_item = Some(it);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }

        let item = final_item.expect("Download did not settle");
        assert_eq!(item.status, "error", "Expected error when non-zero chunk got 200 OK");
        assert!(
            item.error
                .as_deref()
                .unwrap_or("")
                .contains("206 Partial Content"),
            "Unexpected error message: {:?}",
            item.error
        );

        let _ = engine.cancel_download(&id, true).await;
        let _ = std::fs::remove_dir_all(&temp_dir);
        server_task.abort();
    }

    #[tokio::test]
    async fn test_chunked_unknown_length_download_and_duplicate_collision() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let payload = b"Streamed-Chunked-No-Content-Length-Payload-1234567890";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv_payload = payload.to_vec();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = srv_payload.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.starts_with("HEAD ") {
                        // No Content-Length, no Accept-Ranges
                        let resp = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(resp.as_bytes()).await;
                    } else {
                        // Chunked transfer encoding (no Content-Length)
                        let chunk_hdr = format!("{:x}\r\n", data.len());
                        let resp_hdr = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(resp_hdr.as_bytes()).await;
                        let _ = socket.write_all(chunk_hdr.as_bytes()).await;
                        let _ = socket.write_all(&data).await;
                        let _ = socket.write_all(b"\r\n0\r\n\r\n").await;
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!("hdm_chunked_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let engine = DownloadEngine::new_for_test();
        let req1 = AddDownloadRequest {
            url: format!("http://{}/stream.bin", addr),
            filename: Some("dup_test.bin".to_string()),
            save_dir: Some(temp_dir.to_string_lossy().to_string()),
            connections: Some(8),
            category: Some("Other".to_string()),
            expected_hash: None,
            use_ytdlp: Some(false),
            headers: None,
            start_paused: None,
            ..Default::default()
        };
        let req2 = req1.clone();

        let item1 = engine.add_download(req1).await.unwrap();
        let item2 = engine.add_download(req2).await.unwrap();

        assert_eq!(item1.filename, "dup_test.bin");
        assert_eq!(item2.filename, "dup_test (1).bin");

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let list = engine.get_downloads().await;
            let done1 = list.iter().find(|d| d.id == item1.id).is_some_and(|d| d.status == "completed");
            let done2 = list.iter().find(|d| d.id == item2.id).is_some_and(|d| d.status == "completed");
            if done1 && done2 {
                break;
            }
            assert!(Instant::now() < deadline, "Chunked downloads timed out");
            tokio::time::sleep(Duration::from_millis(30)).await;
        }

        let saved1 = std::fs::read(&item1.save_path).unwrap();
        let saved2 = std::fs::read(&item2.save_path).unwrap();
        assert_eq!(saved1, payload);
        assert_eq!(saved2, payload);

        let _ = engine.cancel_download(&item1.id, true).await;
        let _ = engine.cancel_download(&item2.id, true).await;
        let _ = std::fs::remove_dir_all(&temp_dir);
        server_task.abort();
    }

    #[tokio::test]
    async fn test_immediate_add_then_pause_race_condition() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = socket.read(&mut buf).await;
                    // Slowly respond so pause happens right at worker startup
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let resp = "HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n";
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!("hdm_race_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let engine = DownloadEngine::new_for_test();
        let req = AddDownloadRequest {
            url: format!("http://{}/race.bin", addr),
            filename: Some("race.bin".to_string()),
            save_dir: Some(temp_dir.to_string_lossy().to_string()),
            connections: Some(4),
            category: Some("Other".to_string()),
            expected_hash: None,
            use_ytdlp: Some(false),
            headers: None,
            start_paused: None,
            ..Default::default()
        };

        // Call pause immediately without waiting after add_download
        let added = engine.add_download(req).await.unwrap();
        engine.pause_download(&added.id).await.unwrap();

        // Wait longer than server response delay; status must remain paused (never overwritten)
        tokio::time::sleep(Duration::from_millis(250)).await;
        let current = engine
            .get_downloads()
            .await
            .into_iter()
            .find(|d| d.id == added.id)
            .unwrap();
        assert_eq!(current.status, "paused");

        let _ = engine.cancel_download(&added.id, true).await;
        let _ = std::fs::remove_dir_all(&temp_dir);
        server_task.abort();
    }

    #[tokio::test]
    async fn test_e2e_dynamic_work_stealing_and_download_later() {
        use sha2::{Digest, Sha256};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // 2 MiB deterministic payload
        let payload: Vec<u8> = (0..(2 * 1024 * 1024))
            .map(|i| ((i * 31 + 17) % 251) as u8)
            .collect();
        let expected_sha256 = hex::encode(Sha256::digest(&payload));
        let payload_arc = Arc::new(payload);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let p_srv = Arc::clone(&payload_arc);
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let data = Arc::clone(&p_srv);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let is_head = first.starts_with("HEAD ");
                    let range_line = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range: bytes="));

                    if is_head {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nContent-Disposition: attachment; filename=\"steal_test.iso\"\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = socket.write_all(resp.as_bytes()).await;
                        return;
                    }

                    if let Some(rl) = range_line {
                        let spec = rl.split('=').nth(1).unwrap_or("0-").trim();
                        let mut parts = spec.split('-');
                        let start: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                        let end: usize = parts
                            .next()
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(data.len() - 1)
                            .min(data.len() - 1);
                        let slice = &data[start..=end];
                        let header = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            start,
                            end,
                            data.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;

                        // Artificially throttle ONLY the second half so chunk 0 finishes early and steals!
                        if start >= data.len() / 2 && start < (data.len() * 3) / 4 {
                            for block in slice.chunks(32 * 1024) {
                                if socket.write_all(block).await.is_err() {
                                    return;
                                }
                                tokio::time::sleep(Duration::from_millis(8)).await;
                            }
                        } else {
                            let _ = socket.write_all(slice).await;
                        }
                    }
                });
            }
        });

        let temp_dir = std::env::temp_dir().join(format!("hdm_steal_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let engine = DownloadEngine::new_for_test();
        let url = format!("http://{}/steal_test.iso", addr);

        // 1. Verify probe_url_info (for IDM Download File Info dialog)
        let probe = engine.probe_url_info(&url, None).await.unwrap();
        assert_eq!(probe.total_size, Some(2 * 1024 * 1024));
        assert!(probe.resumable);
        assert_eq!(probe.filename, "steal_test.iso");

        // 2. Verify "Download Later" (start_paused = Some(true))
        let later = engine
            .add_download(AddDownloadRequest {
                url: url.clone(),
                filename: Some("later.iso".to_string()),
                save_dir: Some(temp_dir.to_string_lossy().to_string()),
                connections: Some(2),
                category: Some("Archives".to_string()),
                expected_hash: None,
                use_ytdlp: Some(false),
                headers: None,
                start_paused: Some(true),
            ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(later.status, "paused");
        let _ = engine.cancel_download(&later.id, true).await;

        // 3. Verify Dynamic Work-Stealing splits the slow chunk (> 2 chunks) and produces exact SHA-256
        let added = engine
            .add_download(AddDownloadRequest {
                url,
                filename: Some("steal_test.iso".to_string()),
                save_dir: Some(temp_dir.to_string_lossy().to_string()),
                connections: Some(2),
                category: Some("Archives".to_string()),
                expected_hash: Some(expected_sha256.clone()),
                use_ytdlp: Some(false),
                headers: None,
                start_paused: Some(false),
            ..Default::default()
            })
            .await
            .unwrap();

        let mut finished = None;
        for _ in 0..80 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Some(d) = engine
                .get_downloads()
                .await
                .into_iter()
                .find(|x| x.id == added.id)
            {
                if d.status == "completed" || d.status == "error" {
                    finished = Some(d);
                    break;
                }
            }
        }

        let item = finished.expect("download should complete");
        assert_eq!(item.status, "completed", "error: {:?}", item.error);
        assert!(
            item.chunks.len() > 2,
            "expected dynamic work-stealing to split slow chunk, got {} chunks",
            item.chunks.len()
        );
        let hash_res = engine.verify_file_hash(&item.id).await.unwrap();
        assert_eq!(hash_res.sha256, expected_sha256);
        assert_eq!(hash_res.matched, Some(true));

        let _ = engine.cancel_download(&item.id, true).await;
        let _ = std::fs::remove_dir_all(&temp_dir);
        server_task.abort();
    }

    #[test]
    fn test_sliding_window_speed_and_effective_limit() {
        let mut samples = VecDeque::new();
        let t0 = Instant::now();
        // First sample (<50ms window) returns 0
        assert_eq!(
            sliding_window_speed(&mut samples, t0, 0, SPEED_WINDOW),
            0
        );
        // 500 KB in 0.5s => ~1,000,000 B/s
        let bps1 = sliding_window_speed(
            &mut samples,
            t0 + Duration::from_millis(500),
            500_000,
            SPEED_WINDOW,
        );
        assert!((999_000..=1_001_000).contains(&bps1), "bps1 = {}", bps1);

        // Stalls between t=2.0s and t=4.0s: old samples >1.5s ago are evicted so speed drops to 0
        let _ = sliding_window_speed(
            &mut samples,
            t0 + Duration::from_millis(2000),
            1_500_000,
            SPEED_WINDOW,
        );
        let stalled = sliding_window_speed(
            &mut samples,
            t0 + Duration::from_millis(4000),
            1_500_000,
            SPEED_WINDOW,
        );
        assert_eq!(stalled, 0, "stalled speed must drop to 0, got {}", stalled);

        assert_eq!(effective_limit_kbps(0, None), 0);
        assert_eq!(effective_limit_kbps(0, Some(500)), 500);
        assert_eq!(effective_limit_kbps(1000, None), 1000);
        assert_eq!(effective_limit_kbps(1000, Some(0)), 1000);
        assert_eq!(effective_limit_kbps(1000, Some(250)), 250);
        assert_eq!(effective_limit_kbps(250, Some(1000)), 250);
    }

    #[test]
    fn test_retry_classification_and_exponential_backoff() {
        assert!(is_retryable_http_status(reqwest::StatusCode::TOO_MANY_REQUESTS));
        assert!(is_retryable_http_status(reqwest::StatusCode::INTERNAL_SERVER_ERROR));
        assert!(is_retryable_http_status(reqwest::StatusCode::BAD_GATEWAY));
        assert!(is_retryable_http_status(reqwest::StatusCode::SERVICE_UNAVAILABLE));
        assert!(is_retryable_http_status(reqwest::StatusCode::GATEWAY_TIMEOUT));
        assert!(!is_retryable_http_status(reqwest::StatusCode::NOT_FOUND));
        assert!(!is_retryable_http_status(reqwest::StatusCode::FORBIDDEN));
        assert!(!is_retryable_http_status(reqwest::StatusCode::UNAUTHORIZED));

        assert_eq!(compute_retry_backoff_ms(3, 0), 3000);
        assert_eq!(compute_retry_backoff_ms(3, 1), 6000);
        assert_eq!(compute_retry_backoff_ms(3, 2), 12000);
        assert_eq!(compute_retry_backoff_ms(3, 5), 96000);
        // Clamped exponent at 5
        assert_eq!(compute_retry_backoff_ms(3, 10), 96000);
    }

    #[test]
    fn test_check_free_disk_space() {
        let dir = std::env::temp_dir();
        assert!(check_free_disk_space(&dir, 1024).is_ok());
        #[cfg(target_os = "windows")]
        {
            let err = check_free_disk_space(&dir, u64::MAX).unwrap_err();
            assert!(err.contains("Insufficient disk space"));
        }
    }

    #[test]
    fn test_resolve_destination_path_policies() {
        let dir = std::env::temp_dir().join(format!("hdm_dup_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("report.pdf");
        std::fs::write(&existing, b"data").unwrap();

        assert_eq!(
            resolve_destination_path(&dir, "report.pdf", "rename", &[]),
            DestinationResolution::Write {
                filename: "report (1).pdf".to_string(),
                path: dir.join("report (1).pdf"),
                overwrite: false,
            }
        );
        assert_eq!(
            resolve_destination_path(&dir, "report.pdf", "overwrite", &[]),
            DestinationResolution::Write {
                filename: "report.pdf".to_string(),
                path: existing.clone(),
                overwrite: true,
            }
        );
        assert_eq!(
            resolve_destination_path(&dir, "report.pdf", "skip", &[]),
            DestinationResolution::Skip {
                filename: "report.pdf".to_string(),
                path: existing,
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_queue_start_stop_and_priority_reorder() {
        let dir = std::env::temp_dir().join(format!("hdm_q_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = DownloadEngine::new_for_test();

        let first = engine
            .add_download(AddDownloadRequest {
                url: "http://127.0.0.1:9/a.bin".to_string(),
                filename: Some("a.bin".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                start_paused: Some(true),
                queue_name: Some("vip".to_string()),
                ..Default::default()
            })
            .await
            .unwrap();
        let second = engine
            .add_download(AddDownloadRequest {
                url: "http://127.0.0.1:9/b.bin".to_string(),
                filename: Some("b.bin".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                start_paused: Some(true),
                queue_name: Some("vip".to_string()),
                ..Default::default()
            })
            .await
            .unwrap();

        assert!(engine
            .find_duplicate_download("http://127.0.0.1:9/a.bin")
            .await
            .is_some());
        assert!(engine
            .find_duplicate_download("http://127.0.0.1:9/missing.bin")
            .await
            .is_none());

        engine
            .move_download_priority(&first.id, "up")
            .await
            .unwrap();
        let items = engine.get_downloads().await;
        let bumped = items.iter().find(|d| d.id == first.id).unwrap();
        assert_eq!(bumped.priority, 1);

        let started = engine.start_queue("vip").await.unwrap();
        assert_eq!(started, 2);

        let stopped = engine.stop_queue("vip").await.unwrap();
        assert_eq!(stopped, 2);
        let after_stop = engine.get_downloads().await;
        assert!(after_stop
            .iter()
            .filter(|d| d.queue_name == "vip")
            .all(|d| d.status == "paused"));

        let _ = engine.cancel_download(&first.id, true).await;
        let _ = engine.cancel_download(&second.id, true).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_validate_proxy_url() {
        assert_eq!(validate_proxy_url("").unwrap(), None);
        assert_eq!(validate_proxy_url("   ").unwrap(), None);
        assert_eq!(
            validate_proxy_url("http://127.0.0.1:7890").unwrap(),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(
            validate_proxy_url("socks5://127.0.0.1:1080").unwrap(),
            Some("socks5://127.0.0.1:1080".to_string())
        );
        assert_eq!(
            validate_proxy_url("socks5h://user:pass@proxy.local:1080").unwrap(),
            Some("socks5h://user:pass@proxy.local:1080".to_string())
        );
        assert!(validate_proxy_url("--proxy=evil").is_err());
        assert!(validate_proxy_url("ftp://127.0.0.1:21").is_err());
        assert!(validate_proxy_url("http://127.0.0.1\n").is_err());
    }

    #[test]
    fn test_parse_ef2_and_txt_urls() {
        let ef2 = r#"# IDM export
<
https://example.com/file1.zip
cookie: secret=1
>
<
http://cdn.example.org/app.exe
>
https://example.com/file1.zip
ftp://ignored.example.com/x
https://example.com/file2.iso
"#;
        let urls = parse_ef2_and_txt_urls(ef2);
        assert_eq!(
            urls,
            vec![
                "https://example.com/file1.zip",
                "http://cdn.example.org/app.exe",
                "https://example.com/file2.iso",
            ]
        );
    }

    #[tokio::test]
    async fn test_basic_auth_header_encoding_and_non_persistence() {
        assert_eq!(encode_basic_auth("Aladdin", "open sesame"), "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==");

        let dir = std::env::temp_dir().join(format!("hdm_auth_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = DownloadEngine::new_for_test();
        let item = engine
            .add_download(AddDownloadRequest {
                url: "http://127.0.0.1:9/protected.bin".to_string(),
                filename: Some("protected.bin".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                start_paused: Some(true),
                auth_username: Some("alice".to_string()),
                auth_password: Some("s3cr3t".to_string()),
                ..Default::default()
            })
            .await
            .unwrap();

        // Authorization must NEVER be stored on DownloadItem / state.json
        assert!(item.headers.is_none());
        let json = serde_json::to_string(&item).unwrap();
        assert!(!json.contains("s3cr3t"));
        assert!(!json.contains("YWxpY2U"));

        // Ephemeral auth map holds it in memory for the HTTP worker
        let hdrs = engine.headers_with_auth(&item.id, &item.url, item.headers.as_ref()).await.unwrap();
        assert_eq!(
            hdrs.get("Authorization").map(String::as_str),
            Some("Basic YWxpY2U6czNjcjN0")
        );

        let _ = engine.cancel_download(&item.id, true).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_clear_completed_downloads() {
        let dir = std::env::temp_dir().join(format!("hdm_clear_done_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let disk_file = dir.join("finished.bin");
        std::fs::write(&disk_file, b"keep me on disk").unwrap();

        let engine = DownloadEngine::new_for_test();
        let paused_item = engine
            .add_download(AddDownloadRequest {
                url: "http://127.0.0.1:9/active.bin".to_string(),
                filename: Some("active.bin".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                start_paused: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();

        let completed_item = engine
            .add_download(AddDownloadRequest {
                url: "http://127.0.0.1:9/finished.bin".to_string(),
                filename: Some("finished_entry.bin".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                start_paused: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();

        {
            let mut list = engine.downloads.write().await;
            if let Some(it) = list.iter_mut().find(|d| d.id == completed_item.id) {
                it.status = "completed".to_string();
                it.save_path = disk_file.to_string_lossy().to_string();
            }
        }

        let removed = engine.clear_completed_downloads().await.unwrap();
        assert_eq!(removed, 1);

        let remaining = engine.get_downloads().await;
        assert!(remaining.iter().any(|d| d.id == paused_item.id));
        assert!(!remaining.iter().any(|d| d.id == completed_item.id));
        // File on disk must remain untouched!
        assert!(disk_file.exists());
        assert_eq!(std::fs::read(&disk_file).unwrap(), b"keep me on disk");

        let _ = engine.cancel_download(&paused_item.id, true).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_detect_html_warning_and_probe_url_info() {
        assert!(detect_html_warning(
            "https://canvas.example.edu/files/123/download",
            Some("https://canvas.example.edu/login/oauth2/auth"),
            Some("lecture.pdf"),
            Some("text/html; charset=utf-8"),
        ));
        assert!(detect_html_warning(
            "https://example.com/app-setup.exe",
            None,
            None,
            Some("application/xhtml+xml"),
        ));
        // Normal webpage is NOT an HTML trap
        assert!(!detect_html_warning(
            "https://example.com/docs/index.html",
            Some("https://example.com/docs/index.html"),
            Some("index.html"),
            Some("text/html"),
        ));
        // Real binary MIME is NOT an HTML trap
        assert!(!detect_html_warning(
            "https://example.com/archive.zip",
            None,
            Some("archive.zip"),
            Some("application/zip"),
        ));

        // Live server probe returning text/html for an .exe request
        let mut routes: StaticRoutes = HashMap::new();
        routes.insert(
            "/installer.exe".to_string(),
            ("text/html; charset=utf-8".to_string(), b"<html><body>Sign in</body></html>".to_vec()),
        );
        routes.insert(
            "/".to_string(),
            ("text/html; charset=utf-8".to_string(), b"<html><body>Home</body></html>".to_vec()),
        );
        let (addr, server) = spawn_static_server(routes).await;
        let engine = DownloadEngine::new_for_test();
        let res = engine
            .probe_url_info(&format!("http://{}/installer.exe", addr), None)
            .await
            .unwrap();
        assert!(res.is_html_warning);
        assert_eq!(res.filename, "installer.exe");

        // Bare root HTML page must NOT trigger false-positive is_html_warning via synthetic "download.bin"
        let root_res = engine
            .probe_url_info(&format!("http://{}/", addr), None)
            .await
            .unwrap();
        assert!(!root_res.is_html_warning);
        assert_eq!(root_res.filename, "download.bin");
        server.abort();

        // Fallback desired_name must prefer item.filename over adaptive .hdm_<id>_* temp paths
        assert_eq!(
            select_ytdlp_fallback_name(
                Path::new(r"C:\Downloads\.hdm_abc123_v.mp4"),
                "My Video.mp4"
            ),
            Some("My Video.mp4".to_string())
        );
        assert_eq!(
            select_ytdlp_fallback_name(
                Path::new(r"C:\Downloads\media_download.mp4"),
                "media_download.mp4"
            ),
            None
        );
    }

    #[tokio::test]
    async fn test_adaptive_phase_progress_metrics_and_cancel_cleanup() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let video_data: Vec<u8> = (0..(128 * 1024)).map(|i| (i % 251) as u8).collect();
        let audio_data: Vec<u8> = (0..(64 * 1024)).map(|i| ((i * 3) % 251) as u8).collect();
        let v_arc = Arc::new(video_data.clone());
        let a_arc = Arc::new(audio_data.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let v = Arc::clone(&v_arc);
                let a = Arc::clone(&a_arc);
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("GET");
                    let path = parts.next().unwrap_or("/");
                    let body = if path == "/video" { &v } else { &a };
                    let range_hdr = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .map(|l| l.to_string());

                    if method == "HEAD" {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(hdr.as_bytes()).await;
                    } else if let Some(rh) = range_hdr {
                        let spec = rh.split(':').nth(1).unwrap_or("").trim();
                        let range_part = spec.strip_prefix("bytes=").unwrap_or("0-0");
                        let (s_str, e_str) = range_part.split_once('-').unwrap_or(("0", ""));
                        let s: usize = s_str.parse().unwrap_or(0);
                        let e: usize = e_str
                            .parse()
                            .unwrap_or(body.len() - 1)
                            .min(body.len() - 1);
                        let slice = &body[s..=e];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            s,
                            e,
                            body.len(),
                            slice.len()
                        );
                        let _ = socket.write_all(hdr.as_bytes()).await;
                        let _ = socket.write_all(slice).await;
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(hdr.as_bytes()).await;
                        let _ = socket.write_all(body).await;
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });

        let dir = std::env::temp_dir().join(format!("hdm_adaptive_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = DownloadEngine::new_for_test();

        let item = engine
            .add_download(AddDownloadRequest {
                url: format!("http://{}/watch?v=test", addr),
                filename: Some("clip.mp4".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                connections: Some(2),
                use_ytdlp: Some(false),
                start_paused: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();

        let video_tmp = dir.join(format!(".hdm_{}_v.mp4", item.id));
        let audio_tmp = dir.join(format!(".hdm_{}_a.m4a", item.id));
        let video_done = dir.join(format!(".hdm_{}_v.done", item.id));
        let combined_total = (video_data.len() + audio_data.len()) as u64;

        // Simulate video phase
        {
            let mut list = engine.downloads.write().await;
            let it = list.iter_mut().find(|d| d.id == item.id).unwrap();
            it.is_media = true;
            it.status = "downloading".to_string();
            it.save_path = video_tmp.to_string_lossy().to_string();
            it.direct_url = Some(format!("http://{}/video", addr));
            it.total_size = Some(combined_total);
        }
        let (_tx, rx) = watch::channel(ControlSignal::Run);
        let sig_v = engine
            .run_http_download_with_phase(
                &item.id,
                rx,
                Some(AdaptivePhase {
                    base_offset: 0,
                    combined_total: Some(combined_total),
                    other_track_estimate: Some(audio_data.len() as u64),
                }),
            )
            .await
            .unwrap();
        assert_eq!(sig_v, ControlSignal::Run);
        tokio::fs::write(&video_done, b"done").await.unwrap();

        let after_v = engine.get_downloads().await.into_iter().find(|d| d.id == item.id).unwrap();
        assert_eq!(after_v.downloaded_size, video_data.len() as u64);
        assert_eq!(after_v.total_size, Some(combined_total));

        // Transition to audio phase and verify downloaded_size does NOT reset to 0
        {
            let mut list = engine.downloads.write().await;
            let it = list.iter_mut().find(|d| d.id == item.id).unwrap();
            it.save_path = audio_tmp.to_string_lossy().to_string();
            it.direct_url = Some(format!("http://{}/audio", addr));
            it.chunks.clear();
            it.downloaded_size = video_data.len() as u64;
            it.resumable = false;
        }
        let (_tx2, rx2) = watch::channel(ControlSignal::Run);
        let sig_a = engine
            .run_http_download_with_phase(
                &item.id,
                rx2,
                Some(AdaptivePhase {
                    base_offset: video_data.len() as u64,
                    combined_total: Some(combined_total),
                    other_track_estimate: None,
                }),
            )
            .await
            .unwrap();
        assert_eq!(sig_a, ControlSignal::Run);

        let after_a = engine.get_downloads().await.into_iter().find(|d| d.id == item.id).unwrap();
        assert_eq!(after_a.downloaded_size, combined_total);
        assert_eq!(after_a.total_size, Some(combined_total));

        // Verify update_live_metrics computes speed when is_media && direct_url.is_some(),
        // and clears speed/ETA during Muxing status.
        {
            let mut tracker = engine.speed_tracker.lock().await;
            let mut q = VecDeque::new();
            q.push_back((Instant::now() - Duration::from_millis(500), video_data.len() as u64));
            tracker.insert(item.id.clone(), q);
        }
        assert!(engine.update_live_metrics().await);
        let mid_metrics = engine.get_downloads().await.into_iter().find(|d| d.id == item.id).unwrap();
        assert!(mid_metrics.speed_bytes_per_sec > 0);

        {
            let mut list = engine.downloads.write().await;
            let it = list.iter_mut().find(|d| d.id == item.id).unwrap();
            it.status_detail = Some("Muxing Video + Audio...".to_string());
        }
        assert!(engine.update_live_metrics().await);
        let mux_metrics = engine.get_downloads().await.into_iter().find(|d| d.id == item.id).unwrap();
        assert_eq!(mux_metrics.speed_bytes_per_sec, 0);
        assert_eq!(mux_metrics.eta_seconds, None);

        // cancel_download(id, false) must still delete .hdm_<id>_* temp files!
        assert!(video_tmp.exists());
        assert!(audio_tmp.exists());
        assert!(video_done.exists());
        engine.cancel_download(&item.id, false).await.unwrap();
        assert!(!video_tmp.exists());
        assert!(!audio_tmp.exists());
        assert!(!video_done.exists());

        let _ = std::fs::remove_dir_all(&dir);
        srv.abort();
    }

    #[test]
    fn test_extract_filename_from_signed_cdn_query_params() {
        let r2 = Url::parse(
            "https://r2.zerofs.io/objects/699230be?response-content-disposition=attachment%3B%20filename%3D%22win11_26h2.iso%22&X-Amz-Signature=deadbeef",
        )
        .unwrap();
        assert_eq!(
            extract_filename_from_url(&r2).as_deref(),
            Some("win11_26h2.iso")
        );

        let rscd = Url::parse(
            "https://cdn.example.com/blob/abc123?rscd=attachment%3B%20filename*%3DUTF-8''release%20v2.zip",
        )
        .unwrap();
        assert_eq!(
            extract_filename_from_url(&rscd).as_deref(),
            Some("release v2.zip")
        );

        let qf = Url::parse("https://cdn.example.com/dl?id=42&filename=archive.tar.xz").unwrap();
        assert_eq!(
            extract_filename_from_url(&qf).as_deref(),
            Some("archive.tar.xz")
        );

        let normal = Url::parse("https://releases.ubuntu.com/24.04/ubuntu.iso").unwrap();
        assert_eq!(
            extract_filename_from_url(&normal).as_deref(),
            Some("ubuntu.iso")
        );

        let gdrive_dl = Url::parse("https://drive.usercontent.google.com/download?id=19M1gTIbcwPpuNMfxwdanAriFsYtFfshP&export=download").unwrap();
        assert_eq!(extract_filename_from_url(&gdrive_dl), None);

        let canvas_dl = Url::parse("https://canvas.phenikaa-uni.edu.vn/courses/29257/files/46289/download?download_frd=1").unwrap();
        assert_eq!(extract_filename_from_url(&canvas_dl), None);
    }

    #[test]
    fn test_placeholder_filename_and_synthesize_media_chunks() {
        assert!(is_placeholder_filename(""));
        assert!(is_placeholder_filename("download"));
        assert!(is_placeholder_filename("DOWNLOAD.BIN"));
        assert!(is_placeholder_filename("uc"));
        assert!(is_placeholder_filename("file"));
        assert!(is_placeholder_filename("export"));
        assert!(!is_placeholder_filename("lecture_01.pdf"));

        let active = synthesize_media_chunks(400, Some(800), 8, false);
        assert_eq!(active.len(), 8);
        assert_eq!(active.iter().map(|c| c.downloaded).sum::<u64>(), 400);
        assert!(active.iter().all(|c| c.status == "active"));

        let done = synthesize_media_chunks(800, Some(800), 8, true);
        assert_eq!(done.len(), 8);
        assert_eq!(done.iter().map(|c| c.downloaded).sum::<u64>(), 800);
        assert!(done.iter().all(|c| c.status == "done"));
    }

    #[test]
    fn test_sanitize_loaded_downloads_heals_zombie_youtube_and_zero_byte_items() {
        let mut items = vec![
            DownloadItem {
                id: "1c79b06d-fe57-474c-a5dd-c513c45bdb9a".to_string(),
                url: "https://www.youtube.com/watch?v=5GYQDQ5Dbko".to_string(),
                filename: "Sample Video.mp4".to_string(),
                save_path: r"E:\Dowloads\.hdm_1c79b06d-fe57-474c-a5dd-c513c45bdb9a_v.mp4".to_string(),
                category: "Videos".to_string(),
                status: "downloading".to_string(),
                total_size: Some(123456),
                downloaded_size: 1024,
                speed_bytes_per_sec: 50000,
                eta_seconds: Some(12),
                connections: 1,
                resumable: false,
                is_media: false,
                chunks: vec![ChunkProgress {
                    id: 0,
                    start: 0,
                    end: 123455,
                    downloaded: 1024,
                    status: "active".to_string(),
                }],
                expected_hash: None,
                sha256: None,
                md5: None,
                hash_matched: None,
                error: None,
                created_at: Utc::now().to_rfc3339(),
                headers: None,
                segmented: false,
                speed_limit_kbps: None,
                direct_url: Some("https://rr7---sn-42u.googlevideo.com/videoplayback?expire=1".to_string()),
                media_format_id: None,
                audio_only: None,
                audio_format: None,
                subtitle_lang: None,
                trim_start: None,
                trim_end: None,
                cookie_source: None,
                embed_metadata: None,
                embed_thumbnail: None,
                sponsorblock: None,
                queue_name: "main".to_string(),
                priority: 0,
                retry_count: 0,
                status_detail: Some("Downloading...".to_string()),
                prefetch_prompt: None,
                final_path: None,
            },
            DownloadItem {
                id: "zero-byte-fake-done".to_string(),
                url: "https://www.youtube.com/".to_string(),
                filename: "(50) YouTube.mp4".to_string(),
                save_path: r"Z:\nonexistent_hdm_path\empty.mp4".to_string(),
                category: "Videos".to_string(),
                status: "completed".to_string(),
                total_size: Some(0),
                downloaded_size: 0,
                speed_bytes_per_sec: 0,
                eta_seconds: Some(0),
                connections: 1,
                resumable: false,
                is_media: true,
                chunks: Vec::new(),
                expected_hash: None,
                sha256: None,
                md5: None,
                hash_matched: None,
                error: None,
                created_at: Utc::now().to_rfc3339(),
                headers: None,
                segmented: false,
                speed_limit_kbps: None,
                direct_url: None,
                media_format_id: None,
                audio_only: None,
                audio_format: None,
                subtitle_lang: None,
                trim_start: None,
                trim_end: None,
                cookie_source: None,
                embed_metadata: None,
                embed_thumbnail: None,
                sponsorblock: None,
                queue_name: "main".to_string(),
                priority: 0,
                retry_count: 0,
                status_detail: None,
                prefetch_prompt: None,
                final_path: None,
            },
        ];

        assert!(sanitize_loaded_downloads(&mut items));

        let yt = &items[0];
        assert_eq!(yt.status, "paused");
        assert_eq!(yt.speed_bytes_per_sec, 0);
        assert!(yt.eta_seconds.is_none());
        assert!(yt.is_media);
        assert!(yt.resumable);
        assert_eq!(yt.connections, 8);
        assert!(yt.direct_url.is_none());
        assert!(yt.save_path.ends_with("Sample Video.mp4"));
        assert!(!yt.save_path.contains(".hdm_"));

        let zero = &items[1];
        assert_eq!(zero.status, "error");
        assert!(zero.error.as_deref().unwrap_or("").contains("0 bytes"));
    }

    #[test]
    fn test_bh01_scrub_sensitive_headers_prevents_cookie_leak_to_disk() {
        let mut hdrs = HashMap::new();
        hdrs.insert("Cookie".to_string(), "SID=secret; __Secure-1PSID=topsecret".to_string());
        hdrs.insert("cookie2".to_string(), "legacy=1".to_string());
        hdrs.insert("Authorization".to_string(), "Bearer tok".to_string());
        hdrs.insert("Proxy-Authorization".to_string(), "Basic abc".to_string());
        hdrs.insert("Referer".to_string(), "https://drive.google.com/".to_string());
        hdrs.insert("User-Agent".to_string(), "Mozilla/5.0".to_string());

        scrub_sensitive_headers(&mut hdrs);
        assert!(!hdrs.contains_key("Cookie"));
        assert!(!hdrs.contains_key("cookie2"));
        assert!(!hdrs.contains_key("Authorization"));
        assert!(!hdrs.contains_key("Proxy-Authorization"));
        assert_eq!(hdrs.get("Referer").map(String::as_str), Some("https://drive.google.com/"));
        assert_eq!(hdrs.get("User-Agent").map(String::as_str), Some("Mozilla/5.0"));
    }

    #[test]
    fn test_bh02_ssrf_link_local_and_internal_host_classification() {
        assert!(validate_url("http://169.254.169.254/latest/meta-data/").is_err());
        assert!(validate_url("http://[::ffff:169.254.169.254]/latest/meta-data/").is_err());
        assert!(validate_url("http://metadata.google.internal/computeMetadata/v1/").is_err());
        assert!(validate_url("http://0.0.0.0:8080/secret").is_err());
        assert!(validate_url("http://127.0.0.1:8080/local-test.bin").is_ok());

        assert!(is_internal_or_private_url(&Url::parse("http://127.0.0.1:45890/").unwrap()));
        assert!(is_internal_or_private_url(&Url::parse("http://[::ffff:127.0.0.1]/").unwrap()));
        assert!(is_internal_or_private_url(&Url::parse("http://localhost:3000/").unwrap()));
        assert!(is_internal_or_private_url(&Url::parse("http://192.168.1.1/admin").unwrap()));
        assert!(is_internal_or_private_url(&Url::parse("http://10.0.0.5/internal").unwrap()));
        assert!(!is_internal_or_private_url(&Url::parse("https://releases.ubuntu.com/24.04/ubuntu.iso").unwrap()));
    }

    #[test]
    fn test_bh08_bh11_registrable_domain_and_cross_origin_header_scrub() {
        let u_phenikaa = Url::parse("https://canvas.phenikaa-uni.edu.vn/files/1").unwrap();
        let u_phenikaa_cdn = Url::parse("https://cdn.phenikaa-uni.edu.vn/files/1").unwrap();
        let u_evil_edu_vn = Url::parse("https://evil.edu.vn/steal").unwrap();
        assert!(shares_same_registrable_domain(&u_phenikaa, &u_phenikaa_cdn));
        assert!(!shares_same_registrable_domain(&u_phenikaa, &u_evil_edu_vn));

        let u_gh_a = Url::parse("https://victim.github.io/app.zip").unwrap();
        let u_gh_b = Url::parse("https://attacker.github.io/app.zip").unwrap();
        assert!(!shares_same_registrable_domain(&u_gh_a, &u_gh_b));

        let u_gdrive_a = Url::parse("https://drive.google.com/uc?id=1").unwrap();
        let u_gdrive_b = Url::parse("https://drive.usercontent.google.com/download?id=1").unwrap();
        assert!(shares_same_registrable_domain(&u_gdrive_a, &u_gdrive_b));

        let mut hm = HeaderMap::new();
        hm.insert("cookie", HeaderValue::from_static("SID=secret"));
        hm.insert(
            reqwest::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer tok"),
        );
        hm.insert(
            reqwest::header::USER_AGENT,
            HeaderValue::from_static("HDM/3.1"),
        );

        let same = sanitize_header_map_for_target(&u_phenikaa, &u_phenikaa_cdn, &hm);
        assert!(same.contains_key("cookie"));
        assert!(same.contains_key(reqwest::header::AUTHORIZATION));

        let cross = sanitize_header_map_for_target(&u_phenikaa, &u_evil_edu_vn, &hm);
        assert!(!cross.contains_key("cookie"));
        assert!(!cross.contains_key(reqwest::header::AUTHORIZATION));
        assert!(cross.contains_key(reqwest::header::USER_AGENT));
    }

    #[tokio::test]
    async fn test_bh14_export_extension_enforced_and_motw_stamps_ntfs() {
        let engine = DownloadEngine::new_for_test();
        let bad = engine
            .export_downloads_list("C:\\temp\\evil.bat".to_string(), "txt".to_string())
            .await;
        assert!(bad.is_err(), "export_downloads_list must reject non-.txt/.ef2 paths");

        #[cfg(target_os = "windows")]
        {
            let tmp = std::env::temp_dir().join(format!("hdm_motw_{}.bin", Uuid::new_v4()));
            std::fs::write(&tmp, b"hello-motw").unwrap();
            apply_mark_of_the_web(&tmp, "https://releases.ubuntu.com/test.bin");
            let ads = format!("{}:Zone.Identifier", tmp.to_string_lossy());
            if let Ok(content) = std::fs::read_to_string(&ads) {
                assert!(content.contains("ZoneId=3"));
            }
            let _ = std::fs::remove_file(&tmp);
        }
    }

    #[tokio::test]
    async fn test_last_modified_rename_and_cleanup_missing() {
        let lm = parse_http_last_modified("Wed, 21 Oct 2015 07:28:00 GMT").unwrap();
        assert!(parse_http_last_modified("not-a-date").is_none());

        let dir = std::env::temp_dir().join(format!("hdm_v32_eng_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file_a = dir.join("orig.txt");
        std::fs::write(&file_a, b"payload").unwrap();
        apply_server_timestamp(&file_a, lm);
        let modified = std::fs::metadata(&file_a).unwrap().modified().unwrap();
        let diff = modified
            .duration_since(lm)
            .or_else(|e| Ok::<Duration, ()>(e.duration()))
            .unwrap();
        assert!(diff.as_secs() <= 2);

        let engine = DownloadEngine::new_for_test();
        let item_a = engine
            .add_download(AddDownloadRequest {
                url: "http://127.0.0.1:9/orig.txt".to_string(),
                filename: Some("orig.txt".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                start_paused: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();
        {
            let mut list = engine.downloads.write().await;
            if let Some(it) = list.iter_mut().find(|d| d.id == item_a.id) {
                it.status = "completed".to_string();
                it.save_path = file_a.to_string_lossy().to_string();
            }
        }

        let renamed = engine
            .rename_download_file(&item_a.id, "renamed.txt")
            .await
            .unwrap();
        assert_eq!(renamed.filename, "renamed.txt");
        assert!(!file_a.exists());
        assert!(dir.join("renamed.txt").exists());

        // Delete file on disk and verify cleanup_missing_downloads removes the entry
        std::fs::remove_file(dir.join("renamed.txt")).unwrap();
        let cleaned = engine.cleanup_missing_downloads().await.unwrap();
        assert_eq!(cleaned, 1);
        assert!(engine.get_downloads().await.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_bh17_bh20_bh21_bidi_rename_and_bounded_segment_fetch() {
        // BH-21: strip Unicode BiDi RLO (U+202E) spoofing
        let spoofed = sanitize_filename("invoice_\u{202E}gpj.exe");
        assert!(!spoofed.contains('\u{202E}'));
        assert_eq!(spoofed, "invoice_gpj.exe");

        // BH-20: Windows NTFS case-only rename & adaptive .hdm_ temp protection
        let dir = std::env::temp_dir().join(format!("hdm_bh20_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file_lower = dir.join("sample.txt");
        std::fs::write(&file_lower, b"abc").unwrap();

        let engine = DownloadEngine::new_for_test();
        let item = engine
            .add_download(AddDownloadRequest {
                url: "http://127.0.0.1:9/sample.txt".to_string(),
                filename: Some("sample.txt".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                start_paused: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();
        {
            let mut list = engine.downloads.write().await;
            if let Some(it) = list.iter_mut().find(|d| d.id == item.id) {
                it.status = "completed".to_string();
                it.save_path = file_lower.to_string_lossy().to_string();
            }
        }
        let case_renamed = engine
            .rename_download_file(&item.id, "Sample.txt")
            .await
            .unwrap();
        assert_eq!(case_renamed.filename, "Sample.txt");

        // Paused adaptive download with .hdm_ temp save_path keeps save_path intact
        let tmp_file = dir.join(".hdm_abc_video.tmp");
        std::fs::write(&tmp_file, b"part").unwrap();
        {
            let mut list = engine.downloads.write().await;
            if let Some(it) = list.iter_mut().find(|d| d.id == item.id) {
                it.status = "paused".to_string();
                it.save_path = tmp_file.to_string_lossy().to_string();
            }
        }
        let adapt_renamed = engine
            .rename_download_file(&item.id, "MyVideo.mp4")
            .await
            .unwrap();
        assert_eq!(adapt_renamed.filename, "MyVideo.mp4");
        assert!(adapt_renamed.save_path.ends_with(".hdm_abc_video.tmp"));
        assert!(tmp_file.exists());

        // BH-17: fetch_segment rejects HTTP 200 on byte-range & rejects oversized key
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            for _ in 0..2 {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut req_buf = [0u8; 1024];
                    let _ = sock.read(&mut req_buf).await;
                    let body = vec![b'X'; 512];
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                    let _ = sock.shutdown().await;
                }
            }
        });
        let client = Client::new();
        let url = format!("http://{}/seg.bin", addr);
        let r1 = fetch_segment(&client, &url, &HeaderMap::new(), Some((0, 15)), 1024).await;
        assert!(r1.is_err() && r1.unwrap_err().contains("206"));
        let r2 = fetch_segment(&client, &url, &HeaderMap::new(), None, MAX_HLS_KEY_BYTES).await;
        assert!(r2.is_err() && r2.unwrap_err().contains("exceeded"));
        let _ = srv.await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_v4_category_dirs_and_set_download_queue() {
        let dir = std::env::temp_dir().join(format!("hdm_v4_catq_{}", Uuid::new_v4()));
        let archives_dir = dir.join("MyArchives");
        std::fs::create_dir_all(&archives_dir).unwrap();

        let engine = DownloadEngine::new_for_test();
        {
            let mut s = engine.settings.write().await;
            s.default_save_dir = dir.to_string_lossy().to_string();
            s.category_dirs.insert(
                "Archives".to_string(),
                archives_dir.to_string_lossy().to_string(),
            );
        }

        let item = engine
            .add_download(AddDownloadRequest {
                url: "https://example.com/release.zip".to_string(),
                filename: Some("release.zip".to_string()),
                save_dir: None,
                connections: Some(4),
                category: Some("Archives".to_string()),
                start_paused: Some(true),
                ..Default::default()
            })
            .await
            .expect("add_download must succeed");

        assert!(
            item.save_path.starts_with(&archives_dir.to_string_lossy().to_string()),
            "expected save_path under MyArchives, got {}",
            item.save_path
        );
        assert_eq!(item.queue_name, "main");

        engine
            .set_download_queue(&item.id, "secondary")
            .await
            .expect("set_download_queue must succeed");
        let list = engine.get_downloads().await;
        let updated = list.iter().find(|d| d.id == item.id).unwrap();
        assert_eq!(updated.queue_name, "secondary");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ── v4.1 IDM-parity mechanism tests: real TCP servers with injected faults ──────────

    #[derive(Clone, Copy, Default)]
    struct FaultCfg {
        /// Max simultaneous data connections; extra ones get HTTP 503 (0 = unlimited).
        max_concurrent: usize,
        /// The first N data requests are cut after `cut_after` bytes (abrupt close).
        cut_first_n: usize,
        /// The first N data requests hang forever after `cut_after` bytes (stall).
        stall_first_n: usize,
        cut_after: usize,
        /// When false the server ignores Range and always answers 200 with the full body.
        support_range: bool,
    }

    #[derive(Default)]
    struct FaultStats {
        head: std::sync::atomic::AtomicUsize,
        probe: std::sync::atomic::AtomicUsize,
        data: std::sync::atomic::AtomicUsize,
        rejected: std::sync::atomic::AtomicUsize,
        active: std::sync::atomic::AtomicUsize,
    }

    async fn spawn_fault_server(
        payload: Arc<Vec<u8>>,
        cfg: FaultCfg,
    ) -> (std::net::SocketAddr, Arc<FaultStats>, tokio::task::JoinHandle<()>) {
        use std::sync::atomic::Ordering as O;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stats = Arc::new(FaultStats::default());
        let stats_srv = Arc::clone(&stats);
        let h = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { break };
                let data = Arc::clone(&payload);
                let st = Arc::clone(&stats_srv);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else { return };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let range = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .and_then(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()));

                    if req.starts_with("HEAD ") {
                        st.head.fetch_add(1, O::SeqCst);
                        let accept = if cfg.support_range { "Accept-Ranges: bytes\r\n" } else { "" };
                        let r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
                            data.len(),
                            accept
                        );
                        let _ = socket.write_all(r.as_bytes()).await;
                        let _ = socket.shutdown().await;
                        return;
                    }
                    if range.as_deref() == Some("bytes=0-0") && cfg.support_range {
                        st.probe.fetch_add(1, O::SeqCst);
                        let r = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/{}\r\nContent-Length: 1\r\nContent-Disposition: attachment; filename=\"fault.bin\"\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = socket.write_all(r.as_bytes()).await;
                        let _ = socket.write_all(&data[..1]).await;
                        let _ = socket.shutdown().await;
                        return;
                    }

                    if cfg.max_concurrent > 0 && st.active.load(O::SeqCst) >= cfg.max_concurrent {
                        st.rejected.fetch_add(1, O::SeqCst);
                        let _ = socket
                            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        let _ = socket.shutdown().await;
                        return;
                    }
                    st.active.fetch_add(1, O::SeqCst);
                    let req_no = st.data.fetch_add(1, O::SeqCst);

                    let (start, end, partial) = match (&range, cfg.support_range) {
                        (Some(r), true) => {
                            let spec = r.trim_start_matches("bytes=");
                            let (s, e) = spec.split_once('-').unwrap_or(("0", ""));
                            let s: usize = s.parse().unwrap_or(0);
                            let e: usize = if e.is_empty() {
                                data.len() - 1
                            } else {
                                e.parse().unwrap_or(data.len() - 1).min(data.len() - 1)
                            };
                            (s, e, true)
                        }
                        _ => (0, data.len() - 1, false),
                    };
                    let slice = &data[start..=end];
                    let hdr = if partial {
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            start, end, data.len(), slice.len()
                        )
                    } else {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        )
                    };
                    if socket.write_all(hdr.as_bytes()).await.is_ok() {
                        let cut = req_no < cfg.cut_first_n;
                        let stall = req_no < cfg.stall_first_n;
                        let limit = if cut || stall { cfg.cut_after.min(slice.len()) } else { slice.len() };
                        let mut sent = 0usize;
                        for c in slice[..limit].chunks(16 * 1024) {
                            if socket.write_all(c).await.is_err() {
                                break;
                            }
                            sent += c.len();
                            // keep a few connections overlapping so the concurrency cap bites
                            tokio::time::sleep(Duration::from_millis(2)).await;
                        }
                        let _ = sent;
                        if stall {
                            tokio::time::sleep(Duration::from_secs(60)).await;
                        }
                    }
                    st.active.fetch_sub(1, O::SeqCst);
                    let _ = socket.shutdown().await;
                });
            }
        });
        (addr, stats, h)
    }

    async fn run_fault_download(
        payload: &Arc<Vec<u8>>,
        cfg: FaultCfg,
        connections: u8,
        max_retries: u32,
    ) -> (DownloadItem, Arc<FaultStats>, PathBuf) {
        let (addr, stats, server) = spawn_fault_server(Arc::clone(payload), cfg).await;
        let dir = std::env::temp_dir().join(format!("hdm_fault_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let engine = DownloadEngine::new_for_test();
        {
            let mut s = engine.settings.write().await;
            s.max_retries = max_retries;
            s.retry_delay_secs = 1;
        }
        let added = engine
            .add_download(AddDownloadRequest {
                url: format!("http://{}/payload.bin", addr),
                filename: Some("payload.bin".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                connections: Some(connections),
                use_ytdlp: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
        let item = wait_for_status(&engine, &added.id, &["completed", "error"], 60).await;
        server.abort();
        (item, stats, dir)
    }

    fn test_payload(len: usize) -> Arc<Vec<u8>> {
        Arc::new((0..len).map(|i| ((i * 31 + 11) % 251) as u8).collect())
    }

    #[tokio::test]
    async fn test_v41_server_connection_cap_completes_via_orphan_adoption() {
        // Server allows only 2 simultaneous connections; HDM asks for 8. IDM keeps going with
        // the connections it gets; the old engine failed the whole download with HTTP 503.
        let payload = test_payload(4 * 1024 * 1024);
        let cfg = FaultCfg { max_concurrent: 2, support_range: true, ..Default::default() };
        let (item, stats, dir) = run_fault_download(&payload, cfg, 8, 1).await;
        assert_eq!(item.status, "completed", "error: {:?}", item.error);
        assert!(stats.rejected.load(Ordering::SeqCst) > 0, "server cap must actually reject");
        assert_eq!(std::fs::read(&item.save_path).unwrap(), *payload);
        assert_eq!(item.downloaded_size, payload.len() as u64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_v41_dropped_connections_reconnect_at_offset() {
        // First 6 data connections are cut after 100 KiB; every range must resume exactly.
        let payload = test_payload(4 * 1024 * 1024);
        let cfg = FaultCfg { cut_first_n: 6, cut_after: 100 * 1024, support_range: true, ..Default::default() };
        let (item, _stats, dir) = run_fault_download(&payload, cfg, 8, 3).await;
        assert_eq!(item.status, "completed", "error: {:?}", item.error);
        assert_eq!(std::fs::read(&item.save_path).unwrap(), *payload);
        assert_eq!(item.downloaded_size, payload.len() as u64);
        assert!(item.retry_count > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_v41_stalled_connection_detected_and_replaced() {
        // First 2 data connections hang forever after 64 KiB. Without stall detection the
        // download never finishes; with it, they are dropped and re-requested.
        let payload = test_payload(2 * 1024 * 1024);
        let cfg = FaultCfg { stall_first_n: 2, cut_after: 64 * 1024, support_range: true, ..Default::default() };
        let t0 = Instant::now();
        let (item, _stats, dir) = run_fault_download(&payload, cfg, 4, 3).await;
        assert_eq!(item.status, "completed", "error: {:?}", item.error);
        assert_eq!(std::fs::read(&item.save_path).unwrap(), *payload);
        assert!(t0.elapsed() < Duration::from_secs(30), "stall must be detected quickly");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_v41_non_resumable_single_stream_retries_from_zero() {
        // Server without Range support; the first response is cut after 300 KiB. IDM restarts
        // non-resumable downloads; the old engine failed the whole download on the first drop.
        let payload = test_payload(1024 * 1024 + 123);
        let cfg = FaultCfg { cut_first_n: 1, cut_after: 300 * 1024, support_range: false, ..Default::default() };
        let (item, _stats, dir) = run_fault_download(&payload, cfg, 8, 3).await;
        assert_eq!(item.status, "completed", "error: {:?}", item.error);
        assert_eq!(std::fs::read(&item.save_path).unwrap(), *payload);
        assert_eq!(item.downloaded_size, payload.len() as u64, "rewind must reset progress");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_v41_probe_single_round_trip_and_cached_for_engine_start() {
        let payload = test_payload(1024 * 1024);
        let cfg = FaultCfg { support_range: true, ..Default::default() };
        let (addr, stats, server) = spawn_fault_server(Arc::clone(&payload), cfg).await;
        let engine = DownloadEngine::new_for_test();
        let url = format!("http://{}/payload.bin", addr);

        let info = engine.probe_url_info(&url, None).await.unwrap();
        assert_eq!(info.total_size, Some(payload.len() as u64));
        assert!(info.resumable);
        assert_eq!(info.filename, "fault.bin");
        assert_eq!(stats.head.load(Ordering::SeqCst), 0, "no HEAD round-trip when ranged GET answers");
        assert_eq!(stats.probe.load(Ordering::SeqCst), 1);

        // Engine start right after the confirm dialog must reuse the probe (0 extra round-trips).
        let again = engine.probe_url(&url, None).await.unwrap();
        assert_eq!(again.total_size, Some(payload.len() as u64));
        assert_eq!(stats.probe.load(Ordering::SeqCst), 1);
        server.abort();
    }

    async fn wait_hidden_status(engine: &Arc<DownloadEngine>, id: &str, target: &str, secs: u64) -> DownloadItem {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(it) = engine.downloads.read().await.iter().find(|d| d.id == id).cloned() {
                if it.status == target {
                    return it;
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for {}", target);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn test_v41_prefetch_while_dialog_open_then_adopt_and_cancel() {
        let payload = test_payload(3 * 1024 * 1024);
        let cfg = FaultCfg { support_range: true, ..Default::default() };
        let (addr, _stats, server) = spawn_fault_server(Arc::clone(&payload), cfg).await;
        let base = std::env::temp_dir().join(format!("hdm_prefetch_{}", Uuid::new_v4()));
        let staging_dir = base.join("default");
        let chosen_dir = base.join("chosen");
        std::fs::create_dir_all(&staging_dir).unwrap();
        let engine = DownloadEngine::new_for_test();
        {
            let mut s = engine.settings.write().await;
            s.default_save_dir = staging_dir.to_string_lossy().to_string();
            s.auto_categorize = false;
        }
        let url = format!("http://{}/payload.bin", addr);

        // 1) Dialog opens -> download starts immediately but stays hidden from the list.
        let pid = "prompt-a";
        let id = engine
            .start_prefetch(pid, &url, Some("payload.bin".to_string()), None)
            .await
            .unwrap();
        assert!(engine.get_downloads().await.is_empty(), "prefetch must be hidden");
        assert!(engine.find_duplicate_download(&url).await.is_none(), "dialog must not see itself as duplicate");
        let done = wait_hidden_status(&engine, &id, "completed", 20).await;
        assert!(done.save_path.ends_with(".hdmpart"), "staging file: {}", done.save_path);

        // 2) User clicks Start Download with another name + folder: the finished file is moved there.
        let adopted = engine
            .add_download(AddDownloadRequest {
                url: url.clone(),
                filename: Some("renamed.bin".to_string()),
                save_dir: Some(chosen_dir.to_string_lossy().to_string()),
                prefetch_prompt_id: Some(pid.to_string()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(adopted.id, id, "must reuse the running download, not start a second one");
        let final_path = chosen_dir.join("renamed.bin");
        assert_eq!(PathBuf::from(&adopted.save_path), final_path);
        assert_eq!(std::fs::read(&final_path).unwrap(), *payload);
        assert!(!PathBuf::from(&done.save_path).exists(), "staging file must be gone");
        assert_eq!(engine.get_downloads().await.len(), 1, "now visible in the list");

        // 3) Another dialog is cancelled -> hidden download and its staging file are removed.
        let id_b = engine
            .start_prefetch("prompt-b", &url, Some("other.bin".to_string()), None)
            .await
            .unwrap();
        let staged_b = engine
            .downloads
            .read()
            .await
            .iter()
            .find(|d| d.id == id_b)
            .map(|d| d.save_path.clone())
            .unwrap();
        engine.cancel_prefetch("prompt-b").await;
        assert!(engine.downloads.read().await.iter().all(|d| d.id != id_b));
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert!(!PathBuf::from(&staged_b).exists(), "cancelled staging file must be deleted");

        server.abort();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn test_v41_prefetch_adopted_mid_download_moves_on_completion() {
        let payload = test_payload(24 * 1024 * 1024);
        let cfg = FaultCfg { support_range: true, ..Default::default() };
        let (addr, _stats, server) = spawn_fault_server(Arc::clone(&payload), cfg).await;
        let base = std::env::temp_dir().join(format!("hdm_prefetch_mid_{}", Uuid::new_v4()));
        std::fs::create_dir_all(base.join("default")).unwrap();
        let engine = DownloadEngine::new_for_test();
        {
            let mut s = engine.settings.write().await;
            s.default_save_dir = base.join("default").to_string_lossy().to_string();
            s.auto_categorize = false;
        }
        let url = format!("http://{}/big.iso", addr);
        let id = engine.start_prefetch("p-mid", &url, None, None).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        let adopted = engine
            .add_download(AddDownloadRequest {
                url: url.clone(),
                filename: Some("ubuntu.iso".to_string()),
                save_dir: Some(base.join("isos").to_string_lossy().to_string()),
                prefetch_prompt_id: Some("p-mid".to_string()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(adopted.id, id);
        let item = wait_for_status(&engine, &id, &["completed", "error"], 60).await;
        assert_eq!(item.status, "completed", "{:?}", item.error);
        let final_path = base.join("isos").join("ubuntu.iso");
        assert_eq!(PathBuf::from(&item.save_path), final_path);
        assert_eq!(item.filename, "ubuntu.iso");
        assert_eq!(std::fs::read(&final_path).unwrap(), *payload);
        let leftovers: Vec<_> = std::fs::read_dir(base.join("default"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".hdmpart"))
            .collect();
        assert!(leftovers.is_empty(), "no staging files left behind");
        server.abort();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn test_v42_per_queue_limits_host_caps_and_quota_window() {
        // 1) Host wildcard & manual + learned limits
        let engine = DownloadEngine::new_for_test();
        {
            let mut s = engine.settings.write().await;
            s.host_connection_limits.insert("*.example.org".to_string(), 4);
            s.host_connection_limits.insert("cdn.example.org".to_string(), 2);
            s.learned_host_limits.insert("slow.example.org".to_string(), 1);
            sanitize_queue_and_host_settings(&mut s);
        }
        assert_eq!(engine.effective_connections("https://dl.example.org/a.zip", 8).await, 4);
        assert_eq!(engine.effective_connections("https://cdn.example.org/a.zip", 8).await, 2);
        assert_eq!(engine.effective_connections("https://slow.example.org/a.zip", 8).await, 1);
        assert_eq!(engine.effective_connections("https://other.net/a.zip", 8).await, 8);

        // 2) Auto-learning a server connection cap on HTTP 503
        let payload = test_payload(2 * 1024 * 1024);
        let cfg = FaultCfg { max_concurrent: 2, support_range: true, ..Default::default() };
        let (addr, _stats, server) = spawn_fault_server(Arc::clone(&payload), cfg).await;
        let dir = std::env::temp_dir().join(format!("hdm_v42_learn_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("http://{}/cap.bin", addr);
        let added = engine
            .add_download(AddDownloadRequest {
                url: url.clone(),
                filename: Some("cap.bin".to_string()),
                save_dir: Some(dir.to_string_lossy().to_string()),
                connections: Some(6),
                use_ytdlp: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
        let done = wait_for_status(&engine, &added.id, &["completed", "error"], 60).await;
        assert_eq!(done.status, "completed", "{:?}", done.error);
        let learned = engine.settings.read().await.learned_host_limits.get("127.0.0.1").copied();
        assert!(learned.is_some_and(|n| n <= 3), "expected learned cap <= 3, got {:?}", learned);
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);

        // 3) Per-queue max_concurrent enforcement (custom queue limited to 1)
        let q_engine = DownloadEngine::new_for_test();
        {
            let mut s = q_engine.settings.write().await;
            s.max_concurrent_downloads = 4;
            s.queues.push(crate::models::QueueConfig {
                name: "Night Sync".to_string(),
                max_concurrent: 1,
                sync_enabled: false,
                sync_interval_mins: 60,
            });
            sanitize_queue_and_host_settings(&mut s);
        }
        for i in 0..2 {
            let it = q_engine
                .add_download(AddDownloadRequest {
                    url: format!("https://example.net/q{}.bin", i),
                    filename: Some(format!("q{}.bin", i)),
                    queue_name: Some("Night Sync".to_string()),
                    start_paused: Some(true),
                    use_ytdlp: Some(false),
                    ..Default::default()
                })
                .await
                .unwrap();
            assert_eq!(it.queue_name, "Night Sync");
        }
        // Mark first as active and second as queued, then schedule: second must stay queued
        {
            let mut list = q_engine.downloads.write().await;
            list[0].status = "downloading".to_string();
            list[1].status = "queued".to_string();
        }
        q_engine.schedule_queue().await;
        let list = q_engine.get_downloads().await;
        let active_night = list.iter().filter(|d| d.queue_name == "Night Sync" && d.status == "downloading").count();
        assert_eq!(active_night, 1, "Night Sync queue max_concurrent=1 must be enforced");

        // 4) Rolling QuotaState window
        let mut qs = QuotaState::default();
        let t0 = Instant::now();
        qs.record(t0, 500);
        assert_eq!(qs.used, 500);
        qs.prune(t0 + Duration::from_secs(10), Duration::from_secs(5));
        assert_eq!(qs.used, 0);
    }
}
