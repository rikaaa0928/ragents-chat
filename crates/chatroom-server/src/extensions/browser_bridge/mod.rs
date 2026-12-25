mod agent_exec;
mod http_api;

use super::{ChatPrincipal, UiContribution};
use crate::coordinator::{constant_time_eq, RoomCoordinator};
use crate::store::{
    BrowserAuditLogRecord, BrowserDeviceRecord, NewBrowserAuditLog, RoomBrowserBindingWithDevice,
};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use futures::{SinkExt, StreamExt};
use rand::Rng;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot};
use uuid::Uuid;

pub(super) const BROWSER_BRIDGE_UI_JS: &str = include_str!("../browser_bridge_ui.js");
pub(super) const PAIRING_TTL_SECS: i64 = 300;
pub(super) const DEFAULT_CMD_TIMEOUT_MS: u64 = 30_000;
pub(super) const MAX_CMD_TIMEOUT_MS: u64 = 120_000;

static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub(super) struct PairingTicket {
    pub(super) user_id: String,
    pub(super) username: String,
    pub(super) display_name: String,
    pub(super) room_id: Option<String>,
    pub(super) expires_at_unix: i64,
}

#[derive(Debug, Clone)]
pub(super) struct ConnectedClient {
    pub(super) conn_id: u64,
    pub(super) browser_id: String,
    pub(super) device_name: String,
    engine_mode: String,
    paused: bool,
    active_tab: Option<Value>,
    tabs: Vec<Value>,
    last_seen_at: String,
    pub(super) tx: mpsc::UnboundedSender<String>,
}

#[derive(Debug, Clone)]
pub(super) struct BrowserCommandReply {
    pub(super) ok: bool,
    pub(super) result: Value,
    pub(super) error: Option<String>,
    pub(super) target_url: Option<String>,
}

pub(super) struct PendingCommand {
    pub(super) browser_id: String,
    pub(super) conn_id: u64,
    pub(super) tx: oneshot::Sender<BrowserCommandReply>,
}

pub struct BrowserBridgeExtension {
    pub(super) coordinator: RoomCoordinator,
    pairing_codes: Mutex<HashMap<String, PairingTicket>>,
    connected: Mutex<HashMap<String, ConnectedClient>>,
    pending_cmds: Mutex<HashMap<String, PendingCommand>>,
    room_events: Mutex<HashMap<String, broadcast::Sender<String>>>,
}

impl BrowserBridgeExtension {
    pub fn new(coordinator: RoomCoordinator) -> Self {
        Self {
            coordinator,
            pairing_codes: Mutex::new(HashMap::new()),
            connected: Mutex::new(HashMap::new()),
            pending_cmds: Mutex::new(HashMap::new()),
            room_events: Mutex::new(HashMap::new()),
        }
    }

    pub fn ui_contributions(&self) -> Vec<UiContribution> {
        vec![UiContribution {
            plugin_id: "browser_bridge".to_string(),
            id: "browser_bridge.panel".to_string(),
            slot: "room.right_column".to_string(),
            title: "浏览器".to_string(),
            icon: "Globe".to_string(),
            require_admin: false,
            entry_url: "/api/v1/ext/browser_bridge/ui.js".to_string(),
        }]
    }

    fn room_sender(&self, room_id: &str) -> broadcast::Sender<String> {
        let mut guard = self.room_events.lock().unwrap();
        guard
            .entry(room_id.to_string())
            .or_insert_with(|| broadcast::channel(64).0)
            .clone()
    }

    pub(super) fn notify_room(&self, room_id: &str, reason: &str) {
        let tx = {
            let guard = self.room_events.lock().unwrap();
            guard.get(room_id).cloned()
        };
        if let Some(tx) = tx {
            let _ = tx.send(
                json!({
                    "type": "state_changed",
                    "room_id": room_id,
                    "reason": reason,
                    "ts": Utc::now().to_rfc3339(),
                })
                .to_string(),
            );
        }
    }

    fn notify_rooms_for_browser(&self, browser_id: &str, reason: &str) {
        if let Ok(rooms) = self
            .coordinator
            .store
            .list_rooms_bound_to_browser(browser_id)
        {
            for rid in rooms {
                self.notify_room(&rid, reason);
            }
        }
    }

