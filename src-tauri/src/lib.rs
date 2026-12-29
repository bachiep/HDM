pub mod clipboard;
pub mod engine;
pub mod file_icon;
pub mod gdrive;
pub mod grabber;
pub mod hasher;
pub mod media_parser;
pub mod media_tools;
pub mod models;
pub mod native_host;
pub mod native_ui;
pub mod prompts;
pub mod shell_ext;
pub mod site_logins;
pub mod storage;
pub mod turbocopy;
pub mod ws_bridge;
pub mod ytdlp;
pub mod zip_preview;

use engine::DownloadEngine;
use models::{
    AddDownloadRequest, AppSettings, BridgeStatus, DownloadItem, GrabbedResource, GrabberRequest,
    HashResult, IncomingBatchLinks, IncomingBrowserDownload, MediaProbeResult, MediaToolsStatus,
    PlaylistEntry, ProbeUrlResult, RefreshUrlRequest, ToolCapabilities, ZipPreviewResult,
};
use prompts::{is_safe_token, PromptStore};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_opener::OpenerExt;
use turbocopy::{BenchmarkResult, TurboCopyJob, TurboCopyManager, TurboCopyRequest};
use ws_bridge::WsBridge;

pub struct AppState {
    pub engine: Arc<DownloadEngine>,
    pub bridge: Arc<WsBridge>,
    pub turbocopy: Arc<TurboCopyManager>,
    /// Browser captures waiting for the user to confirm in a standalone "Download File Info" window.
    pub pending_prompts: Arc<PromptStore>,
    /// Batch links sent from the browser extension ("Download all/selected links with HDM").
    pub pending_batch_links: tokio::sync::Mutex<Option<IncomingBatchLinks>>,
}

pub async fn store_pending_batch_links(app: &AppHandle, batch: IncomingBatchLinks) {
    let state = app.state::<AppState>();
    {
        let mut slot = state.pending_batch_links.lock().await;
        *slot = Some(batch.clone());
    }
    let _ = app.emit("browser-batch-links", batch);
    show_main_window(app);
}

async fn open_ef2_from_cli(app: AppHandle, path: String) {
    let Ok(urls) = engine::DownloadEngine::parse_import_file(path.clone()).await else {
        return;
    };
    let links: Vec<models::BatchLinkEntry> = urls
        .into_iter()
        .filter_map(|u| {
            let parsed = engine::validate_url(&u).ok()?;
            if engine::is_link_local_or_unspecified_url(&parsed) {
                return None;
            }
            Some(models::BatchLinkEntry {
                url: parsed.to_string(),
                filename: None,
                label: None,
            })
        })
        .take(500)
        .collect();
    if links.is_empty() {
        return;
    }
    let page_title = Path::new(&path)
        .file_name()
        .and_then(|n| n.to_str())
        .map(String::from);
    store_pending_batch_links(
        &app,
        IncomingBatchLinks {
            page_url: None,
            page_title,
            links,
            headers: None,
        },
    )
    .await;
}

const MAX_OPEN_CONFIRM_WINDOWS: usize = 5;

/// Set to `true` only when the user explicitly quits the app (Close with minimizeToTray=false
/// or Tray -> Quit) so destroying the lazy `main` window to tray never terminates the daemon.
static EXPLICIT_QUIT: AtomicBool = AtomicBool::new(false);

/// Hints Windows to trim unused working-set pages while HDM sits idle in the tray.
pub fn trim_idle_memory() {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn SetProcessWorkingSetSize(
                h_process: *mut c_void,
                min_size: usize,
                max_size: usize,
            ) -> i32;
        }
        unsafe {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }
}

/// Destroys any idle standby `progress-pool-*` window when no confirm dialogs are open,
/// reclaiming ~65 MB of WebView2 renderer RAM while idle in the tray.
fn release_idle_progress_standby(app: &AppHandle) {
    let state = app.state::<AppState>();
    if let Some(lbl) = state.pending_prompts.take_progress_standby_label() {
        if let Some(w) = app.get_webview_window(&lbl) {
            let _ = w.destroy();
        }
    }
}

/// Pre-warms a hidden standby `confirm-pool-<n>` WebView2 window so browser captures pop up in <30ms.
pub fn prewarm_confirm_standby(app: &AppHandle) {
    let Some(label) = app.state::<AppState>().pending_prompts.try_reserve_standby() else {
        return;
    };
    let url = WebviewUrl::App("index.html?window=confirm-pool".into());
    let built = WebviewWindowBuilder::new(app, &label, url)
        .title("Download File Info")
        .inner_size(540.0, 296.0)
        .resizable(false)
        .maximizable(false)
        .visible(false)
        .focused(false)
        .center()
        .build();
    if built.is_err() {
        app.state::<AppState>()
            .pending_prompts
            .clear_standby_if_matches(&label);
    }
}

/// Pre-warms a hidden standby `progress-pool-<n>` WebView2 window so clicking "Start Download"
/// opens the IDM Progress dialog in <30ms instead of cold-booting a brand-new WebView2 instance.
pub fn prewarm_progress_standby(app: &AppHandle) {
    let Some(label) = app
        .state::<AppState>()
        .pending_prompts
        .try_reserve_progress_standby()
    else {
        return;
    };
    let url = WebviewUrl::App("index.html?window=progress-pool".into());
    let built = WebviewWindowBuilder::new(app, &label, url)
        .title("Download Progress")
        .inner_size(560.0, 460.0)
        .min_inner_size(480.0, 320.0)
        .resizable(true)
        .visible(false)
        .focused(false)
        .center()
        .build();
    if built.is_err() {
        app.state::<AppState>()
            .pending_prompts
            .clear_progress_standby_if_matches(&label);
    }
}

/// Shared Chromium/WebView2 command-line trim flags applied only when a WebView2 window
/// is lazily created (Dashboard / Media Studio / TurboCopy / Playlist or ZIP modal).
const WEBVIEW2_TRIM_ARGS: &str = "--disable-background-networking --disable-component-update --disable-sync --disable-features=msEdgeSidebarV2,msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,OptimizationHints --disable-gpu-shader-disk-cache";

/// Opens the WebView2 fallback Confirm window for specialized interactive modals
/// (YouTube Playlist checklist or remote ZIP archive contents preview).
pub(crate) async fn spawn_webview_confirm_fallback(
    app: &AppHandle,
    prompt_id: &str,
    is_media: bool,
) -> Result<(), String> {
    let label = format!("confirm-{}", prompt_id);
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let target_height = if is_media { 420.0 } else { 340.0 };
    let url = WebviewUrl::App(format!("index.html?window=confirm&promptId={}", prompt_id).into());
    #[allow(unused_mut)]
    let mut builder = WebviewWindowBuilder::new(app, &label, url)
        .title("Download File Info")
        .inner_size(560.0, target_height)
        .resizable(false)
        .maximizable(false)
        .center()
        .focused(true);
    #[cfg(target_os = "windows")]
    {
        builder = builder.additional_browser_args(WEBVIEW2_TRIM_ARGS);
    }
    let w = builder
        .build()
        .map_err(|e| format!("Failed to open fallback confirmation window: {}", e))?;
    app.state::<AppState>()
        .pending_prompts
        .set_window_label(prompt_id, label)
        .await;
    let _ = w.set_focus();
    Ok(())
}

