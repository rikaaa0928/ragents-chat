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

const WEB_INDEX_HTML: &str = include_str!("../../../web/dist/index.html");
const AUTH_COOKIE_NAME: &str = "ragents_chat_token";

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

fn verify_user_auth(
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

fn verify_room_access(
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

fn verify_agent_access(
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

fn extract_bearer_token(headers: &HeaderMap) -> Option<String> {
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

fn extract_cookie_token(headers: &HeaderMap) -> Option<String> {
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

fn extract_bearer_or_cookie_token(headers: &HeaderMap) -> Option<String> {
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

#[derive(Serialize)]
struct ManagerSettingsWithClusterResponse {
    settings: ManagerSettings,
    cluster_nodes: Vec<Node>,
    cluster_models: ClusterModelsResponse,
}

fn filter_cluster_models_for_principal(
    mut resp: ClusterModelsResponse,
    principal: &ChatPrincipal,
) -> ClusterModelsResponse {
    if principal.is_admin {
        return resp;
    }
    resp.models.retain_mut(|m| {
        m.available_on_nodes
            .retain(|nid| principal.can_access_node(Some(nid.as_str())));
        !m.available_on_nodes.is_empty() || m.source != ClusterModelSource::NodeLocal
    });
    resp
}

async fn handle_list_models(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
) -> Result<Json<ClusterModelsResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let catalog = state.coordinator.ragents_client.list_models().await?;
    Ok(Json(filter_cluster_models_for_principal(
        catalog, &principal,
    )))
}

async fn handle_refresh_models(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
) -> Result<Json<ClusterModelsResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let catalog = state.coordinator.ragents_client.refresh_models().await?;
    Ok(Json(filter_cluster_models_for_principal(
        catalog, &principal,
    )))
}

async fn handle_delete_node(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<serde_json::Value>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    if !principal.is_admin {
        return Err(ChatApiError::Http(
            StatusCode::FORBIDDEN,
            "仅管理员 (admin) 可剔除集群节点".into(),
        ));
    }

    let nid = NodeId::new(node_id.clone());
    let node = state
        .coordinator
        .ragents_client
        .get_node(&nid)
        .await?
        .ok_or_else(|| {
            ChatApiError::Http(StatusCode::NOT_FOUND, format!("节点 '{node_id}' 不存在"))
        })?;

    if node.status.phase != NodePhase::NotReady {
        return Err(ChatApiError::Http(
            StatusCode::CONFLICT,
            format!("节点「{node_id}」当前在线，仅允许剔除处于断联 (not_ready) 状态的节点"),
        ));
    }

    let bound_rooms = state.coordinator.store.list_rooms_bound_to_node(&node_id)?;
    if !bound_rooms.is_empty() {
        let room_labels: Vec<String> = bound_rooms
            .iter()
            .map(|r| {
                if r.workspace_path.is_some() {
                    format!("「{}」(固定目录，需删除)", r.name)
                } else {
                    format!("「{}」(浮动模式，可切换节点或删除)", r.name)
                }
            })
            .collect();
        return Err(ChatApiError::Http(
            StatusCode::CONFLICT,
            format!(
                "无法剔除断联节点「{node_id}」：仍有 {} 个关联房间绑定在该节点上（{}）。请先将浮动房间迁移至其他节点或删除所有关联房间后再试。",
                bound_rooms.len(),
                room_labels.join("、")
            ),
        ));
    }

    if let Ok(settings) = state.coordinator.store.get_manager_settings() {
        if settings.default_node_id.as_deref() == Some(node_id.as_str()) {
            let _ = state
                .coordinator
                .store
                .update_manager_settings(UpdateManagerSettingsRequest {
                    manager_model: None,
                    manager_system_prompt: None,
                    default_node_id: Some(None),
                    default_workspace_root: Some(None),
                    default_agent_model: None,
                    default_reasoning_effort: None,
                    default_reasoning_summary: None,
                    default_web_search: None,
                    default_prompt_hint: None,
                    default_extensions: None,
                    idle_peek_debounce_ms: None,
                    max_agent_relay_depth: None,
                    default_agent_room_lock_secs: None,
                    default_agent_join_context_limit: None,
                    default_room_page_size: None,
                });
        }
    }

    let resp = state.coordinator.ragents_client.delete_node(&nid).await?;
    Ok(Json(resp))
}

async fn handle_get_manager_settings(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
) -> Result<Json<ManagerSettingsWithClusterResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let settings = state.coordinator.store.get_manager_settings()?;
    let (nodes_res, models_res) = tokio::join!(
        state.coordinator.ragents_client.list_nodes(),
        state.coordinator.ragents_client.list_models(),
    );
    let cluster_nodes = nodes_res
        .unwrap_or_default()
        .into_iter()
        .filter(|n| principal.can_access_node(Some(n.metadata.id.as_str())))
        .collect();
    let cluster_models = models_res
        .map(|c| filter_cluster_models_for_principal(c, &principal))
        .unwrap_or_default();
    Ok(Json(ManagerSettingsWithClusterResponse {
        settings,
        cluster_nodes,
        cluster_models,
    }))
}

async fn handle_update_manager_settings(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(patch): Json<UpdateManagerSettingsRequest>,
) -> Result<Json<ManagerSettings>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    if !principal.is_admin {
        return Err(ChatApiError::Http(
            StatusCode::FORBIDDEN,
            "仅管理员 (admin) 可修改全局 @Manager 设置".into(),
        ));
    }
    let updated = state.coordinator.store.update_manager_settings(patch)?;
    Ok(Json(updated))
}

async fn handle_list_rooms(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
) -> Result<Json<Vec<RoomSummary>>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let rooms = state.coordinator.store.list_rooms()?;
    let mut summaries = Vec::with_capacity(rooms.len());
    let mut hydrate_agents = Vec::new();
    for room in rooms {
        let raw_agents = state.coordinator.store.list_room_agents(&room.room_id)?;
        if !principal.can_access_room(&room, &raw_agents) {
            continue;
        }
        let mut agents = Vec::with_capacity(raw_agents.len());
        for a in raw_agents {
            hydrate_agents.push(a.clone());
            agents.push(state.coordinator.to_agent_public(a));
        }
        let msgs = state
            .coordinator
            .store
            .list_room_messages(&room.room_id, room.last_msg_seq.saturating_sub(1))?;
        summaries.push(RoomSummary {
            room,
            agents,
            last_message: msgs.into_iter().last(),
        });
    }
    state
        .coordinator
        .trigger_background_usage_hydration(hydrate_agents);
    Ok(Json(summaries))
}

async fn handle_create_room(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<CreateRoomRequest>,
) -> Result<(StatusCode, Json<RoomDetailResponse>), ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    if !principal.can_access_workspace(req.node_id.as_deref(), req.workspace_path.as_deref()) {
        return Err(ChatApiError::Http(
            StatusCode::FORBIDDEN,
            "当前用户无权在所选节点或工作区目录创建聊天室".into(),
        ));
    }
    let detail = state
        .coordinator
        .create_room_with_default_agent(req)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok((StatusCode::CREATED, Json(detail)))
}

