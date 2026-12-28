use super::*;

impl RoomCoordinator {
    pub(super) fn build_agent_membership_badges(
        &self,
        agent: &RoomAgent,
    ) -> Vec<AgentRoomMembershipBadge> {
        if agent.is_manager() {
            return Vec::new();
        }
        let Ok(memberships) = self.store.list_agent_memberships(&agent.agent_id) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(memberships.len());
        for (m, room) in memberships {
            let unread = self
                .store
                .list_room_messages_for_member(&m.room_id, m.last_delivered_seq, agent)
                .unwrap_or_default();
            let unread_count = unread.len() as u64;
            let waiting_mention_count = unread
                .iter()
                .filter(|msg| {
                    msg.mentions
                        .iter()
                        .any(|target| target.eq_ignore_ascii_case(&agent.name))
                })
                .count() as u64;
            out.push(AgentRoomMembershipBadge {
                is_active_room: agent.active_room_id.as_deref() == Some(m.room_id.as_str()),
                room_id: m.room_id,
                room_name: room.name,
                node_id: room.node_id,
                workspace_path: room.workspace_path,
                member_order: m.member_order,
                last_delivered_seq: m.last_delivered_seq,
                room_last_seq: room.last_msg_seq,
                unread_count,
                waiting_mention_count,
                initial_context_limit: m.initial_context_limit,
                initial_context_synced: m.initial_context_synced,
                joined_at: m.joined_at,
            });
        }
        out
    }

    pub fn to_agent_public(&self, agent: RoomAgent) -> RoomAgentPublic {
        let usage = self
            .agent_token_usage
            .lock()
            .expect("agent_token_usage mutex poisoned")
            .get(&agent.agent_id)
            .cloned()
            .unwrap_or_default();
        let effective_lock_secs = self.effective_lock_timeout_secs(&agent);
        let memberships = self.build_agent_membership_badges(&agent);
        let active_room_name = agent.active_room_id.as_deref().and_then(|rid| {
            memberships
                .iter()
                .find(|m| m.room_id == rid)
                .map(|m| m.room_name.clone())
                .or_else(|| self.store.get_room(rid).ok().flatten().map(|r| r.name))
        });
        let waiting_here_count = memberships
            .iter()
            .find(|m| m.room_id == agent.room_id)
            .map(|m| m.unread_count)
            .unwrap_or(0);
        let now = Utc::now();
        let running_bg_count = self.agent_running_background_process_count(&agent.agent_id) as u32;
        let has_active_work = self.agent_has_active_work(&agent);
        let is_locked = self.is_agent_locked_at(&agent, now);
        let is_locked_here = if agent.is_manager() {
            agent.scope_room_id.as_deref() == Some(agent.room_id.as_str())
                || agent.room_id == agent.room_id
        } else {
            agent.active_room_id.as_deref() == Some(agent.room_id.as_str()) && is_locked
        };
        let mut pub_agent: RoomAgentPublic = agent.into();
        pub_agent.token_usage = usage;
        pub_agent.active_schedule_count = self
            .store
            .count_active_agent_schedules(&pub_agent.agent_id)
            .unwrap_or(0);
        pub_agent.effective_room_lock_secs = effective_lock_secs;
        pub_agent.active_room_name = active_room_name;
        pub_agent.waiting_here_count = waiting_here_count;
        pub_agent.joined_rooms = memberships;
        pub_agent.is_locked = is_locked;
        pub_agent.is_locked_here = is_locked_here;
        pub_agent.is_free = !is_locked;
        pub_agent.running_background_process_count = running_bg_count;
        if has_active_work {
            pub_agent.room_locked_until = None;
        }
        pub_agent
    }

    pub async fn to_agent_public_hydrated(&self, agent: RoomAgent) -> RoomAgentPublic {
        self.ensure_agent_usage_hydrated(&agent).await;
        self.to_agent_public(agent)
    }

