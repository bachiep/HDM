pub mod engine;
pub mod hasher;
pub mod models;
pub mod storage;
pub mod turbocopy;
pub mod ws_bridge;
pub mod ytdlp;

use engine::DownloadEngine;
use models::{AddDownloadRequest, AppSettings, BridgeStatus, DownloadItem, HashResult};
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;
use turbocopy::{BenchmarkResult, TurboCopyJob, TurboCopyManager, TurboCopyRequest};
use ws_bridge::WsBridge;

pub struct AppState {
    pub engine: Arc<DownloadEngine>,
    pub bridge: Arc<WsBridge>,
    pub turbocopy: Arc<TurboCopyManager>,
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
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let updated = state.engine.update_settings(settings).await?;
    state.bridge.emit_status().await;
    state.engine.schedule_queue().await;
    Ok(updated)
}

#[tauri::command]
async fn get_bridge_status(state: State<'_, AppState>) -> Result<BridgeStatus, String> {
    Ok(state.bridge.status().await)
}

#[tauri::command]
async fn open_download_folder(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let downloads = state.engine.get_downloads().await;
    let item = downloads
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| format!("Download '{}' not found", id))?;

    let path = Path::new(&item.save_path);

    #[cfg(target_os = "windows")]
    {
        if path.exists() {
            std::process::Command::new("explorer")
                .arg(format!("/select,{}", path.to_string_lossy()))
                .spawn()
                .map_err(|e| format!("Failed to open Explorer: {}", e))?;
        } else if let Some(parent) = path.parent() {
            std::process::Command::new("explorer")
                .arg(parent)
                .spawn()
                .map_err(|e| format!("Failed to open folder in Explorer: {}", e))?;
        } else {
            return Err("Download folder does not exist".to_string());
        }
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        if path.exists() {
            std::process::Command::new("open")
                .arg("-R")
                .arg(path)
                .spawn()
                .map_err(|e| format!("Failed to reveal file in Finder: {}", e))?;
        } else if let Some(parent) = path.parent() {
            std::process::Command::new("open")
                .arg(parent)
                .spawn()
                .map_err(|e| format!("Failed to open folder in Finder: {}", e))?;
        }
        return Ok(());
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let target = path.parent().unwrap_or(path);
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| format!("Failed to open folder: {}", e))?;
        Ok(())
    }
}

#[tauri::command]
async fn open_downloaded_file(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let downloads = state.engine.get_downloads().await;
    let item = downloads
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| format!("Download '{}' not found", id))?;

    let path = Path::new(&item.save_path);
    if !path.exists() {
        return Err(format!("File does not exist: {}", item.save_path));
    }

    app.opener()
        .open_path(&item.save_path, None::<&str>)
        .map_err(|e| format!("Failed to open file: {}", e))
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let engine = DownloadEngine::new();
    let bridge = WsBridge::new(Arc::clone(&engine));
    let turbocopy = TurboCopyManager::new();

    let state = AppState {
        engine: Arc::clone(&engine),
        bridge: Arc::clone(&bridge),
        turbocopy: Arc::clone(&turbocopy),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .manage(state)
        .setup(move |app| {
            let handle = app.handle().clone();
            let engine_setup = Arc::clone(&engine);
            let bridge_setup = Arc::clone(&bridge);
            let tc_setup = Arc::clone(&turbocopy);

            tauri::async_runtime::spawn(async move {
                engine_setup.attach_app_handle(handle.clone()).await;
                tc_setup.attach_app_handle(handle.clone()).await;
                bridge_setup.start(handle).await;
                engine_setup.emit_downloads().await;
            });

            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_title("HDM — Hyper Download Manager");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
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
            run_turbo_benchmark
        ])
        .run(tauri::generate_context!())
        .expect("error while running HDM application");
}
