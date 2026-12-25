use super::*;

pub(super) async fn handle_create_agent(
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

pub(super) async fn handle_attach_existing_agent(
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

pub(super) async fn handle_recruit_agent(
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

pub(super) async fn handle_patch_agent(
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

pub(super) async fn handle_remove_agent(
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

pub(super) async fn handle_list_global_agents(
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

pub(super) async fn handle_get_global_agent(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Result<Json<RoomAgentPublic>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    let ag = verify_agent_access(&state, &principal, &agent_id)?;
    Ok(Json(state.coordinator.to_agent_public_hydrated(ag).await))
}

pub(super) async fn handle_patch_global_agent(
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

pub(super) async fn handle_release_agent_lock(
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

pub(super) async fn handle_create_private_room(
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
pub(super) struct InspectorQuery {
    pub(super) session_id: Option<String>,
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

pub(super) async fn handle_get_inspector(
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

pub(super) async fn handle_inspector_stream(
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

pub(super) async fn handle_approve_permission(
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

pub(super) async fn handle_revoke_agent_permission(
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

pub(super) async fn handle_cancel_agent_activation(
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
pub(super) struct RetryAgentTurnRequest {
    #[serde(default)]
    dismiss_msg_seq: Option<u64>,
}

pub(super) async fn handle_retry_agent_activation(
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

pub(super) async fn handle_get_agent_queues(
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
