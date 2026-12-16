//! Chrome / Edge Native Messaging host (`--native-host`) — mirrors IDM's `IDMMsgHost.exe`
//! inside the single `hdm.exe` binary so browser downloads automatically launch HDM even when closed.

use crate::storage;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

const HOST_NAME: &str = "com.bachiep.hdm";
pub const MAX_NATIVE_MSG_BYTES: usize = 512 * 1024;
pub const MAX_ALLOWED_ORIGINS: usize = 8;

static REGISTERED_ORIGINS_THIS_RUN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

/// Merges a normalized extension origin into `allowed_origins`, deduplicating and capping
/// the list to `MAX_ALLOWED_ORIGINS` (8) newest entries so `hdm_native_host.json` never bloats.
pub fn merge_allowed_origins(existing: Vec<String>, norm_origin: &str) -> (Vec<String>, bool) {
    let mut cleaned: Vec<String> = Vec::new();
    for raw in existing {
        if let Some(norm) = normalize_extension_origin(&raw) {
            if !cleaned.contains(&norm) {
                cleaned.push(norm);
            }
        }
    }
    let already_present = cleaned.iter().any(|o| o == norm_origin);
    if !already_present {
        cleaned.push(norm_origin.to_string());
    }
    while cleaned.len() > MAX_ALLOWED_ORIGINS {
        cleaned.remove(0);
    }
    (cleaned, !already_present)
}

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

    // Fast-path: each authenticated extension origin is verified/registered at most once per process.
    let cache = REGISTERED_ORIGINS_THIS_RUN.get_or_init(|| Mutex::new(HashSet::new()));
    if cache.lock().map(|g| g.contains(&norm_origin)).unwrap_or(false) {
        return Ok(());
    }

    let exe = std::env::current_exe()
        .map_err(|e| format!("Cannot resolve current exe: {}", e))?;
    let exe_str = exe.to_string_lossy().to_string();
    let mpath = manifest_path();
    if let Some(parent) = mpath.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Cannot create host dir: {}", e))?;
    }

    let existing_json: Option<Value> = fs::read_to_string(&mpath)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let existing_path_matches = existing_json
        .as_ref()
        .and_then(|v| v.get("path")?.as_str())
        .is_some_and(|p| p == exe_str);
    let existing_origins: Vec<String> = existing_json
        .as_ref()
        .and_then(|v| v.get("allowed_origins")?.as_array().cloned())
        .map(|arr| {
            arr.into_iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    let (origins, origin_added) = merge_allowed_origins(existing_origins, &norm_origin);
    if existing_path_matches && !origin_added {
        if let Ok(mut g) = cache.lock() {
            g.insert(norm_origin);
        }
        return Ok(());
    }

    let manifest = json!({
        "name": HOST_NAME,
        "description": "HDM — Hyper Download Manager Native Messaging Host",
        "path": exe_str,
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

    if let Ok(mut g) = cache.lock() {
        g.insert(norm_origin);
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

fn read_native_message_from<R: Read>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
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
    reader.read_exact(&mut body)?;
    let val: Value = serde_json::from_slice(&body)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some(val))
}

fn read_native_message() -> io::Result<Option<Value>> {
    let mut stdin = io::stdin().lock();
    read_native_message_from(&mut stdin)
}

fn write_native_message_to<W: Write>(writer: &mut W, val: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(val)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    writer.write_all(&(bytes.len() as u32).to_le_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn write_native_message(val: &Value) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    write_native_message_to(&mut stdout, val)
}

pub fn is_bridge_running(ws_port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], ws_port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(60)).is_ok()
}

/// Handles `{"action": "ping"}` without spawning `hdm.exe`.
pub fn handle_ping_action(msg: &Value, ws_port: u16) -> Option<Value> {
    if msg.get("action").and_then(|v| v.as_str()) == Some("ping") {
        Some(json!({ "ok": true, "running": is_bridge_running(ws_port) }))
    } else {
        None
    }
}

pub fn is_show_main_action(msg: &Value) -> bool {
    msg.get("action").and_then(|v| v.as_str()) == Some("show_main")
        || msg.get("type").and_then(|v| v.as_str()) == Some("show_main")
}

pub fn is_add_download_action(msg: &Value) -> bool {
    msg.get("type").and_then(|v| v.as_str()) == Some("add_download")
        || msg.get("action").and_then(|v| v.as_str()) == Some("add_download")
}

pub fn is_add_batch_links_action(msg: &Value) -> bool {
    msg.get("type").and_then(|v| v.as_str()) == Some("add_batch_links")
        || msg.get("action").and_then(|v| v.as_str()) == Some("add_batch_links")
}

pub fn unsupported_action_reply(request_id: Option<&Value>) -> Value {
    with_request_id(
        json!({ "ok": false, "error": "Unsupported action" }),
        request_id,
    )
}

pub fn with_request_id(mut reply: Value, request_id: Option<&Value>) -> Value {
    if let Some(req_id) = request_id.filter(|v| !v.is_null()) {
        if let Some(obj) = reply.as_object_mut() {
            obj.insert("requestId".to_string(), req_id.clone());
        }
    }
    reply
}

fn wait_for_bridge_ready(ws_port: u16) -> Result<(), String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], ws_port));
    for _ in 0..170 {
        std::thread::sleep(Duration::from_millis(35));
        if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
            return Ok(());
        }
    }
    Err("Timed out waiting for HDM desktop bridge".to_string())
}

