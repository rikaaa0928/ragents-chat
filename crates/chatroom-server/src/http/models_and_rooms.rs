use super::*;

#[derive(Serialize)]
pub(super) struct ManagerSettingsWithClusterResponse {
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

pub(super) async fn handle_list_models(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
) -> Result<Json<ClusterModelsResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let catalog = state.coordinator.ragents_client.list_models().await?;
    Ok(Json(filter_cluster_models_for_principal(
        catalog, &principal,
    )))
}

pub(super) async fn handle_refresh_models(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
) -> Result<Json<ClusterModelsResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let catalog = state.coordinator.ragents_client.refresh_models().await?;
    Ok(Json(filter_cluster_models_for_principal(
        catalog, &principal,
    )))
}

pub(super) async fn handle_delete_node(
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

pub(super) async fn handle_get_manager_settings(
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

pub(super) async fn handle_update_manager_settings(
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

pub(super) async fn handle_list_rooms(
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

pub(super) async fn handle_create_room(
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
pub(super) struct RoomMessagesQuery {
    before_seq: Option<u64>,
    limit: Option<u32>,
}

pub(super) async fn handle_get_room(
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

pub(super) async fn handle_list_room_messages_page(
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

pub(super) async fn handle_get_room_pending_pool(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(room_id): Path<String>,
) -> Result<Json<RoomPendingPoolResponse>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_room_access(&state, &principal, &room_id)?;
    Ok(Json(state.coordinator.build_room_pending_pool(&room_id)))
}

pub(super) async fn handle_withdraw_room_pending_message(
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

pub(super) async fn handle_patch_room(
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

pub(super) async fn handle_delete_room(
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

pub(super) async fn handle_mutate_room_prompts(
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

pub(super) async fn handle_post_message(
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

pub(super) async fn handle_resume_relay(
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

pub(super) async fn handle_room_stream(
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

pub(super) async fn handle_global_stream(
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