    pub fn emit_agent_updated_everywhere(&self, agent: &RoomAgent) {
        if agent.is_manager() {
            if !agent.room_id.is_empty() {
                self.emit_room_event(ChatroomEvent::AgentUpdated {
                    room_id: agent.room_id.clone(),
                    agent: self.to_agent_public(agent.clone()),
                });
            }
            return;
        }
        let global_pub = self.to_agent_public(agent.clone());
        self.emit_room_event(ChatroomEvent::GlobalAgentUpdated { agent: global_pub });

        if let Ok(memberships) = self.store.list_agent_memberships(&agent.agent_id) {
            for (m, _) in memberships {
                if let Ok(Some(room_scoped)) =
                    self.store.get_agent_in_room(&m.room_id, &agent.agent_id)
                {
                    self.emit_room_event(ChatroomEvent::AgentUpdated {
                        room_id: m.room_id,
                        agent: self.to_agent_public(room_scoped),
                    });
                }
            }
        }
    }

    pub fn record_turn_usage(
        &self,
        agent_id: &str,
        is_active_session: bool,
        rv: u64,
        usage: &openresponses_rust::Usage,
    ) {
        {
            let mut seen = self
                .seen_usage_rvs
                .lock()
                .expect("seen_usage_rvs mutex poisoned");
            if !seen.insert(rv) {
                return;
            }
        }
        let input_tokens = i64::from(usage.input_tokens);
        let output_tokens = i64::from(usage.output_tokens);
        let total = if usage.total_tokens > 0 {
            i64::from(usage.total_tokens)
        } else {
            input_tokens + output_tokens
        };
        let bd = TokenUsageBreakdown {
            input_tokens,
            output_tokens,
            total_tokens: total,
            cached_tokens: i64::from(usage.input_tokens_details.cached_tokens),
            reasoning_tokens: i64::from(usage.output_tokens_details.reasoning_tokens),
        };
        let mut guard = self
            .agent_token_usage
            .lock()
            .expect("agent_token_usage mutex poisoned");
        let entry = guard.entry(agent_id.to_string()).or_default();
        if is_active_session || entry.current_context_tokens == 0 {
            entry.current_context_tokens = bd.total_tokens;
        }
        entry.last_usage = Some(bd.clone());
        entry.total_usage.input_tokens += bd.input_tokens;
        entry.total_usage.output_tokens += bd.output_tokens;
        entry.total_usage.total_tokens += bd.total_tokens;
        entry.total_usage.cached_tokens += bd.cached_tokens;
        entry.total_usage.reasoning_tokens += bd.reasoning_tokens;
        entry.turn_count += 1;
    }

    pub async fn ensure_agent_usage_hydrated(&self, agent: &RoomAgent) {
        let already_hydrated = {
            let guard = self
                .hydrated_usage_agents
                .lock()
                .expect("hydrated_usage_agents mutex poisoned");
            guard.contains(&agent.agent_id)
        };
        if already_hydrated {
            return;
        }

        let mut session_ids = Vec::new();
        for entry in &agent.session_chain {
            if let Some(ref c_sid) = entry.compaction_session_id {
                if !session_ids.contains(c_sid) {
                    session_ids.push(c_sid.clone());
                }
            }
            if !session_ids.contains(&entry.working_session_id) {
                session_ids.push(entry.working_session_id.clone());
            }
        }
        if !session_ids.contains(&agent.active_session_id) {
            session_ids.push(agent.active_session_id.clone());
        }

        let results = futures::future::join_all(session_ids.into_iter().map(|sid| async move {
            let events = self
                .ragents_client
                .read_events_with_mode(Some(&sid), 0, ContentFetchMode::View)
                .await
                .ok();
            (sid, events)
        }))
        .await;

        for (sid, maybe_events) in results {
            if let Some(events) = maybe_events {
                for env in events {
                    if let SessionEvent::TurnCompleted {
                        usage: Some(ref u), ..
                    } = env.event
                    {
                        self.record_turn_usage(
                            &agent.agent_id,
                            sid == agent.active_session_id,
                            env.resource_version.value(),
                            u,
                        );
                    }
                }
            }
        }

        let mut guard = self
            .hydrated_usage_agents
            .lock()
            .expect("hydrated_usage_agents mutex poisoned");
        guard.insert(agent.agent_id.clone());
    }

