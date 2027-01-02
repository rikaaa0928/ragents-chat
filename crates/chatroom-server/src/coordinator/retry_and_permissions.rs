use super::*;

impl RoomCoordinator {
    pub async fn retry_agent_turn(
        &self,
        agent_id: &str,
        dismiss_msg_seq: Option<u64>,
    ) -> anyhow::Result<Activation> {
        let base_agent = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;
        let active_room_id = base_agent
            .active_room_id
            .clone()
            .or_else(|| base_agent.scope_room_id.clone())
            .ok_or_else(|| anyhow::anyhow!("Agent 当前未处于任何活跃房间"))?;
        let agent = self
            .store
            .get_agent_in_room(&active_room_id, agent_id)?
            .unwrap_or(base_agent);
        let room = self
            .store
            .get_room(&active_room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {active_room_id} not found"))?;

        if let Some(seq) = dismiss_msg_seq {
            if let Ok(Some(sys_msg)) = self.store.get_room_message(&room.room_id, seq) {
                if sys_msg.sender_kind == SenderKind::System {
                    let _ = self.store.delete_room_message(&room.room_id, seq);
                    self.emit_room_event(ChatroomEvent::MessageWithdrawn {
                        room_id: room.room_id.clone(),
                        msg_seq: seq,
                        withdrawn_message: sys_msg,
                    });
                }
            }
        }

        let room = self
            .store
            .get_room(&active_room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {active_room_id} not found"))?;
        let (formatted_opt, delivered_msgs) = if !room.peek_enabled {
            match self.store.collect_direct_mention_plan(
                &room.room_id,
                &agent,
                room.non_peek_context_limit,
            )? {
                Some(plan) => (
                    Some(format_direct_mention_plan(&room, &agent, &plan)),
                    plan.delivered_messages,
                ),
                None => (None, Vec::new()),
            }
        } else {
            let unread = self.store.list_room_messages_for_member(
                &room.room_id,
                agent.last_delivered_seq,
                &agent,
            )?;
            if unread.is_empty() {
                (None, Vec::new())
            } else {
                let fmt =
                    format_delivery_payload(&room, &agent, &unread, DeliveryMode::DirectMention);
                (Some(fmt), unread)
            }
        };

        if !agent.is_manager() {
            let lock_secs = self.effective_lock_timeout_secs(&agent);
            let _ = self
                .store
                .lock_agent_to_room(&agent.agent_id, &room.room_id, lock_secs);
            self.record_activation_started_lock_snapshot(&agent, true);
        }

        let (updated_agent, act) = if let Some(formatted) = formatted_opt {
            let max_seq = room.last_msg_seq;
            let metadata = build_chatroom_queue_metadata(&delivered_msgs, "chatroom_retry", true);
            let upd = self.store.advance_agent_delivery_cursor(
                &room.room_id,
                &agent.agent_id,
                max_seq,
            )?;
            let _ = self
                .store
                .mark_membership_synced(&room.room_id, &agent.agent_id, max_seq);
            let resp = self
                .enqueue_agent_session_message(
                    &upd.agent_id,
                    &upd.active_session_id,
                    QueueKind::Pending,
                    EnqueueSessionMessageRequest {
                        content: vec![MessageContent::InputText { text: formatted }],
                        tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                        metadata,
                        model_override: None,
                    },
                    SpeakTrackKind::Supervised,
                )
                .await?;
            let act = if let Some(act_id) = resp.spawned_activation_id {
                self.ragents_client
                    .get_activation(&act_id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("spawned activation {act_id} missing"))?
            } else {
                let sess = self
                    .ragents_client
                    .get_session(&upd.active_session_id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("session missing"))?;
                if let Some(active_id) = sess.status.active_activation_id {
                    self.ragents_client
                        .get_activation(&active_id)
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("active activation missing"))?
                } else {
                    anyhow::bail!("重试消息已加入阻塞队列，等待当前绑定节点就绪后执行")
                }
            };
            (upd, act)
        } else {
            let upd = self.store.advance_agent_delivery_cursor(
                &room.room_id,
                &agent.agent_id,
                agent.last_delivered_seq,
            )?;
            let resumed = self
                .resume_supervised_agent_session(&upd.agent_id, &upd.active_session_id)
                .await?;
            (upd, resumed.activation)
        };

        let act_id = ActivationId::new(act.metadata.id.clone());
        let mut final_agent = updated_agent.clone();
        self.cancel_agent_per_agent_timer(&room.room_id, &updated_agent.agent_id);
        if act.status.phase.is_active() {
            if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                &updated_agent.agent_id,
                AgentRuntimeState::Thinking,
                Some(act_id),
            ) {
                final_agent = thinking_agent;
            }
        }
        self.emit_agent_updated_everywhere(&final_agent);
        self.emit_flow_status(
            &room.room_id,
            format!(
                "[🔄 异常重试] 已触发 @{} 直接重试中断/失败的回合",
                final_agent.display_name()
            ),
        );

        Ok(act)
    }

