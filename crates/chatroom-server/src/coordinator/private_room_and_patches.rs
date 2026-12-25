use super::*;

impl RoomCoordinator {
    pub async fn create_private_room_for_agent(
        &self,
        agent_id: &str,
        req: CreatePrivateRoomRequest,
    ) -> Result<RoomDetailResponse, (u16, String)> {
        let agent = self
            .store
            .get_agent(agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {agent_id} not found")))?;

        if agent.is_manager() {
            return Err((
                400,
                "Room @Manager 绑定在所属房间，不支持创建独立私聊房".to_string(),
            ));
        }
        let agent = self.reconcile_agent_runtime_and_processes(&agent).await;
        let bg_count = self.agent_running_background_process_count(&agent.agent_id);
        if bg_count > 0 {
            return Err((
                409,
                format!(
                    "Agent @{} 当前仍有 {bg_count} 个后台进程正在运行，请先停止或等待其完成后再创建私聊房间",
                    agent.name
                ),
            ));
        }
        if agent.has_active_activation() {
            return Err((
                409,
                format!(
                    "Agent @{} 当前仍有回合正在执行，请等待其空闲后再创建私聊房间",
                    agent.name
                ),
            ));
        }
        if self.is_agent_locked_at(&agent, Utc::now()) {
            let locked_name = agent
                .active_room_id
                .as_deref()
                .and_then(|rid| self.store.get_room(rid).ok().flatten())
                .map(|r| r.name)
                .unwrap_or_else(|| "其他房间".to_string());
            return Err((
                409,
                format!(
                    "Agent @{} 当前仍锁定于「{}」，请先点击「释放」进入 Free 状态后再创建私聊房间",
                    agent.name, locked_name
                ),
            ));
        }

        // Resolve target node/workspace binding:
        // explicit request -> source_room -> current active_room -> agent's Pinned scheduling -> Floating
        let force_floating = req.node_id.as_deref() == Some("__floating__");
        let (target_node_id, target_ws) = if force_floating {
            (None, None)
        } else if req
            .node_id
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
            || req
                .workspace_path
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        {
            (
                req.node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                req.workspace_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            )
        } else {
            let candidate_room = req
                .source_room_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .filter(|rid| {
                    self.store
                        .is_agent_member_of_room(rid, agent_id)
                        .unwrap_or(false)
                })
                .and_then(|rid| self.store.get_room(rid).ok().flatten())
                .or_else(|| {
                    agent
                        .active_room_id
                        .as_deref()
                        .and_then(|rid| self.store.get_room(rid).ok().flatten())
                });
            if let Some(ref cr) = candidate_room {
                (cr.node_id.clone(), cr.workspace_path.clone())
            } else {
                match &agent.scheduling {
                    SchedulingMode::Pinned {
                        node_id,
                        workspace_path,
                    } => (
                        Some(node_id.as_str().to_string()),
                        Some(workspace_path.to_string_lossy().into_owned()),
                    ),
                    SchedulingMode::Floating { .. } => (None, None),
                }
            }
        };

        let existing_rooms = self.store.list_rooms().map_err(|e| (500, e.to_string()))?;
        let room_name = match req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => explicit.to_string(),
            None => {
                let base = format!("私聊 · @{}", agent.name);
                let mut candidate = base.clone();
                let mut suffix = 2u32;
                while existing_rooms
                    .iter()
                    .any(|r| r.name.trim().eq_ignore_ascii_case(&candidate))
                {
                    candidate = format!("{base} #{suffix}");
                    suffix += 1;
                }
                candidate
            }
        };

        let desc = format!("1 对 1 私聊房间（仅用户与 @{}）", agent.name);
        let mgr_settings = self
            .store
            .get_manager_settings()
            .map_err(|e| (500, e.to_string()))?;
        let limit = req
            .initial_context_limit
            .unwrap_or(mgr_settings.default_agent_join_context_limit)
            .clamp(1, 200);

        let room = self
            .store
            .create_room_with_prompts(&room_name, &desc, None)
            .map_err(|e| (500, e.to_string()))?;
        if target_node_id.is_some() || target_ws.is_some() {
            if let Err(err) = self.store.set_room_binding(
                &room.room_id,
                target_node_id.as_deref(),
                target_ws.as_deref(),
            ) {
                let _ = self.store.delete_room(&room.room_id);
                return Err((500, err.to_string()));
            }
        }

        if let Err(err) = self
            .store
            .attach_existing_agent_to_room(&room.room_id, agent_id, limit)
        {
            let _ = self.store.delete_room(&room.room_id);
            return Err((400, err.to_string()));
        }
        let _ = self
            .store
            .mark_membership_synced(&room.room_id, agent_id, 0);

        let switched = match self
            .switch_agent_to_room(agent_id, &room.room_id, "private_room_created", false)
            .await
        {
            Ok(ag) => ag,
            Err(err) => {
                let _ = self.store.delete_room(&room.room_id);
                return Err((500, err.to_string()));
            }
        };

        let updated_room = self
            .store
            .get_room(&room.room_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(room);
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: updated_room.room_id.clone(),
            room: updated_room.clone(),
        });
        self.emit_flow_status(
            &updated_room.room_id,
            format!(
                "[💬 私聊建房] 已创建 1v1 私聊房间「{}」，@{} 已携带完整上下文切入并锁定",
                updated_room.name, switched.name
            ),
        );