fn ensure_hdm_gui_running(ws_port: u16) -> Result<(), String> {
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

    wait_for_bridge_ready(ws_port)
}

fn launch_hdm_main_gui(ws_port: u16) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map_err(|e| format!("Failed to launch HDM main window: {}", e))?;

    wait_for_bridge_ready(ws_port)
}

type BridgeWsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct CachedBridgeWs {
    port: u16,
    token: String,
    ws: BridgeWsStream,
}

async fn connect_and_auth_bridge(port: u16, token: &str) -> Result<CachedBridgeWs, String> {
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

    Ok(CachedBridgeWs {
        port,
        token: token.to_string(),
        ws,
    })
}

async fn send_on_ws(ws: &mut BridgeWsStream, msg: &Value) -> Result<Value, String> {
    let msg_type = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if msg_type == "add_download" || msg_type == "show_main" || msg_type == "add_batch_links" {
        ws.send(Message::Text(msg.to_string()))
            .await
            .map_err(|e| format!("WS forward failed: {}", e))?;
        match ws.next().await {
            Some(Ok(Message::Text(txt))) => {
                return Ok(serde_json::from_str(&txt).unwrap_or_else(|_| json!({ "ok": true })));
            }
            Some(Ok(Message::Close(_))) | None => {
                return Err("WS closed before ACK".to_string());
            }
            Some(Err(e)) => {
                return Err(format!("WS recv failed: {}", e));
            }
            _ => {}
        }
    }
    Ok(json!({ "ok": true, "launched": true }))
}

async fn send_via_cached_ws(
    cache: &mut Option<CachedBridgeWs>,
    port: u16,
    token: &str,
    msg: &Value,
) -> Result<Value, String> {
    let needs_new = match cache.as_ref() {
        Some(c) => c.port != port || c.token != token,
        None => true,
    };

    if !needs_new {
        if let Some(cached) = cache.as_mut() {
            if let Ok(reply) = send_on_ws(&mut cached.ws, msg).await {
                return Ok(reply);
            }
        }
        *cache = None;
    }

    let mut fresh = connect_and_auth_bridge(port, token).await?;
    let reply = send_on_ws(&mut fresh.ws, msg).await?;
    *cache = Some(fresh);
    Ok(reply)
}