    pub async fn build_agent_permission_summary(
        &self,
        agent: &RoomAgent,
        session: Option<&Session>,
        events: &[SessionEventEnvelope],
    ) -> AgentPermissionSummary {
        let scheduling = session
            .map(|s| &s.spec.scheduling)
            .unwrap_or(&agent.scheduling);
        let (node_id, workspace_path) = match scheduling {
            SchedulingMode::Pinned {
                node_id,
                workspace_path,
            } => (
                Some(node_id.clone()),
                Some(workspace_path.to_string_lossy().into_owned()),
            ),
            SchedulingMode::Floating { .. } => {
                (session.and_then(|s| s.status.bound_node_id.clone()), None)
            }
        };

        let node = match &node_id {
            Some(nid) => self.ragents_client.get_node(nid).await.ok().flatten(),
            None => None,
        };

        let mut defaults = BTreeMap::new();
        for cat in ["file_read", "file_write", "command_work_dir", "http_hosts"] {
            defaults.insert(cat.to_string(), "ask".to_string());
        }

        fn apply_default(
            defaults: &mut BTreeMap<String, String>,
            cat: &str,
            rs: &Option<RuleSet<String>>,
        ) {
            if let Some(r) = rs {
                if let Some(d) = r.default {
                    let s = match d {
                        DefaultPermissionDecision::Allow => "allow",
                        DefaultPermissionDecision::Deny => "deny",
                        DefaultPermissionDecision::Ask => "ask",
                    };
                    defaults.insert(cat.to_string(), s.to_string());
                }
            }
        }

        fn collect_layer_rules(
            layer: &PermissionPolicyLayer,
            scope: &str,
            scope_label: &str,
            can_delete: bool,
            defaults: &mut BTreeMap<String, String>,
            out: &mut Vec<PermissionRuleEntry>,
        ) {
            let cats = [
                ("file_read", &layer.file_read),
                ("file_write", &layer.file_write),
                ("command_work_dir", &layer.command_work_dir),
                ("http_hosts", &layer.http_hosts),
            ];
            for (cat, rs_opt) in cats {
                apply_default(defaults, cat, rs_opt);
                let Some(rs) = rs_opt else { continue };
                if let Some(ref allow_list) = rs.allow {
                    for rule in allow_list {
                        if !can_delete
                            && scope == "node_base"
                            && (rule == "." || rule == "/tmp")
                            && matches!(cat, "file_read" | "file_write" | "command_work_dir")
                        {
                            continue;
                        }
                        out.push(PermissionRuleEntry {
                            category: cat.to_string(),
                            list_kind: "allow".to_string(),
                            rule: rule.clone(),
                            scope: scope.to_string(),
                            scope_label: scope_label.to_string(),
                            can_delete,
                        });
                    }
                }
                if let Some(ref deny_list) = rs.deny {
                    for rule in deny_list {
                        out.push(PermissionRuleEntry {
                            category: cat.to_string(),
                            list_kind: "deny".to_string(),
                            rule: rule.clone(),
                            scope: scope.to_string(),
                            scope_label: scope_label.to_string(),
                            can_delete,
                        });
                    }
                }
            }
        }

        let mut rules = Vec::new();
        let active_rid = agent
            .active_room_id
            .as_deref()
            .or(agent.scope_room_id.as_deref())
            .unwrap_or(&agent.room_id);
        let room_tmp_dir = Self::room_tmp_dir(active_rid);
        let sess_id_str = session
            .map(|s| s.metadata.id.as_str())
            .unwrap_or_else(|| agent.active_session_id.as_str());
        let sess_tmp_dir = format!("$TMPDIR (sessions/{sess_id_str})");
        let ws_display = workspace_path
            .as_deref()
            .map(|p| format!(". ({p})"))
            .unwrap_or_else(|| format!(". ({room_tmp_dir})"));
        for cat in ["file_read", "file_write", "command_work_dir"] {
            rules.push(PermissionRuleEntry {
                category: cat.to_string(),
                list_kind: "allow".to_string(),
                rule: ws_display.clone(),
                scope: "builtin".to_string(),
                scope_label: "内置默认 · 工作目录".to_string(),
                can_delete: false,
            });
            if workspace_path.is_some() {
                rules.push(PermissionRuleEntry {
                    category: cat.to_string(),
                    list_kind: "allow".to_string(),
                    rule: room_tmp_dir.clone(),
                    scope: "builtin".to_string(),
                    scope_label: "内置默认 · 附加临时目录".to_string(),
                    can_delete: false,
                });
            }
            rules.push(PermissionRuleEntry {
                category: cat.to_string(),
                list_kind: "allow".to_string(),
                rule: sess_tmp_dir.clone(),
                scope: "builtin".to_string(),
                scope_label: "内置默认 · Session临时目录".to_string(),
                can_delete: false,
            });
            if let Some(s) = session {
                for anc_sid in s.status.ancestor_session_ids.iter().take(3) {
                    if anc_sid.as_str() == sess_id_str {
                        continue;
                    }
                    rules.push(PermissionRuleEntry {
                        category: cat.to_string(),
                        list_kind: "allow".to_string(),
                        rule: format!("$TMPDIR (sessions/{anc_sid})"),
                        scope: "builtin".to_string(),
                        scope_label: "内置默认 · 历史Session临时目录 (最近3代)".to_string(),
                        can_delete: false,
                    });
                }
            }
        }

        if let Some(ref n) = node {
            collect_layer_rules(
                &n.spec.base_permissions,
                "node_base",
                "节点配置 (daemon.toml)",
                false,
                &mut defaults,
                &mut rules,
            );
            collect_layer_rules(
                &n.mut_spec.granted_permissions,
                "node_grant",
                "节点全局授权 (AllowNode)",
                true,
                &mut defaults,
                &mut rules,
            );
            if let Some(ref ws_str) = workspace_path {
                let norm_ws = normalize_and_resolve_workspace_path(std::path::Path::new(ws_str))
                    .to_string_lossy()
                    .into_owned();
                let mut matched_keys = vec![norm_ws];
                if !matched_keys.contains(ws_str) {
                    matched_keys.push(ws_str.clone());
                }
                for key in matched_keys {
                    if let Some(ws_layer) = n.mut_spec.workspace_permissions.get(&key) {
                        collect_layer_rules(
                            ws_layer,
                            "workspace_grant",
                            "当前项目授权 (AllowWorkspace)",
                            true,
                            &mut defaults,
                            &mut rules,
                        );
                    }
                }
            }
        }

        if let Some(s) = session {
            collect_layer_rules(
                &s.mut_spec.permissions,
                "session_grant",
                "本 Agent 会话授权 (AllowSession)",
                true,
                &mut defaults,
                &mut rules,
            );
        }

        // Also extract `AllowActivation` grants for the currently active activation (if any)
        let active_act_id = session
            .and_then(|s| s.status.active_activation_id.clone())
            .or_else(|| {
                if agent.runtime_state != AgentRuntimeState::Idle {
                    agent.active_activation_id.clone()
                } else {
                    None
                }
            });

        if let Some(ref current_act_id) = active_act_id {
            let mut req_map: BTreeMap<PermissionRequestId, CapabilityRequest> = BTreeMap::new();
            for env in events {
                if let SessionEvent::PermissionRequested { ref request } = env.event {
                    let ev_act = env.activation_id.as_ref().unwrap_or(&request.activation_id);
                    if ev_act == current_act_id {
                        req_map.insert(request.id.clone(), request.capability.clone());
                    }
                }
            }

            let mut active_act_layer = PermissionPolicyLayer::default();
            for env in events {
                if let SessionEvent::PermissionResolved {
                    ref request_id,
                    decision: PermissionDecision::AllowActivation,
                    ref override_path,
                    ..
                } = env.event
                {
                    if let Some(base_cap) = req_map.get(request_id) {
                        let effective_cap = base_cap.with_override_path(override_path.as_deref());
                        active_act_layer.grant_capability(&effective_cap);
                    }
                }
            }

            collect_layer_rules(
                &active_act_layer,
                "activation_grant",
                "本轮回复激活 (AllowActivation)",
                false,
                &mut defaults,
                &mut rules,
            );
        }

        AgentPermissionSummary {
            node_id: node_id.map(|n| n.to_string()),
            workspace_path,
            defaults,
            rules,
        }
    }