    fn verify_room_access(
        &self,
        principal: Option<&ChatPrincipal>,
        room_id: &str,
    ) -> Result<ChatPrincipal, (StatusCode, String)> {
        let p = principal
            .cloned()
            .ok_or((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()))?;
        let room = self
            .coordinator
            .store
            .get_room(room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or((StatusCode::NOT_FOUND, "room not found".to_string()))?;
        let agents = self
            .coordinator
            .store
            .list_room_agents(room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        if !p.can_access_room(&room, &agents) {
            return Err((
                StatusCode::FORBIDDEN,
                "Forbidden: 当前用户无权访问该聊天室".to_string(),
            ));
        }
        Ok(p)
    }

    pub async fn handle_ws(
        self: &Arc<Self>,
        subpath: &str,
        query: &HashMap<String, String>,
        headers: &HeaderMap,
        ws: WebSocketUpgrade,
    ) -> Result<Response, (StatusCode, String)> {
        let sub = subpath.trim_start_matches('/');
        if sub != "client/ws" {
            return Err((
                StatusCode::NOT_FOUND,
                format!("browser_bridge ws endpoint '/{sub}' not found"),
            ));
        }

        let token = extract_bearer_token(headers)
            .or_else(|| query.get("token").cloned())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or((
                StatusCode::UNAUTHORIZED,
                "Missing browser device token".to_string(),
            ))?;

        let tok_hash = sha256_hex(&token);
        let device = self
            .coordinator
            .store
            .get_browser_device_by_token_hash(&tok_hash)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or((
                StatusCode::UNAUTHORIZED,
                "Invalid browser device token".to_string(),
            ))?;

        let ext = Arc::clone(self);
        Ok(ws
            .max_message_size(16 * 1024 * 1024)
            .on_upgrade(move |socket| async move {
                ext.run_client_ws(socket, device).await;
            }))
    }

    async fn run_client_ws(self: Arc<Self>, socket: WebSocket, device: BrowserDeviceRecord) {
        let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
        let (mut ws_sink, mut ws_stream) = socket.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();

        let now = Utc::now().to_rfc3339();
        let client_entry = ConnectedClient {
            conn_id,
            browser_id: device.browser_id.clone(),
            device_name: device.device_name.clone(),
            engine_mode: device
                .capabilities
                .get("engine_mode")
                .and_then(|v| v.as_str())
                .unwrap_or("dom")
                .to_string(),
            paused: false,
            active_tab: None,
            tabs: Vec::new(),
            last_seen_at: now,
            tx: tx.clone(),
        };

        let old_client = {
            let mut guard = self.connected.lock().unwrap();
            guard.insert(device.browser_id.clone(), client_entry)
        };
        if let Some(prev) = old_client {
            drop(prev.tx);
        }

        let _ = self
            .coordinator
            .store
            .touch_browser_device(&device.browser_id, None, None);
        self.notify_rooms_for_browser(&device.browser_id, "device_connected");

        let welcome = json!({
            "type": "welcome",
            "browser_id": device.browser_id,
            "device_name": device.device_name,
            "conn_id": conn_id,
        })
        .to_string();
        let _ = tx.send(welcome);

        let writer_handle = tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if ws_sink.send(Message::Text(msg.into())).await.is_err() {
                    break;
                }
            }
            let _ = ws_sink.close().await;
        });

