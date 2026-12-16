use crate::engine::DownloadEngine;
use crate::models::{AddDownloadRequest, BridgeStatus, IncomingBrowserDownload};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{RwLock, Semaphore};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;

const MAX_WS_CONNECTIONS: usize = 32;
const MAX_WS_FRAME_BYTES: usize = 512 * 1024;

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum IncomingWsMessage {
    #[serde(rename = "auth")]
    Auth { token: String },
    #[serde(rename = "pair")]
    Pair,
    #[serde(rename = "add_download")]
    AddDownload {
        url: String,
        #[serde(default)]
        filename: Option<String>,
        #[serde(default)]
        headers: Option<HashMap<String, String>>,
        #[serde(default, rename = "isMedia")]
        is_media: Option<bool>,
        #[serde(default, rename = "fileSize")]
        file_size: Option<u64>,
        #[serde(default, rename = "contentType")]
        content_type: Option<String>,
        #[serde(default)]
        referer: Option<String>,
    },
    #[serde(rename = "show_main")]
    ShowMain,
    #[serde(rename = "add_batch_links")]
    AddBatchLinks {
        #[serde(default, rename = "pageUrl")]
        page_url: Option<String>,
        #[serde(default, rename = "pageTitle")]
        page_title: Option<String>,
        #[serde(default)]
        links: Vec<crate::models::BatchLinkEntry>,
        #[serde(default)]
        headers: Option<HashMap<String, String>>,
    },
    #[serde(rename = "ping")]
    Ping,
}

pub fn sanitize_batch_links(
    page_url: Option<&str>,
    links: Vec<crate::models::BatchLinkEntry>,
) -> Vec<crate::models::BatchLinkEntry> {
    let origin_page = page_url
        .and_then(|u| crate::engine::validate_url(u).ok());
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for entry in links {
        if let Ok(parsed) = crate::engine::validate_url(&entry.url) {
            if crate::engine::is_link_local_or_unspecified_url(&parsed) {
                continue;
            }
            if let Some(ref origin) = origin_page {
                if crate::engine::validate_subresource_url(origin, &parsed).is_err() {
                    continue;
                }
            }
            let norm = parsed.to_string();
            if seen.insert(norm.clone()) {
                out.push(crate::models::BatchLinkEntry {
                    url: norm,
                    filename: entry.filename.map(|f| crate::engine::sanitize_filename(&f)),
                    label: entry.label,
                });
                if out.len() >= 500 {
                    break;
                }
            }
        }
    }
    out
}

pub struct WsBridge {
    engine: Arc<DownloadEngine>,
    bound_port: AtomicU16,
    connected_clients: AtomicUsize,
    connection_semaphore: Arc<Semaphore>,
    app_handle: RwLock<Option<AppHandle>>,
}

pub fn is_extension_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    matches!(
        parsed.scheme(),
        "chrome-extension" | "moz-extension" | "extension"
    ) && parsed.host_str().is_some_and(|h| !h.is_empty())
}

pub fn is_allowed_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    match parsed.scheme() {
        "chrome-extension" | "moz-extension" | "extension" => {
            parsed.host_str().is_some_and(|h| !h.is_empty())
        }
        "http" | "https" => matches!(
            parsed.host_str(),
            Some("localhost") | Some("127.0.0.1") | Some("[::1]")
        ),
        _ => false,
    }
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

impl WsBridge {
    pub fn new(engine: Arc<DownloadEngine>) -> Arc<Self> {
        Arc::new(Self {
            engine,
            bound_port: AtomicU16::new(45890),
            connected_clients: AtomicUsize::new(0),
            connection_semaphore: Arc::new(Semaphore::new(MAX_WS_CONNECTIONS)),
            app_handle: RwLock::new(None),
        })
    }

    pub async fn status(&self) -> BridgeStatus {
        let settings = self.engine.get_settings().await;
        BridgeStatus {
            port: self.bound_port.load(Ordering::Relaxed),
            token: settings.ws_token,
            connected_clients: self.connected_clients.load(Ordering::Relaxed),
        }
    }