#[derive(Debug, Default, Deserialize)]
struct RoomMessagesQuery {
    before_seq: Option<u64>,
    limit: Option<u32>,
}

async fn handle_get_room(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Query(query): Query<RoomMessagesQuery>,
) -> Result<Json<RoomDetailResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let room = verify_room_access(&state, &principal, &room_id)?;
    let mgr_settings = state.coordinator.store.get_manager_settings()?;
    let limit = query
        .limit
        .unwrap_or(mgr_settings.default_room_page_size)
        .clamp(1, 200);
    let mut hydrate_agents = Vec::new();
    let manager_agent = match state.coordinator.store.get_room_manager_agent(&room_id) {
        Ok(Some(m)) => {
            hydrate_agents.push(m.clone());
            Some(state.coordinator.to_agent_public(m))
        }
        _ => None,
    };
    let raw_agents = state.coordinator.store.list_room_agents(&room_id)?;
    let mut agents = Vec::with_capacity(raw_agents.len());
    for a in raw_agents {
        hydrate_agents.push(a.clone());
        agents.push(state.coordinator.to_agent_public(a));
    }
    state
        .coordinator
        .trigger_background_usage_hydration(hydrate_agents);
    let page =
        state
            .coordinator
            .store
            .list_room_messages_page(&room_id, query.before_seq, limit)?;
    let flow_logs = state.coordinator.get_room_flow_logs(&room_id);
    let pending_pool = state.coordinator.build_room_pending_pool(&room_id);
    Ok(Json(RoomDetailResponse {
        room,
        manager_agent,
        agents,
        messages: page.messages,
        has_earlier_messages: page.has_earlier,
        earliest_loaded_seq: page.earliest_seq,
        total_messages: page.total_messages,
        flow_logs,
        pending_pool,
    }))
}

async fn handle_list_room_messages_page(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Query(query): Query<RoomMessagesQuery>,
) -> Result<Json<RoomMessagesPageResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    let mgr_settings = state.coordinator.store.get_manager_settings()?;
    let limit = query
        .limit
        .unwrap_or(mgr_settings.default_room_page_size)
        .clamp(1, 200);
    let page =
        state
            .coordinator
            .store
            .list_room_messages_page(&room_id, query.before_seq, limit)?;
    Ok(Json(page))
}

async fn handle_get_room_pending_pool(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Result<Json<RoomPendingPoolResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    Ok(Json(state.coordinator.build_room_pending_pool(&room_id)))
}

