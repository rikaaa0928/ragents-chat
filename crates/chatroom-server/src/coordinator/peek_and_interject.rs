use super::*;

impl RoomCoordinator {
    pub fn schedule_room_peek_if_ready(&self, room_id: &str) {
        let Ok(Some(room)) = self.store.get_room(room_id) else {
            return;
        };
        if !room.peek_enabled
            || (room.max_agent_relay_depth > 0
                && room.consecutive_agent_msgs >= room.max_agent_relay_depth)
        {
            return;
        }

        match room.peek_idle_mode {
            PeekIdleMode::Global => {
                let my_gen = {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    let st = guard.entry(room_id.to_string()).or_default();
                    if st.active_peeking_agent_id.is_some()
                        || !st.eligible_queue.is_empty()
                        || !st.muted_queue.is_empty()
                    {
                        return;
                    }
                    st.timer_generation += 1;
                    st.timer_generation
                };

                let delay_ms = (room.peek_idle_secs * 1000).max(200);
                let coord = self.clone();
                let room_id_owned = room_id.to_string();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let still_valid = {
                        let guard = coord
                            .room_peek_states
                            .lock()
                            .expect("room_peek_states mutex poisoned");
                        guard
                            .get(&room_id_owned)
                            .map(|st| {
                                st.timer_generation == my_gen
                                    && st.active_peeking_agent_id.is_none()
                            })
                            .unwrap_or(false)
                    };
                    if still_valid {
                        coord.start_peek_and_interject_round(&room_id_owned).await;
                    }
                });
            }
            PeekIdleMode::PerAgent => {
                let Ok(agents) = self.store.list_room_agents(room_id) else {
                    return;
                };
                let delay_ms = (room.peek_idle_secs * 1000).max(200);
                let threshold = u64::from(room.peek_msg_interval.max(1));
                let mut newly_armed = Vec::new();
                let mut to_spawn: Vec<(String, u64)> = Vec::new();

                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    let st = guard.entry(room_id.to_string()).or_default();

                    for ag in &agents {
                        if ag.active_room_id.as_deref() != Some(room_id) {
                            continue;
                        }
                        if ag.has_active_activation() {
                            let gen = st
                                .per_agent_timer_gens
                                .entry(ag.agent_id.clone())
                                .or_insert(0);
                            *gen += 1;
                            st.per_agent_armed.remove(&ag.agent_id);
                            continue;
                        }
                        if st.active_peeking_agent_id.as_deref() == Some(ag.agent_id.as_str())
                            || st.eligible_queue.iter().any(|(id, _)| id == &ag.agent_id)
                        {
                            continue;
                        }
                        if st
                            .per_agent_armed
                            .get(&ag.agent_id)
                            .copied()
                            .unwrap_or(false)
                        {
                            continue;
                        }

                        let unread_msgs = self
                            .store
                            .list_room_messages_for_member(room_id, ag.last_delivered_seq, ag)
                            .unwrap_or_default();
                        let countable_unread = unread_msgs
                            .iter()
                            .filter(|m| is_peek_countable_message(m))
                            .count() as u64;
                        if countable_unread < threshold {
                            continue;
                        }

                        let gen = {
                            let g = st
                                .per_agent_timer_gens
                                .entry(ag.agent_id.clone())
                                .or_insert(0);
                            *g += 1;
                            *g
                        };
                        st.per_agent_armed.insert(ag.agent_id.clone(), true);
                        newly_armed.push(format!("@{}({}条)", ag.name, countable_unread));
                        to_spawn.push((ag.agent_id.clone(), gen));
                    }
                }

                if !newly_armed.is_empty() {
                    self.emit_flow_status(
                        room_id,
                        format!(
                            "[⏳ 单体窥屏计时] 为 {} 启动 {}s 静默倒计时",
                            newly_armed.join("、"),
                            room.peek_idle_secs
                        ),
                    );
                }

