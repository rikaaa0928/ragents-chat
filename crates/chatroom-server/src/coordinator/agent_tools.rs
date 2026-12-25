use super::*;

impl RoomCoordinator {
    pub async fn handle_internal_agent_speak(
        &self,
        bearer_token: Option<&str>,
        req: InternalAgentSpeakRequest,
    ) -> Result<RoomMessage, (u16, String)> {
        let base_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &base_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let active_room_id = if base_agent.is_manager() {
            base_agent.scope_room_id.clone()
        } else {
            base_agent.active_room_id.clone()
        }
        .ok_or_else(|| (403, "agent has no active room".to_string()))?;

        if !req.room_id.trim().is_empty() && req.room_id != active_room_id {
            return Err((
                403,
                format!(
                    "agent is currently active in room '{active_room_id}', not '{}'; call chatroom_enter_room first if you want to switch rooms",
                    req.room_id
                ),
            ));
        }

        let agent = self
            .store
            .get_agent_in_room(&active_room_id, &base_agent.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(base_agent);

        let is_manager = agent.is_manager();
        let sender_kind = if is_manager {
            SenderKind::Manager
        } else {
            SenderKind::Agent
        };

        let agents = self
            .store
            .list_room_agents(&active_room_id)
            .map_err(|e| (500, e.to_string()))?;
        let mgr_name = self
            .store
            .get_room_manager_agent(&active_room_id)
            .ok()
            .flatten()
            .map(|m| m.name);
        let mut mentions = resolve_explicit_mentions(
            &req.mentions,
            &agents,
            Some(&agent.display_name()),
            mgr_name.as_deref(),
        );
        // Enforce Lead-Agent handoff discipline for @Manager: never wake multiple newly recruited agents simultaneously
        if is_manager && mentions.len() > 1 {
            if let Some(lead) = agents.first() {
                mentions = vec![lead.name.clone()];
            }
        }
        let mut visible_to =
            resolve_explicit_mentions(&req.visible_to, &agents, None, mgr_name.as_deref());
        // If `visible_to` is specified, ensure any explicitly @mentioned target can also see the message
        if !visible_to.is_empty() {
            for m in &mentions {
                if !visible_to.iter().any(|v| v.eq_ignore_ascii_case(m)) {
                    visible_to.push(m.clone());
                }
            }
        }
        let cleaned_content = strip_leading_redundant_mentions(&req.content, &mentions);
        let has_agent_mention = mentions.iter().any(|m| !m.eq_ignore_ascii_case("Human"));
        let effective_is_realtime = req.delivery_mode.unwrap_or(ScheduleDeliveryMode::Realtime)
            == ScheduleDeliveryMode::Realtime
            && has_agent_mention;

        // Mark that this agent has spoken in its current turn (and is not a silent peek)
        {
            let mut dm_guard = self
                .direct_mentions
                .lock()
                .expect("direct_mentions mutex poisoned");
            if let Some(st) = dm_guard.get_mut(&agent.agent_id) {
                st.spoke = true;
            }
        }
        self.upgrade_activation_lock_to_real_task(&agent.agent_id);

        if !is_manager {
            let lock_secs = self.effective_lock_timeout_secs(&agent);
            if lock_secs > 0 {
                let _ =
                    self.store
                        .refresh_agent_room_lock(&agent.agent_id, &active_room_id, lock_secs);
                self.known_locked_agents
                    .lock()
                    .expect("known_locked_agents mutex poisoned")
                    .insert(agent.agent_id.clone());
            }
        }

        // Interrupt any ongoing sequential peek queue for this room because a new message just arrived!
        let room_mode = self
            .store
            .get_room(&active_room_id)
            .ok()
            .flatten()
            .map(|r| r.peek_idle_mode)
            .unwrap_or_default();
        {
            let mut peek_guard = self
                .room_peek_states
                .lock()
                .expect("room_peek_states mutex poisoned");
            if let Some(st) = peek_guard.get_mut(&active_room_id) {
                st.eligible_queue.clear();
                st.muted_queue.clear();
                let active_is_speaker =
                    st.active_peeking_agent_id.as_deref() == Some(agent.agent_id.as_str());
                if room_mode == PeekIdleMode::Global || active_is_speaker {
                    st.active_peeking_agent_id = None;
                }
                st.timer_generation += 1;
            }
        }

        let (msg, updated_room) = self
            .store
            .append_message(
                &active_room_id,
                sender_kind,
                &agent.agent_id,
                &agent.name,
                cleaned_content,
                mentions,
                visible_to,
                req.reply_to_seq,
                effective_is_realtime,
                Some(agent.active_session_id.clone()),
                agent.active_activation_id.clone(),
            )
            .map_err(|e| (500, e.to_string()))?;

        self.emit_room_event(ChatroomEvent::MessagePosted {
            room_id: active_room_id.clone(),
            message: msg.clone(),
        });
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: active_room_id.clone(),
            room: updated_room,
        });
        if let Ok(Some(updated_sender)) = self
            .store
            .get_agent_in_room(&active_room_id, &agent.agent_id)
        {
            self.emit_agent_updated_everywhere(&updated_sender);
        }

