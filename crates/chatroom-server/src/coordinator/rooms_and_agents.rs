use super::*;

impl RoomCoordinator {
    pub async fn create_room_with_default_agent(
        &self,
        req: CreateRoomRequest,
    ) -> anyhow::Result<RoomDetailResponse> {
        let mgr = self.store.get_manager_settings()?;
        let room =
            self.store
                .create_room_with_prompts(&req.name, &req.description, req.room_prompts)?;

        let default_name = match req
            .default_agent_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            Some(explicit) => explicit,
            None => {
                let base = format!(
                    "{}_Assistant",
                    crate::store::sanitize_room_name_for_manager(&room.name)
                );
                let mut candidate = base.clone();
                let mut suffix = 2u32;
                while self
                    .store
                    .get_agent_by_name_any_room(&candidate)
                    .ok()
                    .flatten()
                    .is_some()
                {
                    candidate = format!("{base}_{suffix}");
                    suffix += 1;
                }
                candidate
            }
        };
        let default_role = req
            .default_agent_role
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "全能 AI 研发助手".to_string());
        let default_persona = req
            .default_agent_persona
            .map(|s| s.trim().to_string())
            .unwrap_or_default();

        let manager_agent = self.ensure_room_manager_agent(&room.room_id).await?;
        let agent = self
            .create_agent_in_room(
                &room.room_id,
                CreateAgentRequest {
                    name: default_name,
                    role_title: default_role,
                    avatar: "🤖".to_string(),
                    persona_prompt: default_persona,
                    model: req.default_agent_model.or(Some(mgr.default_agent_model)),
                    reasoning_effort: req.reasoning_effort.or(mgr.default_reasoning_effort),
                    reasoning_summary: req.reasoning_summary.or(mgr.default_reasoning_summary),
                    web_search: req.web_search.or(Some(mgr.default_web_search)),
                    prompt_hint: req.prompt_hint.or(Some(mgr.default_prompt_hint)),
                    node_id: req.node_id.or(mgr.default_node_id),
                    workspace_path: req.workspace_path.or(mgr.default_workspace_root),
                    room_lock_secs: None,
                    initial_context_limit: None,
                },
                "system",
            )
            .await?;

        let updated_room = self.store.get_room(&room.room_id)?.unwrap_or(room);
        let pending_pool = self.build_room_pending_pool(&updated_room.room_id);
        Ok(RoomDetailResponse {
            room: updated_room,
            manager_agent: Some(self.to_agent_public(manager_agent)),
            agents: vec![self.to_agent_public(agent)],
            messages: vec![],
            has_earlier_messages: false,
            earliest_loaded_seq: None,
            total_messages: 0,
            flow_logs: vec![],
            pending_pool,
        })
    }

    pub async fn ensure_room_manager_agent(&self, room_id: &str) -> anyhow::Result<RoomAgent> {
        if let Some(existing) = self.store.get_room_manager_agent(room_id)? {
            return Ok(existing);
        }
        let room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
        let mgr = self.store.get_manager_settings()?;

        let agent_id = format!("agt_mgr_{}", Uuid::now_v7());
        let stored_mgr_name =
            self.store
                .make_unique_manager_name(&room.name, &room.room_id, Some(&agent_id))?;
        let agent_secret_token = format!("agtok_{}{}", Uuid::now_v7(), Uuid::new_v4());
        let model_name = mgr.manager_model.clone();
        let reasoning_effort = mgr.default_reasoning_effort.clone();
        let reasoning_summary = mgr.default_reasoning_summary.clone();
        let reasoning_cfg =
            build_reasoning_config(reasoning_effort.as_deref(), reasoning_summary.as_deref());

        let compaction_id = CanonicalExtensionId::parse("compaction").expect("valid id");
        let chatroom_id = Self::chatroom_extension_id();
        // Disable all cluster/default tools on Manager except `compaction` and `chatroom:chatroom`
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let has_compaction =
            cluster_public.is_empty() || cluster_public.iter().any(|c| c.id == compaction_id);

        let mut extensions = Vec::new();
        if has_compaction {
            if let Some(compact_ext) = mgr
                .default_extensions
                .iter()
                .find(|e| e.id == compaction_id && e.enabled != Some(false))
            {
                extensions.push(compact_ext.clone());
            }
        }

        for c_ext in cluster_public {
            if c_ext.id != compaction_id
                && c_ext.id != chatroom_id
                && !extensions.iter().any(|e| e.id == c_ext.id)
            {
                extensions.push(SessionExtensionOverride {
                    id: c_ext.id,
                    enabled: Some(false),
                    config_patch: None,
                });
            }
        }
        for d_ext in &mgr.default_extensions {
            if d_ext.id != compaction_id
                && d_ext.id != chatroom_id
                && !extensions.iter().any(|e| e.id == d_ext.id)
            {
                extensions.push(SessionExtensionOverride {
                    id: d_ext.id.clone(),
                    enabled: Some(false),
                    config_patch: None,
                });
            }
        }

        let base = self.callback_base_url.trim_end_matches('/');
        let callback_url = format!("{base}/api/v1/internal/agent-speak");
        let add_agent_url = format!("{base}/api/v1/internal/manager/add-agent");
        let remove_agent_url = format!("{base}/api/v1/internal/manager/remove-agent");
        let room_prompt_url = format!("{base}/api/v1/internal/room-prompt");
        let room_info_url = format!("{base}/api/v1/internal/manager/room-info");
        let search_messages_url = format!("{base}/api/v1/internal/search-messages");
        let room_context_url = format!("{base}/api/v1/internal/room-context");

        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let extra_tmp_dirs = vec![PathBuf::from(&room_tmp_dir)];

        extensions.push(SessionExtensionOverride {
            id: chatroom_id,
            enabled: Some(true),
            config_patch: Some(serde_json::json!({
                "is_manager": true,
                "chatroom_callback_url": callback_url,
                "chatroom_add_agent_url": add_agent_url,
                "chatroom_remove_agent_url": remove_agent_url,
                "chatroom_room_prompt_url": room_prompt_url,
                "chatroom_room_info_url": room_info_url,
                "chatroom_search_messages_url": search_messages_url,
                "chatroom_room_context_url": room_context_url,
                "room_id": room.room_id,
                "room_name": room.name,
                "workspace_path": room.workspace_path,
                "room_tmp_dir": room_tmp_dir,
                "room_prompts": room.room_prompts,
                "agent_id": agent_id,
                "agent_name": "Manager",
                "stored_agent_name": stored_mgr_name,
                "agent_role": "聊天室管家",
                "agent_token": agent_secret_token,
            })),
        });

        let mut labels = BTreeMap::new();
        labels.insert("ragents.chat.room_id".to_string(), room.room_id.clone());
        labels.insert("ragents.chat.room_name".to_string(), room.name.clone());
        labels.insert("ragents.chat.agent_id".to_string(), agent_id.clone());
        labels.insert("ragents.chat.agent_name".to_string(), "Manager".to_string());
        labels.insert(
            "ragents.chat.role".to_string(),
            "chatroom_manager".to_string(),
        );
        labels.insert(
            "ragents.chat.role_title".to_string(),
            "聊天室管家".to_string(),
        );

        let permissions = PermissionPolicyLayer::default();

        let scheduling = SchedulingMode::Floating {
            node_selector: BTreeMap::new(),
        };

        let created_sess = self
            .ragents_client
            .create_session(CreateSessionRequest {
                session_id: None,
                metadata: CreateMetadata {
                    labels,
                    ..Default::default()
                },
                spec: SessionSpec {
                    scheduling: scheduling.clone(),
                    sources: vec![],
                    producer: None,
                },
                mut_spec: SessionMutSpec {
                    desired_phase: DesiredSessionPhase::Open,
                    bound_node_id: room.node_id.clone().map(NodeId::new),
                    system_prompt: Some(mgr.manager_system_prompt.clone()),
                    model: Some(ModelRequestSpec {
                        name: model_name.clone(),
                        temperature: None,
                        max_output_tokens: None,
                        reasoning: reasoning_cfg,
                        built_in_tools: build_built_in_tools(mgr.default_web_search),
                    }),
                    extensions,
                    permissions,
                    extra_tmp_dirs,
                    tolerations: vec![],
                },
                initial_message: None,
            })
            .await?;

        let sess_id = SessionId::new(created_sess.session.metadata.id);
        let now = Utc::now();
        let manager_agent = RoomAgent {
            agent_id,
            room_id: room.room_id.clone(),
            agent_kind: AgentKind::RoomManager,
            scope_room_id: Some(room.room_id.clone()),
            active_room_id: Some(room.room_id.clone()),
            room_lock_secs: None,
            room_locked_until: None,
            pending_handoff_room_id: None,
            name: stored_mgr_name,
            role_title: "聊天室管家".to_string(),
            avatar: "🎩".to_string(),
            persona_prompt: mgr.manager_system_prompt,
            model: model_name,
            reasoning_effort,
            reasoning_summary,
            web_search: mgr.default_web_search,
            prompt_hint: mgr.default_prompt_hint,
            scheduling,
            root_session_id: sess_id.clone(),
            active_session_id: sess_id.clone(),
            session_chain: vec![SessionChainEntry {
                generation: 0,
                working_session_id: sess_id,
                compaction_session_id: None,
                tokens_before: None,
                room_id: Some(room.room_id.clone()),
                room_name: Some(room.name.clone()),
                transition_reason: Some("init".to_string()),
                created_at: now,
            }],
            last_delivered_seq: room.last_msg_seq,
            runtime_state: AgentRuntimeState::Idle,
            active_activation_id: None,
            agent_secret_token,
            created_by: "system_manager".to_string(),
            created_at: now,
        };

        let (inserted, _) = self.store.insert_agent_in_room(
            manager_agent,
            &room.room_id,
            mgr.default_agent_join_context_limit,
            None,
            true,
        )?;
        Ok(inserted)
    }

    pub async fn create_agent_in_room(
        &self,
        room_id: &str,
        req: CreateAgentRequest,
        created_by: &str,
    ) -> anyhow::Result<RoomAgent> {
        let room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
        let mgr = self.store.get_manager_settings()?;

        let clean_name = crate::store::validate_standard_agent_name(&req.name)?;
        if let Some(dup) = self.store.get_agent_by_name_any_room(&clean_name)? {
            anyhow::bail!(
                "Agent 名称 '{}' 已存在（全局唯一，agent_id={}）。请更换其他名称（建议加房间前缀，如 '{}_{}'）。",
                dup.name,
                dup.agent_id,
                crate::store::sanitize_room_name_for_manager(&room.name),
                clean_name
            );
        }

        let agent_id = format!("agt_{}", Uuid::now_v7());
        let agent_secret_token = format!("agtok_{}{}", Uuid::now_v7(), Uuid::new_v4());
        let model_name = req
            .model
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(mgr.default_agent_model);
        let reasoning_effort = req
            .reasoning_effort
            .filter(|s| !s.trim().is_empty())
            .or(mgr.default_reasoning_effort);
        let reasoning_summary = req
            .reasoning_summary
            .filter(|s| !s.trim().is_empty())
            .or(mgr.default_reasoning_summary);
        let reasoning_cfg =
            build_reasoning_config(reasoning_effort.as_deref(), reasoning_summary.as_deref());
        let web_search = req.web_search.unwrap_or(mgr.default_web_search);
        let prompt_hint = req.prompt_hint.unwrap_or(mgr.default_prompt_hint);

        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let extra_tmp_dirs = vec![PathBuf::from(&room_tmp_dir)];

        let force_floating = req.node_id.as_deref() == Some("__floating__");
        let existing_room_pinned = if !force_floating {
            room.node_id.clone().zip(room.workspace_path.clone())
        } else {
            None
        };

        let effective_node_id = if force_floating {
            None
        } else {
            req.node_id
                .filter(|s| !s.trim().is_empty())
                .or_else(|| existing_room_pinned.as_ref().map(|(n, _)| n.clone()))
                .or_else(|| mgr.default_node_id.filter(|s| !s.trim().is_empty()))
        };

        let effective_workspace_path = if force_floating {
            None
        } else {
            req.workspace_path
                .filter(|s| !s.trim().is_empty())
                .or_else(|| existing_room_pinned.as_ref().map(|(_, w)| w.clone()))
                .or_else(|| mgr.default_workspace_root.filter(|s| !s.trim().is_empty()))
        };

        let mut preferred_floating_node: Option<String> = None;
        let mut pinned_workspace_str: Option<String> = None;

        let scheduling = if force_floating || effective_workspace_path.is_none() {
            let sticky = effective_node_id.or_else(|| room.node_id.clone());
            if let Some(ref sn) = sticky {
                if room.node_id.as_deref() != Some(sn.as_str()) && room.workspace_path.is_none() {
                    let _ = self.store.set_room_binding(room_id, Some(sn), None);
                }
            }
            preferred_floating_node = sticky;
            SchedulingMode::Floating {
                node_selector: BTreeMap::new(),
            }
        } else {
            let nodes = self.ragents_client.list_nodes().await.unwrap_or_default();
            let target_node_id = effective_node_id
                .or_else(|| nodes.first().map(|n| n.metadata.id.clone()))
                .ok_or_else(|| {
                    anyhow::anyhow!("no active daemon nodes available for pinned scheduling")
                })?;

            let target_node = nodes.iter().find(|n| n.metadata.id == target_node_id);
            let abs_w = match effective_workspace_path {
                Some(w) => {
                    let trimmed = w.trim_end_matches('/');
                    let p = Path::new(if trimmed.is_empty() { "/" } else { trimmed });
                    if p == Path::new("/tmp") || p == Path::new("/private/tmp") {
                        PathBuf::from(&room_tmp_dir)
                    } else if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        std::env::current_dir()?.join(p)
                    }
                }
                None => PathBuf::from(&room_tmp_dir),
            };

            if let Some(node) = target_node {
                if !node.status.allowed_workspace_dirs.is_empty()
                    && !is_workspace_path_allowed(&abs_w, &node.status.allowed_workspace_dirs)
                {
                    anyhow::bail!(
                        "工作目录 '{}' 不在节点 '{}' 允许的目录白名单内 (允许目录: {:?})",
                        abs_w.display(),
                        target_node_id,
                        node.status.allowed_workspace_dirs
                    );
                }
            }
            let _ = std::fs::create_dir_all(&abs_w);
            let ws_str = abs_w.to_string_lossy().to_string();
            if room.node_id.is_none() || room.workspace_path.is_none() {
                let _ = self
                    .store
                    .set_room_binding(room_id, Some(&target_node_id), Some(&ws_str));
            }
            pinned_workspace_str = Some(ws_str);
            SchedulingMode::Pinned {
                node_id: NodeId::new(target_node_id),
                workspace_path: abs_w,
            }
        };

        let chatroom_id = Self::chatroom_extension_id();
        let browser_id = Self::browser_extension_id();
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let cluster_ids: HashSet<String> = cluster_public
            .iter()
            .map(|e| e.id.canonical_full())
            .collect();
        let has_browser_ext = cluster_ids.contains(&browser_id.canonical_full());
        let updated_room_snapshot = self.store.get_room(room_id)?.unwrap_or(room);
        let mut extensions = mgr.default_extensions;
        extensions.retain(|e| {
            e.id != chatroom_id
                && e.id != browser_id
                && (cluster_ids.is_empty() || cluster_ids.contains(&e.id.canonical_full()))
        });
        if has_browser_ext {
            self.apply_browser_extension_spec(
                &mut extensions,
                &updated_room_snapshot.room_id,
                &agent_id,
                &clean_name,
                &agent_secret_token,
            );
        }

        let base = self.callback_base_url.trim_end_matches('/');
        let callback_url = format!("{base}/api/v1/internal/agent-speak");
        let schedule_url = format!("{base}/api/v1/internal/agent-schedule");
        let room_prompt_url = format!("{base}/api/v1/internal/room-prompt");
        let enter_room_url = format!("{base}/api/v1/internal/enter-room");
        let search_messages_url = format!("{base}/api/v1/internal/search-messages");
        let room_context_url = format!("{base}/api/v1/internal/room-context");
        let now = Utc::now();
        let effective_lock_secs = req
            .room_lock_secs
            .unwrap_or(mgr.default_agent_room_lock_secs);
        let initial_ctx_limit = req
            .initial_context_limit
            .unwrap_or(mgr.default_agent_join_context_limit)
            .clamp(1, 200);
        let joined_rooms_init = vec![serde_json::json!({
            "room_id": updated_room_snapshot.room_id,
            "room_name": updated_room_snapshot.name,
            "node_id": updated_room_snapshot.node_id,
            "workspace_path": pinned_workspace_str,
            "is_active": true,
            "unread_count": 0,
            "unread_mentions": 0,
            "last_delivered_seq": updated_room_snapshot.last_msg_seq,
            "room_last_seq": updated_room_snapshot.last_msg_seq,
            "is_locked": effective_lock_secs > 0,
            "lock_remaining_secs": effective_lock_secs,
        })];

        extensions.push(SessionExtensionOverride {
            id: chatroom_id,
            enabled: Some(true),
            config_patch: Some(serde_json::json!({
                "is_manager": false,
                "chatroom_callback_url": callback_url,
                "chatroom_schedule_url": schedule_url,
                "chatroom_room_prompt_url": room_prompt_url,
                "chatroom_enter_room_url": enter_room_url,
                "chatroom_search_messages_url": search_messages_url,
                "chatroom_room_context_url": room_context_url,
                "room_id": updated_room_snapshot.room_id,
                "room_name": updated_room_snapshot.name,
                "workspace_path": pinned_workspace_str,
                "room_tmp_dir": room_tmp_dir,
                "room_prompts": updated_room_snapshot.room_prompts,
                "joined_rooms": joined_rooms_init,
                "is_free": effective_lock_secs == 0,
                "lock_remaining_secs": effective_lock_secs,
                "agent_id": agent_id,
                "agent_name": clean_name,
                "agent_role": req.role_title,
                "agent_token": agent_secret_token,
            })),
        });

        let mut labels = BTreeMap::new();
        labels.insert(
            "ragents.chat.room_id".to_string(),
            updated_room_snapshot.room_id.clone(),
        );
        labels.insert(
            "ragents.chat.room_name".to_string(),
            updated_room_snapshot.name.clone(),
        );
        labels.insert("ragents.chat.agent_id".to_string(), agent_id.clone());
        labels.insert("ragents.chat.agent_name".to_string(), clean_name.clone());
        labels.insert(
            "ragents.chat.role_title".to_string(),
            req.role_title.clone(),
        );

        let permissions = PermissionPolicyLayer::default();

        let created_sess = self
            .ragents_client
            .create_session(CreateSessionRequest {
                session_id: None,
                metadata: CreateMetadata {
                    labels,
                    ..Default::default()
                },
                spec: SessionSpec {
                    scheduling: scheduling.clone(),
                    sources: vec![],
                    producer: None,
                },
                mut_spec: SessionMutSpec {
                    desired_phase: DesiredSessionPhase::Open,
                    bound_node_id: preferred_floating_node.map(NodeId::new),
                    system_prompt: Some(req.persona_prompt.clone()),
                    model: Some(ModelRequestSpec {
                        name: model_name.clone(),
                        temperature: None,
                        max_output_tokens: None,
                        reasoning: reasoning_cfg,
                        built_in_tools: build_built_in_tools(web_search),
                    }),
                    extensions,
                    permissions,
                    extra_tmp_dirs,
                    tolerations: vec![],
                },
                initial_message: None,
            })
            .await?;

        let sess_id = SessionId::new(created_sess.session.metadata.id);
        let locked_until = if effective_lock_secs > 0 {
            Some(now + chrono::Duration::seconds(effective_lock_secs as i64))
        } else {
            None
        };
        let agent = RoomAgent {
            agent_id,
            room_id: updated_room_snapshot.room_id.clone(),
            agent_kind: AgentKind::Standard,
            scope_room_id: None,
            active_room_id: Some(updated_room_snapshot.room_id.clone()),
            room_lock_secs: req.room_lock_secs,
            room_locked_until: locked_until,
            pending_handoff_room_id: None,
            name: clean_name,
            role_title: req.role_title,
            avatar: if req.avatar.trim().is_empty() {
                "🤖".to_string()
            } else {
                req.avatar
            },
            persona_prompt: req.persona_prompt,
            model: model_name,
            reasoning_effort,
            reasoning_summary,
            web_search,
            prompt_hint,
            scheduling,
            root_session_id: sess_id.clone(),
            active_session_id: sess_id.clone(),
            session_chain: vec![SessionChainEntry {
                generation: 0,
                working_session_id: sess_id,
                compaction_session_id: None,
                tokens_before: None,
                room_id: Some(updated_room_snapshot.room_id.clone()),
                room_name: Some(updated_room_snapshot.name.clone()),
                transition_reason: Some("init".to_string()),
                created_at: now,
            }],
            last_delivered_seq: updated_room_snapshot.last_msg_seq,
            runtime_state: AgentRuntimeState::Idle,
            active_activation_id: None,
            agent_secret_token,
            created_by: created_by.to_string(),
            created_at: now,
        };

        let initial_synced = updated_room_snapshot.last_msg_seq == 0;
        let (inserted, updated_room) = self.store.insert_agent_in_room(
            agent,
            &updated_room_snapshot.room_id,
            initial_ctx_limit,
            Some(effective_lock_secs),
            initial_synced,
        )?;
        if self.is_agent_locked_at(&inserted, Utc::now()) {
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .insert(inserted.agent_id.clone());
        }
        self.emit_agent_updated_everywhere(&inserted);
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: updated_room.room_id.clone(),
            room: updated_room,
        });
        Ok(inserted)
    }

    pub async fn attach_existing_agent_to_room(
        &self,
        room_id: &str,
        req: AttachAgentToRoomRequest,
    ) -> anyhow::Result<RoomAgent> {
        let mgr = self.store.get_manager_settings()?;
        let limit = req
            .initial_context_limit
            .unwrap_or(mgr.default_agent_join_context_limit)
            .clamp(1, 200);
        let (attached, updated_room, _) =
            self.store
                .attach_existing_agent_to_room(room_id, &req.agent_id, limit)?;

        self.sync_agent_chatroom_context(&attached.agent_id).await;
        self.emit_agent_updated_everywhere(&attached);
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: updated_room.room_id.clone(),
            room: updated_room,
        });
        self.emit_flow_status(
            room_id,
            format!(
                "[➕ 邀请成员] 已将全局智能体 @{} ({}) 拉入本房间 (入群上下文窗口 {} 条)",
                attached.name, attached.role_title, limit
            ),
        );
        Ok(attached)
    }
}