/// Opens a standalone, compact "Download File Info" OS window for a browser capture.
/// On Windows, uses native Win32 UI (< 5 ms, 0 WebView2 processes, ~8-12 MB RAM).
/// Deduplicates by URL and caps concurrent confirm windows at 5.
/// Never shows or focuses the main window. Returns the prompt id.
pub async fn spawn_confirm_window(
    app: &AppHandle,
    payload: IncomingBrowserDownload,
) -> Result<String, String> {
    let state = app.state::<AppState>();

    // 1. Deduplicate: if an open confirm window already exists for this exact URL, focus it.
    if let Some(existing_id) = state.pending_prompts.find_by_url(&payload.url).await {
        if native_ui::focus_confirm(&existing_id) {
            return Ok(existing_id);
        }
        let existing_label = state
            .pending_prompts
            .window_label(&existing_id)
            .await
            .unwrap_or_else(|| format!("confirm-{}", existing_id));
        if let Some(w) = app.get_webview_window(&existing_label) {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            return Ok(existing_id);
        }
        // Stale entry whose window no longer exists: clean it up before spawning.
        state.pending_prompts.remove(&existing_id).await;
        state.engine.cancel_prefetch(&existing_id).await;
    }

    // 2. Cap concurrent confirm windows at MAX_OPEN_CONFIRM_WINDOWS to prevent desktop flooding.
    if state.pending_prompts.len().await >= MAX_OPEN_CONFIRM_WINDOWS {
        if let Some(any_id) = state.pending_prompts.any_id().await {
            if native_ui::focus_confirm(&any_id) {
                return Ok(any_id);
            }
            let label = state
                .pending_prompts
                .window_label(&any_id)
                .await
                .unwrap_or_else(|| format!("confirm-{}", any_id));
            if let Some(w) = app.get_webview_window(&label) {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
                return Ok(any_id);
            }
        }
        return Err("Maximum open confirmation windows (5) reached".to_string());
    }

    let payload_for_emit = payload.clone();
    let is_media = payload.is_media;
    let yt_preprobe_url = (is_media && ytdlp::is_youtube_host(&payload.url))
        .then(|| payload.url.clone());
    let prefetch_src = (!is_media && !ytdlp::is_ytdlp_url(&payload.url)).then(|| {
        (payload.url.clone(), payload.filename.clone(), payload.headers.clone())
    });
    let prompt_id = state.pending_prompts.insert(payload).await;
    let target_height = if is_media { 348.0 } else { 296.0 };

    // Speculative background YouTube probe: starts Innertube lookup (~144ms) in parallel with window show
    if let Some(yt_url) = yt_preprobe_url {
        let eng = Arc::clone(&state.engine);
        tauri::async_runtime::spawn(async move {
            let s = eng.get_settings().await;
            let cookie = {
                let c = s.cookie_source.trim();
                if c.is_empty() { None } else { Some(c.to_string()) }
            };
            let _ = ytdlp::probe_media_info(&yt_url, cookie.as_deref(), &s.ffmpeg_path).await;
        });
    }

    // IDM: start downloading while the "Download File Info" dialog is still on screen.
    if let Some((p_url, p_name, p_headers)) = prefetch_src {
        if state.engine.get_settings().await.prestart_while_confirm {
            let eng = Arc::clone(&state.engine);
            let pid = prompt_id.clone();
            tauri::async_runtime::spawn(async move {
                let _ = eng.start_prefetch(&pid, &p_url, p_name, p_headers).await;
            });
        }
    }

    // 3. Zero-WebView2 Native Win32 fast path (< 5 ms, 0 msedgewebview2.exe processes).
    let settings = state.engine.get_settings().await;
    if native_ui::open_confirm(
        app.clone(),
        prompt_id.clone(),
        payload_for_emit.clone(),
        settings.clone(),
    ) {
        state
            .pending_prompts
            .set_window_label(&prompt_id, format!("native-confirm-{}", prompt_id))
            .await;
        return Ok(prompt_id);
    }

    // 4. Non-Windows / fallback: activate pre-warmed standby WebView2 window or build fresh.
    if let Some(standby_label) = state.pending_prompts.take_ready_standby() {
        if let Some(w) = app.get_webview_window(&standby_label) {
            state
                .pending_prompts
                .set_window_label(&prompt_id, standby_label.clone())
                .await;

            let _ = w.emit(
                "confirm-pool-activate",
                serde_json::json!({
                    "targetLabel": standby_label,
                    "promptId": prompt_id,
                    "payload": payload_for_emit,
                    "settings": settings,
                }),
            );
            let _ = w.set_size(tauri::LogicalSize::new(540.0, target_height));
            let _ = w.center();
            let _ = w.unminimize();
            let _ = w.set_always_on_top(true);
            let _ = w.show();
            let _ = w.set_focus();

            let app_prewarm = app.clone();
            tauri::async_runtime::spawn(async move {
                prewarm_confirm_standby(&app_prewarm);
            });
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                let _ = w.set_always_on_top(false);
            });
            return Ok(prompt_id);
        }
    }

    let label = format!("confirm-{}", prompt_id);
    let url = WebviewUrl::App(
        format!("index.html?window=confirm&promptId={}", prompt_id).into(),
    );

    let built = WebviewWindowBuilder::new(app, &label, url)
        .title("Download File Info")
        .inner_size(540.0, target_height)
        .resizable(false)
        .maximizable(false)
        .center()
        .focused(true)
        .always_on_top(true)
        .build();

    match built {
        Ok(w) => {
            state
                .pending_prompts
                .set_window_label(&prompt_id, label)
                .await;
            let _ = w.set_focus();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                let _ = w.set_always_on_top(false);
            });
            Ok(prompt_id)
        }
        Err(e) => {
            state.pending_prompts.remove(&prompt_id).await;
            state.engine.cancel_prefetch(&prompt_id).await;
            Err(format!("Failed to open confirmation window: {}", e))
        }
    }
}

