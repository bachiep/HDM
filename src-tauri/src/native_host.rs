//! Chrome / Edge Native Messaging host (`--native-host`) — mirrors IDM's `IDMMsgHost.exe`
//! inside the single `hdm.exe` binary so browser downloads automatically launch HDM even when closed.

use crate::storage;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

const HOST_NAME: &str = "com.bachiep.hdm";
const MAX_NATIVE_MSG_BYTES: usize = 64 * 1024;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Returns true when the process was launched by Chrome/Edge as a Native Messaging host.
pub fn is_native_host_invocation() -> bool {
    std::env::args().any(|a| a == "--native-host")
}

/// Normalizes `"chrome-extension://<id>"` into `"chrome-extension://<id>/"` (required by Chromium).
pub fn normalize_extension_origin(origin: &str) -> Option<String> {
    let trimmed = origin.trim();
    let parsed = url::Url::parse(trimmed).ok()?;
    if parsed.scheme() != "chrome-extension" {
        return None;
    }
    let host = parsed.host_str()?;
    if host.len() != 32 || !host.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    Some(format!("chrome-extension://{}/", host))
}

fn manifest_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("HDM")
        .join("hdm_native_host.json")
}

/// Returns true only when running as the real `hdm.exe` binary (never `cargo test` runners).
pub fn is_production_hdm_exe() -> bool {
    if cfg!(test) {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let expected = if cfg!(target_os = "windows") {
        "hdm.exe"
    } else {
        "hdm"
    };
    exe.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(expected))
}

/// If `hdm_native_host.json` exists with a stale `"path"`, rewrites it to the running `hdm.exe`.
pub fn ensure_manifest_exe_path() {
    if !is_production_hdm_exe() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe_str = exe.to_string_lossy().to_string();
    let mpath = manifest_path();
    let Ok(raw) = fs::read_to_string(&mpath) else {
        return;
    };
    let Ok(mut val) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    if val.get("path").and_then(|v| v.as_str()) != Some(exe_str.as_str()) {
        if let Some(obj) = val.as_object_mut() {
            obj.insert("path".to_string(), json!(exe_str));
            if let Ok(pretty) = serde_json::to_string_pretty(&val) {
                let _ = fs::write(&mpath, pretty);
            }
        }
    }
}

/// Writes `hdm_native_host.json` with the given `chrome-extension://<id>/` origin and registers it
/// under per-user HKCU registry keys for both Microsoft Edge and Google Chrome.
pub fn register_for_origin(origin: &str) -> Result<(), String> {
    if !is_production_hdm_exe() {
        return Ok(());
    }
    let Some(norm_origin) = normalize_extension_origin(origin) else {
        return Ok(());
    };

    let exe = std::env::current_exe()
        .map_err(|e| format!("Cannot resolve current exe: {}", e))?;
    let mpath = manifest_path();
    if let Some(parent) = mpath.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Cannot create host dir: {}", e))?;
    }

    // Merge with any previously registered extension origins (e.g. Chrome + Edge simultaneously)
    let mut origins: Vec<String> = fs::read_to_string(&mpath)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("allowed_origins")?.as_array().cloned())
        .map(|arr| {
            arr.into_iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    if !origins.contains(&norm_origin) {
        origins.push(norm_origin);
    }

    // Chrome/Edge native messaging cannot pass CLI args in `path`, so write a tiny `.cmd` shim
    //? Wait: Windows Chromium supports `.bat`/`.cmd` or direct `.exe`. Direct `.exe` needs no args
    // if we detect `stdin` is a pipe, OR a 1-line `.cmd` wrapper `@"%~dp0hdm.exe" --native-host`!
    // Actually Chromium on Windows passes `chrome-extension://<id>/` as argv[1] to direct `.exe`!
    // So `hdm.exe` directly detects `argv` starting with `chrome-extension://` — ZERO `.cmd` window!
    let manifest = json!({
        "name": HOST_NAME,
        "description": "HDM — Hyper Download Manager Native Messaging Host",
        "path": exe.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": origins
    });

    fs::write(
        &mpath,
        serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("Failed writing native host manifest: {}", e))?;

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mpath_str = mpath.to_string_lossy().to_string();
        for key in [
            format!(r"HKCU\Software\Microsoft\Edge\NativeMessagingHosts\{}", HOST_NAME),
            format!(r"HKCU\Software\Google\Chrome\NativeMessagingHosts\{}", HOST_NAME),
        ] {
            let _ = Command::new("reg")
                .args(["add", &key, "/ve", "/d", &mpath_str, "/f"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    Ok(())
}

/// Detects Chromium Native Messaging invocation: either explicit `--native-host` or
/// Chromium's automatic `chrome-extension://<32-char-id>/` argument on Windows.
pub fn is_chromium_native_host_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().skip(1).any(|a| {
        let s = a.as_ref();
        s == "--native-host" || s.starts_with("chrome-extension://")
    })
}

fn read_native_message() -> io::Result<Option<Value>> {
    let mut stdin = io::stdin().lock();
    let mut len_buf = [0u8; 4];
    match stdin.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_NATIVE_MSG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid native message length",
        ));
    }
    let mut body = vec![0u8; len];
    stdin.read_exact(&mut body)?;
    let val: Value = serde_json::from_slice(&body)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(val))
}

