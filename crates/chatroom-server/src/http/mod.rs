mod agents_and_inspector;
mod models_and_rooms;
mod processes_internal_schedules;

use agents_and_inspector::*;
use models_and_rooms::*;
use processes_internal_schedules::*;

use crate::coordinator::RoomCoordinator;
use crate::extensions::{ChatExtensionHost, ChatPrincipal, ExtensionManifestResponse};
use crate::manager::recruit_agents_via_manager;
use crate::schedule::*;
use crate::types::*;
use axum::{
    body::Bytes,
    extract::{ws::WebSocketUpgrade, Path, Query, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{
        sse::{Event as SseEvent, KeepAlive, Sse},
        Html, IntoResponse, Response,
    },
    routing::{any, delete, get, patch, post},
    Json, Router,
};
use futures::stream::Stream;
use ragents_protocol::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::HashMap,
    convert::Infallible,
    net::SocketAddr,
    sync::{Arc, OnceLock},
};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tower_http::compression::{
    predicate::{DefaultPredicate, NotForContentType, Predicate},
    CompressionLayer,
};

pub(super) const WEB_INDEX_HTML: &str = include_str!("../../../../web/dist/index.html");
pub(super) const AUTH_COOKIE_NAME: &str = "ragents_chat_token";

#[derive(Clone)]
pub struct ChatServerState {
    pub coordinator: RoomCoordinator,
    pub auth_token: Option<Arc<String>>,
    pub extensions: ChatExtensionHost,
}

impl ChatServerState {
    pub fn new(coordinator: RoomCoordinator, auth_token: Option<String>) -> Self {
        let extensions = ChatExtensionHost::new(coordinator.clone(), auth_token.clone());
        Self {
            coordinator,
            auth_token: auth_token.map(Arc::new),
            extensions,
        }
    }
}

