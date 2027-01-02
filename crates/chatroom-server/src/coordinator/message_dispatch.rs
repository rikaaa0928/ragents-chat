use super::*;

impl RoomCoordinator {
    pub fn dispatch_after_message<'a>(
        &'a self,
        msg: RoomMessage,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let Ok(Some(room)) = self.store.get_room(&msg.room_id) else {
                return;
            };
            let Ok(agents) = self.store.list_room_agents(&msg.room_id) else {
                return;
            };

            // Check relay depth guard when an Agent sends a message (0 means unlimited)
            if msg.sender_kind == SenderKind::Agent
                && room.max_agent_relay_depth > 0
                && room.consecutive_agent_msgs >= room.max_agent_relay_depth
            {
                if let Ok((sys_msg, updated_room)) = self.store.append_message(
                    &room.room_id,
                    SenderKind::System,
                    "system",
                    "System",
                    format!(
                        "群内 Agent 已连续发言达到上限 ({} 轮)，已自动暂停接力。人类发言或点击“继续讨论”即可恢复。",
                        room.max_agent_relay_depth
                    ),
                    vec![],
                    vec![],
                    None,
                    false,
                    None,
                    None,
                ) {
                    self.emit_room_event(ChatroomEvent::MessagePosted {
                        room_id: room.room_id.clone(),
                        message: sys_msg,
                    });
                    self.emit_room_event(ChatroomEvent::RoomUpdated {
                        room_id: room.room_id.clone(),
                        room: updated_room,
                    });
                }
                return;
            }