/// Opens (or focuses) the standalone "Download Progress" window for a download.
/// On Windows, uses native Win32 UI (< 3 ms, 0 WebView2 processes).
pub async fn open_progress_window_for(app: &AppHandle, id: &str) -> Result<(), String> {
    if !is_safe_token(id) {
        return Err("Invalid download id".to_string());
    }
    let state = app.state::<AppState>();
    let Some(item) = state
        .engine
        .get_downloads()
        .await
        .into_iter()
        .find(|d| d.id == id)
    else {
        return Err(format!("Download '{}' not found", id));
    };

    if native_ui::focus_progress(id) {
        return Ok(());
    }

    let settings = state.engine.get_settings().await;
    if native_ui::open_progress(app.clone(), id.to_string(), item.clone(), settings.clone()) {
        return Ok(());
    }

    let existing_label = state
        .pending_prompts
        .progress_window_label(id)
        .await
        .unwrap_or_else(|| format!("progress-{}", id));
    if let Some(w) = app.get_webview_window(&existing_label) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }

    // Non-Windows fallback: activate standby WebView2 or build fresh progress-<id> window.
    if let Some(standby_label) = state.pending_prompts.take_ready_progress_standby() {
        if let Some(w) = app.get_webview_window(&standby_label) {
            state
                .pending_prompts
                .set_progress_window_label(id, standby_label.clone())
                .await;
            let _ = w.emit(
                "progress-pool-activate",
                serde_json::json!({
                    "targetLabel": standby_label,
                    "downloadId": id,
                    "item": item,
                    "settings": settings,
                }),
            );
            let _ = w.set_size(tauri::LogicalSize::new(560.0, 460.0));
            let _ = w.center();
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
            return Ok(());
        }
    }

    let label = format!("progress-{}", id);
    let url = WebviewUrl::App(format!("index.html?window=progress&id={}", id).into());
    let w = WebviewWindowBuilder::new(app, &label, url)
        .title("Download Progress")
        .inner_size(560.0, 460.0)
        .min_inner_size(480.0, 320.0)
        .resizable(true)
        .center()
        .focused(true)
        .build()
        .map_err(|e| format!("Failed to open progress window: {}", e))?;
    state
        .pending_prompts
        .set_progress_window_label(id, label)
        .await;
    let _ = w.set_focus();
    Ok(())
}

#[tauri::command]
async fn get_pending_prompt(
    state: State<'_, AppState>,
    prompt_id: String,
) -> Result<IncomingBrowserDownload, String> {
    state
        .pending_prompts
        .get(&prompt_id)
        .await
        .ok_or_else(|| format!("Prompt '{}' not found", prompt_id))
}

#[tauri::command]
async fn remove_pending_prompt(
    state: State<'_, AppState>,
    prompt_id: String,
) -> Result<(), String> {
    state.pending_prompts.remove(&prompt_id).await;
    // No-op when the dialog already adopted the prefetch via add_download.
    state.engine.cancel_prefetch(&prompt_id).await;
    Ok(())
}

#[tauri::command]
fn confirm_pool_ready(window: tauri::Window, state: State<'_, AppState>) -> Result<(), String> {
    state.pending_prompts.mark_standby_ready(window.label());
    Ok(())
}

#[tauri::command]
fn progress_pool_ready(window: tauri::Window, state: State<'_, AppState>) -> Result<(), String> {
    state
        .pending_prompts
        .mark_progress_standby_ready(window.label());
    Ok(())
}

#[tauri::command]
async fn get_clipboard_url() -> Result<Option<String>, String> {
    clipboard::get_clipboard_url().await
}

#[tauri::command]
async fn open_confirm_window(
    app: AppHandle,
    payload: IncomingBrowserDownload,
) -> Result<String, String> {
    let parsed = engine::validate_url(&payload.url)?;
    let payload = IncomingBrowserDownload {
        url: parsed.to_string(),
        ..payload
    };
    spawn_confirm_window(&app, payload).await
}

#[tauri::command]
async fn open_progress_window(app: AppHandle, id: String) -> Result<(), String> {
    open_progress_window_for(&app, &id).await
}

#[tauri::command]
async fn set_download_speed_limit(
    state: State<'_, AppState>,
    id: String,
    speed_limit_kbps: u64,
) -> Result<(), String> {
    state
        .engine
        .set_download_speed_limit(&id, speed_limit_kbps)
        .await
}

#[tauri::command]
async fn find_duplicate_download(
    state: State<'_, AppState>,
    url: String,
) -> Result<Option<models::DownloadItem>, String> {
    Ok(state.engine.find_duplicate_download(&url).await)
}

#[tauri::command]
async fn start_queue(state: State<'_, AppState>, queue_name: String) -> Result<usize, String> {
    state.engine.start_queue(&queue_name).await
}

#[tauri::command]
async fn stop_queue(state: State<'_, AppState>, queue_name: String) -> Result<usize, String> {
    state.engine.stop_queue(&queue_name).await
}

#[tauri::command]
async fn set_download_queue(
    state: State<'_, AppState>,
    id: String,
    queue_name: String,
) -> Result<(), String> {
    state.engine.set_download_queue(&id, &queue_name).await
}

#[tauri::command]
fn cancel_media_tool_job() -> bool {
    media_tools::cancel_active_media_job()
}

#[tauri::command]
async fn clear_finished_turbo_jobs(state: State<'_, AppState>) -> Result<usize, String> {
    Ok(state.turbocopy.clear_finished_jobs().await)
}

#[tauri::command]
async fn open_local_folder(app: AppHandle, path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Path cannot be empty".to_string());
    }
    let p = Path::new(trimmed);
    if !p.exists() {
        return Err(format!("Path does not exist: {}", trimmed));
    }
    if p.is_file() {
        app.opener()
            .reveal_item_in_dir(p)
            .map_err(|e| format!("Failed to reveal file: {}", e))
    } else {
        app.opener()
            .open_path(trimmed, None::<&str>)
            .map_err(|e| format!("Failed to open folder: {}", e))
    }
}

#[tauri::command]
async fn move_download_priority(
    state: State<'_, AppState>,
    id: String,
    direction: String,
) -> Result<(), String> {
    state.engine.move_download_priority(&id, &direction).await
}

#[tauri::command]
async fn export_downloads_list(
    state: State<'_, AppState>,
    path: String,
    format: String,
) -> Result<usize, String> {
    state.engine.export_downloads_list(path, format).await
}

#[tauri::command]
async fn parse_import_file(path: String) -> Result<Vec<String>, String> {
    engine::DownloadEngine::parse_import_file(path).await
}

#[tauri::command]
async fn clear_completed_downloads(state: State<'_, AppState>) -> Result<usize, String> {
    state.engine.clear_completed_downloads().await
}

#[tauri::command]
async fn cleanup_missing_downloads(state: State<'_, AppState>) -> Result<usize, String> {
    state.engine.cleanup_missing_downloads().await
}

#[tauri::command]
async fn rename_download_file(
    state: State<'_, AppState>,
    id: String,
    new_filename: String,
) -> Result<DownloadItem, String> {
    state.engine.rename_download_file(&id, &new_filename).await
}

#[tauri::command]
async fn preview_zip_url(
    state: State<'_, AppState>,
    url: String,
    headers: Option<std::collections::HashMap<String, String>>,
) -> Result<ZipPreviewResult, String> {
    zip_preview::preview_remote_zip(&state.engine, &url, headers.as_ref()).await
}