        while let Some(frame_res) = ws_stream.next().await {
            let Ok(frame) = frame_res else {
                break;
            };
            match frame {
                Message::Text(text) => {
                    self.handle_client_ws_message(&device.browser_id, conn_id, text.as_str());
                }
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) | Message::Binary(_) => {}
            }
        }

        writer_handle.abort();

        let removed = {
            let mut guard = self.connected.lock().unwrap();
            if guard
                .get(&device.browser_id)
                .is_some_and(|c| c.conn_id == conn_id)
            {
                guard.remove(&device.browser_id);
                true
            } else {
                false
            }
        };

        let orphaned_cmds = {
            let mut pending = self.pending_cmds.lock().unwrap();
            let keys: Vec<String> = pending
                .iter()
                .filter_map(|(k, v)| {
                    if v.browser_id == device.browser_id && v.conn_id == conn_id {
                        Some(k.clone())
                    } else {
                        None
                    }
                })
                .collect();
            keys.into_iter()
                .filter_map(|k| pending.remove(&k))
                .collect::<Vec<_>>()
        };
        for cmd in orphaned_cmds {
            let _ = cmd.tx.send(BrowserCommandReply {
                ok: false,
                result: Value::Null,
                error: Some("Browser extension disconnected while executing command".to_string()),
                target_url: None,
            });
        }

        if removed {
            self.notify_rooms_for_browser(&device.browser_id, "device_disconnected");
        }
    }

    fn handle_client_ws_message(&self, browser_id: &str, conn_id: u64, raw: &str) {
        let Ok(val) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let now = Utc::now().to_rfc3339();

        match msg_type {
            "ping" => {
                let ts = val
                    .get("ts")
                    .cloned()
                    .unwrap_or_else(|| json!(Utc::now().timestamp_millis()));
                let tx_opt = {
                    let mut guard = self.connected.lock().unwrap();
                    if let Some(c) = guard.get_mut(browser_id) {
                        if c.conn_id == conn_id {
                            c.last_seen_at = now;
                            Some(c.tx.clone())
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some(tx) = tx_opt {
                    let _ = tx.send(json!({ "type": "pong", "ts": ts }).to_string());
                }
            }
            "hello" | "state_update" => {
                let mut touched_name: Option<String> = None;
                let mut touched_caps: Option<Value> = None;
                {
                    let mut guard = self.connected.lock().unwrap();
                    if let Some(c) = guard.get_mut(browser_id) {
                        if c.conn_id == conn_id {
                            c.last_seen_at = now;
                            if let Some(name) = val
                                .get("device_name")
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                c.device_name = name.to_string();
                                touched_name = Some(name.to_string());
                            }
                            if let Some(mode) = val
                                .get("engine_mode")
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                c.engine_mode = mode.to_string();
                            }
                            if let Some(paused) = val.get("paused").and_then(|v| v.as_bool()) {
                                c.paused = paused;
                            }
                            if let Some(active_tab) = val.get("active_tab") {
                                if active_tab.is_null() {
                                    c.active_tab = None;
                                } else if active_tab.is_object() {
                                    c.active_tab = Some(active_tab.clone());
                                }
                            }
                            if let Some(tabs) = val.get("tabs").and_then(|v| v.as_array()) {
                                c.tabs = tabs.clone();
                            }
                            if msg_type == "hello" {
                                touched_caps = Some(json!({
                                    "engine_mode": c.engine_mode,
                                    "version": val.get("version").cloned().unwrap_or(Value::Null),
                                }));
                            }
                        }
                    }
                }
                if msg_type == "hello" {
                    let _ = self.coordinator.store.touch_browser_device(
                        browser_id,
                        touched_name.as_deref(),
                        touched_caps.as_ref(),
                    );
                }
                self.notify_rooms_for_browser(browser_id, msg_type);
            }
            "command_result" => {
                let cmd_id = val
                    .get("cmd_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if cmd_id.is_empty() {
                    return;
                }
                {
                    let mut guard = self.connected.lock().unwrap();
                    if let Some(c) = guard.get_mut(browser_id) {
                        if c.conn_id == conn_id {
                            c.last_seen_at = now;
                            if let Some(active_tab) = val.get("active_tab") {
                                if active_tab.is_object() {
                                    c.active_tab = Some(active_tab.clone());
                                }
                            }
                            if let Some(tabs) = val.get("tabs").and_then(|v| v.as_array()) {
                                c.tabs = tabs.clone();
                            }
                        }
                    }
                }

                let pending_opt = {
                    let mut pending = self.pending_cmds.lock().unwrap();
                    if pending
                        .get(&cmd_id)
                        .is_some_and(|p| p.browser_id == browser_id)
                    {
                        pending.remove(&cmd_id)
                    } else {
                        None
                    }
                };
                if let Some(pending) = pending_opt {
                    let ok = val.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                    let result = val.get("result").cloned().unwrap_or(Value::Null);
                    let error = val
                        .get("error")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    let target_url = val
                        .get("target_url")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .or_else(|| {
                            result
                                .get("url")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                        });
                    let _ = pending.tx.send(BrowserCommandReply {
                        ok,
                        result,
                        error,
                        target_url,
                    });
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct CreatePairingCodeRequest {
    pub(super) room_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ClientPairRequest {
    pub(super) code: String,
    pub(super) device_name: Option<String>,
    pub(super) driver_type: Option<String>,
    pub(super) capabilities: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct UpsertRoomBindingRequest {
    pub(super) browser_id: String,
    pub(super) mode: Option<String>,
    pub(super) allowed_agent_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AgentBrowserExecRequest {
    pub(super) room_id: String,
    pub(super) agent_id: String,
    pub(super) action: String,
    #[serde(default)]
    pub(super) params: Value,
    pub(super) browser_id: Option<String>,
    pub(super) timeout_ms: Option<u64>,
}

pub(super) fn generate_pairing_code() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let mut rng = rand::thread_rng();
    let mut chars = Vec::with_capacity(8);
    for _ in 0..8 {
        chars.push(ALPHABET[rng.gen_range(0..ALPHABET.len())] as char);
    }
    let left: String = chars[..4].iter().collect();
    let right: String = chars[4..].iter().collect();
    format!("{left}-{right}")
}

pub(super) fn normalize_pairing_code(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub(super) fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let bytes = hasher.finalize();
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub(super) fn extract_bearer_token(headers: &HeaderMap) -> Option<String> {
    let val = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    val.strip_prefix("Bearer ")
        .or_else(|| val.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

pub(super) fn format_audit_summary(action: &str, params: &Value, result: &Value) -> String {
    match action {
        "navigate" => {
            let sub = params
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("goto");
            let url = result
                .get("url")
                .or_else(|| params.get("url"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            format!("navigate({sub}) {url}")
        }
        "act" => {
            let sub = params
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("act");
            let target = params
                .get("ref")
                .or_else(|| params.get("selector"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            format!("act({sub}) {target}")
        }
        "tabs" => {
            let sub = params
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("list");
            format!("tabs({sub})")
        }
        "screenshot" => {
            let detail = params
                .get("detail")
                .and_then(|v| v.as_str())
                .unwrap_or("preview");
            let w = result.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
            let h = result.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
            format!("screenshot({detail} {w}x{h})")
        }
        "snapshot" => {
            let count = result
                .get("element_count")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            format!("snapshot({count} elements)")
        }
        other => other.to_string(),
    }
}
