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

const BROWSER_BRIDGE_UI_JS: &str = include_str!("browser_bridge_ui.js");
const PAIRING_TTL_SECS: i64 = 300;
const DEFAULT_CMD_TIMEOUT_MS: u64 = 30_000;
const MAX_CMD_TIMEOUT_MS: u64 = 120_000;

static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct PairingTicket {
    user_id: String,
    username: String,
    display_name: String,
    room_id: Option<String>,
    expires_at_unix: i64,
}

#[derive(Debug, Clone)]
struct ConnectedClient {
    conn_id: u64,
    browser_id: String,
    device_name: String,
    engine_mode: String,
    paused: bool,
    active_tab: Option<Value>,
    tabs: Vec<Value>,
    last_seen_at: String,
    tx: mpsc::UnboundedSender<String>,
}

#[derive(Debug, Clone)]
struct BrowserCommandReply {
    ok: bool,
    result: Value,
    error: Option<String>,
    target_url: Option<String>,
}

struct PendingCommand {
    browser_id: String,
    conn_id: u64,
    tx: oneshot::Sender<BrowserCommandReply>,
}

pub struct BrowserBridgeExtension {
    coordinator: RoomCoordinator,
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

    fn notify_room(&self, room_id: &str, reason: &str) {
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

    pub async fn handle_http(
        self: &Arc<Self>,
        method: Method,
        subpath: &str,
        query: &HashMap<String, String>,
        headers: &HeaderMap,
        principal: Option<&ChatPrincipal>,
        body: Bytes,
    ) -> Result<Response, (StatusCode, String)> {
        let sub = subpath.trim_start_matches('/');
        let parts: Vec<&str> = sub.split('/').filter(|s| !s.is_empty()).collect();

        match (method, parts.as_slice()) {
            (Method::GET, ["ui.js"]) => Ok((
                [(
                    header::CONTENT_TYPE,
                    "application/javascript; charset=utf-8",
                )],
                BROWSER_BRIDGE_UI_JS,
            )
                .into_response()),

            (Method::POST, ["pairing-codes"]) => {
                let p = principal.ok_or((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()))?;
                let req: CreatePairingCodeRequest = if body.is_empty() {
                    CreatePairingCodeRequest::default()
                } else {
                    serde_json::from_slice(&body)
                        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid json: {e}")))?
                };
                if let Some(ref rid) = req.room_id {
                    self.verify_room_access(Some(p), rid)?;
                }
                let code = generate_pairing_code();
                let code_norm = normalize_pairing_code(&code);
                let now_unix = Utc::now().timestamp();
                let ticket = PairingTicket {
                    user_id: p.user_id.clone(),
                    username: p.username.clone(),
                    display_name: p.display_name.clone(),
                    room_id: req.room_id.clone(),
                    expires_at_unix: now_unix + PAIRING_TTL_SECS,
                };
                {
                    let mut guard = self.pairing_codes.lock().unwrap();
                    guard.retain(|_, v| v.expires_at_unix > now_unix);
                    guard.insert(code_norm, ticket);
                }
                Ok(Json(json!({
                    "ok": true,
                    "code": code,
                    "expires_in_secs": PAIRING_TTL_SECS,
                    "room_id": req.room_id,
                    "ws_path": "/api/v1/ext/browser_bridge/client/ws",
                }))
                .into_response())
            }

            (Method::POST, ["client", "pair"]) => {
                let req: ClientPairRequest = serde_json::from_slice(&body)
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid json: {e}")))?;
                let code_norm = normalize_pairing_code(&req.code);
                if code_norm.is_empty() {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        "pairing code is required".to_string(),
                    ));
                }
                let now_unix = Utc::now().timestamp();
                let ticket = {
                    let mut guard = self.pairing_codes.lock().unwrap();
                    guard.retain(|_, v| v.expires_at_unix > now_unix);
                    guard.remove(&code_norm)
                }
                .ok_or((
                    StatusCode::UNAUTHORIZED,
                    "配对码无效或已过期，请在 Web UI 重新生成".to_string(),
                ))?;

                let browser_id = format!("brw_{}", Uuid::new_v4().simple());
                let device_token =
                    format!("rbt_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
                let token_hash = sha256_hex(&device_token);
                let now_str = Utc::now().to_rfc3339();
                let device_name = req
                    .device_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Chrome Browser")
                    .to_string();
                let driver_type = req
                    .driver_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("chrome_extension")
                    .to_string();

                let record = BrowserDeviceRecord {
                    browser_id: browser_id.clone(),
                    user_id: ticket.user_id.clone(),
                    device_name: device_name.clone(),
                    driver_type,
                    token_hash,
                    capabilities: req.capabilities.unwrap_or_else(|| json!({})),
                    created_at: now_str.clone(),
                    last_seen_at: now_str,
                };
                self.coordinator
                    .store
                    .insert_browser_device(&record)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

                if let Some(ref rid) = ticket.room_id {
                    if self
                        .coordinator
                        .store
                        .get_room(rid)
                        .ok()
                        .flatten()
                        .is_some()
                    {
                        let _ = self.coordinator.store.upsert_room_browser_binding(
                            rid,
                            &ticket.user_id,
                            &browser_id,
                            "active",
                            &[],
                        );
                        self.notify_room(rid, "device_paired");
                        self.coordinator.sync_room_browser_context(rid).await;
                    }
                }

                Ok(Json(json!({
                    "ok": true,
                    "browser_id": browser_id,
                    "device_token": device_token,
                    "device_name": device_name,
                    "user_id": ticket.user_id,
                    "username": ticket.username,
                    "display_name": ticket.display_name,
                    "room_id": ticket.room_id,
                }))
                .into_response())
            }

            (Method::GET, ["devices"]) => {
                let p = principal.ok_or((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()))?;
                let devices = self
                    .coordinator
                    .store
                    .list_user_browser_devices(&p.user_id)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                let views: Vec<Value> = devices
                    .into_iter()
                    .map(|d| self.hydrate_device_view(&d))
                    .collect();
                Ok(Json(json!({ "ok": true, "devices": views })).into_response())
            }

            (Method::DELETE, ["devices", browser_id]) => {
                let p = principal.ok_or((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()))?;
                let dev = self
                    .coordinator
                    .store
                    .get_browser_device(browser_id)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
                    .ok_or((
                        StatusCode::NOT_FOUND,
                        "browser device not found".to_string(),
                    ))?;
                if dev.user_id != p.user_id && !p.is_admin {
                    return Err((
                        StatusCode::FORBIDDEN,
                        "Forbidden: 无权删除其他用户的浏览器设备".to_string(),
                    ));
                }
                let affected_rooms = self
                    .coordinator
                    .store
                    .delete_browser_device(browser_id)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                if let Some(prev) = self.connected.lock().unwrap().remove(*browser_id) {
                    drop(prev.tx);
                }
                for rid in &affected_rooms {
                    self.notify_room(rid, "device_deleted");
                    self.coordinator.sync_room_browser_context(rid).await;
                }
                Ok(Json(json!({ "ok": true, "deleted": browser_id })).into_response())
            }

            (Method::GET, ["rooms", room_id, "state"]) => {
                let p = self.verify_room_access(principal, room_id)?;
                let state = self.build_room_state_json(&p, room_id)?;
                Ok(Json(state).into_response())
            }

            (Method::GET, ["rooms", room_id, "events"]) => {
                let _p = self.verify_room_access(principal, room_id)?;
                let mut rx = self.room_sender(room_id).subscribe();
                let (out_tx, out_rx) = mpsc::unbounded_channel::<Result<SseEvent, Infallible>>();
                let rid = room_id.to_string();
                tokio::spawn(async move {
                    if out_tx
                        .send(Ok(SseEvent::default()
                            .event("ready")
                            .data(json!({ "room_id": rid }).to_string())))
                        .is_err()
                    {
                        return;
                    }
                    loop {
                        match rx.recv().await {
                            Ok(payload) => {
                                if out_tx
                                    .send(Ok(SseEvent::default()
                                        .event("state_changed")
                                        .data(payload)))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                if out_tx
                                    .send(Ok(SseEvent::default().event("state_changed").data("{}")))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                let stream = futures::stream::unfold(out_rx, |mut r| async move {
                    r.recv().await.map(|item| (item, r))
                });
                Ok(Sse::new(stream)
                    .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
                    .into_response())
            }

            (Method::PUT, ["rooms", room_id, "binding"]) => {
                let p = self.verify_room_access(principal, room_id)?;
                let req: UpsertRoomBindingRequest = serde_json::from_slice(&body)
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid json: {e}")))?;
                let dev = self
                    .coordinator
                    .store
                    .get_browser_device(&req.browser_id)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
                    .ok_or((
                        StatusCode::NOT_FOUND,
                        format!("browser device '{}' not found", req.browser_id),
                    ))?;
                if dev.user_id != p.user_id {
                    return Err((
                        StatusCode::FORBIDDEN,
                        "Forbidden: 只能将您自己的浏览器设备挂载到房间".to_string(),
                    ));
                }
                let mode = match req.mode.as_deref().unwrap_or("active").trim() {
                    "active" => "active",
                    "paused" => "paused",
                    other => {
                        return Err((
                            StatusCode::BAD_REQUEST,
                            format!("invalid mode '{other}', expected 'active' or 'paused'"),
                        ))
                    }
                };
                let allowed_agent_ids = req.allowed_agent_ids.unwrap_or_default();
                self.coordinator
                    .store
                    .upsert_room_browser_binding(
                        room_id,
                        &p.user_id,
                        &req.browser_id,
                        mode,
                        &allowed_agent_ids,
                    )
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                self.notify_room(room_id, "binding_updated");
                self.coordinator.sync_room_browser_context(room_id).await;
                let state = self.build_room_state_json(&p, room_id)?;
                Ok(Json(state).into_response())
            }

            (Method::DELETE, ["rooms", room_id, "binding"]) => {
                let p = self.verify_room_access(principal, room_id)?;
                let owner_uid = if p.is_admin {
                    query
                        .get("owner_user_id")
                        .map(String::as_str)
                        .unwrap_or(&p.user_id)
                } else {
                    &p.user_id
                };
                self.coordinator
                    .store
                    .delete_room_browser_binding(room_id, owner_uid)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                self.notify_room(room_id, "binding_deleted");
                self.coordinator.sync_room_browser_context(room_id).await;
                let state = self.build_room_state_json(&p, room_id)?;
                Ok(Json(state).into_response())
            }

            (Method::POST, ["agent", "exec"]) => {
                let bearer = extract_bearer_token(headers).ok_or((
                    StatusCode::UNAUTHORIZED,
                    "Missing agent Authorization Bearer token".to_string(),
                ))?;
                let req: AgentBrowserExecRequest = serde_json::from_slice(&body)
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid json: {e}")))?;
                self.handle_agent_exec(&bearer, req).await
            }

            _ => Err((
                StatusCode::NOT_FOUND,
                format!("browser_bridge endpoint '/{sub}' not found"),
            )),
        }
    }

    async fn handle_agent_exec(
        &self,
        bearer_token: &str,
        req: AgentBrowserExecRequest,
    ) -> Result<Response, (StatusCode, String)> {
        let agent = self
            .coordinator
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or((
                StatusCode::NOT_FOUND,
                format!("agent '{}' not found", req.agent_id),
            ))?;

        if !constant_time_eq(bearer_token, &agent.agent_secret_token) {
            return Err((
                StatusCode::UNAUTHORIZED,
                "Invalid agent_secret_token".to_string(),
            ));
        }

        let agent_room = if agent.is_manager() {
            agent.scope_room_id.as_deref()
        } else {
            agent.active_room_id.as_deref()
        };
        if agent_room != Some(req.room_id.as_str()) {
            return Err((
                StatusCode::FORBIDDEN,
                format!(
                    "agent '{}' is not active in room '{}'",
                    req.agent_id, req.room_id
                ),
            ));
        }

        let bindings = self
            .coordinator
            .store
            .list_room_browser_bindings(&req.room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        if req.action == "status" {
            let hydrated: Vec<Value> = bindings
                .iter()
                .map(|b| self.hydrate_binding_view(b, None, &req.agent_id))
                .collect();
            return Ok(Json(json!({
                "ok": true,
                "room_id": req.room_id,
                "browsers": hydrated,
            }))
            .into_response());
        }

        let target_binding = self.resolve_target_binding(&bindings, &req)?;
        let client_snapshot = {
            let guard = self.connected.lock().unwrap();
            guard.get(&target_binding.browser_id).cloned()
        };
        let Some(client) = client_snapshot else {
            return Ok(Json(json!({
                "ok": false,
                "browser_id": target_binding.browser_id,
                "device_name": target_binding.device_name,
                "error": format!(
                    "浏览器 '{}' ({}) 当前离线。请提醒用户在 Chrome 中打开扩展并确认已连接。",
                    target_binding.device_name, target_binding.browser_id
                ),
            }))
            .into_response());
        };

        if client.paused {
            return Ok(Json(json!({
                "ok": false,
                "browser_id": target_binding.browser_id,
                "device_name": target_binding.device_name,
                "error": "BrowserPausedByUser: 用户已在 Chrome 扩展中暂停 AI 浏览器接管。",
            }))
            .into_response());
        }

        let cmd_id = format!("cmd_{}", Uuid::new_v4().simple());
        let timeout_ms = req
            .timeout_ms
            .unwrap_or(DEFAULT_CMD_TIMEOUT_MS)
            .clamp(1_000, MAX_CMD_TIMEOUT_MS);

        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending_cmds.lock().unwrap();
            pending.insert(
                cmd_id.clone(),
                PendingCommand {
                    browser_id: client.browser_id.clone(),
                    conn_id: client.conn_id,
                    tx,
                },
            );
        }

        let outbound = json!({
            "type": "exec_command",
            "cmd_id": cmd_id,
            "room_id": req.room_id,
            "agent_id": agent.agent_id,
            "agent_name": agent.name,
            "action": req.action,
            "params": req.params,
            "timeout_ms": timeout_ms,
        })
        .to_string();

        if client.tx.send(outbound).is_err() {
            self.pending_cmds.lock().unwrap().remove(&cmd_id);
            return Ok(Json(json!({
                "ok": false,
                "browser_id": target_binding.browser_id,
                "device_name": target_binding.device_name,
                "error": "Failed to dispatch command to browser WebSocket",
            }))
            .into_response());
        }

        let started = Instant::now();
        let reply = match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => BrowserCommandReply {
                ok: false,
                result: Value::Null,
                error: Some("Browser command channel closed unexpectedly".to_string()),
                target_url: None,
            },
            Err(_) => {
                self.pending_cmds.lock().unwrap().remove(&cmd_id);
                let _ = client.tx.send(
                    json!({
                        "type": "cancel_command",
                        "cmd_id": cmd_id,
                        "reason": "timeout",
                    })
                    .to_string(),
                );
                BrowserCommandReply {
                    ok: false,
                    result: Value::Null,
                    error: Some(format!(
                        "Browser command '{}' timed out after {timeout_ms}ms",
                        req.action
                    )),
                    target_url: None,
                }
            }
        };

        let duration_ms = started.elapsed().as_millis() as u64;
        let inferred_url = reply
            .target_url
            .clone()
            .or_else(|| {
                req.params
                    .get("url")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .or_else(|| {
                client
                    .active_tab
                    .as_ref()
                    .and_then(|t| t.get("url"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            });
        let summary = if reply.ok {
            format_audit_summary(&req.action, &req.params, &reply.result)
        } else {
            reply
                .error
                .clone()
                .unwrap_or_else(|| format!("{} failed", req.action))
        };

        let _ = self
            .coordinator
            .store
            .insert_browser_audit_log(&NewBrowserAuditLog {
                room_id: &req.room_id,
                browser_id: &target_binding.browser_id,
                owner_user_id: &target_binding.owner_user_id,
                agent_id: &agent.agent_id,
                agent_name: &agent.name,
                action: &req.action,
                target_url: inferred_url.as_deref(),
                summary: &summary,
                ok: reply.ok,
                duration_ms,
            });
        self.notify_room(&req.room_id, "audit_logged");

        Ok(Json(json!({
            "ok": reply.ok,
            "browser_id": target_binding.browser_id,
            "device_name": target_binding.device_name,
            "result": reply.result,
            "error": reply.error,
            "duration_ms": duration_ms,
        }))
        .into_response())
    }

    fn resolve_target_binding<'a>(
        &self,
        bindings: &'a [RoomBrowserBindingWithDevice],
        req: &AgentBrowserExecRequest,
    ) -> Result<&'a RoomBrowserBindingWithDevice, (StatusCode, String)> {
        let eligible: Vec<&RoomBrowserBindingWithDevice> = bindings
            .iter()
            .filter(|b| {
                b.mode == "active"
                    && (b.allowed_agent_ids.is_empty()
                        || b.allowed_agent_ids.iter().any(|id| id == &req.agent_id))
            })
            .collect();

        if let Some(ref wanted_id) = req
            .browser_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(found) = eligible
                .iter()
                .copied()
                .find(|b| b.browser_id == *wanted_id)
            {
                return Ok(found);
            }
            if let Some(found_any) = bindings.iter().find(|b| b.browser_id == *wanted_id) {
                return Err((
                    StatusCode::FORBIDDEN,
                    format!(
                        "浏览器 '{}' ({}) 当前处于暂停状态或未授权给本 Agent",
                        found_any.device_name, found_any.browser_id
                    ),
                ));
            }
            return Err((
                StatusCode::NOT_FOUND,
                format!(
                    "browser_id '{wanted_id}' is not bound to room '{}'",
                    req.room_id
                ),
            ));
        }

        if eligible.is_empty() {
            if bindings.is_empty() {
                return Err((
                    StatusCode::CONFLICT,
                    "当前房间尚未挂载任何用户浏览器。请提醒用户在右侧「🌐 浏览器」工作台挂载 Chrome 扩展。".to_string(),
                ));
            }
            return Err((
                StatusCode::CONFLICT,
                "当前房间挂载的浏览器处于暂停状态或未授权给本 Agent。".to_string(),
            ));
        }

        if eligible.len() == 1 {
            return Ok(eligible[0]);
        }

        let online_eligible: Vec<&RoomBrowserBindingWithDevice> = {
            let guard = self.connected.lock().unwrap();
            eligible
                .iter()
                .copied()
                .filter(|b| guard.get(&b.browser_id).is_some_and(|c| !c.paused))
                .collect()
        };

        if online_eligible.len() == 1 {
            return Ok(online_eligible[0]);
        }

        let choices: Vec<String> = eligible
            .iter()
            .map(|b| {
                format!(
                    "{} ({}, owner={})",
                    b.browser_id, b.device_name, b.owner_display_name
                )
            })
            .collect();
        Err((
            StatusCode::CONFLICT,
            format!(
                "当前房间有多个已挂载浏览器，请在参数中传入 `browser_id` 指定目标：[{}]",
                choices.join("; ")
            ),
        ))
    }

    fn hydrate_device_view(&self, d: &BrowserDeviceRecord) -> Value {
        let live = self.connected.lock().unwrap().get(&d.browser_id).cloned();
        let bound_rooms = self
            .coordinator
            .store
            .list_rooms_bound_to_browser(&d.browser_id)
            .unwrap_or_default();
        json!({
            "browser_id": d.browser_id,
            "user_id": d.user_id,
            "device_name": live.as_ref().map(|c| c.device_name.as_str()).unwrap_or(&d.device_name),
            "driver_type": d.driver_type,
            "online": live.is_some(),
            "paused": live.as_ref().map(|c| c.paused).unwrap_or(false),
            "engine_mode": live.as_ref().map(|c| c.engine_mode.as_str()).unwrap_or("dom"),
            "active_tab": live.as_ref().and_then(|c| c.active_tab.clone()),
            "tabs_count": live.as_ref().map(|c| c.tabs.len()).unwrap_or(0),
            "bound_rooms": bound_rooms,
            "created_at": d.created_at,
            "last_seen_at": live.as_ref().map(|c| c.last_seen_at.as_str()).unwrap_or(&d.last_seen_at),
        })
    }

    fn hydrate_binding_view(
        &self,
        b: &RoomBrowserBindingWithDevice,
        viewer_user_id: Option<&str>,
        agent_id_filter: &str,
    ) -> Value {
        let live = self.connected.lock().unwrap().get(&b.browser_id).cloned();
        let allowed_for_agent = agent_id_filter.is_empty()
            || b.allowed_agent_ids.is_empty()
            || b.allowed_agent_ids.iter().any(|id| id == agent_id_filter);
        json!({
            "room_id": b.room_id,
            "browser_id": b.browser_id,
            "owner_user_id": b.owner_user_id,
            "owner_username": b.owner_username,
            "owner_display_name": b.owner_display_name,
            "is_mine": viewer_user_id.is_some_and(|u| u == b.owner_user_id),
            "device_name": live.as_ref().map(|c| c.device_name.as_str()).unwrap_or(&b.device_name),
            "driver_type": b.driver_type,
            "mode": b.mode,
            "allowed_agent_ids": b.allowed_agent_ids,
            "allowed_for_agent": allowed_for_agent,
            "online": live.is_some(),
            "paused": live.as_ref().map(|c| c.paused).unwrap_or(false),
            "engine_mode": live.as_ref().map(|c| c.engine_mode.as_str()).unwrap_or("dom"),
            "active_tab": live.as_ref().and_then(|c| c.active_tab.clone()),
            "tabs": live.as_ref().map(|c| c.tabs.clone()).unwrap_or_default(),
            "tabs_count": live.as_ref().map(|c| c.tabs.len()).unwrap_or(0),
            "updated_at": b.updated_at,
        })
    }

    fn build_room_state_json(
        &self,
        principal: &ChatPrincipal,
        room_id: &str,
    ) -> Result<Value, (StatusCode, String)> {
        let my_devices = self
            .coordinator
            .store
            .list_user_browser_devices(&principal.user_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let my_device_views: Vec<Value> = my_devices
            .iter()
            .map(|d| self.hydrate_device_view(d))
            .collect();

        let bindings = self
            .coordinator
            .store
            .list_room_browser_bindings(room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let binding_views: Vec<Value> = bindings
            .iter()
            .map(|b| self.hydrate_binding_view(b, Some(&principal.user_id), ""))
            .collect();

        let audit_logs: Vec<BrowserAuditLogRecord> = self
            .coordinator
            .store
            .list_room_browser_audit_logs(room_id, 40)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        Ok(json!({
            "ok": true,
            "room_id": room_id,
            "my_devices": my_device_views,
            "bindings": binding_views,
            "audit_logs": audit_logs,
        }))
    }
}

#[derive(Debug, Default, Deserialize)]
struct CreatePairingCodeRequest {
    room_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ClientPairRequest {
    code: String,
    device_name: Option<String>,
    driver_type: Option<String>,
    capabilities: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct UpsertRoomBindingRequest {
    browser_id: String,
    mode: Option<String>,
    allowed_agent_ids: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct AgentBrowserExecRequest {
    room_id: String,
    agent_id: String,
    action: String,
    #[serde(default)]
    params: Value,
    browser_id: Option<String>,
    timeout_ms: Option<u64>,
}

fn generate_pairing_code() -> String {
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

fn normalize_pairing_code(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn sha256_hex(input: &str) -> String {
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

fn extract_bearer_token(headers: &HeaderMap) -> Option<String> {
    let val = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    val.strip_prefix("Bearer ")
        .or_else(|| val.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn format_audit_summary(action: &str, params: &Value, result: &Value) -> String {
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