async fn handle_withdraw_room_pending_message(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path((room_id, msg_seq)): Path<(String, u64)>,
) -> Result<Json<serde_json::Value>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    let (withdrawn_message, pending_pool) = state
        .coordinator
        .withdraw_room_pending_message(&room_id, msg_seq)
        .await?;
    Ok(Json(json!({
        "withdrawn_message": withdrawn_message,
        "pending_pool": pending_pool,
    })))
}

async fn handle_patch_room(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Json(patch): Json<PatchRoomRequest>,
) -> Result<Json<Room>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    let requested_node_drift = patch
        .node_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref target_nid) = requested_node_drift {
        if !principal.can_access_node(Some(target_nid.as_str())) {
            return Err(ChatApiError::Http(
                StatusCode::FORBIDDEN,
                format!("当前 Token 无权将聊天室切换至节点 '{target_nid}'"),
            ));
        }
    }
    let peek_settings_touched = patch.peek_enabled.is_some()
        || patch.peek_idle_mode.is_some()
        || patch.peek_idle_secs.is_some()
        || patch.peek_msg_interval.is_some()
        || patch.interject_enabled.is_some()
        || patch.mute_probability.is_some()
        || patch.max_agent_relay_depth.is_some();
    let mut updated = state
        .coordinator
        .patch_room_and_sync(&room_id, patch)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    if let Some(target_nid) = requested_node_drift {
        updated = state
            .coordinator
            .sync_floating_room_node(
                &room_id,
                &target_nid,
                Some(format!(
                    "[🔄 手动切换节点] Floating 房间已手动切换至节点 {target_nid}，将在该节点初始化房间临时目录 {}",
                    crate::coordinator::RoomCoordinator::room_tmp_dir(&room_id)
                )),
            )
            .await
            .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    } else {
        state
            .coordinator
            .emit_room_event(ChatroomEvent::RoomUpdated {
                room_id: room_id.clone(),
                room: updated.clone(),
            });
    }
    if peek_settings_touched {
        state.coordinator.on_room_peek_config_updated(&updated);
    } else if updated.peek_enabled {
        state.coordinator.schedule_room_peek_if_ready(&room_id);
    }
    Ok(Json(updated))
}

async fn handle_delete_room(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Result<Json<serde_json::Value>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    state
        .coordinator
        .delete_room_and_sessions(&room_id)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

async fn handle_mutate_room_prompts(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Json(req): Json<RoomPromptMutationRequest>,
) -> Result<Json<Room>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    let actor = format!("@{}", principal.display_name);
    let updated = state
        .coordinator
        .mutate_room_prompts_by_user(&room_id, req, &actor)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok(Json(updated))
}

async fn handle_post_message(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Json(mut req): Json<PostMessageRequest>,
) -> Result<(StatusCode, Json<RoomMessage>), ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    if req.sender_name.trim().is_empty()
        || (req.sender_name == "Human" && principal.display_name != "Human")
    {
        req.sender_name = principal.display_name;
    }
    let msg = state
        .coordinator
        .post_human_message(&room_id, req)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok((StatusCode::CREATED, Json(msg)))
}

async fn handle_resume_relay(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Result<Json<Room>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    let updated = state
        .coordinator
        .store
        .reset_consecutive_agent_msgs(&room_id)?;
    state
        .coordinator
        .emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: room_id.clone(),
            room: updated.clone(),
        });
    state.coordinator.schedule_room_peek_if_ready(&room_id);
    Ok(Json(updated))
}