    pub async fn revoke_agent_permission_rule(
        &self,
        agent_id: &str,
        req: RevokeAgentPermissionRuleRequest,
    ) -> anyhow::Result<AgentPermissionSummary> {
        let agent = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;
        let target_session_id = req
            .session_id
            .clone()
            .unwrap_or_else(|| agent.active_session_id.clone());
        let mut session = self
            .ragents_client
            .get_session(&target_session_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("session {target_session_id} not found"))?;

        let target_node_id = match &session.spec.scheduling {
            SchedulingMode::Pinned { node_id, .. } => Some(node_id.clone()),
            SchedulingMode::Floating { .. } => session.status.bound_node_id.clone(),
        };

        match req.scope.as_str() {
            "session_grant" => {
                let mut perms = session.mut_spec.permissions.clone();
                if !perms.revoke_rule(&req.category, &req.list_kind, &req.rule) {
                    anyhow::bail!("未在当前会话权限中找到规则: {}", req.rule);
                }
                session = self
                    .ragents_client
                    .patch_session(
                        &target_session_id,
                        PatchSessionRequest {
                            metadata: None,
                            mut_spec: Some(SessionMutSpecPatch {
                                permissions: Some(perms),
                                ..Default::default()
                            }),
                        },
                    )
                    .await?;
                if !agent.is_manager() {
                    if let Some(ref active_rid) = agent.active_room_id {
                        if let Ok(Some(active_room)) = self.store.get_room(active_rid) {
                            let (pk_node, pk_ws) =
                                crate::store::permission_key_for_room(&active_room);
                            let _ = self.store.save_agent_workspace_permissions(
                                &agent.agent_id,
                                &pk_node,
                                &pk_ws,
                                &session.mut_spec.permissions,
                            );
                        }
                    }
                }
            }
            "workspace_grant" => {
                let nid = target_node_id
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("当前 Agent 未绑定节点"))?;
                let node = self
                    .ragents_client
                    .get_node(&nid)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("节点 {nid} 不存在"))?;
                let mut ws_map = node.mut_spec.workspace_permissions.clone();
                let mut removed = false;
                if let SchedulingMode::Pinned {
                    ref workspace_path, ..
                } = session.spec.scheduling
                {
                    let raw_ws = workspace_path.to_string_lossy().into_owned();
                    let norm_ws = normalize_and_resolve_workspace_path(workspace_path)
                        .to_string_lossy()
                        .into_owned();
                    for k in [norm_ws, raw_ws] {
                        if let Some(layer) = ws_map.get_mut(&k) {
                            if layer.revoke_rule(&req.category, &req.list_kind, &req.rule) {
                                removed = true;
                            }
                        }
                    }
                }
                if !removed {
                    anyhow::bail!("未在项目工作区权限中找到规则: {}", req.rule);
                }
                self.ragents_client
                    .patch_node(
                        &nid,
                        PatchNodeRequest {
                            metadata: None,
                            mut_spec: Some(NodeMutSpecPatch {
                                workspace_permissions: Some(ws_map),
                                ..Default::default()
                            }),
                        },
                    )
                    .await?;
            }
            "node_grant" => {
                let nid = target_node_id
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("当前 Agent 未绑定节点"))?;
                let node = self
                    .ragents_client
                    .get_node(&nid)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("节点 {nid} 不存在"))?;
                let mut granted = node.mut_spec.granted_permissions.clone();
                if !granted.revoke_rule(&req.category, &req.list_kind, &req.rule) {
                    anyhow::bail!("未在节点全局授权中找到规则: {}", req.rule);
                }
                self.ragents_client
                    .patch_node(
                        &nid,
                        PatchNodeRequest {
                            metadata: None,
                            mut_spec: Some(NodeMutSpecPatch {
                                granted_permissions: Some(granted),
                                ..Default::default()
                            }),
                        },
                    )
                    .await?;
            }
            other => {
                anyhow::bail!(
                    "该权限来源 ({other}) 属于系统默认或 daemon.toml 静态配置，不支持直接删除"
                );
            }
        }

        let active_rid = agent
            .active_room_id
            .as_deref()
            .or(agent.scope_room_id.as_deref())
            .unwrap_or(&agent.room_id);
        if !active_rid.is_empty() {
            self.emit_flow_status(
                active_rid,
                format!(
                    "[🔒 权限移除] 已删除 @{} 的 {} ({}) 权限规则 `{}`",
                    agent.display_name(),
                    req.category,
                    req.scope,
                    req.rule
                ),
            );
        }
        self.emit_agent_updated_everywhere(&agent);

        let events = self
            .ragents_client
            .read_events_with_mode(Some(&target_session_id), 0, ContentFetchMode::View)
            .await
            .unwrap_or_default();

        Ok(self
            .build_agent_permission_summary(&agent, Some(&session), &events)
            .await)
    }
}