pub fn build_chat_router(state: ChatServerState) -> Router {
    Router::new()
        .route("/", get(handle_index_html))
        .route("/api/v1/auth/status", get(handle_auth_status))
        .route("/api/v1/auth/login", post(handle_auth_login))
        .route("/api/v1/auth/logout", post(handle_auth_logout))
        .route(
            "/api/v1/extensions/manifest",
            get(handle_extensions_manifest),
        )
        .route(
            "/api/v1/ext/{plugin_id}/{*subpath}",
            any(handle_extension_gateway).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/api/v1/settings/manager",
            get(handle_get_manager_settings).put(handle_update_manager_settings),
        )
        .route("/api/v1/models", get(handle_list_models))
        .route("/api/v1/models/refresh", post(handle_refresh_models))
        .route("/api/v1/nodes/{node_id}", delete(handle_delete_node))
        .route(
            "/api/v1/rooms",
            get(handle_list_rooms).post(handle_create_room),
        )
        .route(
            "/api/v1/rooms/{room_id}",
            get(handle_get_room)
                .patch(handle_patch_room)
                .delete(handle_delete_room),
        )
        .route(
            "/api/v1/rooms/{room_id}/prompts",
            post(handle_mutate_room_prompts),
        )
        .route(
            "/api/v1/rooms/{room_id}/pending-pool",
            get(handle_get_room_pending_pool),
        )
        .route(
            "/api/v1/rooms/{room_id}/pending-pool/{msg_seq}/withdraw",
            post(handle_withdraw_room_pending_message),
        )
        .route(
            "/api/v1/rooms/{room_id}/messages",
            get(handle_list_room_messages_page).post(handle_post_message),
        )
        .route(
            "/api/v1/rooms/{room_id}/resume-relay",
            post(handle_resume_relay),
        )
        .route("/api/v1/rooms/{room_id}/stream", get(handle_room_stream))
        .route("/api/v1/events/stream", get(handle_global_stream))
        .route("/api/v1/rooms/{room_id}/agents", post(handle_create_agent))
        .route(
            "/api/v1/rooms/{room_id}/agents/attach",
            post(handle_attach_existing_agent),
        )
        .route(
            "/api/v1/rooms/{room_id}/recruit",
            post(handle_recruit_agent),
        )
        .route(
            "/api/v1/rooms/{room_id}/agents/{agent_id}",
            patch(handle_patch_agent).delete(handle_remove_agent),
        )
        .route("/api/v1/agents", get(handle_list_global_agents))
        .route(
            "/api/v1/agents/{agent_id}",
            get(handle_get_global_agent).patch(handle_patch_global_agent),
        )
        .route(
            "/api/v1/agents/{agent_id}/release-lock",
            post(handle_release_agent_lock),
        )
        .route(
            "/api/v1/agents/{agent_id}/private-room",
            post(handle_create_private_room),
        )
        .route(
            "/api/v1/agents/{agent_id}/inspector",
            get(handle_get_inspector),
        )
        .route(
            "/api/v1/agents/{agent_id}/inspector/stream",
            get(handle_inspector_stream),
        )
        .route(
            "/api/v1/agents/{agent_id}/approve",
            post(handle_approve_permission),
        )
        .route(
            "/api/v1/agents/{agent_id}/permissions/revoke",
            post(handle_revoke_agent_permission),
        )
        .route(
            "/api/v1/agents/{agent_id}/cancel",
            post(handle_cancel_agent_activation),
        )
        .route(
            "/api/v1/agents/{agent_id}/retry",
            post(handle_retry_agent_activation),
        )
        .route(
            "/api/v1/agents/{agent_id}/queues",
            get(handle_get_agent_queues),
        )
        .route(
            "/api/v1/agents/{agent_id}/processes",
            get(handle_get_agent_processes),
        )
        .route(
            "/api/v1/agents/{agent_id}/processes/{process_id}/stop",
            post(handle_stop_agent_process),
        )
        .route(
            "/api/v1/agents/{agent_id}/queue/{queue_id}/withdraw",
            post(handle_withdraw_queued_message),
        )
        .route(
            "/api/v1/agents/{agent_id}/schedules",
            get(handle_list_agent_schedules),
        )
        .route(
            "/api/v1/agents/{agent_id}/schedules/{schedule_id}",
            patch(handle_patch_agent_schedule).delete(handle_delete_agent_schedule),
        )
        .route(
            "/api/v1/agents/{agent_id}/schedules/{schedule_id}/run",
            post(handle_run_agent_schedule_now),
        )
        .route(
            "/api/v1/internal/agent-speak",
            post(handle_internal_agent_speak),
        )
        .route(
            "/api/v1/internal/agent-schedule",
            post(handle_internal_agent_schedule),
        )
        .route(
            "/api/v1/internal/room-prompt",
            post(handle_internal_room_prompt),
        )
        .route(
            "/api/v1/internal/enter-room",
            post(handle_internal_enter_room),
        )
        .route(
            "/api/v1/internal/search-messages",
            post(handle_internal_search_messages),
        )
        .route(
            "/api/v1/internal/room-context",
            post(handle_internal_room_context),
        )
        .route(
            "/api/v1/internal/manager/add-agent",
            post(handle_internal_manager_add_agent),
        )
        .route(
            "/api/v1/internal/manager/remove-agent",
            post(handle_internal_manager_remove_agent),
        )
        .route(
            "/api/v1/internal/manager/room-info",
            post(handle_internal_manager_room_info),
        )
        .with_state(state)
        .layer(
            CompressionLayer::new().compress_when(
                DefaultPredicate::new()
                    .and(NotForContentType::new("text/event-stream"))
                    .and(NotForContentType::IMAGES),
            ),
        )
}

pub async fn serve_chat_tcp(
    listener: TcpListener,
    state: ChatServerState,
    cancel: CancellationToken,
) -> anyhow::Result<SocketAddr> {
    let addr = listener.local_addr()?;
    state.coordinator.spawn_background_watcher(cancel.clone());
    let app = build_chat_router(state);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                cancel.cancelled().await;
            })
            .await;
    });
    Ok(addr)
}

pub(super) fn verify_user_auth(
    state: &ChatServerState,
    headers: &HeaderMap,
) -> Result<ChatPrincipal, ChatApiError> {
    let cand = extract_bearer_or_cookie_token(headers);
    if let Some(principal) = state.extensions.authenticate_token(cand.as_deref()) {
        return Ok(principal);
    }

    Err(ChatApiError::Http(
        StatusCode::UNAUTHORIZED,
        "Unauthorized: valid access token required".to_string(),
    ))
}