async fn handle_room_stream(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    let mut rx = state.coordinator.subscribe_room_events();
    let (tx, out_rx) = mpsc::unbounded_channel::<Result<SseEvent, Infallible>>();

    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            let ev_room_id = match &ev {
                ChatroomEvent::MessagePosted { room_id, .. }
                | ChatroomEvent::MessageWithdrawn { room_id, .. }
                | ChatroomEvent::AgentUpdated { room_id, .. }
                | ChatroomEvent::AgentQueueUpdated { room_id, .. }
                | ChatroomEvent::AgentRemoved { room_id, .. }
                | ChatroomEvent::RoomUpdated { room_id, .. }
                | ChatroomEvent::PermissionAlert { room_id, .. }
                | ChatroomEvent::PeekRoundStatus { room_id, .. }
                | ChatroomEvent::AgentActivity { room_id, .. }
                | ChatroomEvent::AgentSchedulesUpdated { room_id, .. } => room_id,
                ChatroomEvent::GlobalAgentUpdated { .. }
                | ChatroomEvent::GlobalAgentRemoved { .. } => continue,
            };
            if ev_room_id != &room_id {
                continue;
            }
            if let Ok(json_str) = serde_json::to_string(&ev) {
                if tx.send(Ok(SseEvent::default().data(json_str))).is_err() {
                    break;
                }
            }
        }
    });

    let stream = futures::stream::unfold(out_rx, |mut r| async move {
        r.recv().await.map(|item| (item, r))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn handle_global_stream(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let mut rx = state.coordinator.subscribe_room_events();
    let (tx, out_rx) = mpsc::unbounded_channel::<Result<SseEvent, Infallible>>();
    let coord = state.coordinator.clone();

    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            let allowed = match &ev {
                ChatroomEvent::GlobalAgentUpdated { agent } => {
                    if principal.is_admin {
                        true
                    } else {
                        agent.joined_rooms.iter().all(|jr| {
                            principal.can_access_workspace(
                                jr.node_id.as_deref(),
                                jr.workspace_path.as_deref(),
                            )
                        })
                    }
                }
                ChatroomEvent::GlobalAgentRemoved { .. } => true,
                ChatroomEvent::RoomUpdated { room, .. } => principal
                    .can_access_workspace(room.node_id.as_deref(), room.workspace_path.as_deref()),
                ChatroomEvent::MessagePosted { room_id, .. }
                | ChatroomEvent::MessageWithdrawn { room_id, .. } => {
                    if principal.is_admin {
                        true
                    } else if let Ok(Some(room)) = coord.store.get_room(room_id) {
                        principal.can_access_workspace(
                            room.node_id.as_deref(),
                            room.workspace_path.as_deref(),
                        )
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if !allowed {
                continue;
            }
            if let Ok(json_str) = serde_json::to_string(&ev) {
                if tx.send(Ok(SseEvent::default().data(json_str))).is_err() {
                    break;
                }
            }
        }
    });

    let stream = futures::stream::unfold(out_rx, |mut r| async move {
        r.recv().await.map(|item| (item, r))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn handle_create_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Json(req): Json<CreateAgentRequest>,
) -> Result<(StatusCode, Json<RoomAgentPublic>), ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    let agent = state
        .coordinator
        .create_agent_in_room(&room_id, req, "human")
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok((
        StatusCode::CREATED,
        Json(state.coordinator.to_agent_public(agent)),
    ))
}

async fn handle_attach_existing_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Json(req): Json<AttachAgentToRoomRequest>,
) -> Result<(StatusCode, Json<RoomAgentPublic>), ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    verify_agent_access(&state, &principal, &req.agent_id)?;
    let attached = state
        .coordinator
        .attach_existing_agent_to_room(&room_id, req)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok((
        StatusCode::CREATED,
        Json(state.coordinator.to_agent_public_hydrated(attached).await),
    ))
}

async fn handle_recruit_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    Json(req): Json<RecruitAgentRequest>,
) -> Result<(StatusCode, Json<RoomMessage>), ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    let msg = recruit_agents_via_manager(&state.coordinator, &room_id, &req.requirement, None)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok((StatusCode::CREATED, Json(msg)))
}

async fn handle_patch_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path((room_id, agent_id)): Path<(String, String)>,
    Json(patch): Json<PatchAgentRequest>,
) -> Result<Json<RoomAgentPublic>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let updated = state
        .coordinator
        .patch_agent_in_room(&room_id, &agent_id, patch)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(
        state.coordinator.to_agent_public_hydrated(updated).await,
    ))
}

async fn handle_remove_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path((room_id, agent_id)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    state
        .coordinator
        .remove_agent_from_room(&room_id, &agent_id)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

async fn handle_list_global_agents(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
) -> Result<Json<Vec<RoomAgentPublic>>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let raw_agents = state.coordinator.store.list_all_standard_agents()?;
    let mut hydrate_agents = Vec::with_capacity(raw_agents.len());
    let mut out = Vec::new();
    for ag in raw_agents {
        hydrate_agents.push(ag.clone());
        let pub_ag = state.coordinator.to_agent_public(ag);
        if principal.is_admin
            || pub_ag.joined_rooms.iter().all(|jr| {
                principal.can_access_workspace(jr.node_id.as_deref(), jr.workspace_path.as_deref())
            })
        {
            out.push(pub_ag);
        }
    }
    state
        .coordinator
        .trigger_background_usage_hydration(hydrate_agents);
    Ok(Json(out))
}

async fn handle_get_global_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Result<Json<RoomAgentPublic>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let ag = verify_agent_access(&state, &principal, &agent_id)?;
    Ok(Json(state.coordinator.to_agent_public_hydrated(ag).await))
}

async fn handle_patch_global_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    Json(patch): Json<PatchAgentRequest>,
) -> Result<Json<RoomAgentPublic>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let updated = state
        .coordinator
        .patch_agent_global(&agent_id, patch)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(
        state.coordinator.to_agent_public_hydrated(updated).await,
    ))
}

async fn handle_release_agent_lock(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    body: Bytes,
) -> Result<Json<RoomAgentPublic>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let req: ReleaseAgentLockRequest = if body.is_empty() {
        ReleaseAgentLockRequest::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let released = state
        .coordinator
        .release_agent_lock(&agent_id, req.cancel_active)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(
        state.coordinator.to_agent_public_hydrated(released).await,
    ))
}