#[tauri::command]
async fn preview_zip_item(
    state: State<'_, AppState>,
    id: String,
) -> Result<ZipPreviewResult, String> {
    let item = state
        .engine
        .get_downloads()
        .await
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| "Download not found".to_string())?;
    let p = std::path::PathBuf::from(&item.save_path);
    if item.status == "completed" && p.is_file() {
        return tokio::task::spawn_blocking(move || zip_preview::preview_local_zip(&p))
            .await
            .map_err(|e| format!("ZIP preview task failed: {}", e))?;
    }
    zip_preview::preview_remote_zip(&state.engine, &item.url, item.headers.as_ref()).await
}

#[tauri::command]
async fn take_pending_batch_links(
    state: State<'_, AppState>,
) -> Result<Option<IncomingBatchLinks>, String> {
    let mut slot = state.pending_batch_links.lock().await;
    Ok(slot.take())
}

#[tauri::command]
async fn probe_media_info(
    state: State<'_, AppState>,
    url: String,
    cookie_source: Option<String>,
) -> Result<MediaProbeResult, String> {
    let settings = state.engine.get_settings().await;
    let effective_cookie = cookie_source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            let s = settings.cookie_source.trim();
            if s.is_empty() { None } else { Some(s.to_string()) }
        });
    ytdlp::probe_media_info(&url, effective_cookie.as_deref(), &settings.ffmpeg_path).await
}

#[tauri::command]
async fn probe_playlist(
    state: State<'_, AppState>,
    url: String,
    cookie_source: Option<String>,
    start: Option<u32>,
    end: Option<u32>,
) -> Result<Vec<PlaylistEntry>, String> {
    let settings = state.engine.get_settings().await;
    let effective_cookie = cookie_source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            let s = settings.cookie_source.trim();
            if s.is_empty() { None } else { Some(s.to_string()) }
        });
    ytdlp::probe_playlist(&url, effective_cookie.as_deref(), start, end).await
}

#[tauri::command]
async fn download_subtitle_only(
    state: State<'_, AppState>,
    url: String,
    lang: String,
    format: String,
    save_dir: String,
    cookie_source: Option<String>,
) -> Result<Vec<String>, String> {
    let settings = state.engine.get_settings().await;
    let effective_cookie = cookie_source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            let s = settings.cookie_source.trim();
            if s.is_empty() { None } else { Some(s.to_string()) }
        });
    media_tools::download_subtitle_only(
        url,
        lang,
        format,
        save_dir,
        effective_cookie,
        &settings.ffmpeg_path,
    )
    .await
}

#[tauri::command]
async fn convert_subtitle_file(
    input_path: String,
    target_format: String,
    offset_ms: Option<i64>,
) -> Result<String, String> {
    media_tools::convert_subtitle_file(input_path, target_format, offset_ms).await
}

#[tauri::command]
async fn convert_local_media(
    state: State<'_, AppState>,
    input_path: String,
    output_format: String,
    audio_bitrate: Option<String>,
    trim_start: Option<String>,
    trim_end: Option<String>,
    resolution: Option<String>,
    quality: Option<String>,
    encoder: Option<String>,
) -> Result<String, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::convert_local_media(
        input_path,
        output_format,
        audio_bitrate,
        trim_start,
        trim_end,
        resolution,
        quality,
        encoder,
        &ffmpeg_path,
    )
    .await
}

#[tauri::command]
async fn merge_media_files(
    state: State<'_, AppState>,
    input_paths: Vec<String>,
    output_format: String,
) -> Result<String, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::merge_media_files(input_paths, output_format, &ffmpeg_path).await
}

#[tauri::command]
async fn mux_video_audio(
    state: State<'_, AppState>,
    video_path: String,
    audio_path: String,
    output_format: Option<String>,
) -> Result<String, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::mux_video_audio(video_path, audio_path, output_format, &ffmpeg_path).await
}

#[tauri::command]
async fn compress_video(
    state: State<'_, AppState>,
    input_path: String,
    target_mb: Option<f64>,
    crf: Option<u8>,
    resolution: Option<String>,
) -> Result<String, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::compress_video(input_path, target_mb, crf, resolution, &ffmpeg_path).await
}

#[tauri::command]
async fn process_audio_tool(
    state: State<'_, AppState>,
    input_path: String,
    action: String,
    gain_db: Option<f32>,
    output_format: Option<String>,
) -> Result<String, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::process_audio_tool(input_path, action, gain_db, output_format, &ffmpeg_path).await
}

#[tauri::command]
async fn burn_subtitles(
    state: State<'_, AppState>,
    video_path: String,
    subtitle_path: String,
) -> Result<String, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::burn_subtitles(video_path, subtitle_path, &ffmpeg_path).await
}

#[tauri::command]
async fn extract_video_frame(
    state: State<'_, AppState>,
    video_path: String,
    timestamp: String,
    format: String,
) -> Result<String, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::extract_video_frame(video_path, timestamp, format, &ffmpeg_path).await
}

#[tauri::command]
async fn inspect_local_media(
    state: State<'_, AppState>,
    input_path: String,
) -> Result<media_tools::LocalMediaInfo, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::inspect_local_media(input_path, &ffmpeg_path).await
}

#[tauri::command]
async fn list_tts_voices() -> Result<Vec<String>, String> {
    media_tools::list_tts_voices().await
}

#[tauri::command]
async fn text_to_speech_file(
    state: State<'_, AppState>,
    text: String,
    voice: Option<String>,
    rate: Option<i8>,
    output_format: String,
    save_dir: Option<String>,
) -> Result<String, String> {
    let settings = state.engine.get_settings().await;
    let effective_dir = save_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| settings.default_save_dir.clone());
    media_tools::text_to_speech_file(
        text,
        voice,
        rate,
        output_format,
        effective_dir,
        &settings.ffmpeg_path,
    )
    .await
}

#[tauri::command]
async fn update_ytdlp_tool() -> Result<String, String> {
    ytdlp::update_ytdlp_tool().await
}

#[tauri::command]
async fn transform_video(
    state: State<'_, AppState>,
    input_path: String,
    speed: Option<f32>,
    rotate: Option<String>,
    crop_vertical: Option<bool>,
) -> Result<String, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::transform_video(input_path, speed, rotate, crop_vertical, &ffmpeg_path).await
}

#[tauri::command]
async fn test_cookie_source(cookie_source: String) -> Result<String, String> {
    ytdlp::test_cookie_source(&cookie_source).await
}

#[tauri::command]
async fn get_available_encoders(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let ffmpeg_path = state.engine.get_settings().await.ffmpeg_path;
    media_tools::get_available_encoders(&ffmpeg_path).await
}

#[tauri::command]
async fn check_media_tools(state: State<'_, AppState>) -> Result<MediaToolsStatus, String> {
    let configured_ffmpeg = state.engine.get_settings().await.ffmpeg_path;
    tokio::task::spawn_blocking(move || {
        let ytdlp_ver = ytdlp::get_ytdlp_version();
        let ffmpeg = ytdlp::resolve_ffmpeg_path(&configured_ffmpeg);
        let ffprobe = ytdlp::resolve_ffprobe_path(&configured_ffmpeg);
        let has_suite = ffmpeg.is_some() && ffprobe.is_some();
        MediaToolsStatus {
            ytdlp_available: ytdlp_ver.is_some(),
            ytdlp_version: ytdlp_ver,
            ffmpeg_available: has_suite,
            ffmpeg_path: if has_suite {
                ffmpeg.map(|p| p.to_string_lossy().to_string())
            } else {
                None
            },
        }
    })
    .await
    .map_err(|e| format!("Media tool check failed: {}", e))
}