pub(super) fn verify_room_access(
    state: &ChatServerState,
    principal: &ChatPrincipal,
    room_id: &str,
) -> Result<Room, ChatApiError> {
    let room = state
        .coordinator
        .store
        .get_room(room_id)?
        .ok_or_else(|| ChatApiError::Http(StatusCode::NOT_FOUND, "room not found".into()))?;
    let agents = state.coordinator.store.list_room_agents(room_id)?;
    if !principal.can_access_room(&room, &agents) {
        return Err(ChatApiError::Http(
            StatusCode::FORBIDDEN,
            "Forbidden: 当前用户无权访问该聊天室绑定的节点或工作区目录".into(),
        ));
    }
    Ok(room)
}

pub(super) fn verify_agent_access(
    state: &ChatServerState,
    principal: &ChatPrincipal,
    agent_id: &str,
) -> Result<RoomAgent, ChatApiError> {
    let agent = state
        .coordinator
        .store
        .get_agent(agent_id)?
        .ok_or_else(|| ChatApiError::Http(StatusCode::NOT_FOUND, "agent not found".into()))?;
    if principal.is_admin {
        return Ok(agent);
    }
    if agent.is_manager() {
        let rid = agent.scope_room_id.as_deref().unwrap_or(&agent.room_id);
        verify_room_access(state, principal, rid)?;
        return Ok(agent);
    }
    let memberships = state.coordinator.store.list_agent_memberships(agent_id)?;
    let joined_rooms: Vec<Room> = memberships.into_iter().map(|(_, r)| r).collect();
    if !principal.can_access_agent(&joined_rooms) {
        return Err(ChatApiError::Http(
            StatusCode::FORBIDDEN,
            "Forbidden: 当前用户无权访问该智能体关联的节点或工作区目录".into(),
        ));
    }
    Ok(agent)
}

pub(super) fn extract_bearer_token(headers: &HeaderMap) -> Option<String> {
    if let Some(auth_val) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let trimmed = auth_val.trim();
        if let Some(rest) = trimmed
            .strip_prefix("Bearer ")
            .or_else(|| trimmed.strip_prefix("bearer "))
        {
            let tok = rest.trim();
            if !tok.is_empty() {
                return Some(tok.to_string());
            }
        }
    }
    None
}