                for (agent_id, my_gen) in to_spawn {
                    let coord = self.clone();
                    let room_id_owned = room_id.to_string();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        let should_fire = {
                            let mut guard = coord
                                .room_peek_states
                                .lock()
                                .expect("room_peek_states mutex poisoned");
                            if let Some(st) = guard.get_mut(&room_id_owned) {
                                let gen_ok =
                                    st.per_agent_timer_gens.get(&agent_id).copied() == Some(my_gen);
                                let armed_ok =
                                    st.per_agent_armed.get(&agent_id).copied().unwrap_or(false);
                                if gen_ok && armed_ok {
                                    st.per_agent_armed.remove(&agent_id);
                                    true
                                } else {
                                    false
                                }
                            } else {
                                false
                            }
                        };
                        if should_fire {
                            coord
                                .trigger_single_agent_peek(&room_id_owned, &agent_id)
                                .await;
                        }
                    });
                }
            }
        }
    }

    pub(super) async fn trigger_single_agent_peek(&self, room_id: &str, agent_id: &str) {
        let Ok(Some(room)) = self.store.get_room(room_id) else {
            return;
        };
        if !room.peek_enabled
            || room.peek_idle_mode != PeekIdleMode::PerAgent
            || (room.max_agent_relay_depth > 0
                && room.consecutive_agent_msgs >= room.max_agent_relay_depth)
        {
            return;
        }

        let Ok(all_agents) = self.store.list_room_agents(room_id) else {
            return;
        };
        let Some(target_agent) = all_agents.iter().find(|a| a.agent_id == agent_id) else {
            return;
        };
        if target_agent.active_room_id.as_deref() != Some(room_id)
            || target_agent.has_active_activation()
        {
            return;
        }

        let Ok(unread) = self.store.list_room_messages_for_member(
            room_id,
            target_agent.last_delivered_seq,
            target_agent,
        ) else {
            return;
        };
        if unread.is_empty() {
            return;
        }

        let countable_unread = unread
            .iter()
            .filter(|m| is_peek_countable_message(m))
            .count() as u64;
        if countable_unread < u64::from(room.peek_msg_interval.max(1)) {
            return;
        }

        let roll: u8 = rand::thread_rng().gen_range(0..=100);
        let allow_speak = room.interject_enabled && roll >= room.mute_probability;
        let status_label = if allow_speak {
            format!("≥{}% 可主动插话", room.mute_probability)
        } else if room.interject_enabled {
            format!("<{}% 禁言只读", room.mute_probability)
        } else {
            "插话已关 禁言只读".to_string()
        };

        self.emit_flow_status(
            room_id,
            format!(
                "[🎲 单体窥屏掷骰] @{} 静默满 {}s (未读 {} 条) -> 🎲{} ({})",
                target_agent.name, room.peek_idle_secs, countable_unread, roll, status_label
            ),
        );

        if allow_speak {
            let can_dispatch_now = {
                let mut guard = self
                    .room_peek_states
                    .lock()
                    .expect("room_peek_states mutex poisoned");
                let st = guard.entry(room_id.to_string()).or_default();
                if st.active_peeking_agent_id.is_none() && st.eligible_queue.is_empty() {
                    st.active_peeking_agent_id = Some(target_agent.agent_id.clone());
                    true
                } else {
                    if !st
                        .eligible_queue
                        .iter()
                        .any(|(id, _)| id == &target_agent.agent_id)
                        && st.active_peeking_agent_id.as_deref()
                            != Some(target_agent.agent_id.as_str())
                    {
                        st.eligible_queue
                            .push_back((target_agent.agent_id.clone(), roll));
                        let mut vec: Vec<_> = st.eligible_queue.drain(..).collect();
                        vec.sort_by(|a, b| b.1.cmp(&a.1));
                        st.eligible_queue = vec.into_iter().collect();
                    }
                    false
                }
            };
            if can_dispatch_now {
                let dispatched = self
                    .dispatch_peek_to_agent(&room, target_agent, &unread, roll, true)
                    .await;
                if !dispatched {
                    {
                        let mut guard = self
                            .room_peek_states
                            .lock()
                            .expect("room_peek_states mutex poisoned");
                        if let Some(st) = guard.get_mut(room_id) {
                            if st.active_peeking_agent_id.as_deref()
                                == Some(target_agent.agent_id.as_str())
                            {
                                st.active_peeking_agent_id = None;
                            }
                        }
                    }
                    self.step_sequential_peek_queue(room_id).await;
                }
            }
        } else {
            self.dispatch_peek_to_agent(&room, target_agent, &unread, roll, false)
                .await;
        }
    }

    pub(super) async fn dispatch_peek_to_agent(
        &self,
        room: &Room,
        target_agent: &RoomAgent,
        unread: &[RoomMessage],
        roll: u8,
        allow_speak: bool,
    ) -> bool {
        let Ok(Some(fresh_agent)) = self
            .store
            .get_agent_in_room(&room.room_id, &target_agent.agent_id)
        else {
            return false;
        };
        if fresh_agent.active_room_id.as_deref() != Some(room.room_id.as_str())
            || fresh_agent.has_active_activation()
        {
            return false;
        }
        if let Ok(queues) = self
            .ragents_client
            .list_session_queues(&fresh_agent.active_session_id)
            .await
        {
            if !queues.realtime.is_empty() || !queues.pending.is_empty() {
                return false;
            }
        }

        let max_seq = room.last_msg_seq;
        let mode = if allow_speak {
            DeliveryMode::PeekAllowed { roll }
        } else {
            DeliveryMode::PeekMuted { roll }
        };
        let formatted = format_delivery_payload(room, &fresh_agent, unread, mode);
        let source = if allow_speak {
            "chatroom_peek_allowed"
        } else {
            "chatroom_peek_muted"
        };
        let mut metadata = build_chatroom_queue_metadata(unread, source, false);
        metadata.insert(
            "sender_name".to_string(),
            if allow_speak {
                format!("👀 空闲窥屏 (roll={roll}, 可插话)")
            } else {
                format!("🤫 空闲窥屏 (roll={roll}, 禁言只读)")
            },
        );

        let Ok(updated_agent) =
            self.store
                .advance_agent_delivery_cursor(&room.room_id, &fresh_agent.agent_id, max_seq)
        else {
            return false;
        };
        let _ = self
            .store
            .mark_membership_synced(&room.room_id, &fresh_agent.agent_id, max_seq);
        self.cancel_agent_per_agent_timer(&room.room_id, &fresh_agent.agent_id);
        self.silent_peek_agents
            .lock()
            .expect("silent_peek_agents mutex poisoned")
            .insert(fresh_agent.agent_id.clone());
        self.record_activation_started_lock_snapshot(&fresh_agent, false);

        self.emit_flow_status(
            &room.room_id,
            format!(
                "[👀 正在窥屏] @{} 正在浏览 {} 条未读消息 (roll={}, {})",
                updated_agent.name,
                unread.len(),
                roll,
                if allow_speak {
                    "ALLOWED 可主动插话"
                } else {
                    "MUTED 本轮禁言只读(已剥夺发言工具)"
                }
            ),
        );

        let tool_policy = if allow_speak {
            QueueToolPolicy::with_enabled(["chatroom_speak".to_string()])
        } else {
            QueueToolPolicy::with_disabled(["chatroom_speak".to_string()])
        };

        match self
            .enqueue_agent_session_message(
                &updated_agent.agent_id,
                &updated_agent.active_session_id,
                QueueKind::Pending,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: formatted }],
                    tool_policy,
                    metadata,
                    model_override: None,
                },
                SpeakTrackKind::Unsupervised,
            )
            .await
        {
            Ok(resp) => {
                if let Some(act_id) = resp.spawned_activation_id {
                    if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                        &fresh_agent.agent_id,
                        AgentRuntimeState::Thinking,
                        Some(act_id),
                    ) {
                        self.sync_agent_chatroom_context(&thinking_agent.agent_id)
                            .await;
                        self.emit_agent_updated_everywhere(&thinking_agent);
                    }
                }
                true
            }
            Err(_) => {
                self.silent_peek_agents
                    .lock()
                    .expect("silent_peek_agents mutex poisoned")
                    .remove(&fresh_agent.agent_id);
                self.activation_lock_snapshots
                    .lock()
                    .expect("activation_lock_snapshots mutex poisoned")
                    .remove(&fresh_agent.agent_id);
                false
            }
        }
    }

    pub(super) async fn start_peek_and_interject_round(&self, room_id: &str) {
        let Ok(Some(room)) = self.store.get_room(room_id) else {
            return;
        };
        if !room.peek_enabled
            || room.peek_idle_mode != PeekIdleMode::Global
            || (room.max_agent_relay_depth > 0
                && room.consecutive_agent_msgs >= room.max_agent_relay_depth)
        {
            return;
        }

        let Ok(all_agents) = self.store.list_room_agents(room_id) else {
            return;
        };
        let active_here: Vec<&RoomAgent> = all_agents
            .iter()
            .filter(|a| a.active_room_id.as_deref() == Some(room_id))
            .collect();

        // Wait until all active agents in this room are Idle before starting a Global Peek & Interject round
        let busy_names: Vec<String> = active_here
            .iter()
            .filter(|a| a.has_active_activation())
            .map(|a| format!("@{}", a.name))
            .collect();
        if !busy_names.is_empty() {
            self.emit_flow_status(
                room_id,
                format!(
                    "[⏸️ 全局窥屏等待] 仍有成员运行中 ({})，待全员空闲后再重新计时",
                    busy_names.join("、")
                ),
            );
            return;
        }

        // Find all active agents in this room that have countable unread messages meeting `peek_msg_interval`
        let candidates: Vec<&RoomAgent> = active_here
            .into_iter()
            .filter(|a| {
                let unread_msgs = self
                    .store
                    .list_room_messages_for_member(room_id, a.last_delivered_seq, a)
                    .unwrap_or_default();
                let countable_unread = unread_msgs
                    .iter()
                    .filter(|m| is_peek_countable_message(m))
                    .count() as u64;
                countable_unread >= u64::from(room.peek_msg_interval.max(1))
            })
            .collect();

        if candidates.is_empty() {
            self.emit_flow_status(
                room_id,
                format!(
                    "[💤 全局窥屏跳过] 当前无成员满足 ≥{} 条未读阈值",
                    room.peek_msg_interval.max(1)
                ),
            );
            return;
        }

        // Roll 0..=100 for each candidate agent, filter by `mute_probability`, and sort eligible descending!
        let mut eligible = Vec::new();
        let mut muted = Vec::new();
        let mut roll_summary = Vec::new();
        {
            let mut rng = rand::thread_rng();
            for ag in candidates {
                let roll: u8 = rng.gen_range(0..=100);
                if room.interject_enabled && roll >= room.mute_probability {
                    eligible.push((ag.agent_id.clone(), roll));
                    roll_summary.push(format!(
                        "@{}=🎲{}(≥{}% 可插话)",
                        ag.name, roll, room.mute_probability
                    ));
                } else {
                    muted.push((ag.agent_id.clone(), roll));
                    roll_summary.push(format!(
                        "@{}=🎲{}({} 禁言只读)",
                        ag.name,
                        roll,
                        if room.interject_enabled {
                            format!("<{}%", room.mute_probability)
                        } else {
                            "插话已关".to_string()
                        }
                    ));
                }
            }
        }
        eligible.sort_by(|a, b| b.1.cmp(&a.1));

        self.emit_flow_status(
            room_id,
            format!(
                "[🎲 窥屏掷骰] 触发空闲窥屏轮次: {}",
                roll_summary.join(" | ")
            ),
        );

        {
            let mut guard = self
                .room_peek_states
                .lock()
                .expect("room_peek_states mutex poisoned");
            let st = guard.entry(room_id.to_string()).or_default();
            st.eligible_queue = eligible.into_iter().collect();
            st.muted_queue = muted.into_iter().collect();
            st.active_peeking_agent_id = None;
        }

        self.step_sequential_peek_queue(room_id).await;
    }

    pub(super) fn step_sequential_peek_queue<'a>(
        &'a self,
        room_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let Ok(Some(room)) = self.store.get_room(room_id) else {
                return;
            };
            if !room.peek_enabled
                || (room.max_agent_relay_depth > 0
                    && room.consecutive_agent_msgs >= room.max_agent_relay_depth)
            {
                return;
            }
            let Ok(all_agents) = self.store.list_room_agents(room_id) else {
                return;
            };

            let next_pick: Option<(String, u8, bool)> = {
                let mut guard = self
                    .room_peek_states
                    .lock()
                    .expect("room_peek_states mutex poisoned");
                let Some(st) = guard.get_mut(room_id) else {
                    return;
                };
                if st.active_peeking_agent_id.is_some() {
                    return;
                }
                if let Some((aid, roll)) = st.eligible_queue.pop_front() {
                    st.active_peeking_agent_id = Some(aid.clone());
                    Some((aid, roll, true))
                } else if let Some((aid, roll)) = st.muted_queue.pop_front() {
                    st.active_peeking_agent_id = Some(aid.clone());
                    Some((aid, roll, false))
                } else {
                    None
                }
            };

            let Some((agent_id, roll, allow_speak)) = next_pick else {
                if room.peek_idle_mode == PeekIdleMode::Global {
                    self.emit_flow_status(
                        room_id,
                        "[✅ 窥屏轮次结束] 本轮所有候选 Agent 已完成窥屏，无人主动插话".to_string(),
                    );
                }
                return;
            };

            let Some(target_agent) = all_agents.iter().find(|a| a.agent_id == agent_id) else {
                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    if let Some(st) = guard.get_mut(room_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
                self.step_sequential_peek_queue(room_id).await;
                return;
            };
            if target_agent.active_room_id.as_deref() != Some(room_id)
                || target_agent.has_active_activation()
            {
                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    if let Some(st) = guard.get_mut(room_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
                self.step_sequential_peek_queue(room_id).await;
                return;
            }

            let Ok(unread) = self.store.list_room_messages_for_member(
                room_id,
                target_agent.last_delivered_seq,
                target_agent,
            ) else {
                return;
            };
            if unread.is_empty() {
                self.emit_flow_status(
                    room_id,
                    format!(
                        "[🙈 窥屏跳过] @{} 在 #{}..#{} 间无可见消息 (暗语已物理过滤) -> 推进游标并跳过",
                        target_agent.name,
                        target_agent.last_delivered_seq + 1,
                        room.last_msg_seq
                    ),
                );
                let _ = self.store.advance_agent_delivery_cursor(
                    room_id,
                    &target_agent.agent_id,
                    room.last_msg_seq,
                );
                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    if let Some(st) = guard.get_mut(room_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
                self.step_sequential_peek_queue(room_id).await;
                return;
            }

            let dispatched = self
                .dispatch_peek_to_agent(&room, target_agent, &unread, roll, allow_speak)
                .await;
            if !dispatched {
                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    if let Some(st) = guard.get_mut(room_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
                self.step_sequential_peek_queue(room_id).await;
            }
        })
    }
}