#[tauri::command]
async fn install_ffmpeg_local(state: State<'_, AppState>) -> Result<String, String> {
    let installed_path = ytdlp::install_ffmpeg_local().await?;
    let mut settings = state.engine.get_settings().await;
    settings.ffmpeg_path = installed_path.clone();
    let _ = state.engine.update_settings(settings).await;
    Ok(installed_path)
}

#[tauri::command]
async fn get_file_icon(
    filename: String,
    save_path: Option<String>,
    completed: Option<bool>,
) -> Result<Option<String>, String> {
    file_icon::resolve_file_icon(filename, save_path, completed.unwrap_or(false)).await
}

#[tauri::command]
async fn get_downloads(state: State<'_, AppState>) -> Result<Vec<DownloadItem>, String> {
    Ok(state.engine.get_downloads().await)
}

#[tauri::command]
async fn add_download(
    state: State<'_, AppState>,
    req: AddDownloadRequest,
) -> Result<DownloadItem, String> {
    state.engine.add_download(req).await
}

#[tauri::command]
async fn pause_download(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.engine.pause_download(&id).await
}

#[tauri::command]
async fn resume_download(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.engine.resume_download(&id).await
}

#[tauri::command]
async fn cancel_download(
    state: State<'_, AppState>,
    id: String,
    delete_file: Option<bool>,
) -> Result<(), String> {
    state
        .engine
        .cancel_download(&id, delete_file.unwrap_or(false))
        .await
}

#[tauri::command]
async fn verify_file_hash(
    state: State<'_, AppState>,
    id: String,
) -> Result<HashResult, String> {
    state.engine.verify_file_hash(&id).await
}

#[tauri::command]
async fn get_settings(state: State<'_, AppState>) -> Result<AppSettings, String> {
    Ok(state.engine.get_settings().await)
}

#[tauri::command]
async fn update_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let updated = state.engine.update_settings(settings).await?;
    let launch_on_startup = updated.launch_on_startup;
    let _ = tokio::task::spawn_blocking(move || shell_ext::set_launch_on_startup(launch_on_startup))
        .await;
    if let Some(tray) = app.tray_by_id("hdm-tray") {
        if let Ok(menu) = build_tray_menu(&app, &updated.language) {
            let _ = tray.set_menu(Some(menu));
        }
    }
    state.bridge.emit_status().await;
    state.engine.schedule_queue().await;
    Ok(updated)
}

#[tauri::command]
async fn get_bridge_status(state: State<'_, AppState>) -> Result<BridgeStatus, String> {
    Ok(state.bridge.status().await)
}

pub fn is_dangerous_script_or_shortcut(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|ext| {
            matches!(
                ext.as_str(),
                "bat"
                    | "cmd"
                    | "ps1"
                    | "vbs"
                    | "vbe"
                    | "js"
                    | "jse"
                    | "wsf"
                    | "wsh"
                    | "hta"
                    | "scr"
                    | "pif"
                    | "lnk"
                    | "reg"
                    | "cpl"
                    | "msc"
                    | "url"
                    | "settingcontent-ms"
                    | "library-ms"
                    | "searchconnector-ms"
                    | "inf"
                    | "scf"
                    | "chm"
                    | "xsl"
            )
        })
}

pub(crate) async fn open_download_folder_by_id(app: &AppHandle, id: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let downloads = state.engine.get_downloads().await;
    let item = downloads
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| format!("Download '{}' not found", id))?;

    let path = Path::new(&item.save_path);
    if path.exists() {
        return app
            .opener()
            .reveal_item_in_dir(path)
            .map_err(|e| format!("Failed to reveal file: {}", e));
    }
    if let Some(parent) = path.parent() {
        if parent.exists() {
            return app
                .opener()
                .open_path(parent.to_string_lossy().as_ref(), None::<&str>)
                .map_err(|e| format!("Failed to open folder: {}", e));
        }
    }
    Err("Download folder does not exist".to_string())
}

pub(crate) async fn open_downloaded_file_by_id(app: &AppHandle, id: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let downloads = state.engine.get_downloads().await;
    let item = downloads
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| format!("Download '{}' not found", id))?;

    let path = Path::new(&item.save_path);
    if !path.exists() {
        return Err(format!("File does not exist: {}", item.save_path));
    }

    // Never directly execute active script/shortcut payloads on double-click/Enter;
    // reveal them safely in Explorer instead.
    if is_dangerous_script_or_shortcut(path) {
        return app
            .opener()
            .reveal_item_in_dir(path)
            .map_err(|e| format!("Failed to reveal file: {}", e));
    }

    app.opener()
        .open_path(&item.save_path, None::<&str>)
        .map_err(|e| format!("Failed to open file: {}", e))
}

#[tauri::command]
async fn open_download_folder(
    app: AppHandle,
    _state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    open_download_folder_by_id(&app, &id).await
}

#[tauri::command]
async fn open_downloaded_file(
    app: AppHandle,
    _state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    open_downloaded_file_by_id(&app, &id).await
}

#[tauri::command]
async fn start_turbo_copy(
    state: State<'_, AppState>,
    req: TurboCopyRequest,
) -> Result<TurboCopyJob, String> {
    state.turbocopy.start_job(req).await
}

#[tauri::command]
async fn cancel_turbo_copy(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.turbocopy.cancel_job(&id).await
}

#[tauri::command]
async fn get_turbo_copy_jobs(state: State<'_, AppState>) -> Result<Vec<TurboCopyJob>, String> {
    Ok(state.turbocopy.get_jobs().await)
}

#[tauri::command]
async fn run_turbo_benchmark() -> Result<BenchmarkResult, String> {
    turbocopy::run_benchmark_1000_files().await
}

#[tauri::command]
async fn refresh_download_url(
    state: State<'_, AppState>,
    req: RefreshUrlRequest,
) -> Result<DownloadItem, String> {
    state.engine.refresh_download_url(req).await
}

#[tauri::command]
async fn scan_site_grabber(req: GrabberRequest) -> Result<Vec<GrabbedResource>, String> {
    grabber::scan_site(req).await
}