        let coord = self.clone();
        let msg_clone = msg.clone();
        tokio::spawn(async move {
            coord.dispatch_after_message(msg_clone).await;
        });

        Ok(msg)
    }

    pub async fn handle_internal_enter_room(
        &self,
        bearer_token: Option<&str>,
        req: InternalEnterRoomRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }
        if agent.is_manager() {
            return Err((
                403,
                "Room @Manager is permanently bound to its room and cannot switch rooms"
                    .to_string(),
            ));
        }

        let query_room = req.room.trim();
        if query_room.is_empty() {
            return Err((
                400,
                "missing target `room` (room_id or exact room name)".to_string(),
            ));
        }
        let memberships = self
            .store
            .list_agent_memberships(&agent.agent_id)
            .map_err(|e| (500, e.to_string()))?;
        let mut target_room: Option<Room> = None;
        for (_, r) in memberships {
            if r.room_id == query_room || r.name.eq_ignore_ascii_case(query_room) {
                target_room = Some(r);
                break;
            }
        }
        let target_room = target_room.ok_or_else(|| {
            (
                403,
                format!(
                    "Access denied: room '{query_room}' is not in @{}'s joined rooms (room_memberships). You may only enter rooms you have already joined.",
                    agent.name
                ),
            )
        })?;

        if agent.active_room_id.as_deref() == Some(target_room.room_id.as_str()) {
            let lock_secs = self.effective_lock_timeout_secs(&agent);
            if lock_secs > 0 {
                if let Ok(locked) =
                    self.store
                        .lock_agent_to_room(&agent.agent_id, &target_room.room_id, lock_secs)
                {
                    self.known_locked_agents
                        .lock()
                        .expect("known_locked_agents mutex poisoned")
                        .insert(agent.agent_id.clone());
                    self.emit_agent_updated_everywhere(&locked);
                }
            }
            return Ok(serde_json::json!({
                "ok": true,
                "already_active": true,
                "room_id": target_room.room_id,
                "room_name": target_room.name,
            }));
        }

        self.store
            .set_agent_pending_handoff(&agent.agent_id, Some(&target_room.room_id))
            .map_err(|e| (500, e.to_string()))?;
        self.upgrade_activation_lock_to_real_task(&agent.agent_id);

        let reason_note = req
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("agent requested switch");
        if let Some(ref cur_rid) = agent.active_room_id {
            self.emit_flow_status(
                cur_rid,
                format!(
                    "[🚪 请求切房] @{} 调用 chatroom_enter_room 准备前往「{}」({reason_note})",
                    agent.name, target_room.name
                ),
            );
        }
        self.emit_flow_status(
            &target_room.room_id,
            format!(
                "[🚪 准备迁入] @{} 请求切入本房间 ({reason_note})，当前回合结束后立即迁移会话",
                agent.name
            ),
        );

        Ok(serde_json::json!({
            "ok": true,
            "scheduled_switch": true,
            "target_room_id": target_room.room_id,
            "target_room_name": target_room.name,
            "message": format!(
                "Room switch to \"{}\" ({}) scheduled. Finish your current turn cleanly now (do NOT send empty @Manager messages); once this turn finishes, your session will switch to \"{}\" with full inherited context and deliver its recent/unread messages.",
                target_room.name, target_room.room_id, target_room.name
            ),
        }))
    }

    pub async fn handle_internal_search_messages(
        &self,
        bearer_token: Option<&str>,
        req: InternalSearchMessagesRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let base_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &base_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let active_room_id = if base_agent.is_manager() {
            base_agent.scope_room_id.clone()
        } else {
            base_agent.active_room_id.clone()
        }
        .ok_or_else(|| (403, "agent has no active room".to_string()))?;

        let agent = self
            .store
            .get_agent_in_room(&active_room_id, &base_agent.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(base_agent);

        let since_ts = match req
            .start_time
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => Some(parse_flexible_datetime(raw, false).map_err(|e| (400, e))?),
            None => None,
        };
        let until_ts = match req
            .end_time
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => Some(parse_flexible_datetime(raw, true).map_err(|e| (400, e))?),
            None => None,
        };

        let result = self
            .store
            .search_room_messages_for_agent(
                &active_room_id,
                &agent,
                req.query.as_deref(),
                req.sender_name.as_deref(),
                since_ts,
                until_ts,
                req.page.unwrap_or(1),
                req.page_size.unwrap_or(20),
                req.sort.as_deref(),
            )
            .map_err(|e| (500, e.to_string()))?;

        if let Ok(marked) =
            self.store
                .record_pending_human_reads(&active_room_id, &result.results, &agent)
        {
            if marked > 0 {
                if let Ok(Some(room)) = self.store.get_room(&active_room_id) {
                    self.emit_room_event(ChatroomEvent::RoomUpdated {
                        room_id: active_room_id.clone(),
                        room,
                    });
                }
            }
        }

        Ok(serde_json::json!({
            "ok": true,
            "room_id": active_room_id,
            "result": result,
        }))
    }

    pub async fn handle_internal_room_context(
        &self,
        bearer_token: Option<&str>,
        req: InternalRoomContextRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let base_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &base_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let active_room_id = if base_agent.is_manager() {
            base_agent.scope_room_id.clone()
        } else {
            base_agent.active_room_id.clone()
        }
        .ok_or_else(|| (403, "agent has no active room".to_string()))?;

        let agent = self
            .store
            .get_agent_in_room(&active_room_id, &base_agent.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(base_agent);

        let result = self
            .store
            .get_room_context_slice_for_agent(
                &active_room_id,
                &agent,
                req.before_seq,
                req.end_seq,
                req.start_seq,
                req.limit.unwrap_or(20),
            )
            .map_err(|e| (500, e.to_string()))?;

        if let Ok(marked) =
            self.store
                .record_pending_human_reads(&active_room_id, &result.messages, &agent)
        {
            if marked > 0 {
                if let Ok(Some(room)) = self.store.get_room(&active_room_id) {
                    self.emit_room_event(ChatroomEvent::RoomUpdated {
                        room_id: active_room_id.clone(),
                        room,
                    });
                }
            }
        }

        Ok(serde_json::json!({
            "ok": true,
            "room_id": result.room_id,
            "room_name": result.room_name,
            "room_last_seq": result.room_last_seq,
            "messages": result.messages,
            "has_earlier": result.has_earlier,
            "has_later": result.has_later,
            "returned_first_seq": result.returned_first_seq,
            "returned_last_seq": result.returned_last_seq,
        }))
    }

    pub async fn handle_internal_agent_schedule(
        &self,
        bearer_token: Option<&str>,
        req: InternalAgentScheduleRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let base_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &base_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let active_room_id = if base_agent.is_manager() {
            base_agent.scope_room_id.clone()
        } else {
            base_agent.active_room_id.clone()
        }
        .ok_or_else(|| (403, "agent has no active room".to_string()))?;

        if !req.room_id.trim().is_empty() && req.room_id != active_room_id {
            return Err((
                403,
                "agent is currently active in a different room".to_string(),
            ));
        }

        let agent = self
            .store
            .get_agent_in_room(&active_room_id, &base_agent.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(base_agent);

        let action = req.action.trim().to_ascii_lowercase();
        let now = Utc::now();
        let now_ms = now.timestamp_millis();

        match action.as_str() {
            "list" => {
                let schedules = self
                    .store
                    .list_agent_schedules(&agent.agent_id)
                    .map_err(|e| (500, e.to_string()))?;
                Ok(serde_json::json!({
                    "ok": true,
                    "action": "list",
                    "schedules": schedules,
                }))
            }
            "create" => {
                let existing = self
                    .store
                    .list_agent_schedules(&agent.agent_id)
                    .map_err(|e| (500, e.to_string()))?;
                if existing.len() >= MAX_SCHEDULES_PER_AGENT {
                    return Err((
                        400,
                        format!(
                            "maximum number of schedules per agent ({MAX_SCHEDULES_PER_AGENT}) reached; please delete or update an existing schedule"
                        ),
                    ));
                }
                let title = req
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (400, "missing `title` for schedule".to_string()))?
                    .to_string();
                let task_prompt = req
                    .task_prompt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (400, "missing `task_prompt` for schedule".to_string()))?
                    .to_string();
                let (spec, max_runs) =
                    parse_schedule_spec_from_request(&req, now_ms).map_err(|e| (400, e))?;
                let next_ms = compute_next_run_at_ms(&spec, now_ms, 0, max_runs)
                    .map_err(|e| (400, e))?;
                let summary = format_schedule_summary(&spec);
                let delivery_mode = req.delivery_mode.unwrap_or_default();
                let schedule = AgentSchedule {
                    schedule_id: format!("sched_{}", Uuid::now_v7().simple()),
                    room_id: agent.room_id.clone(),
                    agent_id: agent.agent_id.clone(),
                    title: title.clone(),
                    task_prompt,
                    spec,
                    schedule_summary: summary.clone(),
                    delivery_mode,
                    enabled: true,
                    max_runs,
                    run_count: 0,
                    last_run_at: None,
                    next_run_at: next_ms.and_then(chrono::DateTime::from_timestamp_millis),
                    last_status: None,
                    created_at: now,
                    updated_at: now,
                };
                let created = self
                    .store
                    .insert_agent_schedule(schedule)
                    .map_err(|e| (500, e.to_string()))?;
                self.broadcast_agent_schedules_updated(&agent.room_id, &agent.agent_id);
                self.emit_flow_status(
                    &agent.room_id,
                    format!(
                        "[⏰ 定时任务创建] @{} 创建了定时任务「{}」({}, 投递方式: {})",
                        agent.name,
                        title,
                        summary,
                        if delivery_mode == ScheduleDeliveryMode::Realtime {
                            "实时插队"
                        } else {
                            "阻塞排队"
                        }
                    ),
                );
                Ok(serde_json::json!({
                    "ok": true,
                    "action": "create",
                    "schedule": created,
                }))
            }
            "pause" | "resume" | "update" => {
                let schedule_id = req
                    .schedule_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (400, format!("missing `schedule_id` for action='{action}'")))?;
                let mut sched = self
                    .store
                    .get_agent_schedule(schedule_id)
                    .map_err(|e| (500, e.to_string()))?
                    .ok_or_else(|| (404, format!("schedule '{schedule_id}' not found")))?;
                if sched.agent_id != agent.agent_id {
                    return Err((403, "schedule belongs to another agent".to_string()));
                }

                if action == "pause" {
                    sched.enabled = false;
                } else if action == "resume" {
                    sched.enabled = true;
                } else {
                    if let Some(ref t) = req.title {
                        if !t.trim().is_empty() {
                            sched.title = t.trim().to_string();
                        }
                    }
                    if let Some(ref p) = req.task_prompt {
                        if !p.trim().is_empty() {
                            sched.task_prompt = p.trim().to_string();
                        }
                    }
                    if let Some(dm) = req.delivery_mode {
                        sched.delivery_mode = dm;
                    }
                    if req.kind.is_some() {
                        let (new_spec, new_max) =
                            parse_schedule_spec_from_request(&req, now_ms).map_err(|e| (400, e))?;
                        sched.spec = new_spec;
                        sched.schedule_summary = format_schedule_summary(&sched.spec);
                        sched.max_runs = new_max;
                        if matches!(sched.spec, AgentScheduleSpec::Once { .. }) {
                            sched.run_count = 0;
                            sched.enabled = true;
                        }
                    } else if req.max_runs.is_some() {
                        sched.max_runs = req.max_runs;
                    }
                }

                if sched.enabled {
                    let next_ms = compute_next_run_at_ms(
                        &sched.spec,
                        now_ms,
                        sched.run_count,
                        sched.max_runs,
                    )
                    .map_err(|e| (400, e))?;
                    sched.next_run_at = next_ms.and_then(chrono::DateTime::from_timestamp_millis);
                    if sched.next_run_at.is_none() {
                        sched.enabled = false;
                    }
                }
                sched.updated_at = now;
                let updated = self
                    .store
                    .update_agent_schedule(&sched)
                    .map_err(|e| (500, e.to_string()))?;
                self.broadcast_agent_schedules_updated(&agent.room_id, &agent.agent_id);
                self.emit_flow_status(
                    &agent.room_id,
                    format!(
                        "[⏰ 定时任务更新] @{} {}了定时任务「{}」({})",
                        agent.name,
                        if action == "pause" {
                            "暂停"
                        } else if action == "resume" {
                            "恢复"
                        } else {
                            "修改"
                        },
                        updated.title,
                        updated.schedule_summary
                    ),
                );
                Ok(serde_json::json!({
                    "ok": true,
                    "action": action,
                    "schedule": updated,
                }))
            }
            "delete" => {
                let schedule_id = req
                    .schedule_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (400, "missing `schedule_id` for action='delete'".to_string()))?;
                let deleted = self
                    .store
                    .delete_agent_schedule(schedule_id, &agent.agent_id)
                    .map_err(|e| (500, e.to_string()))?
                    .ok_or_else(|| (404, format!("schedule '{schedule_id}' not found")))?;
                self.broadcast_agent_schedules_updated(&agent.room_id, &agent.agent_id);
                self.emit_flow_status(
                    &agent.room_id,
                    format!(
                        "[⏰ 定时任务删除] @{} 删除了定时任务「{}」",
                        agent.name, deleted.title
                    ),
                );
                Ok(serde_json::json!({
                    "ok": true,
                    "action": "delete",
                    "deleted_schedule_id": deleted.schedule_id,
                }))
            }
            other => Err((
                400,
                format!(
                    "unsupported action '{other}' (expected 'create', 'list', 'update', 'pause', 'resume', or 'delete')"
                ),
            )),
        }
    }
}