    pub fn trigger_background_usage_hydration(&self, agents: Vec<RoomAgent>) {
        if agents.is_empty() {
            return;
        }
        let mut to_hydrate = Vec::new();
        {
            let hydrated = self
                .hydrated_usage_agents
                .lock()
                .expect("hydrated_usage_agents mutex poisoned");
            let mut hydrating = self
                .hydrating_usage_agents
                .lock()
                .expect("hydrating_usage_agents mutex poisoned");
            for ag in agents {
                if !hydrated.contains(&ag.agent_id) && hydrating.insert(ag.agent_id.clone()) {
                    to_hydrate.push(ag);
                }
            }
        }
        if to_hydrate.is_empty() {
            return;
        }

        let coord = self.clone();
        tokio::spawn(async move {
            futures::stream::iter(to_hydrate)
                .for_each_concurrent(4, |ag| {
                    let coord = coord.clone();
                    async move {
                        let had_usage_before = {
                            let guard = coord
                                .agent_token_usage
                                .lock()
                                .expect("agent_token_usage mutex poisoned");
                            guard.contains_key(&ag.agent_id)
                        };
                        coord.ensure_agent_usage_hydrated(&ag).await;
                        {
                            let mut hydrating = coord
                                .hydrating_usage_agents
                                .lock()
                                .expect("hydrating_usage_agents mutex poisoned");
                            hydrating.remove(&ag.agent_id);
                        }
                        let has_usage_after = {
                            let guard = coord
                                .agent_token_usage
                                .lock()
                                .expect("agent_token_usage mutex poisoned");
                            guard.contains_key(&ag.agent_id)
                        };
                        if !had_usage_before && has_usage_after {
                            if let Ok(Some(fresh)) = coord.store.get_agent(&ag.agent_id) {
                                coord.emit_agent_updated_everywhere(&fresh);
                            }
                        }
                    }
                })
                .await;
        });
    }