async fn handle_create_private_room(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<RoomDetailResponse>), ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let req: CreatePrivateRoomRequest = if body.is_empty() {
        CreatePrivateRoomRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?
    };
    if let Some(ref src_rid) = req.source_room_id {
        if !src_rid.trim().is_empty() {
            verify_room_access(&state, &principal, src_rid.trim())?;
        }
    }
    if req.node_id.as_deref() != Some("__floating__")
        && (req
            .node_id
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
            || req
                .workspace_path
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false))
        && !principal.can_access_workspace(req.node_id.as_deref(), req.workspace_path.as_deref())
    {
        return Err(ChatApiError::Http(
            StatusCode::FORBIDDEN,
            "当前 Token 无权在该节点/工作目录创建私聊房间".into(),
        ));
    }
    let detail = state
        .coordinator
        .create_private_room_for_agent(&agent_id, req)
        .await
        .map_err(|(code, msg)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                msg,
            )
        })?;
    Ok((StatusCode::CREATED, Json(detail)))
}

#[derive(Deserialize)]
struct InspectorQuery {
    session_id: Option<String>,
}

fn item_identity_keys(item: &openresponses_rust::Item) -> (Option<String>, Option<String>) {
    use openresponses_rust::Item;
    match item {
        Item::Message { id, .. }
        | Item::Reasoning { id, .. }
        | Item::Compaction { id, .. }
        | Item::Extension { id, .. } => (id.clone(), None),
        Item::FunctionCall { id, call_id, .. } => (id.clone(), Some(format!("fc:{call_id}"))),
        Item::FunctionCallOutput { id, call_id, .. } => {
            (id.clone(), Some(format!("fco:{call_id}")))
        }
        Item::ItemReference { id } => (Some(id.clone()), None),
    }
}

fn resolve_inspector_item_timestamps(
    effective_items: &[openresponses_rust::Item],
    events: &[SessionEventEnvelope],
    session_created_at: Option<&str>,
) -> Vec<String> {
    let mut by_id: HashMap<String, String> = HashMap::new();
    let mut by_call_key: HashMap<String, String> = HashMap::new();
    let mut positional_times: Vec<String> = Vec::new();

    for env in events {
        let ts = env.created_at.to_rfc3339();
        let ev_items = match &env.event {
            SessionEvent::ActivationSubmitted { items, .. }
            | SessionEvent::TurnCompleted { items, .. }
            | SessionEvent::ToolCallFinished { items, .. } => items.as_slice(),
            _ => &[],
        };
        for ev_item in ev_items {
            positional_times.push(ts.clone());
            let (id_opt, call_key_opt) = item_identity_keys(ev_item);
            if let Some(id) = id_opt {
                by_id.entry(id).or_insert_with(|| ts.clone());
            }
            if let Some(call_key) = call_key_opt {
                by_call_key.entry(call_key).or_insert_with(|| ts.clone());
            }
        }
    }

    let offset = effective_items.len().saturating_sub(positional_times.len());
    effective_items
        .iter()
        .enumerate()
        .map(|(idx, it)| {
            let (id_opt, call_key_opt) = item_identity_keys(it);
            if let Some(id) = id_opt {
                if let Some(ts) = by_id.get(&id) {
                    return ts.clone();
                }
            }
            if let Some(call_key) = call_key_opt {
                if let Some(ts) = by_call_key.get(&call_key) {
                    return ts.clone();
                }
            }
            if idx >= offset {
                if let Some(ts) = positional_times.get(idx - offset) {
                    return ts.clone();
                }
            }
            if idx == 0 {
                if let Some(ts) = session_created_at {
                    return ts.to_string();
                }
            }
            String::new()
        })
        .collect()
}

