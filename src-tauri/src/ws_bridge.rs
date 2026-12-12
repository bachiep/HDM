use crate::engine::DownloadEngine;
use crate::models::{AddDownloadRequest, BridgeStatus};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::RwLock;
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum IncomingWsMessage {
    #[serde(rename = "auth")]
    Auth { token: String },
    #[serde(rename = "add_download")]
    AddDownload {
        url: String,
        #[serde(default)]
        filename: Option<String>,
        #[serde(default)]
        headers: Option<HashMap<String, String>>,
        #[serde(default, rename = "isMedia")]
        is_media: Option<bool>,
    },
    #[serde(rename = "ping")]
    Ping,
}

pub struct WsBridge {
    engine: Arc<DownloadEngine>,
    bound_port: AtomicU16,
    connected_clients: AtomicUsize,
    app_handle: RwLock<Option<AppHandle>>,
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
        let ws_stream = match tokio_tungstenite::accept_async(stream).await {
            Ok(ws) => ws,
            Err(_) => return,
        };

        let (mut write, mut read) = ws_stream.split();

        // Step 1: First message MUST be a valid auth handshake within 10 seconds.
        let auth_result = tokio::time::timeout(
            std::time::Duration::from_secs(10),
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
        let auth_ok = match serde_json::from_str::<IncomingWsMessage>(&first_text) {
            Ok(IncomingWsMessage::Auth { token }) => constant_time_eq(&token, &expected_token),
            _ => false,
        };

        if !auth_ok {
            let _ = write
                .send(Message::Text(
                    json!({ "type": "auth_error", "message": "Invalid authentication token" })
                        .to_string(),
                ))
                .await;
            let _ = write.close().await;
            return;
        }

        // Authenticated! Track client and emit live status.
        self.connected_clients.fetch_add(1, Ordering::Relaxed);
        self.emit_status().await;

        let _ = write
            .send(Message::Text(
                json!({ "type": "auth_ok", "version": "1.0.0" }).to_string(),
            ))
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
                        }) => {
                            let req = AddDownloadRequest {
                                url,
                                filename,
                                save_dir: None,
                                connections: None,
                                category: None,
                                expected_hash: None,
                                use_ytdlp: is_media,
                                headers,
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
                        Ok(IncomingWsMessage::Ping) => {
                            if write
                                .send(Message::Text(json!({ "type": "pong" }).to_string()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(IncomingWsMessage::Auth { .. }) => {
                            let _ = write
                                .send(Message::Text(
                                    json!({ "type": "auth_ok", "version": "1.0.0" }).to_string(),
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

    #[tokio::test]
    async fn test_ws_bridge_auth_reject_and_accept() {
        let engine = DownloadEngine::new();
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
}