    pub async fn build_agent_message_queues(&self, agent: &RoomAgent) -> AgentMessageQueueSnapshot {
        let Ok(resp) = self
            .ragents_client
            .list_session_queues(&agent.active_session_id)
            .await
        else {
            return AgentMessageQueueSnapshot::default();
        };

        let is_agent_idle =
            agent.runtime_state == AgentRuntimeState::Idle && agent.active_activation_id.is_none();

        let map_entry =
            |msg: SessionQueueMessage, idx: usize, total: usize| -> BaseQueuedMessageEntry {
                let msg_seqs: Vec<u64> = msg
                    .metadata
                    .get("msg_seqs")
                    .map(|raw| {
                        raw.split(',')
                            .filter_map(|s| s.trim().parse::<u64>().ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let primary_msg_seq = msg
                    .metadata
                    .get("primary_msg_seq")
                    .and_then(|s| s.trim().parse::<u64>().ok());

                let raw_text = msg
                    .content
                    .iter()
                    .filter_map(|c| match c {
                        MessageContent::InputText { text }
                        | MessageContent::OutputText { text, .. }
                        | MessageContent::PlainText { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");

                let sender_label = msg.metadata.get("sender_name").cloned().unwrap_or_else(|| {
                    if raw_text.contains("Background Process Exited") {
                        "⚙️ 后台进程通知".to_string()
                    } else if raw_text.contains("<scheduled_task_trigger") {
                        "⏰ 定时任务".to_string()
                    } else if raw_text.contains("[System Reminder") {
                        "🔔 系统提醒".to_string()
                    } else {
                        "System".to_string()
                    }
                });

                let preview = msg.metadata.get("preview").cloned().unwrap_or_else(|| {
                    let trimmed = raw_text.trim();
                    let mut out = String::new();
                    for ch in trimmed.chars().take(180) {
                        out.push(ch);
                    }
                    if trimmed.chars().count() > 180 {
                        out.push_str("...");
                    }
                    out
                });

                let status_label = match msg.queue_kind {
                    QueueKind::Realtime => {
                        if is_agent_idle {
                            "实时队列 · 待调度执行".to_string()
                        } else {
                            "实时队列 · 等待当前步骤间隙全量注入".to_string()
                        }
                    }
                    QueueKind::Pending => {
                        if idx == 0 {
                            if is_agent_idle {
                                "阻塞队首 · 待调度执行".to_string()
                            } else {
                                "阻塞队首 · 等待当前回合结束 (1-by-1)".to_string()
                            }
                        } else {
                            format!("阻塞队列 #{}/{} · 顺位独立执行", idx + 1, total)
                        }
                    }
                };

                BaseQueuedMessageEntry {
                    id: msg.id,
                    queue_kind: msg.queue_kind,
                    sender_label,
                    preview,
                    tool_policy: msg.tool_policy,
                    metadata: msg.metadata,
                    msg_seqs,
                    primary_msg_seq,
                    status_label,
                    created_at: msg.created_at,
                }
            };

        let rt_total = resp.realtime.len();
        let pd_total = resp.pending.len();
        AgentMessageQueueSnapshot {
            realtime_messages: resp
                .realtime
                .into_iter()
                .enumerate()
                .map(|(i, m)| map_entry(m, i, rt_total))
                .collect(),
            pending_messages: resp
                .pending
                .into_iter()
                .enumerate()
                .map(|(i, m)| map_entry(m, i, pd_total))
                .collect(),
        }
    }

    pub fn build_room_pending_pool(&self, room_id: &str) -> RoomPendingPoolResponse {
        let Ok(Some(snap)) = self.store.get_room_pending_pool_snapshot(room_id) else {
            return RoomPendingPoolResponse {
                room_id: room_id.to_string(),
                ..Default::default()
            };
        };
        let crate::store::RoomPendingPoolSnapshot {
            room,
            agents,
            manager,
            memberships,
            messages,
            reads_map,
        } = snap;

        let mut waiting_messages = Vec::new();
        let mut per_agent_unread: HashMap<String, (u64, u64)> = HashMap::new();
        for ag in &agents {
            per_agent_unread.insert(ag.agent_id.clone(), (0, 0));
        }

        for m in messages {
            if m.sender_kind == SenderKind::System {
                continue;
            }
            let reads_for_msg = reads_map.get(&m.msg_seq).map(Vec::as_slice).unwrap_or(&[]);
            let status = ChatroomStore::evaluate_message_consumption(
                &m,
                &agents,
                manager.as_ref(),
                &memberships,
                reads_for_msg,
            );
            for aid in &status.waiting_agent_ids {
                if let Some((total, countable)) = per_agent_unread.get_mut(aid) {
                    *total += 1;
                    if is_peek_countable_message(&m) {
                        *countable += 1;
                    }
                }
            }
            if !status.waiting_agent_names.is_empty() {
                waiting_messages.push(RoomPendingPoolMessageEntry {
                    msg_seq: m.msg_seq,
                    sender_name: m.sender_name,
                    sender_kind: m.sender_kind,
                    content: m.content,
                    mentions: m.mentions,
                    is_realtime: m.is_realtime,
                    can_withdraw: status.can_withdraw,
                    waiting_agent_names: status.waiting_agent_names,
                    delivered_agent_names: status.delivered_agent_names,
                    created_at: m.created_at,
                });
            }
        }

        let now = Utc::now();
        let per_agent = agents
            .into_iter()
            .map(|ag| {
                let (unread_count, countable_unread_count) = per_agent_unread
                    .get(&ag.agent_id)
                    .copied()
                    .unwrap_or((0, 0));
                let active_room_name = ag.active_room_id.as_deref().and_then(|rid| {
                    if rid == room_id {
                        Some(room.name.clone())
                    } else {
                        self.store.get_room(rid).ok().flatten().map(|r| r.name)
                    }
                });
                let is_locked_elsewhere = ag.active_room_id.as_deref() != Some(room_id)
                    && self.is_agent_locked_at(&ag, now);
                let room_locked_until = if self.agent_has_active_work(&ag) {
                    None
                } else {
                    ag.room_locked_until
                };
                RoomPendingPoolAgentStatus {
                    agent_id: ag.agent_id,
                    agent_name: ag.name,
                    avatar: ag.avatar,
                    last_delivered_seq: ag.last_delivered_seq,
                    unread_count,
                    countable_unread_count,
                    is_locked_elsewhere,
                    active_room_name,
                    room_locked_until,
                }
            })
            .collect();

        RoomPendingPoolResponse {
            room_id: room_id.to_string(),
            room_last_seq: room.last_msg_seq,
            total_undelivered_messages: waiting_messages.len(),
            waiting_messages,
            per_agent,
        }
    }

    pub async fn withdraw_room_pending_message(
        &self,
        room_id: &str,
        msg_seq: u64,
    ) -> Result<(RoomMessage, RoomPendingPoolResponse), crate::store::ChatStoreError> {
        let (msg, updated_room) = self
            .store
            .withdraw_room_pending_message_atomic(room_id, msg_seq)?;
        self.emit_room_event(ChatroomEvent::MessageWithdrawn {
            room_id: room_id.to_string(),
            msg_seq,
            withdrawn_message: msg.clone(),
        });
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: room_id.to_string(),
            room: updated_room,
        });
        self.emit_flow_status(
            room_id,
            format!("[↩️ 暂存撤回] 已从聊天室未投递暂存池撤回用户消息 #{msg_seq}"),
        );
        let pool = self.build_room_pending_pool(room_id);
        Ok((msg, pool))
    }

    pub async fn withdraw_agent_queued_message(
        &self,
        agent_id: &str,
        queue_msg_id: i64,
    ) -> anyhow::Result<WithdrawQueuedMessageResponse> {
        let agent = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("Agent {agent_id} 不存在"))?;

        let removed = self
            .ragents_client
            .withdraw_session_queue_message(&agent.active_session_id, queue_msg_id)
            .await
            .map_err(|e| anyhow::anyhow!("该排队消息已被 Agent 读取或不存在，无法撤回: {e}"))?;
        self.on_queued_message_withdrawn(agent_id, queue_msg_id);

        let meta = &removed.removed_message.metadata;
        let msg_seqs: Vec<u64> = meta
            .get("msg_seqs")
            .map(|raw| {
                raw.split(',')
                    .filter_map(|s| s.trim().parse::<u64>().ok())
                    .collect()
            })
            .unwrap_or_default();
        let primary_msg_seq = meta
            .get("primary_msg_seq")
            .and_then(|s| s.trim().parse::<u64>().ok());

        let active_room_id = agent
            .active_room_id
            .clone()
            .or_else(|| agent.scope_room_id.clone())
            .unwrap_or_else(|| agent.room_id.clone());

        if let Some(min_seq) = msg_seqs.iter().copied().min() {
            if !active_room_id.is_empty() && agent.last_delivered_seq >= min_seq {
                let _ = self.store.set_agent_last_delivered_seq(
                    &active_room_id,
                    &agent.agent_id,
                    min_seq.saturating_sub(1),
                );
            }
        }

        let mut withdrawn_room_msg: Option<RoomMessage> = None;
        if let Some(pseq) = primary_msg_seq {
            if !active_room_id.is_empty() {
                if let Ok(Some(existing)) = self.store.get_room_message(&active_room_id, pseq) {
                    let _ = self.store.delete_room_message(&active_room_id, pseq)?;
                    self.emit_room_event(ChatroomEvent::MessageWithdrawn {
                        room_id: active_room_id.clone(),
                        msg_seq: pseq,
                        withdrawn_message: existing.clone(),
                    });
                    withdrawn_room_msg = Some(existing);
                }
            }
        }

        let updated_agent = self
            .store
            .get_agent_in_room(&active_room_id, agent_id)?
            .unwrap_or(agent);
        let message_queues = self.build_agent_message_queues(&updated_agent).await;

        self.emit_agent_updated_everywhere(&updated_agent);
        if !active_room_id.is_empty() {
            self.emit_flow_status(
                &active_room_id,
                format!(
                    "[↩️ 队列撤回] 已从 @{} 的底层 {:?} 队列撤回条目 #{}",
                    updated_agent.display_name(),
                    removed.removed_message.queue_kind,
                    queue_msg_id
                ),
            );
        }

        Ok(WithdrawQueuedMessageResponse {
            withdrawn_message: withdrawn_room_msg,
            removed_queue_id: queue_msg_id,
            message_queues,
        })
    }
}
