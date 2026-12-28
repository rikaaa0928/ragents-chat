use super::*;

impl RoomCoordinator {
    pub(super) async fn handle_ragents_event(&self, env: SessionEventEnvelope) {
        match env.event {
            SessionEvent::ActivationSubmitted { ref items, .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    self.on_activation_submitted_for_supervision(
                        &agent.agent_id,
                        env.activation_id.as_ref(),
                        items,
                    );
                }
            }
            SessionEvent::ActivationScheduled { .. } | SessionEvent::ActivationStarted { .. } => {
                let scheduled_node_id = match &env.event {
                    SessionEvent::ActivationScheduled { node_id, .. } => Some(node_id.clone()),
                    _ => None,
                };
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    self.on_activation_started_or_scheduled_for_supervision(
                        &agent.agent_id,
                        env.activation_id.as_ref(),
                    );
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if let Some(ref sched_nid) = scheduled_node_id {
                        if !active_rid.is_empty() {
                            if let Ok(Some(room)) = self.store.get_room(active_rid) {
                                if room.workspace_path.is_none()
                                    && room.node_id.as_deref() != Some(sched_nid.as_str())
                                {
                                    let _ = self
                                        .sync_floating_room_node(
                                            active_rid,
                                            sched_nid.as_str(),
                                            Some(format!(
                                                "[📌 节点固化] Floating 房间已绑定至节点 {sched_nid} (房间共享临时目录: {})",
                                                Self::room_tmp_dir(active_rid)
                                            )),
                                        )
                                        .await;
                                }
                            }
                        }
                    }
                    self.record_activation_started_lock_snapshot(&agent, false);
                    if let Ok(updated) = self.store.update_agent_runtime_state(
                        &agent.agent_id,
                        AgentRuntimeState::Thinking,
                        env.activation_id.clone(),
                    ) {
                        if !active_rid.is_empty() {
                            self.cancel_agent_per_agent_timer(active_rid, &updated.agent_id);
                            self.emit_room_event(ChatroomEvent::AgentActivity {
                                room_id: active_rid.to_string(),
                                agent_id: updated.agent_id.clone(),
                                activity: "🚀 已调度至节点，准备启动回合...".to_string(),
                            });
                        }
                        self.sync_agent_chatroom_context(&updated.agent_id).await;
                        self.emit_agent_updated_everywhere(&updated);
                    }
                }
            }
            SessionEvent::TurnStarted => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    self.emit_agent_updated_everywhere(&agent);
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: "🧠 模型正在思考/推理中...".to_string(),
                        });
                    }
                }
            }
            SessionEvent::SessionQueueUpdated {
                realtime_count,
                pending_count,
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentQueueUpdated {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id.clone(),
                            realtime_count,
                            pending_count,
                        });
                    }
                    self.emit_agent_updated_everywhere(&agent);
                }
            }
            SessionEvent::RealtimeMessagesDrained { count, .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let upgraded_to_supervised = self.on_realtime_drained_for_supervision(
                        &agent.agent_id,
                        env.activation_id.as_ref(),
                    );
                    if upgraded_to_supervised {
                        self.upgrade_activation_lock_to_real_task(&agent.agent_id);
                    }
                    self.emit_agent_updated_everywhere(&agent);
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        if upgraded_to_supervised {
                            self.emit_flow_status(
                                active_rid,
                                format!(
                                    "[⚡ 实时互动升级] @{} 运行中吸收实时对话消息 -> 本轮已纳入按需发言监督",
                                    agent.display_name()
                                ),
                            );
                        }
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: format!("⚡ 已从实时队列读取 {count} 条消息并注入上下文"),
                        });
                    }
                }
            }
            SessionEvent::TurnCompleted { ref usage, .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    self.ensure_agent_usage_hydrated(&agent).await;
                    if let Some(u) = usage {
                        self.record_turn_usage(
                            &agent.agent_id,
                            true,
                            env.resource_version.value(),
                            u,
                        );
                    }
                    self.emit_agent_updated_everywhere(&agent);
                }
            }
            SessionEvent::ModelReasoningDelta { .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: "💭 正在输出思维链 (Reasoning)...".to_string(),
                        });
                    }
                }
            }
            SessionEvent::ModelTextDelta { .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: "✍️ 正在生成内部响应...".to_string(),
                        });
                    }
                }
            }
            SessionEvent::ToolCallStarted { name, .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: format!("🔧 正在调用工具: {name} ..."),
                        });
                    }
                }
            }
            SessionEvent::ToolCallFinished {
                name, duration_ms, ..
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: format!("✅ 工具 {name} 执行完成 ({duration_ms}ms)"),
                        });
                    }
                }
            }
            SessionEvent::PermissionRequested { request } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let act_id = env
                        .activation_id
                        .clone()
                        .unwrap_or_else(|| request.activation_id.clone());
                    if let Ok(updated) = self.store.update_agent_runtime_state(
                        &agent.agent_id,
                        AgentRuntimeState::WaitingPermission,
                        Some(act_id.clone()),
                    ) {
                        self.emit_agent_updated_everywhere(&updated);
                        let active_rid = updated
                            .active_room_id
                            .clone()
                            .or_else(|| updated.scope_room_id.clone())
                            .unwrap_or_else(|| updated.room_id.clone());
                        if !active_rid.is_empty() {
                            let agent_name = updated.display_name();
                            self.emit_room_event(ChatroomEvent::PermissionAlert {
                                room_id: active_rid,
                                agent_id: updated.agent_id,
                                agent_name,
                                activation_id: act_id,
                                request,
                            });
                        }
                    }
                }
            }
            SessionEvent::PermissionResolved {
                decision, message, ..
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    if decision == PermissionDecision::AllowSession && !agent.is_manager() {
                        if let Some(ref active_rid) = agent.active_room_id {
                            if let (Ok(Some(active_room)), Ok(Some(sess))) = (
                                self.store.get_room(active_rid),
                                self.ragents_client.get_session(&env.session_id).await,
                            ) {
                                let (pk_node, pk_ws) =
                                    crate::store::permission_key_for_room(&active_room);
                                let _ = self.store.save_agent_workspace_permissions(
                                    &agent.agent_id,
                                    &pk_node,
                                    &pk_ws,
                                    &sess.mut_spec.permissions,
                                );
                            }
                        }
                    }
                    if let Ok(updated) = self.store.update_agent_runtime_state(
                        &agent.agent_id,
                        AgentRuntimeState::Thinking,
                        env.activation_id.clone().or(agent.active_activation_id),
                    ) {
                        self.emit_agent_updated_everywhere(&updated);
                        let active_rid = updated
                            .active_room_id
                            .clone()
                            .or_else(|| updated.scope_room_id.clone())
                            .unwrap_or_else(|| updated.room_id.clone());
                        let activity = match (decision, message.as_deref()) {
                            (PermissionDecision::Deny, Some(msg)) => {
                                let snippet: String = msg.chars().take(60).collect();
                                if msg.chars().count() > 60 {
                                    format!("🚫 权限已拒绝（附言：{snippet}…）")
                                } else {
                                    format!("🚫 权限已拒绝（附言：{snippet}）")
                                }
                            }
                            (PermissionDecision::Deny, None) => "🚫 权限已拒绝".to_string(),
                            _ => "🔓 权限已放行".to_string(),
                        };
                        if !active_rid.is_empty() {
                            self.emit_room_event(ChatroomEvent::AgentActivity {
                                room_id: active_rid,
                                agent_id: updated.agent_id,
                                activity,
                            });
                        }
                    }
                }
            }
            SessionEvent::SessionCompacted {
                from_session_id,
                compaction_session_id,
                continued_session_id,
                continued_activation_id,
                compaction_generation,
                tokens_before,
                ..
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&from_session_id) {
                    self.on_session_compacted_for_supervision(
                        &agent.agent_id,
                        env.activation_id.as_ref(),
                        &continued_activation_id,
                    );
                    if let Ok(updated) = self.store.update_agent_compaction(
                        &agent.agent_id,
                        compaction_session_id,
                        continued_session_id,
                        continued_activation_id,
                        compaction_generation,
                        tokens_before,
                    ) {
                        self.emit_agent_updated_everywhere(&updated);
                    }
                }
            }
            SessionEvent::ActivationRescheduled {
                from_node,
                to_node,
                reason,
                ..
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        if let Ok(Some(room)) = self.store.get_room(active_rid) {
                            if room.workspace_path.is_none()
                                && room.node_id.as_deref() != Some(to_node.as_str())
                            {
                                let _ = self
                                    .sync_floating_room_node(active_rid, to_node.as_str(), None)
                                    .await;
                            }
                        }
                        self.emit_flow_status(
                            active_rid,
                            format!(
                                "[🔄 节点自动漂移] @{} 从 {} 自动漂移至 {}，已初始化房间临时目录 {} ({})",
                                agent.display_name(),
                                from_node,
                                to_node,
                                Self::room_tmp_dir(active_rid),
                                reason
                            ),
                        );
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: format!("🔄 节点已从 {from_node} 自动漂移至 {to_node}"),
                        });
                    }
                }
            }
            SessionEvent::BackgroundProcessStarted { process } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    if !agent.is_manager()
                        && process.session_id == agent.active_session_id
                        && process.phase == ManagedProcessPhase::Running
                    {
                        self.upsert_agent_running_background_process(
                            &agent.agent_id,
                            process.clone(),
                        );
                        if process.lifecycle == ProcessLifecycle::Session {
                            self.upgrade_activation_lock_to_real_task(&agent.agent_id);
                        }
                        self.known_locked_agents
                            .lock()
                            .expect("known_locked_agents mutex poisoned")
                            .insert(agent.agent_id.clone());
                        self.sync_agent_chatroom_context(&agent.agent_id).await;
                        self.emit_agent_updated_everywhere(&agent);
                    }
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        let pid_str = process
                            .pid
                            .map(|p| p.to_string())
                            .unwrap_or_else(|| "?".to_string());
                        self.emit_flow_status(
                            active_rid,
                            format!(
                                "[⚙️ 后台任务启动] @{} 启动异步命令 (id={}, pid={}, lifecycle={:?})",
                                agent.display_name(),
                                process.process_id,
                                pid_str,
                                process.lifecycle
                            ),
                        );
                    }
                }
            }
            SessionEvent::BackgroundProcessExited { process } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_flow_status(
                            active_rid,
                            format!(
                                "[✅ 后台任务结束] @{} 异步命令退出 (id={}, phase={:?}, exit_code={:?}, {}ms)",
                                agent.display_name(),
                                process.process_id,
                                process.phase,
                                process.exit_code,
                                process.duration_ms
                            ),
                        );
                    }
                    if !agent.is_manager() {
                        let prev_count =
                            self.agent_running_background_process_count(&agent.agent_id);
                        if prev_count == 1 && !agent.has_active_activation() {
                            if let Some(ref curr_rid) = agent.active_room_id {
                                let lock_secs = self.effective_lock_timeout_secs(&agent);
                                if lock_secs > 0 {
                                    let _ = self.store.refresh_agent_room_lock(
                                        &agent.agent_id,
                                        curr_rid,
                                        lock_secs,
                                    );
                                }
                            }
                        }
                        self.remove_agent_running_background_process(
                            &agent.agent_id,
                            process.process_id.as_str(),
                        );
                        let now_count =
                            self.agent_running_background_process_count(&agent.agent_id);
                        if prev_count > 0 && now_count == 0 {
                            let reconciled =
                                self.reconcile_agent_runtime_and_processes(&agent).await;
                            if !self.agent_has_active_work(&reconciled) {
                                let finalized =
                                    self.finalize_agent_idle_lock(&reconciled, true, None).await;
                                if !self.is_agent_locked_at(&finalized, Utc::now()) {
                                    let coord = self.clone();
                                    let ag_clone = finalized.clone();
                                    tokio::spawn(async move {
                                        let _ = coord.evaluate_free_agent_dispatch(&ag_clone).await;
                                    });
                                }
                            } else {
                                self.sync_agent_chatroom_context(&reconciled.agent_id).await;
                                self.emit_agent_updated_everywhere(&reconciled);
                            }
                        } else if prev_count != now_count {
                            self.sync_agent_chatroom_context(&agent.agent_id).await;
                            self.emit_agent_updated_everywhere(&agent);
                        }
                    }
                }
            }
            SessionEvent::ActivationCompleted { .. }
            | SessionEvent::ActivationFailed { .. }
            | SessionEvent::ActivationCancelled
            | SessionEvent::ActivationInterrupted { .. } => {
                let is_completed_ok = matches!(env.event, SessionEvent::ActivationCompleted { .. });
                let fail_err = match &env.event {
                    SessionEvent::ActivationFailed { error } => Some(error.clone()),
                    _ => None,
                };
                let interrupted_reason = match &env.event {
                    SessionEvent::ActivationInterrupted { reason } => Some(reason.clone()),
                    _ => None,
                };
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    self.purge_activation_scoped_processes(
                        &agent.agent_id,
                        env.activation_id.as_ref(),
                    );
                    let lock_snapshot = self
                        .activation_lock_snapshots
                        .lock()
                        .expect("activation_lock_snapshots mutex poisoned")
                        .remove(&agent.agent_id);
                    let was_silent_peek = self
                        .silent_peek_agents
                        .lock()
                        .expect("silent_peek_agents mutex poisoned")
                        .remove(&agent.agent_id);
                    if let Ok(updated) = self.store.update_agent_runtime_state(
                        &agent.agent_id,
                        AgentRuntimeState::Idle,
                        None,
                    ) {
                        let active_rid = updated
                            .active_room_id
                            .clone()
                            .or_else(|| updated.scope_room_id.clone())
                            .unwrap_or_else(|| updated.room_id.clone());
                        if !active_rid.is_empty() {
                            let already_logged = env
                                .activation_id
                                .as_ref()
                                .and_then(|aid| {
                                    self.store
                                        .has_system_message_for_activation(&active_rid, aid)
                                        .ok()
                                })
                                .unwrap_or(false);
                            if let Some(err_msg) = fail_err {
                                self.emit_flow_status(
                                    &active_rid,
                                    format!(
                                        "[❌ 执行报错] @{} 内部执行报错: {}",
                                        updated.display_name(),
                                        err_msg
                                    ),
                                );
                                if !already_logged {
                                    if let Ok((sys_msg, updated_room)) = self.store.append_message(
                                        &active_rid,
                                        SenderKind::System,
                                        "system",
                                        "System",
                                        format!(
                                            "⚠️ @{} 内部执行报错：{}",
                                            updated.display_name(),
                                            err_msg
                                        ),
                                        vec![],
                                        vec![],
                                        None,
                                        false,
                                        Some(env.session_id.clone()),
                                        env.activation_id.clone(),
                                    ) {
                                        self.emit_room_event(ChatroomEvent::MessagePosted {
                                            room_id: active_rid.clone(),
                                            message: sys_msg,
                                        });
                                        self.emit_room_event(ChatroomEvent::RoomUpdated {
                                            room_id: active_rid.clone(),
                                            room: updated_room,
                                        });
                                    }
                                }
                            } else if let Some(reason) = interrupted_reason {
                                self.emit_flow_status(
                                    &active_rid,
                                    format!(
                                        "[⚠️ 任务中断] @{} 任务被中断: {}",
                                        updated.display_name(),
                                        reason
                                    ),
                                );
                                if !already_logged {
                                    if let Ok((sys_msg, updated_room)) = self.store.append_message(
                                        &active_rid,
                                        SenderKind::System,
                                        "system",
                                        "System",
                                        format!(
                                            "⚠️ @{} 任务执行已中断（Interrupted）：{}",
                                            updated.display_name(),
                                            reason
                                        ),
                                        vec![],
                                        vec![],
                                        None,
                                        false,
                                        Some(env.session_id.clone()),
                                        env.activation_id.clone(),
                                    ) {
                                        self.emit_room_event(ChatroomEvent::MessagePosted {
                                            room_id: active_rid.clone(),
                                            message: sys_msg,
                                        });
                                        self.emit_room_event(ChatroomEvent::RoomUpdated {
                                            room_id: active_rid.clone(),
                                            room: updated_room,
                                        });
                                    }
                                }
                            }
                            self.emit_room_event(ChatroomEvent::AgentActivity {
                                room_id: active_rid,
                                agent_id: updated.agent_id.clone(),
                                activity: String::new(),
                            });
                        }
                        self.on_agent_activation_finished(
                            &updated,
                            env.activation_id.as_ref(),
                            is_completed_ok,
                            lock_snapshot,
                            was_silent_peek,
                        )
                        .await;
                    }
                }
            }
            _ => {}
        }
    }
}