    pub async fn emit_status(&self) {
        let handle = self.app_handle.read().await.clone();
        if let Some(app) = handle {
            let st = self.status().await;
            let _ = app.emit("bridge-status", st);
        }
    }

    pub async fn start(self: &Arc<Self>, app_handle: AppHandle) {
        {
            let mut slot = self.app_handle.write().await;
            *slot = Some(app_handle);
        }

        let desired_port = self.engine.get_settings().await.ws_port;
        self.bound_port.store(desired_port, Ordering::Relaxed);

        let bridge = Arc::clone(self);
        tokio::spawn(async move {
            // Strictly localhost-only binding (127.0.0.1) — never 0.0.0.0.
            let addr = SocketAddr::from(([127, 0, 0, 1], desired_port));
            let listener = match TcpListener::bind(addr).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("[HDM ws_bridge] Failed to bind {}: {}", addr, e);
                    return;
                }
            };

            if let Ok(local) = listener.local_addr() {
                bridge.bound_port.store(local.port(), Ordering::Relaxed);
            }
            bridge.emit_status().await;

            loop {
                match listener.accept().await {
                    Ok((stream, _peer)) => {
                        let b = Arc::clone(&bridge);
                        tokio::spawn(async move {
                            b.handle_connection(stream).await;
                        });
                    }
                    Err(e) => {
                        eprintln!("[HDM ws_bridge] Accept error: {}", e);
                    }
                }
            }
        });
    }

    async fn handle_connection(self: Arc<Self>, stream: TcpStream) {
        let Ok(_conn_permit) = Arc::clone(&self.connection_semaphore).try_acquire_owned() else {
            drop(stream);
            return;
        };

        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(MAX_WS_FRAME_BYTES);
        ws_config.max_frame_size = Some(MAX_WS_FRAME_BYTES);
        let verified_ext_origin: Arc<std::sync::Mutex<Option<String>>> =
            Arc::new(std::sync::Mutex::new(None));
        let ext_origin_slot = Arc::clone(&verified_ext_origin);

        let ws_stream = match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio_tungstenite::accept_hdr_async_with_config(
                stream,
                move |req: &Request, response: Response| -> Result<Response, ErrorResponse> {
                    let mut found_ext: Option<String> = None;
                    for origin_val in req.headers().get_all("origin") {
                        let origin_str = origin_val.to_str().unwrap_or("");
                        if !is_allowed_origin(origin_str) {
                            let reject = tokio_tungstenite::tungstenite::http::Response::builder()
                                .status(403)
                                .body(Some("Forbidden Origin".to_string()))
                                .unwrap();
                            return Err(reject);
                        }
                        if is_extension_origin(origin_str) {
                            found_ext = Some(origin_str.to_string());
                        }
                    }
                    if let Some(ext_orig) = found_ext {
                        if let Ok(mut slot) = ext_origin_slot.lock() {
                            *slot = Some(ext_orig);
                        }
                    }
                    Ok(response)
                },
                Some(ws_config),
            ),
        )
        .await
        {
            Ok(Ok(ws)) => ws,
            _ => return,
        };

        let (mut write, mut read) = ws_stream.split();

        // Step 1: First message MUST be a valid auth handshake within 5 seconds.
        let auth_result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            read.next(),
        )
        .await;

        let first_text = match auth_result {
            Ok(Some(Ok(Message::Text(txt)))) => txt,
            _ => {
                let _ = write
                    .send(Message::Text(
                        json!({ "type": "auth_error", "message": "Authentication required" })
                            .to_string(),
                    ))
                    .await;
                let _ = write.close().await;
                return;
            }
        };

        let expected_token = self.engine.get_settings().await.ws_token;
        let ext_origin = verified_ext_origin
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let is_ext = ext_origin.is_some();
        let (auth_ok, paired) = match serde_json::from_str::<IncomingWsMessage>(&first_text) {
            Ok(IncomingWsMessage::Auth { token }) => {
                (constant_time_eq(&token, &expected_token), false)
            }
            Ok(IncomingWsMessage::Pair) if is_ext => (true, true),
            _ => (false, false),
        };

        if !auth_ok {
            let _ = write
                .send(Message::Text(
                    json!({ "type": "auth_error", "message": "Invalid authentication token" })
                        .to_string(),
                ))
                .await;
            let _ = write
                .send(Message::Close(Some(
                    tokio_tungstenite::tungstenite::protocol::CloseFrame {
                        code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Policy,
                        reason: "Invalid authentication token".into(),
                    },
                )))
                .await;
            let _ = write.close().await;
            return;
        }

        // Authenticated! Register verified extension origin post-auth (idempotent) and track client.
        if let Some(orig) = ext_origin {
            tokio::task::spawn_blocking(move || {
                let _ = crate::native_host::register_for_origin(&orig);
            });
        }
        self.connected_clients.fetch_add(1, Ordering::Relaxed);
        self.emit_status().await;

        let handshake_reply = if paired {
            json!({
                "type": "pair_ok",
                "token": expected_token,
                "version": env!("CARGO_PKG_VERSION")
            })
        } else {
            json!({
                "type": "auth_ok",
                "version": env!("CARGO_PKG_VERSION")
            })
        };
        let _ = write
            .send(Message::Text(handshake_reply.to_string()))
            .await;

        // Step 2: Process authenticated messages.
        while let Some(msg_res) = read.next().await {
            match msg_res {
                Ok(Message::Text(text)) => {
                    match serde_json::from_str::<IncomingWsMessage>(&text) {
                        Ok(IncomingWsMessage::AddDownload {
                            url,
                            filename,
                            headers,
                            is_media,
                            file_size,
                            content_type,
                            referer,
                        }) => {
                            if let Some(app) = self.app_handle.read().await.clone() {
                                // Validate URL before popping the IDM Download File Info dialog
                                let reply = match crate::engine::validate_url(&url) {
                                    Ok(parsed) => {
                                        let fname = filename.clone().unwrap_or_default();
                                        let url_str = parsed.to_string();
                                        let incoming = IncomingBrowserDownload {
                                            url: url_str.clone(),
                                            filename,
                                            headers,
                                            is_media: is_media.unwrap_or(false),
                                            file_size,
                                            content_type,
                                            referer,
                                        };
                                        // Open ONLY the standalone "Download File Info" window;
                                        // never raise or focus the main HDM window.
                                        match crate::spawn_confirm_window(&app, incoming).await {
                                            Ok(prompt_id) => json!({
                                                "type": "download_prompted",
                                                "promptId": prompt_id,
                                                "url": url_str,
                                                "filename": fname
                                            }),
                                            Err(err) => json!({
                                                "type": "error",
                                                "message": err
                                            }),
                                        }
                                    }
                                    Err(err) => json!({
                                        "type": "error",
                                        "message": err
                                    }),
                                };
                                if write.send(Message::Text(reply.to_string())).await.is_err() {
                                    break;
                                }
                            } else {
                                // Headless/test fallback: queue directly
                                let req = AddDownloadRequest {
                                    url,
                                    filename,
                                    save_dir: None,
                                    connections: None,
                                    category: None,
                                    expected_hash: None,
                                    use_ytdlp: is_media,
                                    headers,
                                    start_paused: None,
                                    ..Default::default()
                                };
                                let reply = match self.engine.add_download(req).await {
                                    Ok(item) => json!({
                                        "type": "download_added",
                                        "id": item.id,
                                        "filename": item.filename
                                    }),
                                    Err(err) => json!({
                                        "type": "error",
                                        "message": err
                                    }),
                                };
                                if write.send(Message::Text(reply.to_string())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Ok(IncomingWsMessage::ShowMain) => {
                            let reply = if let Some(app) = self.app_handle.read().await.clone() {
                                crate::show_main_window(&app);
                                json!({ "type": "main_shown" })
                            } else {
                                json!({ "type": "error", "message": "Main window unavailable" })
                            };
                            if write.send(Message::Text(reply.to_string())).await.is_err() {
                                break;
                            }
                        }
                        Ok(IncomingWsMessage::AddBatchLinks {
                            page_url,
                            page_title,
                            links,
                            mut headers,
                        }) => {
                            let valid_page = page_url
                                .as_deref()
                                .and_then(|u| crate::engine::validate_url(u).ok())
                                .map(|u| u.to_string());
                            if valid_page.is_none() {
                                if let Some(ref mut hdrs) = headers {
                                    crate::engine::scrub_sensitive_headers(hdrs);
                                }
                            }
                            let valid_links = sanitize_batch_links(valid_page.as_deref(), links);
                            let count = valid_links.len();
                            let reply = if let Some(app) = self.app_handle.read().await.clone() {
                                let batch = crate::models::IncomingBatchLinks {
                                    page_url: valid_page,
                                    page_title,
                                    links: valid_links,
                                    headers,
                                };
                                crate::store_pending_batch_links(&app, batch).await;
                                json!({ "type": "batch_links_received", "count": count })
                            } else {
                                json!({ "type": "error", "message": "Main window unavailable" })
                            };
                            if write.send(Message::Text(reply.to_string())).await.is_err() {
                                break;
                            }
                        }
                        Ok(IncomingWsMessage::Ping) => {
                            if write
                                .send(Message::Text(json!({ "type": "pong" }).to_string()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(IncomingWsMessage::Auth { .. }) | Ok(IncomingWsMessage::Pair) => {
                            let _ = write
                                .send(Message::Text(
                                    json!({ "type": "auth_ok", "version": env!("CARGO_PKG_VERSION") }).to_string(),
                                ))
                                .await;
                        }
                        Err(e) => {
                            let _ = write
                                .send(Message::Text(
                                    json!({ "type": "error", "message": format!("Invalid message: {}", e) })
                                        .to_string(),
                                ))
                                .await;
                        }
                    }
                }
                Ok(Message::Ping(payload)) => {
                    if write.send(Message::Pong(payload)).await.is_err() {
                        break;
                    }
                }
                Ok(Message::Close(_)) | Err(_) => break,
                _ => {}
            }
        }

        // Clean disconnect bookkeeping
        self.connected_clients.fetch_sub(1, Ordering::Relaxed);
        self.emit_status().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    #[test]
    fn test_is_allowed_origin() {
        assert!(is_allowed_origin("chrome-extension://abcdefghijklmnop"));
        assert!(is_allowed_origin("moz-extension://1234-5678"));
        assert!(is_allowed_origin("extension://edge-id"));
        assert!(is_allowed_origin("http://localhost"));
        assert!(is_allowed_origin("http://localhost:1420"));
        assert!(is_allowed_origin("http://127.0.0.1:45890"));

        assert!(!is_allowed_origin("https://evil.com"));
        assert!(!is_allowed_origin("http://localhost.evil.com"));
        assert!(!is_allowed_origin("file://"));
        assert!(!is_allowed_origin(""));
    }

    #[tokio::test]
    async fn test_ws_bridge_origin_enforcement() {
        let engine = DownloadEngine::new_for_test();
        let bridge = WsBridge::new(Arc::clone(&engine));
        let token = engine.get_settings().await.ws_token;

        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        let b_srv = Arc::clone(&bridge);
        let server_task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let b = Arc::clone(&b_srv);
                tokio::spawn(async move {
                    b.handle_connection(stream).await;
                });
            }
        });

        // 1. Disallowed Origin must be rejected during WS upgrade with 403
        let mut bad_req = format!("ws://{}", addr).into_client_request().unwrap();
        bad_req
            .headers_mut()
            .insert("Origin", "https://evil.com".parse().unwrap());
        let bad_res = connect_async(bad_req).await;
        assert!(bad_res.is_err(), "Expected evil.com Origin to be rejected");

        // 2. Prefix-spoofed localhost Origin must also be rejected
        let mut spoof_req = format!("ws://{}", addr).into_client_request().unwrap();
        spoof_req
            .headers_mut()
            .insert("Origin", "http://localhost.evil.com".parse().unwrap());
        assert!(connect_async(spoof_req).await.is_err());

        // 3. chrome-extension:// Origin must be allowed and authenticate cleanly
        let mut ext_req = format!("ws://{}", addr).into_client_request().unwrap();
        ext_req.headers_mut().insert(
            "Origin",
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .parse()
                .unwrap(),
        );
        let (mut ws_ext, _) = connect_async(ext_req).await.unwrap();
        ws_ext
            .send(Message::Text(
                json!({ "type": "auth", "token": token }).to_string(),
            ))
            .await
            .unwrap();
        let reply = ws_ext.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(reply.contains("auth_ok"), "unexpected: {}", reply);

        let _ = ws_ext.close(None).await;
        server_task.abort();
    }

    #[tokio::test]
    async fn test_ws_bridge_auth_reject_and_accept() {
        let engine = DownloadEngine::new_for_test();
        let bridge = WsBridge::new(Arc::clone(&engine));
        let token = engine.get_settings().await.ws_token;

        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        let b_srv = Arc::clone(&bridge);
        let server_task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let b = Arc::clone(&b_srv);
                tokio::spawn(async move {
                    b.handle_connection(stream).await;
                });
            }
        });

        // 1. Wrong token must be rejected with auth_error
        let (mut ws_bad, _) = connect_async(format!("ws://{}", addr)).await.unwrap();
        ws_bad
            .send(Message::Text(
                json!({ "type": "auth", "token": "wrong_token" }).to_string(),
            ))
            .await
            .unwrap();
        let reply_bad = ws_bad.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(reply_bad.contains("auth_error"), "unexpected: {}", reply_bad);

        // 2. Correct token must succeed with auth_ok and respond to ping -> pong
        let (mut ws_ok, _) = connect_async(format!("ws://{}", addr)).await.unwrap();
        ws_ok
            .send(Message::Text(
                json!({ "type": "auth", "token": token }).to_string(),
            ))
            .await
            .unwrap();
        let reply_ok = ws_ok.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(reply_ok.contains("auth_ok"), "unexpected: {}", reply_ok);
        assert_eq!(bridge.connected_clients.load(Ordering::Relaxed), 1);

        ws_ok
            .send(Message::Text(json!({ "type": "ping" }).to_string()))
            .await
            .unwrap();
        let pong = ws_ok.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(pong.contains("pong"), "unexpected: {}", pong);

        let _ = ws_ok.close(None).await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(bridge.connected_clients.load(Ordering::Relaxed), 0);

        server_task.abort();
    }

    #[tokio::test]
    async fn test_ws_bridge_pair_allows_extension_and_rejects_localhost() {
        let engine = DownloadEngine::new_for_test();
        let bridge = WsBridge::new(Arc::clone(&engine));
        let expected_token = engine.get_settings().await.ws_token;

        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        let b_srv = Arc::clone(&bridge);
        let server_task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let b = Arc::clone(&b_srv);
                tokio::spawn(async move {
                    b.handle_connection(stream).await;
                });
            }
        });

        // 1. Localhost web page trying {"type":"pair"} MUST be rejected (cannot steal token)
        let mut local_req = format!("ws://{}", addr).into_client_request().unwrap();
        local_req
            .headers_mut()
            .insert("Origin", "http://localhost:3000".parse().unwrap());
        let (mut ws_local, _) = connect_async(local_req).await.unwrap();
        ws_local
            .send(Message::Text(json!({ "type": "pair" }).to_string()))
            .await
            .unwrap();
        let local_reply = ws_local.next().await.unwrap().unwrap().into_text().unwrap();
        assert!(local_reply.contains("auth_error"), "unexpected: {}", local_reply);

        // 2. Browser extension origin trying {"type":"pair"} MUST receive pair_ok + token
        let mut ext_req = format!("ws://{}", addr).into_client_request().unwrap();
        ext_req.headers_mut().insert(
            "Origin",
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .parse()
                .unwrap(),
        );
        let (mut ws_ext, _) = connect_async(ext_req).await.unwrap();
        ws_ext
            .send(Message::Text(json!({ "type": "pair" }).to_string()))
            .await
            .unwrap();
        let ext_reply: serde_json::Value =
            serde_json::from_str(&ws_ext.next().await.unwrap().unwrap().into_text().unwrap())
                .unwrap();
        assert_eq!(ext_reply["type"], "pair_ok");
        assert_eq!(ext_reply["token"], expected_token);

        let _ = ws_ext.close(None).await;
        server_task.abort();
    }

    #[test]
    fn test_incoming_ws_message_add_download_and_show_main_deserialization() {
        let add_json = r#"{
            "type": "add_download",
            "url": "https://example.com/file.zip",
            "filename": "file.zip",
            "headers": {"Cookie": "sid=123"},
            "isMedia": false,
            "fileSize": 123456,
            "contentType": "application/zip",
            "referer": "https://example.com/"
        }"#;
        match serde_json::from_str::<IncomingWsMessage>(add_json).unwrap() {
            IncomingWsMessage::AddDownload {
                url,
                filename,
                file_size,
                content_type,
                referer,
                ..
            } => {
                assert_eq!(url, "https://example.com/file.zip");
                assert_eq!(filename.as_deref(), Some("file.zip"));
                assert_eq!(file_size, Some(123456));
                assert_eq!(content_type.as_deref(), Some("application/zip"));
                assert_eq!(referer.as_deref(), Some("https://example.com/"));
            }
            other => panic!("unexpected variant: {:?}", other),
        }

        match serde_json::from_str::<IncomingWsMessage>(r#"{"type":"show_main"}"#).unwrap() {
            IncomingWsMessage::ShowMain => {}
            other => panic!("unexpected variant: {:?}", other),
        }

        let batch_json = r#"{
            "type": "add_batch_links",
            "pageUrl": "https://example.com/gallery",
            "pageTitle": "Gallery",
            "links": [
                {"url": "https://example.com/a.zip", "filename": "../../a.zip", "label": "Archive A"},
                {"url": "javascript:alert(1)", "filename": "xss.js"},
                {"url": "https://example.com/a.zip", "filename": "dup.zip"}
            ],
            "headers": {"Referer": "https://example.com/gallery"}
        }"#;
        match serde_json::from_str::<IncomingWsMessage>(batch_json).unwrap() {
            IncomingWsMessage::AddBatchLinks {
                page_url,
                page_title,
                links,
                headers,
            } => {
                assert_eq!(page_url.as_deref(), Some("https://example.com/gallery"));
                assert_eq!(page_title.as_deref(), Some("Gallery"));
                assert!(headers.is_some());
                let clean = sanitize_batch_links(page_url.as_deref(), links);
                assert_eq!(clean.len(), 1);
                assert_eq!(clean[0].url, "https://example.com/a.zip");
                assert_eq!(clean[0].filename.as_deref(), Some("a.zip"));

                // BH-18: public pageUrl must drop internal/loopback/metadata links
                let ssrf_links = vec![
                    crate::models::BatchLinkEntry {
                        url: "http://127.0.0.1:9200/snapshot.zip".to_string(),
                        filename: None,
                        label: None,
                    },
                    crate::models::BatchLinkEntry {
                        url: "http://169.254.169.254/latest/meta-data/".to_string(),
                        filename: None,
                        label: None,
                    },
                    crate::models::BatchLinkEntry {
                        url: "https://cdn.example.com/ok.pdf".to_string(),
                        filename: Some("ok.pdf".to_string()),
                        label: None,
                    },
                ];
                let safe = sanitize_batch_links(Some("https://example.com/gallery"), ssrf_links);
                assert_eq!(safe.len(), 1);
                assert_eq!(safe[0].url, "https://cdn.example.com/ok.pdf");
            }
            other => panic!("unexpected variant: {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_bh14_duplicate_forged_origin_header_rejected() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let engine = DownloadEngine::new_for_test();
        let bridge = WsBridge::new(Arc::clone(&engine));
        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();

        let b = Arc::clone(&bridge);
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                b.handle_connection(stream).await;
            }
        });

        let mut sock = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET / HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: chrome-extension://gaejfbhlipnfbboondppoleplofcdkeh\r\nOrigin: https://evil.example.com\r\n\r\n",
            addr
        );
        sock.write_all(req.as_bytes()).await.unwrap();
        let mut buf = [0u8; 512];
        let n = sock.read(&mut buf).await.unwrap();
        let resp = String::from_utf8_lossy(&buf[..n]);
        assert!(
            resp.contains("403"),
            "duplicate forged Origin header must be rejected with 403, got: {}",
            resp
        );
    }
}