async fn handle_get_inspector(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    Query(query): Query<InspectorQuery>,
) -> Result<Json<InspectorResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let agent = verify_agent_access(&state, &principal, &agent_id)?;

    let selected_session_id = query
        .session_id
        .filter(|s| !s.trim().is_empty())
        .map(SessionId::new)
        .unwrap_or_else(|| agent.active_session_id.clone());

    let (session_res, context_res, events_res, bg_procs_res) = tokio::join!(
        state
            .coordinator
            .ragents_client
            .get_session(&selected_session_id),
        state
            .coordinator
            .ragents_client
            .get_session_context_with_options(&selected_session_id, ContentFetchMode::View, false),
        state.coordinator.ragents_client.read_events_with_mode(
            Some(&selected_session_id),
            0,
            ContentFetchMode::View
        ),
        state
            .coordinator
            .ragents_client
            .list_session_processes(&selected_session_id),
    );
    let session = session_res.ok().flatten();
    let context = context_res.ok();
    let mut events = events_res.unwrap_or_default();
    let pinned_node_id = match &agent.scheduling {
        SchedulingMode::Pinned { node_id, .. } => Some(node_id.clone()),
        SchedulingMode::Floating { .. } => None,
    };
    let background_processes =
        filter_running_processes(
            bg_procs_res.unwrap_or_else(|e| ListSessionProcessesResponse {
                session_id: selected_session_id.clone(),
                node_id: pinned_node_id,
                node_online: false,
                processes: Vec::new(),
                error: Some(e.to_string()),
            }),
        );
    if selected_session_id == agent.active_session_id {
        state
            .coordinator
            .sync_agent_running_processes_from_snapshot(&agent, &background_processes)
            .await;
    }

    let mut pending_permissions = Vec::new();
    if let Some(ref act_id) = agent.active_activation_id {
        if let Ok(Some(act)) = state
            .coordinator
            .ragents_client
            .get_activation(act_id)
            .await
        {
            pending_permissions = act.status.pending_interactions;
        }
    }

    let can_edit_prompt = true;

    let message_queues = state.coordinator.build_agent_message_queues(&agent).await;
    let permission_summary = state
        .coordinator
        .build_agent_permission_summary(&agent, session.as_ref(), &events)
        .await;

    let session_created_at = session.as_ref().map(|s| s.metadata.created_at.to_rfc3339());
    let item_timestamps = context
        .as_ref()
        .map(|ctx| {
            resolve_inspector_item_timestamps(
                &ctx.effective_items,
                &events,
                session_created_at.as_deref(),
            )
        })
        .unwrap_or_default();

    // Historical items are already present in `context.effective_items`; clear duplicate `items`
    // payloads from the historical `events` snapshot to avoid sending redundant data to the browser.
    for env in &mut events {
        match &mut env.event {
            SessionEvent::ActivationSubmitted { items, .. }
            | SessionEvent::TurnCompleted { items, .. }
            | SessionEvent::ToolCallFinished { items, .. } => {
                items.clear();
            }
            _ => {}
        }
    }

    let schedules = state
        .coordinator
        .store
        .list_agent_schedules(&agent.agent_id)
        .unwrap_or_default();
    let latest_agent = state
        .coordinator
        .store
        .get_agent(&agent.agent_id)?
        .unwrap_or(agent);
    let agent_pub = state
        .coordinator
        .to_agent_public_hydrated(latest_agent)
        .await;

    Ok(Json(InspectorResponse {
        agent: agent_pub,
        selected_session_id,
        session,
        context,
        item_timestamps,
        events,
        pending_permissions,
        can_edit_prompt,
        message_queues,
        permission_summary,
        schedules,
        background_processes,
    }))
}

async fn handle_inspector_stream(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    Query(query): Query<InspectorQuery>,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let agent = verify_agent_access(&state, &principal, &agent_id)?;

    let follow_latest = query.session_id.is_none();
    let watched_agent_id = agent.agent_id.clone();
    let mut watched_session_id = query
        .session_id
        .filter(|s| !s.trim().is_empty())
        .map(SessionId::new)
        .unwrap_or_else(|| agent.active_session_id.clone());

    let mut rx = state.coordinator.subscribe_inspector_events();
    let mut room_rx = state.coordinator.subscribe_room_events();
    let (tx, out_rx) = mpsc::unbounded_channel::<Result<SseEvent, Infallible>>();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                res = rx.recv() => {
                    let Ok(env) = res else { break; };
                    if env.session_id != watched_session_id {
                        continue;
                    }
                    if follow_latest {
                        if let SessionEvent::SessionCompacted {
                            ref continued_session_id,
                            ..
                        } = env.event
                        {
                            watched_session_id = continued_session_id.clone();
                        }
                    }
                    if let Ok(json_str) = serde_json::to_string(&env) {
                        if tx.send(Ok(SseEvent::default().data(json_str))).is_err() {
                            break;
                        }
                    }
                }
                room_res = room_rx.recv(), if follow_latest => {
                    if let Ok(ChatroomEvent::GlobalAgentUpdated { agent: pub_ag }) = room_res {
                        if pub_ag.agent_id == watched_agent_id && pub_ag.active_session_id != watched_session_id {
                            watched_session_id = pub_ag.active_session_id.clone();
                        }
                    }
                }
            }
        }
    });

    let stream = futures::stream::unfold(out_rx, |mut r| async move {
        r.recv().await.map(|item| (item, r))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn handle_approve_permission(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(_agent_id): Path<String>,
    Json(req): Json<ApproveAgentPermissionRequest>,
) -> Result<Json<Activation>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let decision_str = match req.decision {
        PermissionDecision::Deny => "deny",
        PermissionDecision::AllowOnce => "allow_once",
        PermissionDecision::AllowActivation => "allow_activation",
        PermissionDecision::AllowSession => "allow_session",
        PermissionDecision::AllowWorkspace => "allow_workspace",
        PermissionDecision::AllowNode => "allow_node",
    };
    if !principal.can_approve_decision(decision_str) {
        return Err(ChatApiError::Http(
            StatusCode::FORBIDDEN,
            format!(
                "当前用户权限不足：最高仅允许审批到 {} 范围",
                principal.max_approval_scope
            ),
        ));
    }
    let deny_message = if matches!(req.decision, PermissionDecision::Deny) {
        req.message
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        None
    };
    let act = state
        .coordinator
        .ragents_client
        .respond_permission_with_options(
            &req.activation_id,
            req.request_id,
            req.decision,
            req.override_path.map(std::path::PathBuf::from),
            deny_message,
        )
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(act))
}

