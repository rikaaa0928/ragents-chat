use super::*;

impl RoomCoordinator {
    pub async fn post_human_message(
        &self,
        room_id: &str,
        req: PostMessageRequest,
    ) -> anyhow::Result<RoomMessage> {
        let agents = self.store.list_room_agents(room_id)?;
        let mgr_name = self.store.get_room_manager_agent(room_id)?.map(|m| m.name);
        let mut mentions =
            parse_mentions(&req.content, &req.mentions, &agents, mgr_name.as_deref());

        // Single-chat rule: if the room has only 1 agent and the human didn't explicitly @Manager or @Agent,
        // automatically @ that sole agent!
        if mentions.is_empty() && agents.len() == 1 {
            mentions.push(agents[0].name.clone());
        }

        let visible_to =
            resolve_explicit_mentions(&req.visible_to, &agents, None, mgr_name.as_deref());
        // Realtime delivery only applies to explicitly @mentioned targets; unmentioned members (or broadcasts with no @mentions) always treat it as non-realtime.
        let has_agent_mention = mentions.iter().any(|m| !m.eq_ignore_ascii_case("Human"));
        let effective_is_realtime = req.is_realtime && has_agent_mention;
        let (msg, updated_room) = self.store.append_message(
            room_id,
            SenderKind::Human,
            "human",
            if req.sender_name.trim().is_empty() {
                "Human"
            } else {
                req.sender_name.trim()
            },
            req.content,
            mentions,
            visible_to,
            req.reply_to_seq,
            effective_is_realtime,
            None,
            None,
        )?;

        self.emit_room_event(ChatroomEvent::MessagePosted {
            room_id: room_id.to_string(),
            message: msg.clone(),
        });
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: room_id.to_string(),
            room: updated_room,
        });

        self.dispatch_after_message(msg.clone()).await;
        Ok(msg)
    }

    pub async fn handle_internal_manager_add_agent(
        &self,
        bearer_token: Option<&str>,
        req: InternalManagerAddAgentRequest,
    ) -> Result<RoomAgentPublic, (u16, String)> {
        let mgr_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("manager agent {} not found", req.agent_id)))?;

        if !mgr_agent.is_manager()
            || mgr_agent.scope_room_id.as_deref() != Some(req.room_id.as_str())
        {
            return Err((
                403,
                "only room @Manager can call chatroom_add_agent".to_string(),
            ));
        }

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &mgr_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let room = self
            .store
            .get_room(&req.room_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("room {} not found", req.room_id)))?;

        let clean_name = crate::store::validate_standard_agent_name(&req.name)
            .map_err(|e| (400, e.to_string()))?;

        let existing_agents = self
            .store
            .list_room_agents(&req.room_id)
            .map_err(|e| (500, e.to_string()))?;
        if let Some(existing) = existing_agents
            .into_iter()
            .find(|a| a.name.eq_ignore_ascii_case(&clean_name))
        {
            return Ok(self.to_agent_public(existing));
        }

        if let Some(dup) = self
            .store
            .get_agent_by_name_any_room(&clean_name)
            .map_err(|e| (500, e.to_string()))?
        {
            let prefix = crate::store::sanitize_room_name_for_manager(&room.name);
            return Err((
                409,
                format!(
                    "Agent name '{}' already exists globally (another room's agent). @Manager can only create new agents for its own room and cannot view or invite agents from other rooms. Please pick a unique room-prefixed name such as '{}_{}'.",
                    dup.name, prefix, clean_name
                ),
            ));
        }

        let available_models: Vec<String> = self
            .ragents_client
            .list_models()
            .await
            .map(|resp| resp.models.into_iter().map(|m| m.id).collect())
            .unwrap_or_default();
        let mgr_settings = self
            .store
            .get_manager_settings()
            .map_err(|e| (500, e.to_string()))?;

        let model_to_use = req
            .model
            .filter(|m| {
                !m.trim().is_empty()
                    && (available_models.is_empty() || available_models.contains(m))
            })
            .or_else(|| Some(mgr_settings.default_agent_model.clone()));

        let created = self
            .create_agent_in_room(
                &req.room_id,
                CreateAgentRequest {
                    name: clean_name,
                    role_title: req.role_title,
                    avatar: if req.avatar.trim().is_empty() {
                        "🤖".to_string()
                    } else {
                        req.avatar
                    },
                    persona_prompt: req.persona_prompt,
                    model: model_to_use,
                    reasoning_effort: mgr_settings.default_reasoning_effort,
                    reasoning_summary: mgr_settings.default_reasoning_summary,
                    web_search: Some(mgr_settings.default_web_search),
                    prompt_hint: Some(mgr_settings.default_prompt_hint),
                    node_id: None,
                    workspace_path: None,
                    room_lock_secs: None,
                },
                "manager",
            )
            .await
            .map_err(|e| (400, e.to_string()))?;

        self.emit_flow_status(
            &req.room_id,
            format!(
                "[🎩 管家加人] @Manager 调用 chatroom_add_agent 创建了 @{} ({}, model={})",
                created.name, created.role_title, created.model
            ),
        );

        Ok(self.to_agent_public(created))
    }

    pub async fn handle_internal_manager_remove_agent(
        &self,
        bearer_token: Option<&str>,
        req: InternalManagerRemoveAgentRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let mgr_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("manager agent {} not found", req.agent_id)))?;

        if !mgr_agent.is_manager()
            || mgr_agent.scope_room_id.as_deref() != Some(req.room_id.as_str())
        {
            return Err((
                403,
                "only room @Manager can call chatroom_remove_agent".to_string(),
            ));
        }

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &mgr_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let target_clean = req.target_name.trim().trim_start_matches('@');
        let existing_agents = self
            .store
            .list_room_agents(&req.room_id)
            .map_err(|e| (500, e.to_string()))?;
        let target = existing_agents
            .into_iter()
            .find(|a| a.name.eq_ignore_ascii_case(target_clean) || a.agent_id == target_clean)
            .ok_or_else(|| {
                (
                    404,
                    format!("agent '{}' not found in room", req.target_name),
                )
            })?;

        self.remove_agent_from_room(&req.room_id, &target.agent_id)
            .await
            .map_err(|e| (400, e.to_string()))?;

        self.emit_flow_status(
            &req.room_id,
            format!(
                "[🎩 管家移人] @Manager 调用 chatroom_remove_agent 移除了 @{} ({})",
                target.name, target.role_title
            ),
        );

        Ok(serde_json::json!({
            "ok": true,
            "removed_agent_id": target.agent_id,
            "removed_name": target.name,
        }))
    }

    pub async fn handle_internal_manager_room_info(
        &self,
        bearer_token: Option<&str>,
        req: InternalManagerRoomInfoRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let mgr_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("manager agent {} not found", req.agent_id)))?;

        if !mgr_agent.is_manager()
            || mgr_agent.scope_room_id.as_deref() != Some(req.room_id.as_str())
        {
            return Err((
                403,
                "only room @Manager can call chatroom_room_info".to_string(),
            ));
        }

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &mgr_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let room = self
            .store
            .get_room(&req.room_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("room {} not found", req.room_id)))?;
        let agents = self
            .store
            .list_room_agents(&req.room_id)
            .map_err(|e| (500, e.to_string()))?;
        let mut schedules = Vec::new();
        for a in &agents {
            if let Ok(list) = self.store.list_agent_schedules(&a.agent_id) {
                for s in list {
                    if s.room_id == req.room_id {
                        schedules.push(s);
                    }
                }
            }
        }
        let pending_pool = self.build_room_pending_pool(&req.room_id);
        let mgr_settings = self
            .store
            .get_manager_settings()
            .map_err(|e| (500, e.to_string()))?;
        let available_models: Vec<String> = self
            .ragents_client
            .list_models()
            .await
            .map(|resp| resp.models.into_iter().map(|m| m.id).collect())
            .unwrap_or_default();
        let cluster_nodes: Vec<serde_json::Value> = self
            .ragents_client
            .list_nodes()
            .await
            .map(|nodes| {
                nodes
                    .into_iter()
                    .map(|n| {
                        let status = n.status;
                        serde_json::json!({
                            "node_id": n.metadata.id,
                            "phase": format!("{:?}", status.phase),
                            "hostname": status.hostname,
                            "os": status.os,
                            "arch": status.arch,
                            "default_model": status.default_model,
                            "supported_models": status.supported_models,
                            "allowed_workspace_dirs": status.allowed_workspace_dirs,
                            "installed_extensions": status.installed_extensions,
                            "active_runners": status.active_runners,
                            "max_concurrent_runners": status.max_concurrent_runners,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let agent_name_map: std::collections::HashMap<&str, &str> = agents
            .iter()
            .map(|a| (a.agent_id.as_str(), a.name.as_str()))
            .collect();
        let now = Utc::now();

        let agents_json: Vec<serde_json::Value> = agents
            .iter()
            .enumerate()
            .map(|(idx, a)| {
                let is_active_here = a.active_room_id.as_deref() == Some(room.room_id.as_str());
                let is_free = !self.is_agent_locked_at(a, now);
                let has_active_work = self.agent_has_active_work(a);
                let running_bg_count = self.agent_running_background_process_count(&a.agent_id);
                let room_locked_until = if has_active_work {
                    None
                } else {
                    a.room_locked_until
                };
                let active_room_name = a.active_room_id.as_deref().and_then(|rid| {
                    if rid == room.room_id {
                        Some(room.name.clone())
                    } else {
                        self.store.get_room(rid).ok().flatten().map(|r| r.name)
                    }
                });
                serde_json::json!({
                    "index": idx,
                    "is_default_lead": idx == 0,
                    "agent_id": a.agent_id,
                    "name": a.name,
                    "role_title": a.role_title,
                    "avatar": a.avatar,
                    "model": a.model,
                    "reasoning_effort": a.reasoning_effort,
                    "reasoning_summary": a.reasoning_summary,
                    "web_search": a.web_search,
                    "prompt_hint": a.prompt_hint,
                    "runtime_state": a.runtime_state.as_str(),
                    "is_active_here": is_active_here,
                    "active_room_id": a.active_room_id,
                    "active_room_name": active_room_name,
                    "is_free": is_free,
                    "room_locked_until": room_locked_until,
                    "running_background_process_count": running_bg_count,
                    "active_session_id": a.active_session_id.as_str(),
                    "active_activation_id": a.active_activation_id.as_ref().map(|x| x.as_str()),
                    "last_delivered_seq": a.last_delivered_seq,
                    "persona_prompt": a.persona_prompt,
                    "created_by": a.created_by,
                    "created_at": a.created_at,
                })
            })
            .collect();

        let schedules_json: Vec<serde_json::Value> = schedules
            .into_iter()
            .map(|s| {
                serde_json::json!({
                    "schedule_id": s.schedule_id,
                    "agent_id": s.agent_id,
                    "agent_name": agent_name_map.get(s.agent_id.as_str()).copied().unwrap_or(""),
                    "title": s.title,
                    "schedule_summary": s.schedule_summary,
                    "delivery_mode": s.delivery_mode,
                    "enabled": s.enabled,
                    "run_count": s.run_count,
                    "next_run_at": s.next_run_at,
                    "last_status": s.last_status,
                })
            })
            .collect();

        Ok(serde_json::json!({
            "room": {
                "room_id": room.room_id,
                "name": room.name,
                "suggested_agent_prefix": format!("{}_", crate::store::sanitize_room_name_for_manager(&room.name)),
                "description": room.description,
                "node_id": room.node_id,
                "workspace_path": room.workspace_path,
                "room_tmp_dir": room_tmp_dir,
                "last_msg_seq": room.last_msg_seq,
                "peek_enabled": room.peek_enabled,
                "peek_idle_mode": room.peek_idle_mode,
                "peek_idle_secs": room.peek_idle_secs,
                "peek_msg_interval": room.peek_msg_interval,
                "non_peek_context_limit": room.non_peek_context_limit,
                "interject_enabled": room.interject_enabled,
                "mute_probability": room.mute_probability,
                "max_agent_relay_depth": room.max_agent_relay_depth,
                "consecutive_agent_msgs": room.consecutive_agent_msgs,
                "created_at": room.created_at,
                "updated_at": room.updated_at,
            },
            "room_prompts": format_room_prompts_response(&room),
            "manager_agent": {
                "agent_id": mgr_agent.agent_id,
                "name": "Manager",
                "stored_name": mgr_agent.name,
                "role_title": mgr_agent.role_title,
                "model": mgr_agent.model,
                "reasoning_effort": mgr_agent.reasoning_effort,
                "reasoning_summary": mgr_agent.reasoning_summary,
                "web_search": mgr_agent.web_search,
                "runtime_state": mgr_agent.runtime_state.as_str(),
                "last_delivered_seq": mgr_agent.last_delivered_seq,
                "active_session_id": mgr_agent.active_session_id.as_str(),
            },
            "agents": agents_json,
            "schedules": schedules_json,
            "pending_pool": {
                "total_undelivered_messages": pending_pool.total_undelivered_messages,
                "per_agent": pending_pool.per_agent,
            },
            "cluster_nodes": cluster_nodes,
            "available_models": available_models,
            "default_agent_model": mgr_settings.default_agent_model,
        }))
    }
}