#[tauri::command]
async fn get_tool_capabilities() -> Result<ToolCapabilities, String> {
    tokio::task::spawn_blocking(|| ToolCapabilities {
        ytdlp_available: ytdlp::is_tool_available("yt-dlp"),
        ffmpeg_available: ytdlp::is_tool_available("ffmpeg"),
        explorer_menu_enabled: shell_ext::is_explorer_context_menu_enabled(),
    })
    .await
    .map_err(|e| format!("Capability probe failed: {}", e))
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct HdmUpdateInfo {
    current_version: String,
    latest_version: String,
    has_update: bool,
    release_url: String,
    installer_url: Option<String>,
    notes: String,
}

fn parse_semver_tuple(v: &str) -> (u64, u64, u64) {
    let clean = v.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split('.').map(|p| {
        p.chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse::<u64>()
            .unwrap_or(0)
    });
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

async fn handle_idm_cli(app: AppHandle, cmd: shell_ext::IdmCliCommand) {
    let state = app.state::<AppState>();
    if let Some(url) = cmd.url {
        if cmd.silent || cmd.add_only {
            let _ = state
                .engine
                .add_download(AddDownloadRequest {
                    url,
                    filename: cmd.filename,
                    save_dir: cmd.save_dir,
                    start_paused: Some(cmd.add_only),
                    ..Default::default()
                })
                .await;
        } else {
            let incoming = IncomingBrowserDownload {
                url,
                filename: cmd.filename,
                headers: None,
                is_media: ytdlp::is_ytdlp_url(""),
                file_size: None,
                content_type: None,
                referer: None,
            };
            let _ = spawn_confirm_window(&app, incoming).await;
        }
    }
    if cmd.start_queue {
        let _ = state.engine.start_queue("main").await;
    }
}

#[tauri::command]
async fn list_site_logins() -> Result<Vec<site_logins::SiteLoginPublic>, String> {
    tokio::task::spawn_blocking(|| {
        site_logins::load_records()
            .iter()
            .map(site_logins::SiteLoginPublic::from)
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| format!("Failed reading site logins: {}", e))
}

#[tauri::command]
async fn upsert_site_login(
    state: State<'_, AppState>,
    id: Option<String>,
    pattern: String,
    username: String,
    password: String,
) -> Result<Vec<site_logins::SiteLoginPublic>, String> {
    let list = tokio::task::spawn_blocking(move || {
        site_logins::upsert_record(id, pattern, username, password)
    })
    .await
    .map_err(|e| format!("Vault task failed: {}", e))??;
    state.engine.reload_site_logins().await;
    Ok(list)
}

#[tauri::command]
async fn delete_site_login(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<site_logins::SiteLoginPublic>, String> {
    let list = tokio::task::spawn_blocking(move || site_logins::delete_record(&id))
        .await
        .map_err(|e| format!("Vault task failed: {}", e))??;
    state.engine.reload_site_logins().await;
    Ok(list)
}

#[tauri::command]
async fn pause_turbo_copy(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.turbocopy.pause_job(&id).await
}

#[tauri::command]
async fn resume_turbo_copy(
    state: State<'_, AppState>,
    id: String,
) -> Result<TurboCopyJob, String> {
    state.turbocopy.resume_job(&id).await
}

#[tauri::command]
async fn sync_queue_now(state: State<'_, AppState>, queue_name: String) -> Result<usize, String> {
    Ok(state.engine.sync_queue_once(&queue_name).await)
}

#[tauri::command]
async fn open_drop_target_window(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("drop-target") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    #[allow(unused_mut)]
    let mut builder = WebviewWindowBuilder::new(
        &app,
        "drop-target",
        WebviewUrl::App("index.html?window=droptarget".into()),
    )
    .title("HDM Drop Target")
    .inner_size(116.0, 116.0)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .always_on_top(true)
    .skip_taskbar(true);
    #[cfg(target_os = "windows")]
    {
        builder = builder.additional_browser_args(WEBVIEW2_TRIM_ARGS);
    }
    builder
        .build()
        .map_err(|e| format!("Failed opening Drop Target: {}", e))?;
    Ok(())
}

#[tauri::command]
async fn check_hdm_update() -> Result<HdmUpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .user_agent(format!("HDM/{}", current))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))?;
    let resp = client
        .get("https://api.github.com/repos/bachiep/HDM/releases/latest")
        .send()
        .await
        .map_err(|e| format!("Update check failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub API returned HTTP {}", resp.status()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("Failed reading release body: {}", e))?;
    let json: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| format!("Invalid release JSON: {}", e))?;
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or(&current)
        .to_string();
    let latest_clean = tag.trim_start_matches(['v', 'V']).to_string();
    let release_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/bachiep/HDM/releases/latest")
        .to_string();
    let notes = json
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .chars()
        .take(1500)
        .collect();
    let installer_url = json
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|asset| {
                let name = asset.get("name")?.as_str()?;
                if name.to_ascii_lowercase().ends_with("-setup.exe") {
                    asset
                        .get("browser_download_url")
                        .and_then(|u| u.as_str())
                        .map(str::to_string)
                } else {
                    None
                }
            })
        });
    let has_update = parse_semver_tuple(&latest_clean) > parse_semver_tuple(&current);
    Ok(HdmUpdateInfo {
        current_version: current,
        latest_version: latest_clean,
        has_update,
        release_url,
        installer_url,
        notes,
    })
}

#[tauri::command]
async fn set_explorer_context_menu(enabled: bool) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || shell_ext::set_explorer_context_menu(enabled))
        .await
        .map_err(|e| format!("Registry task failed: {}", e))?
}

#[tauri::command]
async fn pause_all_downloads(state: State<'_, AppState>) -> Result<usize, String> {
    state.engine.pause_all_downloads().await
}

#[tauri::command]
async fn resume_all_downloads(state: State<'_, AppState>) -> Result<usize, String> {
    state.engine.resume_all_downloads().await
}

#[tauri::command]
async fn probe_url(
    state: State<'_, AppState>,
    url: String,
    headers: Option<std::collections::HashMap<String, String>>,
) -> Result<ProbeUrlResult, String> {
    state.engine.probe_url_info(&url, headers.as_ref()).await
}

pub fn tray_labels(lang: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    match lang.trim().to_ascii_lowercase().as_str() {
        "vi" => ("Mở HDM", "Tạm dừng tất cả", "Tiếp tục tất cả", "Thoát"),
        "ja" => ("HDMを表示", "すべて一時停止", "すべて再開", "終了"),
        "zh" => ("打开 HDM", "全部暂停", "全部继续", "退出"),
        "ko" => ("HDM 열기", "모두 일시 중지", "모두 다시 시작", "종료"),
        "es" => ("Abrir HDM", "Pausar todo", "Reanudar todo", "Salir"),
        "fr" => ("Ouvrir HDM", "Tout suspendre", "Tout reprendre", "Quitter"),
        "de" => ("HDM öffnen", "Alle pausieren", "Alle fortsetzen", "Beenden"),
        _ => ("Show HDM", "Pause All", "Resume All", "Quit"),
    }
}

