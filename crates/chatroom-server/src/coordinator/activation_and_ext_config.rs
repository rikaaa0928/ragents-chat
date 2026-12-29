use super::*;

impl RoomCoordinator {
    pub(super) async fn on_agent_activation_finished(
        &self,
        agent: &RoomAgent,
        finished_activation_id: Option<&ActivationId>,
        completed_ok: bool,
        lock_snapshot: Option<ActivationLockSnapshot>,
        was_silent_peek: bool,
    ) {
        let active_rid = agent
            .active_room_id
            .clone()
            .or_else(|| agent.scope_room_id.clone())
            .unwrap_or_else(|| agent.room_id.clone());

        // Refresh latest agent state to inspect `pending_handoff_room_id`
        let latest_agent = self
            .store
            .get_agent(&agent.agent_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| agent.clone());
        let has_pending_handoff = latest_agent.pending_handoff_room_id.is_some();

        // 1. Check Speak Supervision Auto-Nudge: if this activation had chat interaction
        //    (triggered by a user/agent or absorbed a user/agent realtime message mid-run),
        //    completed normally without `chatroom_enter_room`, and did not call `chatroom_speak`,
        //    send 1 concise on-demand reminder!
        let finish_action = self.evaluate_supervision_on_activation_finished(
            &agent.agent_id,
            &agent.display_name(),
            finished_activation_id,
            has_pending_handoff,
            completed_ok,
        );

        match finish_action {
            SpeakFinishAction::SendNudge(nudge_text) if !active_rid.is_empty() => {
                self.emit_flow_status(
                    &active_rid,
                    format!(
                        "[🔔 按需发言提醒] @{} 本轮有互动触发但未调用 chatroom_speak -> 发送 1 次轻量按需提醒",
                        agent.display_name()
                    ),
                );
                let mut metadata = BTreeMap::new();
                metadata.insert("source".to_string(), "auto_nudge".to_string());
                metadata.insert("sender_name".to_string(), "🔔 系统按需提醒".to_string());
                metadata.insert(
                    "preview".to_string(),
                    "本轮有互动但未调用 chatroom_speak 轻量提醒".to_string(),
                );
                self.record_activation_started_lock_snapshot(&latest_agent, true);
                match self
                    .enqueue_agent_session_message(
                        &agent.agent_id,
                        &agent.active_session_id,
                        QueueKind::Realtime,
                        EnqueueSessionMessageRequest {
                            content: vec![MessageContent::InputText { text: nudge_text }],
                            tool_policy: QueueToolPolicy::with_enabled([
                                "chatroom_speak".to_string()
                            ]),
                            metadata,
                            model_override: None,
                        },
                        SpeakTrackKind::AutoNudge,
                    )
                    .await
                {
                    Ok(resp) => {
                        if let Some(spawned_act_id) = resp.spawned_activation_id {
                            if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                                &agent.agent_id,
                                AgentRuntimeState::Thinking,
                                Some(spawned_act_id),
                            ) {
                                self.emit_agent_updated_everywhere(&thinking_agent);
                                return;
                            }
                        }
                        self.emit_agent_updated_everywhere(&latest_agent);
                        return;
                    }
                    Err(_) => {
                        self.activation_lock_snapshots
                            .lock()
                            .expect("activation_lock_snapshots mutex poisoned")
                            .remove(&agent.agent_id);
                    }
                }
            }
            SpeakFinishAction::SilentEnd if !active_rid.is_empty() => {
                self.emit_flow_status(
                    &active_rid,
                    format!(
                        "[🤫 静默结束] @{} 提醒后判断无需公开发言，静默结束",
                        agent.display_name()
                    ),
                );
            }
            _ => {}
        }