async fn handle_revoke_agent_permission(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    Json(req): Json<RevokeAgentPermissionRuleRequest>,
) -> Result<Json<AgentPermissionSummary>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;

    let summary = state
        .coordinator
        .revoke_agent_permission_rule(&agent_id, req)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(summary))
}

async fn handle_cancel_agent_activation(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Result<Json<serde_json::Value>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let agent = verify_agent_access(&state, &principal, &agent_id)?;

    if let Some(ref act_id) = agent.active_activation_id {
        let _ = state
            .coordinator
            .ragents_client
            .cancel_activation(act_id)
            .await;
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Default, Deserialize)]
struct RetryAgentTurnRequest {
    #[serde(default)]
    dismiss_msg_seq: Option<u64>,
}

async fn handle_retry_agent_activation(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    body: Bytes,
) -> Result<Json<Activation>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;

    let req: RetryAgentTurnRequest = if body.is_empty() {
        RetryAgentTurnRequest::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };

    let act = state
        .coordinator
        .retry_agent_turn(&agent_id, req.dismiss_msg_seq)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(act))
}

async fn handle_get_agent_queues(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Result<Json<AgentMessageQueueSnapshot>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let agent = verify_agent_access(&state, &principal, &agent_id)?;
    Ok(Json(
        state.coordinator.build_agent_message_queues(&agent).await,
    ))
}

fn filter_running_processes(
    mut resp: ListSessionProcessesResponse,
) -> ListSessionProcessesResponse {
    resp.processes
        .retain(|p| p.phase == ManagedProcessPhase::Running);
    resp
}

async fn handle_get_agent_processes(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
    Query(query): Query<InspectorQuery>,
) -> Result<Json<ListSessionProcessesResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let agent = verify_agent_access(&state, &principal, &agent_id)?;
    let target_session_id = query
        .session_id
        .filter(|s| !s.trim().is_empty())
        .map(SessionId::new)
        .unwrap_or_else(|| agent.active_session_id.clone());
    let resp = state
        .coordinator
        .ragents_client
        .list_session_processes(&target_session_id)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_GATEWAY, e.to_string()))?;
    let filtered = filter_running_processes(resp);
    if target_session_id == agent.active_session_id {
        state
            .coordinator
            .sync_agent_running_processes_from_snapshot(&agent, &filtered)
            .await;
    }
    Ok(Json(filtered))
}

async fn handle_stop_agent_process(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path((agent_id, process_id)): Path<(String, String)>,
    Query(query): Query<InspectorQuery>,
) -> Result<Json<StopAgentProcessResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let agent = verify_agent_access(&state, &principal, &agent_id)?;
    let target_session_id = query
        .session_id
        .filter(|s| !s.trim().is_empty())
        .map(SessionId::new)
        .unwrap_or_else(|| agent.active_session_id.clone());

    let stop_result = state
        .coordinator
        .ragents_client
        .stop_session_process(&target_session_id, &process_id)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_GATEWAY, e.to_string()))?;
    if !stop_result.ok {
        return Err(ChatApiError::Http(
            StatusCode::CONFLICT,
            stop_result
                .error
                .clone()
                .unwrap_or_else(|| format!("停止进程 {process_id} 失败")),
        ));
    }

    let phase_label = stop_result
        .process
        .as_ref()
        .map(|p| format!("{:?}", p.phase))
        .unwrap_or_else(|| "stopped".to_string());
    let flow_rid = agent
        .active_room_id
        .as_deref()
        .or(agent.scope_room_id.as_deref())
        .unwrap_or(&agent.room_id);
    if !flow_rid.is_empty() {
        state.coordinator.emit_flow_status(
            flow_rid,
            format!(
                "[🛑 手动停止后台进程] @{} 停止进程 {} (phase={})",
                agent.display_name(),
                process_id,
                phase_label
            ),
        );
    }

    let pinned_node_id = match &agent.scheduling {
        SchedulingMode::Pinned { node_id, .. } => Some(node_id.clone()),
        SchedulingMode::Floating { .. } => None,
    };
    let background_processes = filter_running_processes(
        state
            .coordinator
            .ragents_client
            .list_session_processes(&target_session_id)
            .await
            .unwrap_or_else(|e| ListSessionProcessesResponse {
                session_id: target_session_id.clone(),
                node_id: pinned_node_id,
                node_online: false,
                processes: Vec::new(),
                error: Some(e.to_string()),
            }),
    );
    if target_session_id == agent.active_session_id {
        state
            .coordinator
            .sync_agent_running_processes_from_snapshot(&agent, &background_processes)
            .await;
    }

    Ok(Json(StopAgentProcessResponse {
        stop_result,
        background_processes,
    }))
}