        let hydrated_agent = self.to_agent_public_hydrated(switched).await;
        let flow_logs = self.get_room_flow_logs(&updated_room.room_id);
        let pending_pool = self.build_room_pending_pool(&updated_room.room_id);
        Ok(RoomDetailResponse {
            room: updated_room,
            manager_agent: None,
            agents: vec![hydrated_agent],
            messages: vec![],
            has_earlier_messages: false,
            earliest_loaded_seq: None,
            total_messages: 0,
            flow_logs,
            pending_pool,
        })
    }

    pub async fn release_agent_lock(
        &self,
        agent_id: &str,
        cancel_active: bool,
    ) -> anyhow::Result<RoomAgent> {
        let existing = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;
        if existing.is_manager() {
            anyhow::bail!("Room @Manager 绑定在所属房间，不支持解除锁定");
        }
        if cancel_active {
            if let Some(ref act_id) = existing.active_activation_id {
                let _ = self.ragents_client.cancel_activation(act_id).await;
            }
        }
        self.activation_lock_snapshots
            .lock()
            .expect("activation_lock_snapshots mutex poisoned")
            .remove(agent_id);
        self.silent_peek_agents
            .lock()
            .expect("silent_peek_agents mutex poisoned")
            .remove(agent_id);
        self.known_locked_agents
            .lock()
            .expect("known_locked_agents mutex poisoned")
            .remove(agent_id);

        let released = self.store.release_agent_room_lock(agent_id)?;
        let has_active_work = self.agent_has_active_work(&released);
        if has_active_work {
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .insert(released.agent_id.clone());
            if let Some(ref rid) = released.active_room_id {
                self.emit_flow_status(
                    rid,
                    format!(
                        "[🔓 清除空闲计时] @{} 仍在执行任务/后台进程中，待全部任务完成后将直接进入 Free 状态",
                        released.name
                    ),
                );
            }
        } else if let Some(ref rid) = released.active_room_id {
            self.emit_flow_status(
                rid,
                format!(
                    "[🔓 手动释放] @{} 已被手动解除当前房间锁定，进入 Free 状态",
                    released.name
                ),
            );
        }
        self.sync_agent_chatroom_context(&released.agent_id).await;
        self.emit_agent_updated_everywhere(&released);

        if !self.is_agent_locked_at(&released, Utc::now()) {
            let coord = self.clone();
            let ag_clone = released.clone();
            tokio::spawn(async move {
                let _ = coord.evaluate_free_agent_dispatch(&ag_clone).await;
            });
        }
        Ok(released)
    }

    pub async fn patch_agent_global(
        &self,
        agent_id: &str,
        patch: PatchAgentRequest,
    ) -> anyhow::Result<RoomAgent> {
        let existing = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;

        let prompt_changed = patch
            .persona_prompt
            .as_ref()
            .map(|p| p.trim() != existing.persona_prompt.trim())
            .unwrap_or(false);

        let updated = self
            .store
            .update_agent_model_and_reasoning(agent_id, patch)?;
        let reasoning_cfg = build_reasoning_config(
            updated.reasoning_effort.as_deref(),
            updated.reasoning_summary.as_deref(),
        );
        let _ = self
            .ragents_client
            .patch_session(
                &updated.active_session_id,
                PatchSessionRequest {
                    metadata: None,
                    mut_spec: Some(SessionMutSpecPatch {
                        desired_phase: None,
                        system_prompt: if prompt_changed {
                            Some(Some(updated.persona_prompt.clone()))
                        } else {
                            None
                        },
                        model: Some(Some(ModelRequestSpec {
                            name: updated.model.clone(),
                            temperature: None,
                            max_output_tokens: None,
                            reasoning: reasoning_cfg,
                            built_in_tools: build_built_in_tools(updated.web_search),
                        })),
                        ..Default::default()
                    }),
                },
            )
            .await;

        self.sync_agent_chatroom_context(&updated.agent_id).await;
        self.emit_agent_updated_everywhere(&updated);
        Ok(updated)
    }

    pub async fn patch_agent_in_room(
        &self,
        room_id: &str,
        agent_id: &str,
        patch: PatchAgentRequest,
    ) -> anyhow::Result<RoomAgent> {
        let existing = self
            .store
            .get_agent_in_room(room_id, agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} does not belong to room {room_id}"))?;
        let _ = existing;
        let updated = self.patch_agent_global(agent_id, patch).await?;
        Ok(self
            .store
            .get_agent_in_room(room_id, agent_id)?
            .unwrap_or(updated))
    }

    pub async fn patch_room_and_sync(
        &self,
        room_id: &str,
        patch: PatchRoomRequest,
    ) -> anyhow::Result<Room> {
        let name_changed = patch.name.is_some();
        let updated = self.store.patch_room(room_id, patch)?;
        if name_changed {
            if let Ok(Some(mgr)) = self.store.get_room_manager_agent(room_id) {
                self.sync_agent_chatroom_context(&mgr.agent_id).await;
                self.emit_agent_updated_everywhere(&mgr);
            }
            if let Ok(members) = self.store.list_room_agents(room_id) {
                for m in members {
                    self.sync_agent_chatroom_context(&m.agent_id).await;
                    self.emit_agent_updated_everywhere(&m);
                }
            }
        }
        Ok(updated)
    }

    pub async fn remove_agent_from_room(
        &self,
        room_id: &str,
        agent_id: &str,
    ) -> anyhow::Result<()> {
        if let Ok(Some(ag)) = self.store.get_agent(agent_id) {
            if ag.is_manager() {
                anyhow::bail!("cannot remove built-in @Manager agent");
            }
            // If this agent is currently active in `room_id`, save its session permissions first
            // so shared-workspace rooms keep their grants and cancel any running activation cleanly.
            if ag.active_room_id.as_deref() == Some(room_id) {
                if let Some(ref act_id) = ag.active_activation_id {
                    let _ = self.ragents_client.cancel_activation(act_id).await;
                }
                if let (Ok(Some(room)), Ok(Some(sess))) = (
                    self.store.get_room(room_id),
                    self.ragents_client.get_session(&ag.active_session_id).await,
                ) {
                    let (pk_node, pk_ws) = crate::store::permission_key_for_room(&room);
                    let _ = self.store.save_agent_workspace_permissions(
                        agent_id,
                        &pk_node,
                        &pk_ws,
                        &sess.mut_spec.permissions,
                    );
                }
            }
        }

        let res = self.store.remove_agent_from_room(room_id, agent_id)?;
        if res.deleted_agent || res.removed_agent.active_room_id.is_none() {
            let _ = self
                .ragents_client
                .patch_session(
                    &res.removed_agent.active_session_id,
                    PatchSessionRequest {
                        metadata: None,
                        mut_spec: Some(SessionMutSpecPatch {
                            desired_phase: Some(DesiredSessionPhase::Closed),
                            ..Default::default()
                        }),
                    },
                )
                .await;
        }
        self.emit_room_event(ChatroomEvent::AgentRemoved {
            room_id: room_id.to_string(),
            agent_id: agent_id.to_string(),
        });
        if res.deleted_agent {
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .remove(agent_id);
            self.activation_lock_snapshots
                .lock()
                .expect("activation_lock_snapshots mutex poisoned")
                .remove(agent_id);
            self.silent_peek_agents
                .lock()
                .expect("silent_peek_agents mutex poisoned")
                .remove(agent_id);
            self.clear_agent_running_background_processes(agent_id);
            self.emit_room_event(ChatroomEvent::GlobalAgentRemoved {
                agent_id: agent_id.to_string(),
            });
        } else {
            if res.removed_agent.active_room_id.is_none() {
                self.clear_agent_running_background_processes(agent_id);
                self.activation_lock_snapshots
                    .lock()
                    .expect("activation_lock_snapshots mutex poisoned")
                    .remove(agent_id);
                self.silent_peek_agents
                    .lock()
                    .expect("silent_peek_agents mutex poisoned")
                    .remove(agent_id);
            }
            self.sync_agent_chatroom_context(agent_id).await;
            self.emit_agent_updated_everywhere(&res.removed_agent);
            if res.removed_agent.active_room_id.is_none()
                && !self.is_agent_locked_at(&res.removed_agent, Utc::now())
            {
                let coord = self.clone();
                let ag_clone = res.removed_agent.clone();
                tokio::spawn(async move {
                    let _ = coord.evaluate_free_agent_dispatch(&ag_clone).await;
                });
            }
        }
        if let Ok(Some(room)) = self.store.get_room(room_id) {
            self.emit_room_event(ChatroomEvent::RoomUpdated {
                room_id: room_id.to_string(),
                room,
            });
        }
        Ok(())
    }

    pub async fn delete_room_and_sessions(&self, room_id: &str) -> anyhow::Result<()> {
        // Save session permissions for agents currently active in `room_id` before deleting.
        if let Ok(Some(room)) = self.store.get_room(room_id) {
            let (pk_node, pk_ws) = crate::store::permission_key_for_room(&room);
            if let Ok(members) = self.store.list_room_agents(room_id) {
                for ag in members {
                    if ag.active_room_id.as_deref() == Some(room_id) {
                        if let Some(ref act_id) = ag.active_activation_id {
                            let _ = self.ragents_client.cancel_activation(act_id).await;
                        }
                        if let Ok(Some(sess)) =
                            self.ragents_client.get_session(&ag.active_session_id).await
                        {
                            let _ = self.store.save_agent_workspace_permissions(
                                &ag.agent_id,
                                &pk_node,
                                &pk_ws,
                                &sess.mut_spec.permissions,
                            );
                        }
                    }
                }
            }
        }

        let deleted = self.store.delete_room(room_id)?;
        if let Some(mgr) = deleted.manager_agent {
            let _ = self
                .ragents_client
                .patch_session(
                    &mgr.active_session_id,
                    PatchSessionRequest {
                        metadata: None,
                        mut_spec: Some(SessionMutSpecPatch {
                            desired_phase: Some(DesiredSessionPhase::Closed),
                            ..Default::default()
                        }),
                    },
                )
                .await;
        }
        for res in deleted.affected_agents {
            let ag = res.removed_agent;
            if res.deleted_agent || ag.active_room_id.is_none() {
                let _ = self
                    .ragents_client
                    .patch_session(
                        &ag.active_session_id,
                        PatchSessionRequest {
                            metadata: None,
                            mut_spec: Some(SessionMutSpecPatch {
                                desired_phase: Some(DesiredSessionPhase::Closed),
                                ..Default::default()
                            }),
                        },
                    )
                    .await;
            }
            if res.deleted_agent {
                self.known_locked_agents
                    .lock()
                    .expect("known_locked_agents mutex poisoned")
                    .remove(&ag.agent_id);
                self.activation_lock_snapshots
                    .lock()
                    .expect("activation_lock_snapshots mutex poisoned")
                    .remove(&ag.agent_id);
                self.silent_peek_agents
                    .lock()
                    .expect("silent_peek_agents mutex poisoned")
                    .remove(&ag.agent_id);
                self.clear_agent_running_background_processes(&ag.agent_id);
                self.emit_room_event(ChatroomEvent::GlobalAgentRemoved {
                    agent_id: ag.agent_id,
                });
            } else {
                if ag.active_room_id.is_none() {
                    self.clear_agent_running_background_processes(&ag.agent_id);
                    self.activation_lock_snapshots
                        .lock()
                        .expect("activation_lock_snapshots mutex poisoned")
                        .remove(&ag.agent_id);
                    self.silent_peek_agents
                        .lock()
                        .expect("silent_peek_agents mutex poisoned")
                        .remove(&ag.agent_id);
                }
                self.sync_agent_chatroom_context(&ag.agent_id).await;
                self.emit_agent_updated_everywhere(&ag);
                if ag.active_room_id.is_none() && !self.is_agent_locked_at(&ag, Utc::now()) {
                    let coord = self.clone();
                    tokio::spawn(async move {
                        let _ = coord.evaluate_free_agent_dispatch(&ag).await;
                    });
                }
            }
        }
        Ok(())
    }
}