        // 2. Check if this agent was the active candidate in its room's sequential peek queue
        let advance_peek = if !active_rid.is_empty() {
            let mut peek_guard = self
                .room_peek_states
                .lock()
                .expect("room_peek_states mutex poisoned");
            if let Some(st) = peek_guard.get_mut(&active_rid) {
                if st.active_peeking_agent_id.as_deref() == Some(agent.agent_id.as_str()) {
                    st.active_peeking_agent_id = None;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if advance_peek && !active_rid.is_empty() {
            self.emit_flow_status(
                &active_rid,
                format!(
                    "[👀 窥屏完毕] @{} 完成本轮窥屏且未插话 -> 继续推进下一顺位",
                    agent.display_name()
                ),
            );
            self.step_sequential_peek_queue(&active_rid).await;
        }

        // 3. Execute pending `chatroom_enter_room` handoff if scheduled during this completed turn
        if let Some(target_room_id) = latest_agent.pending_handoff_room_id.clone() {
            if completed_ok {
                let _ = self
                    .switch_agent_to_room(
                        &latest_agent.agent_id,
                        &target_room_id,
                        "chatroom_enter_room",
                        true,
                    )
                    .await;
                return;
            } else {
                let _ = self
                    .store
                    .set_agent_pending_handoff(&latest_agent.agent_id, None);
            }
        }

        let latest_agent = self
            .store
            .get_agent(&agent.agent_id)
            .ok()
            .flatten()
            .unwrap_or(latest_agent);

        // 4. Only once BOTH active activation AND running background processes are gone should
        //    the `room_lock_secs` idle countdown run or transition to `Free`.
        if latest_agent.is_manager() {
            self.emit_agent_updated_everywhere(&latest_agent);
            return;
        }

        if self.agent_running_background_process_count(&latest_agent.agent_id) > 0 {
            let mut kept = latest_agent;
            if let Some(ref curr_rid) = kept.active_room_id {
                if kept.room_locked_until.is_some() {
                    if let Ok(Some(cleared)) =
                        self.store
                            .set_agent_room_locked_until(&kept.agent_id, curr_rid, None)
                    {
                        kept = cleared;
                    }
                }
            }
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .insert(kept.agent_id.clone());
            self.sync_agent_chatroom_context(&kept.agent_id).await;
            self.emit_agent_updated_everywhere(&kept);
            if !active_rid.is_empty() {
                self.schedule_room_peek_if_ready(&active_rid);
            }
            return;
        }

        if self.agent_has_active_work(&latest_agent) {
            self.sync_agent_chatroom_context(&latest_agent.agent_id)
                .await;
            self.emit_agent_updated_everywhere(&latest_agent);
            return;
        }

        let effective_silent_peek =
            was_silent_peek && lock_snapshot.map(|s| s.is_silent_peek).unwrap_or(true);
        let finalized = if !effective_silent_peek {
            self.finalize_agent_idle_lock(&latest_agent, true, None)
                .await
        } else {
            let paused_until = lock_snapshot.and_then(|snap| {
                snap.preserved_locked_until.and_then(|orig| {
                    if orig > snap.started_at {
                        Some(Utc::now() + (orig - snap.started_at))
                    } else {
                        None
                    }
                })
            });
            let mut base_agent = latest_agent;
            if let Some(resumed) = paused_until {
                if let Some(ref curr_rid) = base_agent.active_room_id {
                    if let Ok(Some(updated_until)) = self.store.set_agent_room_locked_until(
                        &base_agent.agent_id,
                        curr_rid,
                        Some(resumed),
                    ) {
                        base_agent = updated_until;
                    }
                }
            }
            self.finalize_agent_idle_lock(&base_agent, false, paused_until)
                .await
        };

        if !self.is_agent_locked_at(&finalized, Utc::now())
            && self.evaluate_free_agent_dispatch(&finalized).await
        {
            return;
        }
        if !active_rid.is_empty() {
            self.schedule_room_peek_if_ready(&active_rid);
        }
    }

    pub fn build_chatroom_extension_config(
        &self,
        agent: &RoomAgent,
        active_room: &Room,
    ) -> serde_json::Value {
        let base = self.callback_base_url.trim_end_matches('/');
        let room_tmp_dir = Self::room_tmp_dir(&active_room.room_id);
        let callback_url = format!("{base}/api/v1/internal/agent-speak");
        let schedule_url = format!("{base}/api/v1/internal/agent-schedule");
        let room_prompt_url = format!("{base}/api/v1/internal/room-prompt");
        let enter_room_url = format!("{base}/api/v1/internal/enter-room");
        let search_messages_url = format!("{base}/api/v1/internal/search-messages");
        let room_context_url = format!("{base}/api/v1/internal/room-context");
        let add_agent_url = format!("{base}/api/v1/internal/manager/add-agent");
        let remove_agent_url = format!("{base}/api/v1/internal/manager/remove-agent");
        let room_info_url = format!("{base}/api/v1/internal/manager/room-info");

        if agent.is_manager() {
            return serde_json::json!({
                "is_manager": true,
                "chatroom_callback_url": callback_url,
                "chatroom_add_agent_url": add_agent_url,
                "chatroom_remove_agent_url": remove_agent_url,
                "chatroom_room_prompt_url": room_prompt_url,
                "chatroom_room_info_url": room_info_url,
                "chatroom_search_messages_url": search_messages_url,
                "chatroom_room_context_url": room_context_url,
                "room_id": active_room.room_id,
                "room_name": active_room.name,
                "workspace_path": active_room.workspace_path,
                "room_tmp_dir": room_tmp_dir,
                "room_prompts": active_room.room_prompts,
                "agent_id": agent.agent_id,
                "agent_name": "Manager",
                "stored_agent_name": agent.name,
                "agent_role": agent.role_title,
                "agent_token": agent.agent_secret_token,
            });
        }

        let now = Utc::now();
        let has_active_work = self.agent_has_active_work(agent);
        let is_locked = self.is_agent_locked_at(agent, now);
        let lock_remaining_secs = if has_active_work {
            0
        } else {
            agent
                .room_locked_until
                .and_then(|u| (u - now).to_std().ok())
                .map(|d| d.as_secs())
                .unwrap_or(0)
        };
        let badges = self.build_agent_membership_badges(agent);
        let joined_rooms: Vec<serde_json::Value> = badges
            .into_iter()
            .map(|b| {
                serde_json::json!({
                    "room_id": b.room_id,
                    "room_name": b.room_name,
                    "node_id": b.node_id,
                    "workspace_path": b.workspace_path,
                    "is_active": b.is_active_room,
                    "unread_count": b.unread_count,
                    "unread_mentions": b.waiting_mention_count,
                    "last_delivered_seq": b.last_delivered_seq,
                    "room_last_seq": b.room_last_seq,
                    "is_locked": is_locked && b.is_active_room,
                    "lock_remaining_secs": if b.is_active_room { lock_remaining_secs } else { 0 },
                })
            })
            .collect();

        serde_json::json!({
            "is_manager": false,
            "chatroom_callback_url": callback_url,
            "chatroom_schedule_url": schedule_url,
            "chatroom_room_prompt_url": room_prompt_url,
            "chatroom_enter_room_url": enter_room_url,
            "chatroom_search_messages_url": search_messages_url,
            "chatroom_room_context_url": room_context_url,
            "room_id": active_room.room_id,
            "room_name": active_room.name,
            "workspace_path": active_room.workspace_path,
            "room_tmp_dir": room_tmp_dir,
            "room_prompts": active_room.room_prompts,
            "joined_rooms": joined_rooms,
            "is_free": !is_locked,
            "lock_remaining_secs": lock_remaining_secs,
            "agent_id": agent.agent_id,
            "agent_name": agent.name,
            "agent_role": agent.role_title,
            "agent_token": agent.agent_secret_token,
        })
    }

    pub(super) fn build_browser_extension_config(
        &self,
        room_id: &str,
        agent_id: &str,
        agent_name: &str,
        agent_token: &str,
    ) -> serde_json::Value {
        let base = self.callback_base_url.trim_end_matches('/');
        let bridge_url = format!("{base}/api/v1/ext/browser_bridge/agent/exec");
        let bindings = self
            .store
            .list_room_browser_bindings(room_id)
            .unwrap_or_default();
        let attached_browsers: Vec<serde_json::Value> = bindings
            .into_iter()
            .filter(|b| {
                b.mode == "active"
                    && (b.allowed_agent_ids.is_empty()
                        || b.allowed_agent_ids.iter().any(|id| id == agent_id))
            })
            .map(|b| {
                serde_json::json!({
                    "browser_id": b.browser_id,
                    "device_name": b.device_name,
                    "driver_type": b.driver_type,
                    "owner_user_id": b.owner_user_id,
                    "owner_display_name": b.owner_display_name,
                })
            })
            .collect();
        serde_json::json!({
            "bridge_url": bridge_url,
            "room_id": room_id,
            "agent_id": agent_id,
            "agent_name": agent_name,
            "agent_token": agent_token,
            "browser_attached": !attached_browsers.is_empty(),
            "attached_browsers": attached_browsers,
        })
    }

    pub(super) fn chatroom_extension_id() -> CanonicalExtensionId {
        CanonicalExtensionId::parse("chatroom:chatroom").expect("valid chatroom id")
    }

    pub(super) fn browser_extension_id() -> CanonicalExtensionId {
        CanonicalExtensionId::parse("chatroom:browser").expect("valid browser id")
    }

    pub(super) fn apply_browser_extension_spec(
        &self,
        extensions: &mut Vec<SessionExtensionOverride>,
        room_id: &str,
        agent_id: &str,
        agent_name: &str,
        agent_token: &str,
    ) -> bool {
        let browser_id = Self::browser_extension_id();
        let desired_cfg =
            self.build_browser_extension_config(room_id, agent_id, agent_name, agent_token);
        if let Some(ext) = extensions.iter_mut().find(|e| e.id == browser_id) {
            let mut changed = false;
            if ext.enabled != Some(true) {
                ext.enabled = Some(true);
                changed = true;
            }
            if ext.config_patch.as_ref() != Some(&desired_cfg) {
                ext.config_patch = Some(desired_cfg);
                changed = true;
            }
            return changed;
        }
        extensions.push(SessionExtensionOverride {
            id: browser_id,
            enabled: Some(true),
            config_patch: Some(desired_cfg),
        });
        true
    }

    pub async fn sync_room_browser_context(&self, room_id: &str) {
        let Ok(agents) = self.store.list_room_agents(room_id) else {
            return;
        };
        let targets: Vec<RoomAgent> = agents
            .into_iter()
            .filter(|a| !a.is_manager() && a.active_room_id.as_deref() == Some(room_id))
            .collect();
        let browser_id = Self::browser_extension_id();
        let cluster_has_browser = self
            .ragents_client
            .list_public_extensions()
            .await
            .map(|list| list.iter().any(|e| e.id == browser_id))
            .unwrap_or(false);
        let futs = targets.into_iter().map(|agent| {
            let client = self.ragents_client.clone();
            let room_id = room_id.to_string();
            let browser_id = browser_id.clone();
            async move {
                let Ok(Some(sess)) = client.get_session(&agent.active_session_id).await else {
                    return;
                };
                if !cluster_has_browser
                    && !sess.mut_spec.extensions.iter().any(|e| e.id == browser_id)
                {
                    return;
                }
                let mut exts = sess.mut_spec.extensions.clone();
                if self.apply_browser_extension_spec(
                    &mut exts,
                    &room_id,
                    &agent.agent_id,
                    &agent.name,
                    &agent.agent_secret_token,
                ) {
                    let _ = client
                        .patch_session(
                            &agent.active_session_id,
                            PatchSessionRequest {
                                metadata: None,
                                mut_spec: Some(SessionMutSpecPatch {
                                    extensions: Some(exts),
                                    ..Default::default()
                                }),
                            },
                        )
                        .await;
                }
            }
        });
        futures::future::join_all(futs).await;
    }

    pub async fn sync_agent_chatroom_context(&self, agent_id: &str) {
        let Ok(Some(agent)) = self.store.get_agent(agent_id) else {
            return;
        };
        let active_rid = agent
            .active_room_id
            .clone()
            .or_else(|| agent.scope_room_id.clone());
        let Some(rid) = active_rid else {
            return;
        };
        let Ok(Some(room)) = self.store.get_room(&rid) else {
            return;
        };
        let Ok(Some(sess)) = self
            .ragents_client
            .get_session(&agent.active_session_id)
            .await
        else {
            return;
        };
        let chatroom_id = Self::chatroom_extension_id();
        let desired_cfg = self.build_chatroom_extension_config(&agent, &room);
        let mut exts = sess.mut_spec.extensions.clone();
        let mut changed = false;
        let mut found_chatroom = false;
        for ext in &mut exts {
            if ext.id == chatroom_id {
                found_chatroom = true;
                if ext.enabled != Some(true) {
                    ext.enabled = Some(true);
                    changed = true;
                }
                if ext.config_patch.as_ref() != Some(&desired_cfg) {
                    ext.config_patch = Some(desired_cfg.clone());
                    changed = true;
                }
            }
        }
        if !found_chatroom {
            exts.push(SessionExtensionOverride {
                id: chatroom_id,
                enabled: Some(true),
                config_patch: Some(desired_cfg),
            });
            changed = true;
        }
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let has_browser_ext = cluster_public
            .iter()
            .any(|e| e.id == Self::browser_extension_id());
        if !agent.is_manager()
            && has_browser_ext
            && self.apply_browser_extension_spec(
                &mut exts,
                &room.room_id,
                &agent.agent_id,
                &agent.name,
                &agent.agent_secret_token,
            )
        {
            changed = true;
        }
        if changed {
            let _ = self
                .ragents_client
                .patch_session(
                    &agent.active_session_id,
                    PatchSessionRequest {
                        metadata: None,
                        mut_spec: Some(SessionMutSpecPatch {
                            extensions: Some(exts),
                            ..Default::default()
                        }),
                    },
                )
                .await;
        }
    }
}