async fn handle_withdraw_queued_message(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path((agent_id, queue_id)): Path<(String, i64)>,
) -> Result<Json<WithdrawQueuedMessageResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let resp = state
        .coordinator
        .withdraw_agent_queued_message(&agent_id, queue_id)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::CONFLICT, e.to_string()))?;
    Ok(Json(resp))
}

async fn handle_internal_agent_speak(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<InternalAgentSpeakRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ChatApiError> {
    let bearer = extract_bearer_or_cookie_token(&headers);
    let msg = state
        .coordinator
        .handle_internal_agent_speak(bearer.as_deref(), req)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "msg_seq": msg.msg_seq,
            "message_id": msg.message_id,
        })),
    ))
}

async fn handle_internal_manager_add_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<InternalManagerAddAgentRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ChatApiError> {
    let bearer = extract_bearer_or_cookie_token(&headers);
    let created = state
        .coordinator
        .handle_internal_manager_add_agent(bearer.as_deref(), req)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "agent_id": created.agent_id,
            "name": created.name,
            "role_title": created.role_title,
            "model": created.model,
        })),
    ))
}

async fn handle_internal_manager_remove_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<InternalManagerRemoveAgentRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ChatApiError> {
    let bearer = extract_bearer_or_cookie_token(&headers);
    let res = state
        .coordinator
        .handle_internal_manager_remove_agent(bearer.as_deref(), req)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok((StatusCode::OK, Json(res)))
}

async fn handle_internal_manager_room_info(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<InternalManagerRoomInfoRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ChatApiError> {
    let bearer = extract_bearer_or_cookie_token(&headers);
    let res = state
        .coordinator
        .handle_internal_manager_room_info(bearer.as_deref(), req)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok((StatusCode::OK, Json(res)))
}

async fn handle_internal_agent_schedule(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<InternalAgentScheduleRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ChatApiError> {
    let bearer = extract_bearer_or_cookie_token(&headers);
    let res = state
        .coordinator
        .handle_internal_agent_schedule(bearer.as_deref(), req)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok((StatusCode::OK, Json(res)))
}

async fn handle_internal_room_prompt(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<InternalRoomPromptRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ChatApiError> {
    let bearer = extract_bearer_or_cookie_token(&headers);
    let res = state
        .coordinator
        .handle_internal_room_prompt(bearer.as_deref(), req)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok((StatusCode::OK, Json(res)))
}

async fn handle_internal_enter_room(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<InternalEnterRoomRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ChatApiError> {
    let bearer = extract_bearer_or_cookie_token(&headers);
    let res = state
        .coordinator
        .handle_internal_enter_room(bearer.as_deref(), req)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok((StatusCode::OK, Json(res)))
}

async fn handle_internal_search_messages(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<InternalSearchMessagesRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ChatApiError> {
    let bearer = extract_bearer_or_cookie_token(&headers);
    let res = state
        .coordinator
        .handle_internal_search_messages(bearer.as_deref(), req)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok((StatusCode::OK, Json(res)))
}

async fn handle_internal_room_context(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Json(req): Json<InternalRoomContextRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>), ChatApiError> {
    let bearer = extract_bearer_or_cookie_token(&headers);
    let res = state
        .coordinator
        .handle_internal_room_context(bearer.as_deref(), req)
        .await
        .map_err(|(code, err)| {
            ChatApiError::Http(
                StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                err,
            )
        })?;
    Ok((StatusCode::OK, Json(res)))
}

async fn handle_list_agent_schedules(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Result<Json<Vec<AgentSchedule>>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let schedules = state.coordinator.store.list_agent_schedules(&agent_id)?;
    Ok(Json(schedules))
}

async fn handle_patch_agent_schedule(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path((agent_id, schedule_id)): Path<(String, String)>,
    Json(patch): Json<PatchAgentScheduleRequest>,
) -> Result<Json<AgentSchedule>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let updated = state
        .coordinator
        .patch_agent_schedule_by_user(&agent_id, &schedule_id, patch)
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(updated))
}

async fn handle_delete_agent_schedule(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path((agent_id, schedule_id)): Path<(String, String)>,
) -> Result<Json<Vec<AgentSchedule>>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let remaining = state
        .coordinator
        .delete_agent_schedule_by_user(&agent_id, &schedule_id)
        .map_err(|e| ChatApiError::Http(StatusCode::NOT_FOUND, e.to_string()))?;
    Ok(Json(remaining))
}

async fn handle_run_agent_schedule_now(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path((agent_id, schedule_id)): Path<(String, String)>,
) -> Result<Json<AgentSchedule>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let triggered = state
        .coordinator
        .trigger_agent_schedule(&agent_id, &schedule_id, true)
        .await
        .map_err(|e| ChatApiError::Http(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(triggered))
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