pub(super) fn extract_cookie_token(headers: &HeaderMap) -> Option<String> {
    for cookie_hdr in headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
    {
        for part in cookie_hdr.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k.trim() == AUTH_COOKIE_NAME && !v.trim().is_empty() {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

pub(super) fn extract_bearer_or_cookie_token(headers: &HeaderMap) -> Option<String> {
    extract_bearer_token(headers).or_else(|| extract_cookie_token(headers))
}

fn web_index_etag() -> &'static HeaderValue {
    static ETAG: OnceLock<HeaderValue> = OnceLock::new();
    ETAG.get_or_init(|| {
        let mut h: u64 = 0xcbf29ce484222325;
        for &b in WEB_INDEX_HTML.as_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        HeaderValue::from_str(&format!("\"{h:016x}-{}\"", WEB_INDEX_HTML.len()))
            .expect("valid etag header value")
    })
}

async fn handle_index_html(headers: HeaderMap) -> Response {
    let etag = web_index_etag();
    if let Some(inm) = headers.get(header::IF_NONE_MATCH) {
        if let Ok(inm_str) = inm.to_str() {
            let etag_str = etag.to_str().unwrap_or("");
            if inm_str
                .split(',')
                .any(|tag| tag.trim().trim_start_matches("W/") == etag_str)
            {
                return (
                    StatusCode::NOT_MODIFIED,
                    [
                        (header::ETAG, etag.clone()),
                        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
                    ],
                )
                    .into_response();
            }
        }
    }
    (
        StatusCode::OK,
        [
            (header::ETAG, etag.clone()),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        Html(WEB_INDEX_HTML),
    )
        .into_response()
}

#[derive(Deserialize)]
struct LoginRequest {
    token: String,
}

async fn handle_auth_status(State(state): State<ChatServerState>, headers: HeaderMap) -> Response {
    let required = state.extensions.auth_required;
    let principal = verify_user_auth(&state, &headers).ok();
    let authenticated = principal.is_some();
    let manifest = state.extensions.manifest();
    let body = Json(json!({
        "auth_required": required,
        "authenticated": authenticated,
        "principal": principal,
        "manifest": manifest,
    }));
    if authenticated {
        if let Some(tok) = extract_bearer_or_cookie_token(&headers) {
            let cookie = format!(
                "{}={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000",
                AUTH_COOKIE_NAME, tok
            );
            return ([(header::SET_COOKIE, cookie)], body).into_response();
        }
    }
    body.into_response()
}

async fn handle_auth_login(
    State(state): State<ChatServerState>,
    Json(req): Json<LoginRequest>,
) -> Result<Response, ChatApiError> {
    let trimmed = req.token.trim();
    let principal = if state.extensions.auth_required {
        state
            .extensions
            .token_acl
            .authenticate_token(trimmed)
            .ok_or_else(|| {
                ChatApiError::Http(StatusCode::UNAUTHORIZED, "访问密钥无效".to_string())
            })?
    } else {
        state
            .extensions
            .token_acl
            .authenticate_token(trimmed)
            .unwrap_or_else(ChatPrincipal::anonymous_admin)
    };
    let cookie = format!(
        "{}={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000",
        AUTH_COOKIE_NAME, trimmed
    );
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(json!({
            "ok": true,
            "authenticated": true,
            "principal": principal,
        })),
    )
        .into_response())
}

async fn handle_auth_logout() -> Response {
    let clear_cookie = format!(
        "{}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0",
        AUTH_COOKIE_NAME
    );
    (
        [(header::SET_COOKIE, clear_cookie)],
        Json(json!({ "ok": true })),
    )
        .into_response()
}

async fn handle_extensions_manifest(
    State(state): State<ChatServerState>,
) -> Json<ExtensionManifestResponse> {
    Json(state.extensions.manifest())
}

async fn handle_extension_gateway(
    State(state): State<ChatServerState>,
    Path((plugin_id, subpath)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
    req: axum::extract::Request,
) -> Result<Response, ChatApiError> {
    use axum::extract::FromRequestParts;
    let (mut parts, body) = req.into_parts();
    let method = parts.method.clone();
    let headers = parts.headers.clone();
    let principal = verify_user_auth(&state, &headers).ok();
    if method == Method::GET
        && headers
            .get(header::UPGRADE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
    {
        let ws_upgrade = WebSocketUpgrade::from_request_parts(&mut parts, &state)
            .await
            .map_err(|rej| ChatApiError::Http(StatusCode::BAD_REQUEST, rej.to_string()))?;
        return state
            .extensions
            .dispatch_ws(
                &plugin_id,
                &subpath,
                &query,
                &headers,
                principal.as_ref(),
                ws_upgrade,
            )
            .await
            .map_err(|(code, msg)| ChatApiError::Http(code, msg));
    }

    let mut resp = state
        .extensions
        .dispatch_http(
            &plugin_id,
            method,
            &subpath,
            &query,
            &headers,
            principal.as_ref(),
            body,
        )
        .await
        .map_err(|(code, msg)| ChatApiError::Http(code, msg))?;

    if principal.is_some() {
        if let Some(bearer_tok) = extract_bearer_token(&headers) {
            if extract_cookie_token(&headers).as_deref() != Some(bearer_tok.as_str()) {
                let cookie = format!(
                    "{}={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000",
                    AUTH_COOKIE_NAME, bearer_tok
                );
                if let Ok(val) = header::HeaderValue::from_str(&cookie) {
                    resp.headers_mut().append(header::SET_COOKIE, val);
                }
            }
        }
    }

    Ok(resp)
}

pub enum ChatApiError {
    Store(crate::store::ChatStoreError),
    Http(StatusCode, String),
}

impl From<crate::store::ChatStoreError> for ChatApiError {
    fn from(v: crate::store::ChatStoreError) -> Self {
        Self::Store(v)
    }
}

impl From<ragents_client::ClientError> for ChatApiError {
    fn from(v: ragents_client::ClientError) -> Self {
        match v {
            ragents_client::ClientError::Api { status, message } => Self::Http(
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
                message,
            ),
            other => Self::Http(StatusCode::BAD_GATEWAY, other.to_string()),
        }
    }
}

impl IntoResponse for ChatApiError {
    fn into_response(self) -> Response {
        match self {
            Self::Store(err) => {
                let status = match &err {
                    crate::store::ChatStoreError::NotFound(_) => StatusCode::NOT_FOUND,
                    crate::store::ChatStoreError::Conflict(_) => StatusCode::CONFLICT,
                    crate::store::ChatStoreError::InvalidInput(_) => StatusCode::BAD_REQUEST,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                };
                (status, Json(json!({ "error": err.to_string() }))).into_response()
            }
            Self::Http(status, msg) => (status, Json(json!({ "error": msg }))).into_response(),
        }
    }
}