fn build_tray_menu<R: tauri::Runtime>(app: &AppHandle<R>, lang: &str) -> tauri::Result<Menu<R>> {
    let (show_lbl, pause_lbl, resume_lbl, quit_lbl) = tray_labels(lang);
    let show_i = MenuItem::with_id(app, "show", show_lbl, true, None::<&str>)?;
    let pause_i = MenuItem::with_id(app, "pause_all", pause_lbl, true, None::<&str>)?;
    let resume_i = MenuItem::with_id(app, "resume_all", resume_lbl, true, None::<&str>)?;
    let quit_i = MenuItem::with_id(app, "quit", quit_lbl, true, None::<&str>)?;
    Menu::with_items(app, &[&show_i, &pause_i, &resume_i, &quit_i])
}

/// Shows or lazily constructs the main HDM dashboard window.
/// Applies trimmed Edge WebView2 browser flags to minimize memory when active.
/// Returns `true` if the window was newly created (so callers emitting events can wait for mount).
pub fn show_main_window(app: &AppHandle) -> bool {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_always_on_top(true);
        let _ = w.set_focus();
        let _ = w.set_always_on_top(false);
        return false;
    }
    #[allow(unused_mut)]
    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("HDM — Hyper Download Manager")
        .inner_size(1160.0, 740.0)
        .min_inner_size(900.0, 580.0)
        .resizable(true)
        .decorations(true)
        .center()
        .visible(true)
        .focused(true);
    #[cfg(target_os = "windows")]
    {
        builder = builder.additional_browser_args(WEBVIEW2_TRIM_ARGS);
    }
    if let Ok(w) = builder.build() {
        let _ = w.set_always_on_top(true);
        let _ = w.set_focus();
        let _ = w.set_always_on_top(false);
        return true;
    }
    false
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let engine = DownloadEngine::new();
    let bridge = WsBridge::new(Arc::clone(&engine));
    let turbocopy = TurboCopyManager::new();

    let state = AppState {
        engine: Arc::clone(&engine),
        bridge: Arc::clone(&bridge),
        turbocopy: Arc::clone(&turbocopy),
        pending_prompts: Arc::new(PromptStore::new()),
        pending_batch_links: tokio::sync::Mutex::new(None),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // `--background` launches (browser captures) must never raise the main window.
            let newly_created = if !args.iter().any(|a| a == "--background") {
                show_main_window(app)
            } else {
                false
            };
            if let Some(dest) = shell_ext::parse_turbocopy_paste_arg(args.iter()) {
                let tc = Arc::clone(&app.state::<AppState>().turbocopy);
                let h = app.clone();
                tauri::async_runtime::spawn(async move {
                    let sources = tokio::task::spawn_blocking(clipboard::read_clipboard_drop_files)
                        .await
                        .unwrap_or_default();
                    if newly_created {
                        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                    }
                    if !sources.is_empty() {
                        let _ = tc.start_paste_job(sources, dest).await;
                    }
                    let _ = h.emit("open-turbocopy-dir", String::new());
                });
            } else if let Some(dir) = shell_ext::parse_turbocopy_arg(args.iter()) {
                let h = app.clone();
                tauri::async_runtime::spawn(async move {
                    if newly_created {
                        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                    }
                    let _ = h.emit("open-turbocopy-dir", dir);
                });
            } else if let Some(ef2_path) = shell_ext::parse_ef2_cli_arg(args.iter()) {
                let h = app.clone();
                tauri::async_runtime::spawn(async move {
                    open_ef2_from_cli(h, ef2_path).await;
                });
            } else if let Some(idm_cmd) = shell_ext::parse_idm_cli_args(args.iter()) {
                let h = app.clone();
                tauri::async_runtime::spawn(async move {
                    handle_idm_cli(h, idm_cmd).await;
                });
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .manage(state)
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                if window.label() == "main" {
                    let app = window.app_handle().clone();
                    let state = app.state::<AppState>();
                    let minimize = state
                        .engine
                        .settings
                        .try_read()
                        .map(|s| s.minimize_to_tray)
                        .unwrap_or(true);
                    let has_active = state.engine.has_active_downloads_sync();
                    if minimize || has_active {
                        // Destroy main WebView2 renderer when minimizing to tray (~75 MB RAM saved!);
                        // clicking tray icon recreates it seamlessly with all state preserved in Rust.
                        api.prevent_close();
                        let _ = window.destroy();
                        trim_idle_memory();
                    } else {
                        EXPLICIT_QUIT.store(true, Ordering::Release);
                        native_ui::close_all_windows();
                        let _ = state.pending_prompts.take_standby_label();
                        let _ = state.pending_prompts.take_progress_standby_label();
                        for (lbl, w) in app.webview_windows() {
                            if lbl.starts_with("confirm-pool-") || lbl.starts_with("progress-pool-") {
                                let _ = w.destroy();
                            }
                        }
                        let eng = Arc::clone(&state.engine);
                        tauri::async_runtime::block_on(eng.graceful_shutdown());
                        app.exit(0);
                    }
                }
            }
            WindowEvent::Destroyed => {
                // Closing a confirm or standby pool window must clean up PromptStore.
                let label = window.label().to_string();
                if label.starts_with("confirm-") {
                    let app = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        let state = app.state::<AppState>();
                        let store = &state.pending_prompts;
                        store.clear_standby_if_matches(&label);
                        if let Some(pid) = store.remove_by_label(&label).await {
                            state.engine.cancel_prefetch(&pid).await;
                        }
                        if store.is_empty().await && !state.engine.has_active_downloads_sync() {
                            release_idle_progress_standby(&app);
                            trim_idle_memory();
                        }
                    });
                } else if label.starts_with("progress-") {
                    let app = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        let state = app.state::<AppState>();
                        let store = &state.pending_prompts;
                        store.clear_progress_standby_if_matches(&label);
                        store.remove_progress_by_label(&label).await;
                        if store.is_empty().await && !state.engine.has_active_downloads_sync() {
                            release_idle_progress_standby(&app);
                            trim_idle_memory();
                        }
                    });
                }
            }
            _ => {}
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let engine_setup = Arc::clone(&engine);
            let bridge_setup = Arc::clone(&bridge);
            let tc_setup = Arc::clone(&turbocopy);

            tauri::async_runtime::spawn(async move {
                engine_setup.attach_app_handle(handle.clone()).await;
                tc_setup.attach_app_handle(handle.clone()).await;
                media_tools::attach_app_handle(handle.clone());
                bridge_setup.start(handle.clone()).await;
                engine_setup.emit_downloads().await;
                // Zero-WebView2 idle: on Windows, Confirm & Progress run as Native Win32 dialogs
                // (< 5 ms startup, 0 msedgewebview2.exe processes, ~2-6 MB idle RAM).
                #[cfg(not(target_os = "windows"))]
                prewarm_confirm_standby(&handle);
                tauri::async_runtime::spawn(async move {
                    ytdlp::prewarm_youtube_visitor_data().await;
                });
            });

            clipboard::start_clipboard_watcher(app.handle().clone(), Arc::clone(&engine.settings));

            // System tray: localized Show / Pause All / Resume All / Quit
            let init_lang = engine
                .settings
                .try_read()
                .map(|s| s.language.clone())
                .unwrap_or_else(|_| "vi".to_string());
            let menu = build_tray_menu(app.handle(), &init_lang)?;

            let mut tray = TrayIconBuilder::with_id("hdm-tray")
                .tooltip("HDM — Hyper Download Manager")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        let _ = show_main_window(app);
                    }
                    "pause_all" => {
                        let eng = Arc::clone(&app.state::<AppState>().engine);
                        tauri::async_runtime::spawn(async move {
                            let _ = eng.pause_all_downloads().await;
                        });
                    }
                    "resume_all" => {
                        let eng = Arc::clone(&app.state::<AppState>().engine);
                        tauri::async_runtime::spawn(async move {
                            let _ = eng.resume_all_downloads().await;
                        });
                    }
                    "quit" => {
                        EXPLICIT_QUIT.store(true, Ordering::Release);
                        native_ui::close_all_windows();
                        let state = app.state::<AppState>();
                        let _ = state.pending_prompts.take_standby_label();
                        let _ = state.pending_prompts.take_progress_standby_label();
                        for (lbl, w) in app.webview_windows() {
                            if lbl.starts_with("confirm-pool-") || lbl.starts_with("progress-pool-") {
                                let _ = w.destroy();
                            }
                        }
                        let eng = Arc::clone(&state.engine);
                        tauri::async_runtime::block_on(eng.graceful_shutdown());
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        let _ = show_main_window(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon().cloned() {
                tray = tray.icon(icon);
            }
            tray.build(app)?;

            // Auto-register Windows Explorer right-click menu, autostart & keep native host manifest path accurate
            let launch_on_startup = engine
                .settings
                .try_read()
                .map(|s| s.launch_on_startup)
                .unwrap_or(true);
            tauri::async_runtime::spawn_blocking(move || {
                native_host::ensure_manifest_exe_path();
                let _ = shell_ext::set_launch_on_startup(launch_on_startup);
                if !shell_ext::is_explorer_context_menu_enabled() {
                    let _ = shell_ext::set_explorer_context_menu(true);
                }
            });

            // Launched from Explorer right-click: `--turbocopy-paste "<dest>"` or `--turbocopy "<dir>"`.
            if let Some(dest) = shell_ext::parse_turbocopy_paste_arg(std::env::args()) {
                let h = app.handle().clone();
                let tc = Arc::clone(&app.state::<AppState>().turbocopy);
                tauri::async_runtime::spawn(async move {
                    let sources = tokio::task::spawn_blocking(clipboard::read_clipboard_drop_files)
                        .await
                        .unwrap_or_default();
                    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                    let _ = h.emit("open-turbocopy-dir", String::new());
                    if !sources.is_empty() {
                        let _ = tc.start_paste_job(sources, dest).await;
                    }
                });
            } else if let Some(dir) = shell_ext::parse_turbocopy_arg(std::env::args()) {
                let h = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
                    let _ = h.emit("open-turbocopy-dir", dir);
                });
            } else if let Some(ef2_path) = shell_ext::parse_ef2_cli_arg(std::env::args()) {
                let h = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    open_ef2_from_cli(h, ef2_path).await;
                });
            } else if let Some(idm_cmd) = shell_ext::parse_idm_cli_args(std::env::args()) {
                let h = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                    handle_idm_cli(h, idm_cmd).await;
                });
            }

            let is_background = std::env::args().any(|a| a == "--background")
                || shell_ext::parse_idm_cli_args(std::env::args()).is_some_and(|c| c.silent);
            if !is_background {
                let _ = show_main_window(app.handle());
            } else {
                tauri::async_runtime::spawn(async {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    trim_idle_memory();
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_file_icon,
            get_downloads,
            add_download,
            pause_download,
            resume_download,
            cancel_download,
            verify_file_hash,
            get_settings,
            update_settings,
            get_bridge_status,
            open_download_folder,
            open_downloaded_file,
            start_turbo_copy,
            cancel_turbo_copy,
            get_turbo_copy_jobs,
            run_turbo_benchmark,
            refresh_download_url,
            scan_site_grabber,
            get_tool_capabilities,
            set_explorer_context_menu,
            pause_all_downloads,
            resume_all_downloads,
            probe_url,
            get_pending_prompt,
            remove_pending_prompt,
            confirm_pool_ready,
            progress_pool_ready,
            get_clipboard_url,
            open_confirm_window,
            open_progress_window,
            set_download_speed_limit,
            find_duplicate_download,
            start_queue,
            stop_queue,
            set_download_queue,
            cancel_media_tool_job,
            clear_finished_turbo_jobs,
            open_local_folder,
            move_download_priority,
            export_downloads_list,
            parse_import_file,
            clear_completed_downloads,
            cleanup_missing_downloads,
            rename_download_file,
            preview_zip_url,
            preview_zip_item,
            take_pending_batch_links,
            probe_media_info,
            probe_playlist,
            check_media_tools,
            install_ffmpeg_local,
            download_subtitle_only,
            convert_subtitle_file,
            convert_local_media,
            merge_media_files,
            mux_video_audio,
            compress_video,
            process_audio_tool,
            burn_subtitles,
            extract_video_frame,
            inspect_local_media,
            list_tts_voices,
            text_to_speech_file,
            update_ytdlp_tool,
            transform_video,
            test_cookie_source,
            get_available_encoders,
            list_site_logins,
            upsert_site_login,
            delete_site_login,
            sync_queue_now,
            pause_turbo_copy,
            resume_turbo_copy,
            open_drop_target_window,
            check_hdm_update
        ])
        .build(tauri::generate_context!())
        .expect("error while building HDM application")
        .run(|_app, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                if !EXPLICIT_QUIT.load(Ordering::Acquire) {
                    api.prevent_exit();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tray_labels_all_eight_languages() {
        for lang in ["en", "vi", "ja", "zh", "ko", "es", "fr", "de"] {
            let (show, pause, resume, quit) = tray_labels(lang);
            assert!(!show.is_empty());
            assert!(!pause.is_empty());
            assert!(!resume.is_empty());
            assert!(!quit.is_empty());
        }
        assert_eq!(tray_labels("vi").0, "Mở HDM");
        assert_eq!(tray_labels("unknown").0, "Show HDM");
    }

    #[test]
    fn test_bh10_dangerous_script_extensions_flagged() {
        for risky in [
            "invoice.bat",
            "run.cmd",
            "payload.ps1",
            "script.vbs",
            "dropper.hta",
            "fake.lnk",
            "screen.scr",
            "evil.js",
            "phish.url",
            "rce.settingcontent-ms",
            "share.library-ms",
            "search.searchconnector-ms",
            "setup.inf",
            "icon.scf",
            "help.chm",
            "style.xsl",
        ] {
            assert!(
                is_dangerous_script_or_shortcut(Path::new(risky)),
                "expected {} to be flagged",
                risky
            );
        }
        for normal in ["movie.mp4", "archive.zip", "report.pdf", "setup.exe"] {
            assert!(
                !is_dangerous_script_or_shortcut(Path::new(normal)),
                "did not expect {} to be flagged",
                normal
            );
        }
    }
}