fn write_native_message(val: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(val)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut stdout = io::stdout().lock();
    stdout.write_all(&(bytes.len() as u32).to_le_bytes())?;
    stdout.write_all(&bytes)?;
    stdout.flush()
}

pub fn is_bridge_running(ws_port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], ws_port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

/// Handles `{"action": "ping"}` without spawning `hdm.exe`.
pub fn handle_ping_action(msg: &Value, ws_port: u16) -> Option<Value> {
    if msg.get("action").and_then(|v| v.as_str()) == Some("ping") {
        Some(json!({ "ok": true, "running": is_bridge_running(ws_port) }))
    } else {
        None
    }
}

fn ensure_hdm_gui_running(ws_port: u16) -> Result<(), String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], ws_port));
    if is_bridge_running(ws_port) {
        return Ok(());
    }

    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg("--background")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map_err(|e| format!("Failed to launch HDM GUI: {}", e))?;

    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(200));
        if TcpStream::connect_timeout(&addr, Duration::from_millis(150)).is_ok() {
            return Ok(());
        }
    }
    Err("Timed out waiting for HDM desktop bridge".to_string())
}

async fn forward_to_bridge(port: u16, token: &str, msg: Value) -> Result<Value, String> {
    let url = format!("ws://127.0.0.1:{}", port);
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .map_err(|e| format!("WS connect failed: {}", e))?;

    ws.send(Message::Text(
        json!({ "type": "auth", "token": token }).to_string(),
    ))
    .await
    .map_err(|e| format!("WS auth send failed: {}", e))?;

    let auth_reply = ws
        .next()
        .await
        .ok_or("WS closed during auth")?
        .map_err(|e| format!("WS auth recv failed: {}", e))?
        .into_text()
        .map_err(|e| format!("WS auth text failed: {}", e))?;
    if !auth_reply.contains("auth_ok") {
        return Err(format!("WS auth rejected: {}", auth_reply));
    }

    if msg.get("type").and_then(|v| v.as_str()) == Some("add_download") {
        ws.send(Message::Text(msg.to_string()))
            .await
            .map_err(|e| format!("WS forward failed: {}", e))?;
        if let Some(Ok(Message::Text(txt))) = ws.next().await {
            let _ = ws.close(None).await;
            return Ok(serde_json::from_str(&txt).unwrap_or_else(|_| json!({ "ok": true })));
        }
    }

    let _ = ws.close(None).await;
    Ok(json!({ "ok": true, "launched": true }))
}

/// Entry point when invoked by Chrome/Edge Native Messaging.
pub fn run_native_host() {
    let settings = storage::load_settings();
    let msg = match read_native_message() {
        Ok(Some(v)) => v,
        Ok(None) => return,
        Err(e) => {
            let _ = write_native_message(&json!({ "ok": false, "error": e.to_string() }));
            return;
        }
    };

    if let Some(ping_reply) = handle_ping_action(&msg, settings.ws_port) {
        let _ = write_native_message(&ping_reply);
        return;
    }

    if let Err(e) = ensure_hdm_gui_running(settings.ws_port) {
        let _ = write_native_message(&json!({ "ok": false, "error": e }));
        return;
    }

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            let _ = write_native_message(&json!({ "ok": false, "error": e.to_string() }));
            return;
        }
    };

    match rt.block_on(forward_to_bridge(settings.ws_port, &settings.ws_token, msg)) {
        Ok(reply) => {
            let _ = write_native_message(&json!({ "ok": true, "reply": reply }));
        }
        Err(e) => {
            let _ = write_native_message(&json!({ "ok": false, "error": e }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_extension_origin() {
        assert_eq!(
            normalize_extension_origin("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            Some("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/".to_string())
        );
        assert_eq!(normalize_extension_origin("https://evil.com"), None);
        assert_eq!(normalize_extension_origin("chrome-extension://short"), None);
    }

    #[test]
    fn test_is_chromium_native_host_args() {
        assert!(is_chromium_native_host_args([
            "hdm.exe",
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
        ]));
        assert!(is_chromium_native_host_args(["hdm.exe", "--native-host"]));
        assert!(!is_chromium_native_host_args([
            "hdm.exe",
            "--turbocopy",
            "G:\\Music"
        ]));
        assert!(!is_chromium_native_host_args(["hdm.exe"]));
    }

    #[test]
    fn test_handle_ping_action_without_spawning() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let open_port = listener.local_addr().unwrap().port();
        let reply_up = handle_ping_action(&json!({ "action": "ping" }), open_port).unwrap();
        assert_eq!(reply_up, json!({ "ok": true, "running": true }));
        drop(listener);

        let reply_down = handle_ping_action(&json!({ "action": "ping" }), open_port).unwrap();
        assert_eq!(reply_down, json!({ "ok": true, "running": false }));

        assert!(handle_ping_action(&json!({ "type": "add_download" }), open_port).is_none());
    }

    #[test]
    fn test_is_production_hdm_exe_blocks_test_runner() {
        assert!(!is_production_hdm_exe());
        // Calling register_for_origin in tests must be a safe no-op
        assert!(register_for_origin("chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_ok());
    }
}
