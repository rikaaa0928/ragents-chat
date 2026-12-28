use super::*;

impl RoomCoordinator {
    pub async fn sync_room_prompts_to_sessions(
        &self,
        room_id: &str,
        room_prompts: &[String],
    ) -> anyhow::Result<()> {
        let mut session_ids = Vec::new();
        for ag in self.store.list_room_agents(room_id)? {
            if ag.active_room_id.as_deref() == Some(room_id)
                && !session_ids.contains(&ag.active_session_id)
            {
                session_ids.push(ag.active_session_id);
            }
        }
        if let Ok(Some(mgr)) = self.store.get_room_manager_agent(room_id) {
            if !session_ids.contains(&mgr.active_session_id) {
                session_ids.push(mgr.active_session_id);
            }
        }
        if session_ids.is_empty() {
            return Ok(());
        }

        let room_prompt_url = format!(
            "{}/api/v1/internal/room-prompt",
            self.callback_base_url.trim_end_matches('/')
        );
        let prompts_val = serde_json::json!(room_prompts);
        let futs = session_ids.into_iter().map(|sid| {
            let client = self.ragents_client.clone();
            let prompts_val = prompts_val.clone();
            let room_prompt_url = room_prompt_url.clone();
            async move {
                let Some(sess) = client.get_session(&sid).await? else {
                    return Ok::<(), anyhow::Error>(());
                };
                let chatroom_id = Self::chatroom_extension_id();
                let mut exts = sess.mut_spec.extensions.clone();
                let mut changed = false;
                for ext in &mut exts {
                    if ext.id == chatroom_id {
                        let cfg_obj = ext
                            .config_patch
                            .get_or_insert_with(|| serde_json::json!({}));
                        if let Some(obj) = cfg_obj.as_object_mut() {
                            if obj.get("room_prompts") != Some(&prompts_val) {
                                obj.insert("room_prompts".to_string(), prompts_val.clone());
                                changed = true;
                            }
                            if obj.get("chatroom_room_prompt_url").and_then(|v| v.as_str())
                                != Some(room_prompt_url.as_str())
                            {
                                obj.insert(
                                    "chatroom_room_prompt_url".to_string(),
                                    serde_json::json!(room_prompt_url.clone()),
                                );
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    client
                        .patch_session(
                            &sid,
                            PatchSessionRequest {
                                metadata: None,
                                mut_spec: Some(SessionMutSpecPatch {
                                    extensions: Some(exts),
                                    ..Default::default()
                                }),
                            },
                        )
                        .await?;
                }
                Ok(())
            }
        });

        for res in futures::future::join_all(futs).await {
            res?;
        }
        Ok(())
    }

    pub async fn mutate_room_prompts_by_user(
        &self,
        room_id: &str,
        req: RoomPromptMutationRequest,
        actor: &str,
    ) -> Result<Room, (u16, String)> {
        let action_for_log = req.action.clone();
        let index_for_log = req.index;
        let (updated, changed) = self
            .store
            .mutate_room_prompts(room_id, &req, actor)
            .map_err(|e| match e {
                crate::store::ChatStoreError::NotFound(m) => (404, m),
                crate::store::ChatStoreError::Conflict(m) => (409, m),
                crate::store::ChatStoreError::InvalidInput(m) => (400, m),
                other => (500, other.to_string()),
            })?;

        if changed {
            self.sync_room_prompts_to_sessions(room_id, &updated.room_prompts)
                .await
                .map_err(|e| (502, format!("同步房间公共 Prompt 到 Agent 会话失败: {e}")))?;

            self.emit_room_event(ChatroomEvent::RoomUpdated {
                room_id: room_id.to_string(),
                room: updated.clone(),
            });
            self.emit_flow_status(
                room_id,
                format!(
                    "[📌 公共 Prompt] {} {} (v{}, 公告 {} 条)",
                    actor,
                    describe_room_prompt_action(&action_for_log, index_for_log),
                    updated.room_prompts_version,
                    updated.room_prompts.len().saturating_sub(1)
                ),
            );
        }

        Ok(updated)
    }

    pub async fn handle_internal_room_prompt(
        &self,
        bearer_token: Option<&str>,
        req: InternalRoomPromptRequest,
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
        if action == "list" || action == "get" {
            let room = self
                .store
                .get_room(&active_room_id)
                .map_err(|e| (500, e.to_string()))?
                .ok_or_else(|| (404, format!("room {active_room_id} not found")))?;
            return Ok(format_room_prompts_response(&room));
        }

        let is_manager = agent.is_manager();
        let agents = self
            .store
            .list_room_agents(&active_room_id)
            .map_err(|e| (500, e.to_string()))?;
        let lead_agent = agents.first();
        let is_lead = !is_manager
            && lead_agent
                .map(|a| a.agent_id == agent.agent_id)
                .unwrap_or(false);

        match action.as_str() {
            "set_members" => {
                if !is_manager {
                    return Err((
                        403,
                        "Permission denied: only @Manager can call chatroom_room_prompt(action='set_members') to update [0] member roster info. Ask @Manager if team info needs updating.".to_string(),
                    ));
                }
            }
            "add" | "update" | "remove" | "clear_announcements" => {
                if !is_manager && !is_lead {
                    let lead_hint = lead_agent
                        .map(|a| format!("@{}", a.name))
                        .unwrap_or_else(|| "Default Room Lead".to_string());
                    return Err((
                        403,
                        format!(
                            "Permission denied: only @Manager or the Default Room Lead ({lead_hint}) can modify room announcements. Please ask them to update announcements."
                        ),
                    ));
                }
            }
            other => {
                return Err((
                    400,
                    format!(
                        "unsupported action '{other}' (expected 'list', 'set_members', 'add', 'update', 'remove', or 'clear_announcements')"
                    ),
                ));
            }
        }

        let mutation = RoomPromptMutationRequest {
            action: action.clone(),
            content: req.content,
            index: req.index,
            room_prompts: None,
            expected_version: req.expected_version,
        };
        let actor = format!("@{}", agent.display_name());
        let (updated, changed) = self
            .store
            .mutate_room_prompts(&active_room_id, &mutation, &actor)
            .map_err(|e| match e {
                crate::store::ChatStoreError::NotFound(m) => (404, m),
                crate::store::ChatStoreError::Conflict(m) => (409, m),
                crate::store::ChatStoreError::InvalidInput(m) => (400, m),
                other => (500, other.to_string()),
            })?;

        if changed {
            self.sync_room_prompts_to_sessions(&active_room_id, &updated.room_prompts)
                .await
                .map_err(|e| {
                    (
                        502,
                        format!("failed to propagate updated room_prompts to agent sessions: {e}"),
                    )
                })?;

            self.emit_room_event(ChatroomEvent::RoomUpdated {
                room_id: active_room_id.clone(),
                room: updated.clone(),
            });
            self.emit_flow_status(
                &active_room_id,
                format!(
                    "[📌 公共 Prompt] {} {} (v{}, 公告 {} 条)",
                    actor,
                    describe_room_prompt_action(&action, req.index),
                    updated.room_prompts_version,
                    updated.room_prompts.len().saturating_sub(1)
                ),
            );
        }

        Ok(format_room_prompts_response(&updated))
    }

    pub fn broadcast_agent_schedules_updated(&self, room_id: &str, agent_id: &str) {
        if let Ok(schedules) = self.store.list_agent_schedules(agent_id) {
            self.emit_room_event(ChatroomEvent::AgentSchedulesUpdated {
                room_id: room_id.to_string(),
                agent_id: agent_id.to_string(),
                schedules,
            });
        }
        if let Ok(Some(agent)) = self.store.get_agent(agent_id) {
            self.emit_agent_updated_everywhere(&agent);
        }
    }

    pub fn patch_agent_schedule_by_user(
        &self,
        agent_id: &str,
        schedule_id: &str,
        patch: PatchAgentScheduleRequest,
    ) -> anyhow::Result<AgentSchedule> {
        let mut sched = self
            .store
            .get_agent_schedule(schedule_id)?
            .ok_or_else(|| anyhow::anyhow!("schedule not found"))?;
        if sched.agent_id != agent_id {
            anyhow::bail!("schedule does not belong to target agent");
        }
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        if let Some(en) = patch.enabled {
            sched.enabled = en;
            if en && matches!(sched.spec, AgentScheduleSpec::Once { .. }) && sched.run_count > 0 {
                // Re-enabling a completed one-shot schedule runs it in 10 seconds
                sched.run_count = 0;
                sched.spec = AgentScheduleSpec::Once {
                    run_at_ms: now_ms + 10_000,
                };
            }
        }
        if let Some(t) = patch.title {
            if !t.trim().is_empty() {
                sched.title = t.trim().to_string();
            }
        }
        if let Some(p) = patch.task_prompt {
            if !p.trim().is_empty() {
                sched.task_prompt = p.trim().to_string();
            }
        }
        if let Some(dm) = patch.delivery_mode {
            sched.delivery_mode = dm;
        }
        if sched.enabled {
            let next_ms =
                compute_next_run_at_ms(&sched.spec, now_ms, sched.run_count, sched.max_runs)
                    .map_err(|e| anyhow::anyhow!(e))?;
            sched.next_run_at = next_ms.and_then(chrono::DateTime::from_timestamp_millis);
        }
        sched.updated_at = now;
        let updated = self.store.update_agent_schedule(&sched)?;
        self.broadcast_agent_schedules_updated(&sched.room_id, &sched.agent_id);
        Ok(updated)
    }

    pub fn delete_agent_schedule_by_user(
        &self,
        agent_id: &str,
        schedule_id: &str,
    ) -> anyhow::Result<Vec<AgentSchedule>> {
        let deleted = self
            .store
            .delete_agent_schedule(schedule_id, agent_id)?
            .ok_or_else(|| anyhow::anyhow!("schedule not found"))?;
        self.broadcast_agent_schedules_updated(&deleted.room_id, &deleted.agent_id);
        Ok(self.store.list_agent_schedules(agent_id)?)
    }

    pub async fn poll_due_agent_schedules(&self) {
        let now_ms = Utc::now().timestamp_millis();
        let Ok(due_list) = self.store.list_due_agent_schedules(now_ms) else {
            return;
        };
        for sched in due_list {
            let _ = self
                .trigger_agent_schedule(&sched.agent_id, &sched.schedule_id, false)
                .await;
        }
    }

    pub async fn trigger_agent_schedule(
        &self,
        agent_id: &str,
        schedule_id: &str,
        manual: bool,
    ) -> anyhow::Result<AgentSchedule> {
        let mut sched = self
            .store
            .get_agent_schedule(schedule_id)?
            .ok_or_else(|| anyhow::anyhow!("schedule not found"))?;
        if sched.agent_id != agent_id {
            anyhow::bail!("schedule does not belong to target agent");
        }
        let mut agent = self
            .store
            .get_agent_in_room(&sched.room_id, agent_id)?
            .or_else(|| self.store.get_agent(agent_id).ok().flatten())
            .ok_or_else(|| anyhow::anyhow!("agent not found"))?;
        let room = self
            .store
            .get_room(&sched.room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {} not found", sched.room_id))?;

        let now = Utc::now();
        let now_ms = now.timestamp_millis();

        if !agent.is_manager() && agent.active_room_id.as_deref() != Some(room.room_id.as_str()) {
            if self.is_agent_locked_at(&agent, now) {
                if manual {
                    anyhow::bail!(
                        "Agent @{} 当前锁定于其他房间或仍有任务/后台进程运行中，请先等待完成或解除锁定后再手动跨房间执行此定时任务",
                        agent.name
                    );
                }
                return Ok(sched);
            }
            if self.agent_has_active_work(&agent) {
                return Ok(sched);
            }
            agent = self
                .switch_agent_to_room(&agent.agent_id, &room.room_id, "scheduled_task", false)
                .await?;
        }

        let is_busy = agent.has_active_activation();

        if is_busy && !manual && sched.delivery_mode == ScheduleDeliveryMode::Pending {
            if let Ok(queues) = self
                .ragents_client
                .list_session_queues(&agent.active_session_id)
                .await
            {
                let already_queued = queues.pending.iter().any(|m| {
                    m.metadata.get("schedule_id").map(String::as_str)
                        == Some(sched.schedule_id.as_str())
                });
                if already_queued {
                    let next_ms = compute_next_run_at_ms(
                        &sched.spec,
                        now_ms,
                        sched.run_count,
                        sched.max_runs,
                    )
                    .ok()
                    .flatten();
                    sched.next_run_at = next_ms.and_then(chrono::DateTime::from_timestamp_millis);
                    sched.last_status = Some("skipped_already_queued".to_string());
                    sched.updated_at = now;
                    let updated = self.store.update_agent_schedule(&sched)?;
                    self.broadcast_agent_schedules_updated(&room.room_id, &agent.agent_id);
                    self.emit_flow_status(
                        &room.room_id,
                        format!(
                            "[⏰ 定时任务跳过] @{} 阻塞队列中已存在「{}」的待执行副本，本轮跳过重复入队",
                            agent.name, sched.title
                        ),
                    );
                    return Ok(updated);
                }
            }
        }

        sched.run_count += 1;
        sched.last_run_at = Some(now);
        sched.last_status = Some("triggered".to_string());
        let next_ms = compute_next_run_at_ms(&sched.spec, now_ms, sched.run_count, sched.max_runs)
            .ok()
            .flatten();
        sched.next_run_at = next_ms.and_then(chrono::DateTime::from_timestamp_millis);
        if sched.next_run_at.is_none() {
            sched.enabled = false;
            sched.last_status = Some("completed".to_string());
        }
        sched.updated_at = now;
        let updated_sched = self.store.update_agent_schedule(&sched)?;
        self.broadcast_agent_schedules_updated(&room.room_id, &agent.agent_id);

        let queue_kind = match updated_sched.delivery_mode {
            ScheduleDeliveryMode::Realtime => QueueKind::Realtime,
            ScheduleDeliveryMode::Pending => QueueKind::Pending,
        };
        let queue_tag = if queue_kind == QueueKind::Realtime {
            "实时插队"
        } else {
            "阻塞排队"
        };

        self.emit_flow_status(
            &room.room_id,
            format!(
                "[⏰ 定时任务触发 #{}] 投递给 @{} ({queue_tag}) 执行「{}」({})",
                updated_sched.run_count,
                agent.name,
                updated_sched.title,
                if manual {
                    "手动立即触发"
                } else {
                    &updated_sched.schedule_summary
                }
            ),
        );

        let unread = self
            .store
            .list_room_messages_for_member(&room.room_id, agent.last_delivered_seq, &agent)
            .unwrap_or_default();
        let max_seq = room.last_msg_seq;

        let mut payload_text = if !unread.is_empty() {
            let mut s = format_delivery_payload(
                &room,
                &agent,
                &unread,
                DeliveryMode::PeekAllowed { roll: 100 },
            );
            s.push_str("\n\n");
            s
        } else {
            String::new()
        };

        let cst_offset = chrono::FixedOffset::east_opt(DEFAULT_TZ_OFFSET_MINUTES * 60)
            .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
        let local_time_str = now
            .with_timezone(&cst_offset)
            .format("%Y-%m-%d %H:%M:%S UTC+8")
            .to_string();

        payload_text.push_str(&format!(
            "<scheduled_task_trigger schedule_id=\"{}\" title=\"{}\" schedule=\"{}\" run_count=\"{}\" triggered_at=\"{}\">\n\
Task Instructions:\n\
{}\n\
\n\
(Note: This turn was triggered by your scheduled task above. Execute any required tools or inspections in your private session. If your task instructions or findings require reporting to @Human or the chatroom, call `chatroom_speak`; if no public message is needed, finish your turn silently.)\n\
</scheduled_task_trigger>",
            updated_sched.schedule_id,
            updated_sched.title,
            updated_sched.schedule_summary,
            updated_sched.run_count,
            local_time_str,
            updated_sched.task_prompt
        ));

        let mut metadata = build_chatroom_queue_metadata(&unread, "schedule", false);
        metadata.insert("schedule_id".to_string(), updated_sched.schedule_id.clone());
        metadata.insert(
            "sender_name".to_string(),
            format!("⏰ 定时任务: {}", updated_sched.title),
        );
        metadata.insert(
            "preview".to_string(),
            format!(
                "[#{}] {}",
                updated_sched.run_count,
                updated_sched
                    .task_prompt
                    .chars()
                    .take(160)
                    .collect::<String>()
            ),
        );

        let updated_agent =
            self.store
                .advance_agent_delivery_cursor(&room.room_id, &agent.agent_id, max_seq)?;
        let _ = self
            .store
            .mark_membership_synced(&room.room_id, &agent.agent_id, max_seq);
        if !updated_agent.is_manager() {
            let lock_secs = self.effective_lock_timeout_secs(&updated_agent);
            let _ =
                self.store
                    .lock_agent_to_room(&updated_agent.agent_id, &room.room_id, lock_secs);
            self.record_activation_started_lock_snapshot(&updated_agent, true);
        }

        let resp = self
            .enqueue_agent_session_message(
                &updated_agent.agent_id,
                &updated_agent.active_session_id,
                queue_kind,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: payload_text }],
                    tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                    metadata,
                    model_override: None,
                },
                SpeakTrackKind::Unsupervised,
            )
            .await?;

        let mut final_agent = self
            .store
            .get_agent_in_room(&room.room_id, &updated_agent.agent_id)?
            .unwrap_or(updated_agent);
        if let Some(act_id) = resp.spawned_activation_id {
            if final_agent.runtime_state == AgentRuntimeState::Idle {
                if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                    &agent.agent_id,
                    AgentRuntimeState::Thinking,
                    Some(act_id),
                ) {
                    final_agent = thinking_agent;
                }
            }
        }
        self.emit_agent_updated_everywhere(&final_agent);

        Ok(updated_sched)
    }
}
