use super::*;

impl RoomCoordinator {
    pub async fn switch_agent_to_room(
        &self,
        agent_id: &str,
        target_room_id: &str,
        reason: &str,
        deliver_entry_context: bool,
    ) -> anyhow::Result<RoomAgent> {
        let switch_lock = self.agent_switch_lock(agent_id);
        let _guard = switch_lock.lock().await;

        let agent = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;
        if agent.is_manager() {
            anyhow::bail!("Room Manager 无法切换到其他房间");
        }
        let target_room = self
            .store
            .get_room(target_room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {target_room_id} not found"))?;
        if !self
            .store
            .is_agent_member_of_room(target_room_id, agent_id)?
        {
            anyhow::bail!(
                "Agent @{} 未加入目标房间「{}」，禁止进入",
                agent.name,
                target_room.name
            );
        }

        let mgr = self.store.get_manager_settings()?;
        let lock_secs = agent
            .room_lock_secs
            .unwrap_or(mgr.default_agent_room_lock_secs);

        if agent.active_room_id.as_deref() == Some(target_room_id) {
            let locked = self
                .store
                .lock_agent_to_room(agent_id, target_room_id, lock_secs)?;
            let _ = self.store.set_agent_pending_handoff(agent_id, None);
            if lock_secs > 0 {
                self.known_locked_agents
                    .lock()
                    .expect("known_locked_agents mutex poisoned")
                    .insert(agent_id.to_string());
            }
            self.sync_agent_chatroom_context(agent_id).await;
            self.emit_agent_updated_everywhere(&locked);
            if deliver_entry_context {
                let _ = self
                    .deliver_entry_batch_after_switch(&target_room, &locked, reason)
                    .await;
            }
            return Ok(self.store.get_agent(agent_id)?.unwrap_or(locked));
        }

        let old_room_id_opt = agent.active_room_id.clone();
        let old_sid = agent.active_session_id.clone();

        if let Some(ref old_rid) = old_room_id_opt {
            self.cancel_agent_per_agent_timer(old_rid, agent_id);
            {
                let mut peek_guard = self
                    .room_peek_states
                    .lock()
                    .expect("room_peek_states mutex poisoned");
                if let Some(st) = peek_guard.get_mut(old_rid) {
                    st.eligible_queue.retain(|(id, _)| id != agent_id);
                    st.muted_queue.retain(|(id, _)| id != agent_id);
                    if st.active_peeking_agent_id.as_deref() == Some(agent_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
            }
            let _ = self.store.discard_room_unpeeked_messages(old_rid, agent_id);
            self.emit_flow_status(
                old_rid,
                format!(
                    "[🚪 离开房间] @{} 离开本房间并进入「{}」({})，已丢弃未窥屏积压消息",
                    agent.name, target_room.name, reason
                ),
            );
        }

        let old_sess_opt = self
            .ragents_client
            .get_session(&old_sid)
            .await
            .ok()
            .flatten();
        if let Some(ref old_sess) = old_sess_opt {
            if let Some(ref old_rid) = old_room_id_opt {
                if let Ok(Some(old_room)) = self.store.get_room(old_rid) {
                    let (pk_node, pk_ws) = crate::store::permission_key_for_room(&old_room);
                    let _ = self.store.save_agent_workspace_permissions(
                        agent_id,
                        &pk_node,
                        &pk_ws,
                        &old_sess.mut_spec.permissions,
                    );
                }
            }
        }

        let effective_count = old_sess_opt
            .as_ref()
            .map(|s| s.status.effective_context_item_count)
            .unwrap_or(0);
        let sources = if effective_count > 0 {
            vec![SessionSource {
                kind: SessionSourceKind::ContinuedFrom,
                session_id: old_sid.clone(),
                from_context_pos: ContextPos::new(0),
                through_context_pos: ContextPos::new(effective_count - 1),
            }]
        } else {
            vec![]
        };

        let target_scheduling = match (&target_room.node_id, &target_room.workspace_path) {
            (Some(nid), Some(ws)) => SchedulingMode::Pinned {
                node_id: NodeId::new(nid.clone()),
                workspace_path: PathBuf::from(ws),
            },
            _ => SchedulingMode::Floating {
                node_selector: BTreeMap::new(),
            },
        };

        let (target_pk_node, target_pk_ws) = crate::store::permission_key_for_room(&target_room);
        let restored_permissions = self
            .store
            .load_agent_workspace_permissions(agent_id, &target_pk_node, &target_pk_ws)?
            .unwrap_or_default();

        let target_tmp_dir = Self::room_tmp_dir(&target_room.room_id);
        let extra_tmp_dirs = vec![PathBuf::from(&target_tmp_dir)];

        let chatroom_id = Self::chatroom_extension_id();
        let browser_id = Self::browser_extension_id();
        let sess_hist_id = CanonicalExtensionId::parse("session_history").expect("valid id");
        let perms_id = CanonicalExtensionId::parse("permissions").expect("valid id");
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let cluster_ids: HashSet<String> = cluster_public
            .iter()
            .map(|e| e.id.canonical_full())
            .collect();
        let mut base_extensions = old_sess_opt
            .as_ref()
            .map(|s| s.mut_spec.extensions.clone())
            .unwrap_or_else(|| mgr.default_extensions.clone());
        base_extensions.retain(|e| {
            e.id != chatroom_id
                && e.id != browser_id
                && (cluster_ids.is_empty() || cluster_ids.contains(&e.id.canonical_full()))
        });
        if cluster_ids.contains(&browser_id.canonical_full()) {
            self.apply_browser_extension_spec(
                &mut base_extensions,
                &target_room.room_id,
                &agent.agent_id,
                &agent.name,
                &agent.agent_secret_token,
            );
        }
        if (cluster_ids.is_empty() || cluster_ids.contains(&sess_hist_id.canonical_full()))
            && !base_extensions.iter().any(|e| e.id == sess_hist_id)
        {
            base_extensions.push(SessionExtensionOverride {
                id: sess_hist_id,
                enabled: Some(true),
                config_patch: None,
            });
        }
        if (cluster_ids.is_empty() || cluster_ids.contains(&perms_id.canonical_full()))
            && !base_extensions.iter().any(|e| e.id == perms_id)
        {
            base_extensions.push(SessionExtensionOverride {
                id: perms_id,
                enabled: Some(true),
                config_patch: None,
            });
        }

        // Build chatroom config reflecting target room as active
        let mut preview_agent = agent.clone();
        preview_agent.active_room_id = Some(target_room.room_id.clone());
        preview_agent.room_locked_until = if lock_secs > 0 {
            Some(Utc::now() + chrono::Duration::seconds(lock_secs as i64))
        } else {
            None
        };
        let chatroom_cfg = self.build_chatroom_extension_config(&preview_agent, &target_room);
        base_extensions.push(SessionExtensionOverride {
            id: chatroom_id,
            enabled: Some(true),
            config_patch: Some(chatroom_cfg),
        });

        let mut labels = BTreeMap::new();
        labels.insert(
            "ragents.chat.room_id".to_string(),
            target_room.room_id.clone(),
        );
        labels.insert(
            "ragents.chat.room_name".to_string(),
            target_room.name.clone(),
        );
        labels.insert("ragents.chat.agent_id".to_string(), agent.agent_id.clone());
        labels.insert("ragents.chat.agent_name".to_string(), agent.name.clone());
        labels.insert(
            "ragents.chat.role_title".to_string(),
            agent.role_title.clone(),
        );
        let bound_node_id = if target_room.workspace_path.is_none() {
            target_room.node_id.clone().map(NodeId::new)
        } else {
            None
        };

        let reasoning_cfg = build_reasoning_config(
            agent.reasoning_effort.as_deref(),
            agent.reasoning_summary.as_deref(),
        );
        let created_sess = self
            .ragents_client
            .create_session(CreateSessionRequest {
                session_id: None,
                metadata: CreateMetadata {
                    labels,
                    ..Default::default()
                },
                spec: SessionSpec {
                    scheduling: target_scheduling.clone(),
                    sources,
                    producer: None,
                },
                mut_spec: SessionMutSpec {
                    desired_phase: DesiredSessionPhase::Open,
                    bound_node_id,
                    system_prompt: Some(agent.persona_prompt.clone()),
                    model: Some(ModelRequestSpec {
                        name: agent.model.clone(),
                        temperature: None,
                        max_output_tokens: None,
                        reasoning: reasoning_cfg,
                        built_in_tools: build_built_in_tools(agent.web_search),
                    }),
                    extensions: base_extensions,
                    permissions: restored_permissions,
                    extra_tmp_dirs,
                    tolerations: vec![],
                },
                initial_message: None,
            })
            .await?;

        let new_sid = SessionId::new(created_sess.session.metadata.id);
        let _ = self
            .ragents_client
            .patch_session(
                &old_sid,
                PatchSessionRequest {
                    metadata: None,
                    mut_spec: Some(SessionMutSpecPatch {
                        desired_phase: Some(DesiredSessionPhase::Closed),
                        ..Default::default()
                    }),
                },
            )
            .await;
        self.clear_agent_running_background_processes(agent_id);
        self.activation_lock_snapshots
            .lock()
            .expect("activation_lock_snapshots mutex poisoned")
            .remove(agent_id);
        self.silent_peek_agents
            .lock()
            .expect("silent_peek_agents mutex poisoned")
            .remove(agent_id);

        let switched_agent = self.store.record_agent_room_switch(
            agent_id,
            &target_room.room_id,
            &target_room.name,
            new_sid,
            target_scheduling,
            lock_secs,
            old_room_id_opt.as_deref(),
        )?;
        if lock_secs > 0 {
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .insert(agent_id.to_string());
        }

        self.emit_flow_status(
            &target_room.room_id,
            format!(
                "[🚪 进入房间] @{} 已切换进入「{}」({})，已继承 {} 条历史上下文并锁定 {}s",
                switched_agent.name, target_room.name, reason, effective_count, lock_secs
            ),
        );
        self.sync_agent_chatroom_context(agent_id).await;
        self.emit_agent_updated_everywhere(&switched_agent);

        if deliver_entry_context {
            let _ = self
                .deliver_entry_batch_after_switch(&target_room, &switched_agent, reason)
                .await;
        }
        Ok(self.store.get_agent(agent_id)?.unwrap_or(switched_agent))
    }

    pub(super) async fn deliver_entry_batch_after_switch(
        &self,
        room: &Room,
        agent: &RoomAgent,
        reason: &str,
    ) -> anyhow::Result<()> {
        let mgr = self.store.get_manager_settings()?;
        let entry_msgs = self.store.collect_room_entry_messages(
            &room.room_id,
            agent,
            mgr.default_agent_join_context_limit,
        )?;
        let from_human = entry_msgs
            .iter()
            .any(|m| m.sender_kind == SenderKind::Human);
        let has_realtime = entry_msgs.iter().any(|m| m.is_realtime);
        let has_mention = entry_msgs.iter().any(|m| {
            m.mentions
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&agent.name))
        });

        let payload = if !entry_msgs.is_empty() {
            let mut s = format!(
                "=== [Entered Room \"{}\" (room_id={}, trigger={})] ===\n",
                room.name, room.room_id, reason
            );
            s.push_str(&format_delivery_payload(
                room,
                agent,
                &entry_msgs,
                DeliveryMode::DirectMention,
            ));
            s
        } else if reason == "chatroom_enter_room" {
            format!(
                "=== [Entered Room \"{}\" (room_id={}, trigger=chatroom_enter_room)] ===\n\
                 You have successfully switched into room \"{}\". There are currently no unread messages \
                 (latest seq: #{}). Use `chatroom_get_context` or `chatroom_search_messages` if you want to inspect history, \
                 or call `chatroom_speak` if you wish to post to this room.",
                room.name, room.room_id, room.name, room.last_msg_seq
            )
        } else {
            return Ok(());
        };

        let max_seq = room.last_msg_seq;
        if !entry_msgs.is_empty() {
            let _ = self
                .store
                .record_pending_human_reads(&room.room_id, &entry_msgs, agent);
        }
        self.store
            .mark_membership_synced(&room.room_id, &agent.agent_id, max_seq)?;

        if has_mention || reason == "chatroom_enter_room" {
            let mut dm_guard = self
                .direct_mentions
                .lock()
                .expect("direct_mentions mutex poisoned");
            dm_guard.insert(
                agent.agent_id.clone(),
                DirectMentionState {
                    from_human: from_human && has_mention,
                    spoke: false,
                    nudged: false,
                },
            );
        }

        let mut metadata = build_chatroom_queue_metadata(&entry_msgs, "room_entry", true);
        if entry_msgs.is_empty() {
            metadata.insert(
                "sender_name".to_string(),
                format!("🚪 进入房间: {}", room.name),
            );
            metadata.insert("preview".to_string(), format!("切换进入「{}」", room.name));
        }

        let queue_kind = if has_realtime {
            QueueKind::Realtime
        } else {
            QueueKind::Pending
        };
        self.record_activation_started_lock_snapshot(agent, true);
        let resp = self
            .ragents_client
            .enqueue_session_message(
                &agent.active_session_id,
                queue_kind,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: payload }],
                    tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                    metadata,
                    model_override: None,
                },
            )
            .await?;

        if let Some(spawned_act_id) = resp.spawned_activation_id {
            if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                &agent.agent_id,
                AgentRuntimeState::Thinking,
                Some(spawned_act_id),
            ) {
                self.sync_agent_chatroom_context(&thinking_agent.agent_id)
                    .await;
                self.emit_agent_updated_everywhere(&thinking_agent);
            }
        } else if let Ok(Some(refreshed)) = self.store.get_agent(&agent.agent_id) {
            self.emit_agent_updated_everywhere(&refreshed);
        }
        Ok(())
    }

    pub async fn evaluate_free_agent_dispatch(&self, agent: &RoomAgent) -> bool {
        if agent.is_manager() {
            return false;
        }
        let now = Utc::now();
        if self.is_agent_locked_at(agent, now) || self.agent_has_active_work(agent) {
            return false;
        }
        let Ok(memberships) = self.store.list_agent_memberships(&agent.agent_id) else {
            return false;
        };
        if memberships.is_empty() {
            return false;
        }
        let schedules = self
            .store
            .list_agent_schedules(&agent.agent_id)
            .unwrap_or_default();

        // Priority tier: 0 = realtime (@mention with is_realtime or Realtime schedule), 1 = pending
        #[derive(Debug, Clone)]
        struct RoomCandidate {
            room_id: String,
            tier: u8,
            unread_count: u64,
            earliest_ts: chrono::DateTime<Utc>,
            due_schedule_id: Option<String>,
        }

        let mut best: Option<RoomCandidate> = None;
        for (m, room) in memberships {
            let unread = self
                .store
                .list_room_messages_for_member(&room.room_id, m.last_delivered_seq, agent)
                .unwrap_or_default();
            let unread_count = unread.len() as u64;

            let mention_msgs: Vec<&RoomMessage> = unread
                .iter()
                .filter(|msg| {
                    msg.mentions
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(&agent.name))
                })
                .collect();

            let due_sched = schedules
                .iter()
                .filter(|s| {
                    s.enabled
                        && s.room_id == room.room_id
                        && s.next_run_at.map(|t| t <= now).unwrap_or(false)
                })
                .min_by_key(|s| s.next_run_at);

            if mention_msgs.is_empty() && due_sched.is_none() {
                continue;
            }

            let is_realtime_cand = mention_msgs.iter().any(|msg| msg.is_realtime)
                || due_sched
                    .map(|s| s.delivery_mode == ScheduleDeliveryMode::Realtime)
                    .unwrap_or(false);
            let tier = if is_realtime_cand { 0u8 } else { 1u8 };

            let earliest_msg_ts = mention_msgs
                .iter()
                .map(|msg| msg.created_at)
                .min()
                .or_else(|| unread.first().map(|msg| msg.created_at));
            let earliest_sched_ts = due_sched.and_then(|s| s.next_run_at);
            let earliest_ts = match (earliest_msg_ts, earliest_sched_ts) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => now,
            };

            let cand = RoomCandidate {
                room_id: room.room_id,
                tier,
                unread_count,
                earliest_ts,
                due_schedule_id: due_sched.map(|s| s.schedule_id.clone()),
            };
            let replaces = match &best {
                None => true,
                Some(cur) => {
                    cand.tier < cur.tier
                        || (cand.tier == cur.tier && cand.unread_count > cur.unread_count)
                        || (cand.tier == cur.tier
                            && cand.unread_count == cur.unread_count
                            && cand.earliest_ts < cur.earliest_ts)
                        || (cand.tier == cur.tier
                            && cand.unread_count == cur.unread_count
                            && cand.earliest_ts == cur.earliest_ts
                            && cand.room_id < cur.room_id)
                }
            };
            if replaces {
                best = Some(cand);
            }
        }

        let Some(winner) = best else {
            return false;
        };

        // Re-verify live daemon process snapshot immediately before migrating across rooms
        // (prevents killing `ProcessLifecycle::Session` processes if a start event raced).
        let fresh_agent = self
            .store
            .get_agent(&agent.agent_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| agent.clone());
        if self.is_agent_locked_at(&fresh_agent, Utc::now()) {
            return false;
        }
        let snapshot_at = Utc::now();
        if let Ok(procs_resp) = self
            .ragents_client
            .list_session_processes(&fresh_agent.active_session_id)
            .await
        {
            if procs_resp.node_online && procs_resp.error.is_none() {
                self.replace_agent_running_background_processes(
                    &fresh_agent.agent_id,
                    &fresh_agent.active_session_id,
                    procs_resp.processes,
                    Some(snapshot_at),
                );
                if self.agent_running_background_process_count(&fresh_agent.agent_id) > 0 {
                    self.known_locked_agents
                        .lock()
                        .expect("known_locked_agents mutex poisoned")
                        .insert(fresh_agent.agent_id.clone());
                    self.sync_agent_chatroom_context(&fresh_agent.agent_id)
                        .await;
                    self.emit_agent_updated_everywhere(&fresh_agent);
                    return false;
                }
            }
        }

        if let Some(sched_id) = winner.due_schedule_id {
            if fresh_agent.active_room_id.as_deref() != Some(winner.room_id.as_str())
                && self
                    .switch_agent_to_room(
                        &fresh_agent.agent_id,
                        &winner.room_id,
                        "free_priority_schedule",
                        false,
                    )
                    .await
                    .is_err()
            {
                return false;
            }
            let _ = self
                .trigger_agent_schedule(&fresh_agent.agent_id, &sched_id, false)
                .await;
            return true;
        }

        let reason = if fresh_agent.active_room_id.as_deref() == Some(winner.room_id.as_str()) {
            "free_same_room_mention"
        } else {
            "free_cross_room_mention"
        };
        self.switch_agent_to_room(&fresh_agent.agent_id, &winner.room_id, reason, true)
            .await
            .is_ok()
    }

    pub async fn poll_free_agents_and_expirations(&self) {
        let Ok(agents) = self.store.list_all_standard_agents() else {
            return;
        };
        let now = Utc::now();
        for mut ag in agents {
            if self.agent_running_background_process_count(&ag.agent_id) > 0
                && !ag.has_active_activation()
            {
                if let Ok(procs_resp) = self
                    .ragents_client
                    .list_session_processes(&ag.active_session_id)
                    .await
                {
                    self.sync_agent_running_processes_from_snapshot(&ag, &procs_resp)
                        .await;
                    ag = self
                        .store
                        .get_agent(&ag.agent_id)
                        .ok()
                        .flatten()
                        .unwrap_or(ag);
                }
            }
            if self.is_agent_locked_at(&ag, now) {
                self.known_locked_agents
                    .lock()
                    .expect("known_locked_agents mutex poisoned")
                    .insert(ag.agent_id.clone());
                continue;
            }
            let just_expired = self
                .known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .remove(&ag.agent_id);
            if just_expired {
                if let Some(ref active_rid) = ag.active_room_id {
                    self.emit_flow_status(
                        active_rid,
                        format!(
                            "[🔓 锁定到期] @{} 在本房间的锁定计时已过期，转为 Free 状态",
                            ag.name
                        ),
                    );
                }
                self.sync_agent_chatroom_context(&ag.agent_id).await;
                self.emit_agent_updated_everywhere(&ag);
            }
            if !self.agent_has_active_work(&ag) {
                let _ = self.evaluate_free_agent_dispatch(&ag).await;
            }
        }
    }
}