            // 1. Check if `@Manager` was mentioned (one step at a time: wake ONLY @Manager first,
            //    let @Manager execute chatroom_add_agent / chatroom_remove_agent and then call chatroom_speak
            //    to hand off to the Lead Agent!)
            if msg.sender_kind != SenderKind::Manager
                && msg
                    .mentions
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case("Manager"))
            {
                self.emit_flow_status(
                    &room.room_id,
                    format!(
                        "[#{} 路由] {} 点名 @Manager -> 唤醒 @Manager Agent 执行工具链 (先调加减人工具，再调 chatroom_speak 发言)",
                        msg.msg_seq, msg.sender_name
                    ),
                );
                let _ = self
                    .deliver_direct_mention_to_manager(&room, &agents, &msg)
                    .await;
                return;
            }

            // 2. Wake up or route any explicitly @mentioned members depending on active room lock / Free status
            let mut mentioned_agent_ids = HashSet::new();
            let mut woken_names = Vec::new();
            let mut deferred_locked_notes = Vec::new();
            let mut free_switch_targets = Vec::new();
            let supervised_trigger = matches!(
                msg.sender_kind,
                SenderKind::Human | SenderKind::Agent | SenderKind::Manager
            );
            let now = Utc::now();

            for mention_name in &msg.mentions {
                if let Some(target_agent) = agents
                    .iter()
                    .find(|a| a.name.eq_ignore_ascii_case(mention_name))
                {
                    if target_agent.agent_id == msg.sender_id {
                        continue;
                    }
                    mentioned_agent_ids.insert(target_agent.agent_id.clone());
                    if target_agent.active_room_id.as_deref() == Some(room.room_id.as_str()) {
                        woken_names.push(format!("@{}", target_agent.name));
                        let _ = self
                            .deliver_direct_mention_to_agent(
                                &room,
                                target_agent,
                                supervised_trigger,
                                msg.is_realtime,
                            )
                            .await;
                    } else if self.is_agent_locked_at(target_agent, now) {
                        let locked_room_name = target_agent
                            .active_room_id
                            .as_deref()
                            .and_then(|rid| self.store.get_room(rid).ok().flatten())
                            .map(|r| r.name)
                            .unwrap_or_else(|| "其他房间".to_string());
                        let note = if self
                            .agent_running_background_process_count(&target_agent.agent_id)
                            > 0
                        {
                            format!(
                                "@{} 正在「{}」执行后台任务",
                                target_agent.name, locked_room_name
                            )
                        } else if target_agent.has_active_activation() {
                            format!(
                                "@{} 正在「{}」执行回合中",
                                target_agent.name, locked_room_name
                            )
                        } else {
                            let rem_mins = target_agent
                                .room_locked_until
                                .and_then(|u| (u - now).to_std().ok())
                                .map(|d| d.as_secs().div_ceil(60))
                                .unwrap_or(0);
                            format!(
                                "@{} 锁定于「{}」(剩余~{}m)",
                                target_agent.name, locked_room_name, rem_mins
                            )
                        };
                        deferred_locked_notes.push(note);
                        self.sync_agent_chatroom_context(&target_agent.agent_id)
                            .await;
                        self.emit_agent_updated_everywhere(target_agent);
                    } else {
                        // Agent is Free in another room (or active_room_id is None): update context & summon via priority scheduler!
                        free_switch_targets.push(target_agent.clone());
                        woken_names.push(format!("@{}(Free切入)", target_agent.name));
                        self.sync_agent_chatroom_context(&target_agent.agent_id)
                            .await;
                        self.emit_agent_updated_everywhere(target_agent);
                    }
                }
            }

            if !deferred_locked_notes.is_empty() {
                self.emit_flow_status(
                    &room.room_id,
                    format!(
                        "[🔒 跨房间锁定] #{} 点名暂存未入队：{} (待解锁或 Free 后按优先级接取)",
                        msg.msg_seq,
                        deferred_locked_notes.join("、")
                    ),
                );
            }

            for free_target in free_switch_targets {
                let coord = self.clone();
                tokio::spawn(async move {
                    let _ = coord.evaluate_free_agent_dispatch(&free_target).await;
                });
            }

            // Refresh UI unread badges for non-active, unmentioned members of this room
            for ag in &agents {
                if !mentioned_agent_ids.contains(&ag.agent_id)
                    && ag.active_room_id.as_deref() != Some(room.room_id.as_str())
                {
                    self.emit_agent_updated_everywhere(ag);
                }
            }

            let vis_tag = if msg.visible_to.is_empty() {
                "公开广播".to_string()
            } else {
                format!("🔒 暗语(仅 {:?} 可见)", msg.visible_to)
            };
            let rt_tag = if msg.is_realtime {
                "⚡实时消息"
            } else {
                "常规消息"
            };

            if !woken_names.is_empty() {
                self.emit_flow_status(
                    &room.room_id,
                    format!(
                        "[#{} 路由] {} 发送{}({}) -> 显式点名唤醒 {}",
                        msg.msg_seq,
                        msg.sender_name,
                        vis_tag,
                        rt_tag,
                        woken_names.join(", ")
                    ),
                );
            } else if msg.sender_kind == SenderKind::Manager {
                self.emit_flow_status(
                    &room.room_id,
                    format!(
                        "[#{} 路由] Manager 发送{} (无点名唤醒 Agent，管家消息不触发空闲窥屏与插话)",
                        msg.msg_seq, vis_tag
                    ),
                );
                return;
            } else if deferred_locked_notes.is_empty()
                && !msg
                    .mentions
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case("Manager"))
            {
                if !room.peek_enabled {
                    self.emit_flow_status(
                        &room.room_id,
                        format!(
                            "[#{} 路由] {} 发送{} (无点名唤醒目标，空闲窥屏已关闭 peek_enabled=false)",
                            msg.msg_seq, msg.sender_name, vis_tag
                        ),
                    );
                } else {
                    let mode_label = match room.peek_idle_mode {
                        PeekIdleMode::Global => "全局静默",
                        PeekIdleMode::PerAgent => "单体静默",
                    };
                    self.emit_flow_status(
                        &room.room_id,
                        format!(
                            "[#{} 路由] {} 发送{} (无点名目标) -> 启动{}窥屏计时 ({}s 静默后检测，间隔阈值 ≥{} 条)",
                            msg.msg_seq,
                            msg.sender_name,
                            vis_tag,
                            mode_label,
                            room.peek_idle_secs,
                            room.peek_msg_interval
                        ),
                    );
                }
            }

            // 3. Schedule room peek:
            //    - Global mode: when no agents were explicitly @mentioned (and sender is not @Manager).
            //    - PerAgent mode: whenever any non-Manager message arrives so unmentioned idle agents stay armed.
            if (mentioned_agent_ids.is_empty() || room.peek_idle_mode == PeekIdleMode::PerAgent)
                && msg.sender_kind != SenderKind::Manager
            {
                self.schedule_room_peek_if_ready(&room.room_id);
            }
        })
    }

    pub(super) async fn deliver_direct_mention_to_agent(
        &self,
        room: &Room,
        target_agent: &RoomAgent,
        supervised: bool,
        is_realtime: bool,
    ) -> anyhow::Result<()> {
        let membership = self
            .store
            .get_membership(&room.room_id, &target_agent.agent_id)?;
        let needs_initial_window = membership
            .as_ref()
            .map(|m| !m.initial_context_synced)
            .unwrap_or(false);

        let (formatted, delivered_msgs) = if !room.peek_enabled || needs_initial_window {
            let Some(plan) = self.store.collect_direct_mention_plan(
                &room.room_id,
                target_agent,
                room.non_peek_context_limit,
            )?
            else {
                return Ok(());
            };
            let fmt = format_direct_mention_plan(room, target_agent, &plan);
            (fmt, plan.delivered_messages)
        } else {
            let unread = self.store.list_room_messages_for_member(
                &room.room_id,
                target_agent.last_delivered_seq,
                target_agent,
            )?;
            if unread.is_empty() {
                return Ok(());
            }
            let fmt =
                format_delivery_payload(room, target_agent, &unread, DeliveryMode::DirectMention);
            (fmt, unread)
        };

        let max_seq = room.last_msg_seq;
        if needs_initial_window {
            let _ =
                self.store
                    .record_pending_human_reads(&room.room_id, &delivered_msgs, target_agent);
        }
        let metadata = build_chatroom_queue_metadata(&delivered_msgs, "chatroom_mention", true);

        let updated_agent = self.store.advance_agent_delivery_cursor(
            &room.room_id,
            &target_agent.agent_id,
            max_seq,
        )?;
        let _ = self
            .store
            .mark_membership_synced(&room.room_id, &target_agent.agent_id, max_seq);
        self.cancel_agent_per_agent_timer(&room.room_id, &target_agent.agent_id);

        if !updated_agent.is_manager() {
            let lock_secs = self.effective_lock_timeout_secs(&updated_agent);
            let _ =
                self.store
                    .lock_agent_to_room(&updated_agent.agent_id, &room.room_id, lock_secs);
            self.record_activation_started_lock_snapshot(&updated_agent, true);
        }

        let queue_kind = if is_realtime {
            QueueKind::Realtime
        } else {
            QueueKind::Pending
        };
        let track_kind = if supervised {
            SpeakTrackKind::Supervised
        } else {
            SpeakTrackKind::Unsupervised
        };
        let resp = self
            .enqueue_agent_session_message(
                &updated_agent.agent_id,
                &updated_agent.active_session_id,
                queue_kind,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: formatted }],
                    tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                    metadata,
                    model_override: None,
                },
                track_kind,
            )
            .await?;

        let mut final_agent = self
            .store
            .get_agent_in_room(&room.room_id, &updated_agent.agent_id)?
            .unwrap_or(updated_agent);
        if let Some(spawned_act_id) = resp.spawned_activation_id {
            if final_agent.runtime_state == AgentRuntimeState::Idle {
                if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                    &target_agent.agent_id,
                    AgentRuntimeState::Thinking,
                    Some(spawned_act_id),
                ) {
                    final_agent = thinking_agent;
                }
            }
        }
        self.emit_agent_updated_everywhere(&final_agent);
        Ok(())
    }

    pub(super) async fn deliver_direct_mention_to_manager(
        &self,
        room: &Room,
        all_agents: &[RoomAgent],
        trigger_msg: &RoomMessage,
    ) -> anyhow::Result<()> {
        let mgr_agent = self.ensure_room_manager_agent(&room.room_id).await?;
        let (base_formatted, delivered_msgs) = if !room.peek_enabled {
            let Some(plan) = self.store.collect_direct_mention_plan(
                &room.room_id,
                &mgr_agent,
                room.non_peek_context_limit,
            )?
            else {
                return Ok(());
            };
            let fmt = format_direct_mention_plan(room, &mgr_agent, &plan);
            (fmt, plan.delivered_messages)
        } else {
            let unread = self.store.list_room_messages_for_member(
                &room.room_id,
                mgr_agent.last_delivered_seq,
                &mgr_agent,
            )?;
            if unread.is_empty() {
                return Ok(());
            }
            let fmt =
                format_delivery_payload(room, &mgr_agent, &unread, DeliveryMode::DirectMention);
            (fmt, unread)
        };

        let mgr_settings = self.store.get_manager_settings()?;
        let available_models: Vec<String> = self
            .ragents_client
            .list_models()
            .await
            .map(|resp| resp.models.into_iter().map(|m| m.id).collect())
            .unwrap_or_default();

        let lead_agent_name = if trigger_msg.sender_kind == SenderKind::Agent {
            Some(trigger_msg.sender_name.clone())
        } else {
            all_agents.first().map(|a| a.name.clone())
        };

        let existing_summary: Vec<String> = all_agents
            .iter()
            .enumerate()
            .map(|(idx, a)| {
                let role_tag = if idx == 0 {
                    format!("{}, Default Room Lead", a.role_title)
                } else {
                    a.role_title.clone()
                };
                let loc_tag = if a.active_room_id.as_deref() == Some(room.room_id.as_str()) {
                    "active here".to_string()
                } else {
                    "locked/active in another room".to_string()
                };
                format!(
                    "@{} ({}, model={}, state={}, {})",
                    a.name,
                    role_tag,
                    a.model,
                    a.runtime_state.as_str(),
                    loc_tag
                )
            })
            .collect();

        let lead_hint = match &lead_agent_name {
            Some(lead) => format!(
                "Room Lead Coordinator: @{lead} (When you call `chatroom_speak` after adding new specialist agents, put ONLY `[\"{lead}\"]` in `mentions` to hand off coordination—never put all newly recruited agents in `mentions` at once!)"
            ),
            None => "Room currently has no participant agents; the first recruited agent will become the Default Room Lead.".to_string(),
        };

        let suggested_prefix = crate::store::sanitize_room_name_for_manager(&room.name);
        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let mut formatted = base_formatted;
        formatted.push_str(&format!(
            "\n\n=== [Manager Room & Cluster Status] ===\n\
             - Room: \"{}\" (id={}, node={}, workspace={:?}, room_tmp_dir={}, room_prompts_v={})\n\
             - Suggested New Agent Name Prefix (globally unique): \"{}_\" (e.g. \"{}_Researcher\")\n\
             - Existing Participant Agents in Room: {:?}\n\
             - {}\n\
             - Available Models on Cluster: {:?} (default: {})\n\
             - Inspection Tool: Call `chatroom_room_info` anytime to inspect complete live details of this room.\n\
             - Scope Isolation: You can ONLY create new agents in THIS room (`{}`) and CANNOT view or invite agents from other rooms.\n\
             - Execution Order (when modifying roster): 1) Call `chatroom_add_agent` / `chatroom_remove_agent` FIRST. 2) Update `room_prompts[0]` via `chatroom_room_prompt(action=\"set_members\", ...)` if needed. 3) Call `chatroom_speak` ONCE to announce changes or answer the room question.",
            room.name,
            room.room_id,
            room.node_id.as_deref().unwrap_or("unassigned"),
            room.workspace_path,
            room_tmp_dir,
            room.room_prompts_version,
            suggested_prefix,
            suggested_prefix,
            existing_summary,
            lead_hint,
            available_models,
            mgr_settings.default_agent_model,
            room.name
        ));

        let max_seq = room.last_msg_seq;
        let metadata = build_chatroom_queue_metadata(&delivered_msgs, "chatroom_mention", true);
        let updated_mgr = self.store.advance_agent_delivery_cursor(
            &room.room_id,
            &mgr_agent.agent_id,
            max_seq,
        )?;

        let queue_kind = if trigger_msg.is_realtime {
            QueueKind::Realtime
        } else {
            QueueKind::Pending
        };
        let track_kind = if matches!(
            trigger_msg.sender_kind,
            SenderKind::Human | SenderKind::Agent
        ) {
            SpeakTrackKind::Supervised
        } else {
            SpeakTrackKind::Unsupervised
        };
        let resp = self
            .enqueue_agent_session_message(
                &updated_mgr.agent_id,
                &updated_mgr.active_session_id,
                queue_kind,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: formatted }],
                    tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                    metadata,
                    model_override: None,
                },
                track_kind,
            )
            .await?;

        let mut final_mgr = updated_mgr;
        if let Some(spawned_act_id) = resp.spawned_activation_id {
            if final_mgr.runtime_state == AgentRuntimeState::Idle {
                if let Ok(thinking_mgr) = self.store.update_agent_runtime_state(
                    &mgr_agent.agent_id,
                    AgentRuntimeState::Thinking,
                    Some(spawned_act_id),
                ) {
                    final_mgr = thinking_mgr;
                }
            }
        }
        self.emit_agent_updated_everywhere(&final_mgr);
        Ok(())
    }

    pub(super) fn cancel_agent_per_agent_timer(&self, room_id: &str, agent_id: &str) {
        let mut guard = self
            .room_peek_states
            .lock()
            .expect("room_peek_states mutex poisoned");
        if let Some(st) = guard.get_mut(room_id) {
            let gen = st
                .per_agent_timer_gens
                .entry(agent_id.to_string())
                .or_insert(0);
            *gen += 1;
            st.per_agent_armed.remove(agent_id);
        }
    }

    pub fn on_room_peek_config_updated(&self, room: &Room) {
        {
            let mut guard = self
                .room_peek_states
                .lock()
                .expect("room_peek_states mutex poisoned");
            let st = guard.entry(room.room_id.clone()).or_default();
            st.timer_generation += 1;
            for gen in st.per_agent_timer_gens.values_mut() {
                *gen += 1;
            }
            st.per_agent_armed.clear();
            if !room.peek_enabled {
                st.eligible_queue.clear();
                st.muted_queue.clear();
                st.active_peeking_agent_id = None;
            }
        }
        if !room.peek_enabled {
            self.emit_flow_status(
                &room.room_id,
                "[🛑 窥屏已关闭] 已清空待触发窥屏计时器".to_string(),
            );
            return;
        }
        let mode_label = match room.peek_idle_mode {
            PeekIdleMode::Global => "全局静默",
            PeekIdleMode::PerAgent => "单体静默",
        };
        let interject_label = if room.interject_enabled {
            format!("允许主动插话 (禁言率 {}%)", room.mute_probability)
        } else {
            "仅只读窥屏".to_string()
        };
        self.emit_flow_status(
            &room.room_id,
            format!(
                "[⚙️ 窥屏配置] 已开启{} ({}s 静默, ≥{}条触发, {})",
                mode_label, room.peek_idle_secs, room.peek_msg_interval, interject_label
            ),
        );
        self.schedule_room_peek_if_ready(&room.room_id);
    }
}
