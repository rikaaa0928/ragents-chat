use super::agents_and_inspector::InspectorQuery;
use super::*;

pub(super) fn filter_running_processes(
    mut resp: ListSessionProcessesResponse,
) -> ListSessionProcessesResponse {
    resp.processes
        .retain(|p| p.phase == ManagedProcessPhase::Running);
    resp
}

pub(super) async fn handle_get_agent_processes(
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

pub(super) async fn handle_stop_agent_process(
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

pub(super) async fn handle_withdraw_queued_message(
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

pub(super) async fn handle_internal_agent_speak(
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

pub(super) async fn handle_internal_manager_add_agent(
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

pub(super) async fn handle_internal_manager_remove_agent(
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

pub(super) async fn handle_internal_manager_room_info(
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

pub(super) async fn handle_internal_agent_schedule(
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

pub(super) async fn handle_internal_room_prompt(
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

pub(super) async fn handle_internal_enter_room(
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

pub(super) async fn handle_internal_search_messages(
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

pub(super) async fn handle_internal_room_context(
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

pub(super) async fn handle_list_agent_schedules(
    State(state): State<ChatServerState>,
    headers: HeaderMap,
    Path(agent_id): Path<String>,
) -> Result<Json<Vec<AgentSchedule>>, ChatApiError> {
    let principal = verify_user_auth(&state, &headers)?;
    verify_agent_access(&state, &principal, &agent_id)?;
    let schedules = state.coordinator.store.list_agent_schedules(&agent_id)?;
    Ok(Json(schedules))
}

pub(super) async fn handle_patch_agent_schedule(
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

pub(super) async fn handle_delete_agent_schedule(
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

pub(super) async fn handle_run_agent_schedule_now(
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