/// Entry point when invoked by Chrome/Edge Native Messaging.
/// Keeps a persistent `connectNative` stdio loop and reusable authenticated WS bridge
/// until the browser closes stdin (EOF).
pub fn run_native_host() {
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

    let mut ws_cache: Option<CachedBridgeWs> = None;

    loop {
        let msg = match read_native_message() {
            Ok(Some(v)) => v,
            Ok(None) => break,
            Err(e) => {
                let _ = write_native_message(&json!({ "ok": false, "error": e.to_string() }));
                break;
            }
        };

        let request_id = msg.get("requestId").cloned().filter(|v| !v.is_null());
        let settings = storage::load_settings();

        if let Some(ping_reply) = handle_ping_action(&msg, settings.ws_port) {
            let out = with_request_id(ping_reply, request_id.as_ref());
            if write_native_message(&out).is_err() {
                break;
            }
            continue;
        }

        if is_show_main_action(&msg) {
            let reply = if is_bridge_running(settings.ws_port) {
                let ws_msg = json!({ "type": "show_main" });
                match rt.block_on(send_via_cached_ws(
                    &mut ws_cache,
                    settings.ws_port,
                    &settings.ws_token,
                    &ws_msg,
                )) {
                    Ok(r) => json!({ "ok": true, "reply": r }),
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            } else {
                ws_cache = None;
                match launch_hdm_main_gui(settings.ws_port) {
                    Ok(()) => json!({ "ok": true, "launched": true }),
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            };
            let out = with_request_id(reply, request_id.as_ref());
            if write_native_message(&out).is_err() {
                break;
            }
            continue;
        }

        if is_add_batch_links_action(&msg) {
            let was_running = is_bridge_running(settings.ws_port);
            if !was_running {
                ws_cache = None;
                if let Err(e) = launch_hdm_main_gui(settings.ws_port) {
                    let out =
                        with_request_id(json!({ "ok": false, "error": e }), request_id.as_ref());
                    if write_native_message(&out).is_err() {
                        break;
                    }
                    continue;
                }
            }

            let fresh_settings = if was_running {
                settings
            } else {
                storage::load_settings()
            };

            let mut forward_msg = msg;
            if forward_msg.get("type").and_then(|v| v.as_str()).is_none() {
                if let Some(obj) = forward_msg.as_object_mut() {
                    obj.insert("type".to_string(), json!("add_batch_links"));
                }
            }

            let reply = match rt.block_on(send_via_cached_ws(
                &mut ws_cache,
                fresh_settings.ws_port,
                &fresh_settings.ws_token,
                &forward_msg,
            )) {
                Ok(r) => {
                    let count = r.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
                    json!({ "ok": true, "count": count, "reply": r })
                }
                Err(first_err) => {
                    let reloaded = storage::load_settings();
                    ws_cache = None;
                    match rt.block_on(send_via_cached_ws(
                        &mut ws_cache,
                        reloaded.ws_port,
                        &reloaded.ws_token,
                        &forward_msg,
                    )) {
                        Ok(r) => {
                            let count = r.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
                            json!({ "ok": true, "count": count, "reply": r })
                        }
                        Err(_) => json!({ "ok": false, "error": first_err }),
                    }
                }
            };

            let out = with_request_id(reply, request_id.as_ref());
            if write_native_message(&out).is_err() {
                break;
            }
            continue;
        }

        if is_add_download_action(&msg) {
            let was_running = is_bridge_running(settings.ws_port);
            if !was_running {
                ws_cache = None;
                if let Err(e) = ensure_hdm_gui_running(settings.ws_port) {
                    let out =
                        with_request_id(json!({ "ok": false, "error": e }), request_id.as_ref());
                    if write_native_message(&out).is_err() {
                        break;
                    }
                    continue;
                }
            }

            // Reload settings after cold-wake in case a brand-new ws_token was generated on boot.
            let fresh_settings = if was_running {
                settings
            } else {
                storage::load_settings()
            };

            let mut forward_msg = msg;
            if forward_msg.get("type").and_then(|v| v.as_str()).is_none() {
                if let Some(obj) = forward_msg.as_object_mut() {
                    obj.insert("type".to_string(), json!("add_download"));
                }
            }

            let reply = match rt.block_on(send_via_cached_ws(
                &mut ws_cache,
                fresh_settings.ws_port,
                &fresh_settings.ws_token,
                &forward_msg,
            )) {
                Ok(r) => json!({ "ok": true, "reply": r }),
                Err(first_err) => {
                    // Retry once with freshly loaded settings in case token rotated.
                    let reloaded = storage::load_settings();
                    ws_cache = None;
                    match rt.block_on(send_via_cached_ws(
                        &mut ws_cache,
                        reloaded.ws_port,
                        &reloaded.ws_token,
                        &forward_msg,
                    )) {
                        Ok(r) => json!({ "ok": true, "reply": r }),
                        Err(_) => json!({ "ok": false, "error": first_err }),
                    }
                }
            };
            let out = with_request_id(reply, request_id.as_ref());
            if write_native_message(&out).is_err() {
                break;
            }
            continue;
        }

        let out = unsupported_action_reply(request_id.as_ref());
        if write_native_message(&out).is_err() {
            break;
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

    #[test]
    fn test_native_framing_multi_message_and_large_payload() {
        assert_eq!(MAX_NATIVE_MSG_BYTES, 512 * 1024);

        let large_cookie = "c=".to_string() + &"x".repeat(120 * 1024);
        let msg1 = json!({
            "requestId": "req-1",
            "type": "add_download",
            "url": "https://example.com/file.zip",
            "headers": { "Cookie": large_cookie }
        });
        let msg2 = json!({
            "requestId": 42,
            "action": "show_main"
        });

        let mut buf = Vec::new();
        write_native_message_to(&mut buf, &msg1).unwrap();
        write_native_message_to(&mut buf, &msg2).unwrap();

        let mut cursor = std::io::Cursor::new(buf);
        let decoded1 = read_native_message_from(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded1["requestId"], "req-1");
        let decoded2 = read_native_message_from(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded2["requestId"], 42);
        assert!(is_show_main_action(&decoded2));
        // EOF returns Ok(None)
        assert!(read_native_message_from(&mut cursor).unwrap().is_none());
    }

    #[test]
    fn test_with_request_id_and_show_main_action() {
        assert!(is_show_main_action(&json!({ "action": "show_main" })));
        assert!(is_show_main_action(&json!({ "type": "show_main" })));
        assert!(!is_show_main_action(&json!({ "action": "ping" })));

        let req_id = json!("abc-123");
        let r1 = with_request_id(json!({ "ok": true, "running": false }), Some(&req_id));
        assert_eq!(r1["requestId"], "abc-123");
        assert_eq!(r1["ok"], true);

        let r2 = with_request_id(json!({ "ok": false, "error": "boom" }), Some(&req_id));
        assert_eq!(r2["requestId"], "abc-123");
        assert_eq!(r2["ok"], false);

        let r3 = with_request_id(json!({ "ok": true }), None);
        assert!(r3.get("requestId").is_none());

        assert!(is_add_download_action(&json!({ "type": "add_download", "url": "https://a.com/x.zip" })));
        assert!(is_add_download_action(&json!({ "action": "add_download", "url": "https://a.com/x.zip" })));
        assert!(!is_add_download_action(&json!({ "action": "unknown_cmd" })));

        let r_unsup = unsupported_action_reply(Some(&req_id));
        assert_eq!(r_unsup["ok"], false);
        assert_eq!(r_unsup["error"], "Unsupported action");
        assert_eq!(r_unsup["requestId"], "abc-123");
    }

    #[tokio::test]
    async fn test_cached_ws_reuses_single_authenticated_connection() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept_count = Arc::new(AtomicUsize::new(0));
        let accept_ref = Arc::clone(&accept_count);

        let srv = tokio::spawn(async move {
            for conn_idx in 0..2 {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                accept_ref.fetch_add(1, Ordering::SeqCst);
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                // First message must be auth
                if let Some(Ok(Message::Text(txt))) = ws.next().await {
                    assert!(txt.contains("tok_secret"));
                    ws.send(Message::Text(json!({ "type": "auth_ok" }).to_string()))
                        .await
                        .unwrap();
                }
                let max_msgs = if conn_idx == 0 { 2 } else { 1 };
                for _ in 0..max_msgs {
                    if let Some(Ok(Message::Text(txt))) = ws.next().await {
                        let v: Value = serde_json::from_str(&txt).unwrap();
                        ws.send(Message::Text(
                            json!({ "ok": true, "echo": v["type"] }).to_string(),
                        ))
                        .await
                        .unwrap();
                    }
                }
                let _ = ws.close(None).await;
            }
        });

        let mut cache: Option<CachedBridgeWs> = None;
        let r1 = send_via_cached_ws(
            &mut cache,
            port,
            "tok_secret",
            &json!({ "type": "add_download", "url": "https://example.com/a.zip" }),
        )
        .await
        .unwrap();
        assert_eq!(r1["echo"], "add_download");

        let r2 = send_via_cached_ws(&mut cache, port, "tok_secret", &json!({ "type": "show_main" }))
            .await
            .unwrap();
        assert_eq!(r2["echo"], "show_main");
        // Both calls reused 1 single TCP/WS connection!
        assert_eq!(accept_count.load(Ordering::SeqCst), 1);

        // Server closed conn 0 after 2 messages; 3rd call must transparently reconnect!
        tokio::time::sleep(Duration::from_millis(30)).await;
        let r3 = send_via_cached_ws(&mut cache, port, "tok_secret", &json!({ "type": "show_main" }))
            .await
            .unwrap();
        assert_eq!(r3["echo"], "show_main");
        assert_eq!(accept_count.load(Ordering::SeqCst), 2);

        srv.abort();
    }

    #[test]
    fn test_bh03_merge_allowed_origins_dedup_and_cap() {
        let existing: Vec<String> = (0..MAX_ALLOWED_ORIGINS)
            .map(|i| {
                let ch = (b'a' + i as u8) as char;
                format!("chrome-extension://{}/", ch.to_string().repeat(32))
            })
            .collect();
        let first = existing[0].clone();

        // Idempotent when already present
        let (same, changed) = merge_allowed_origins(existing.clone(), &first);
        assert!(!changed);
        assert_eq!(same.len(), MAX_ALLOWED_ORIGINS);

        // Adding a new origin caps at MAX_ALLOWED_ORIGINS (evicts oldest)
        let extra = format!("chrome-extension://{}/", "z".repeat(32));
        let (capped, changed2) = merge_allowed_origins(existing, &extra);
        assert!(changed2);
        assert_eq!(capped.len(), MAX_ALLOWED_ORIGINS);
        assert!(!capped.contains(&first));
        assert_eq!(capped.last().map(String::as_str), Some(extra.as_str()));
    }
}
