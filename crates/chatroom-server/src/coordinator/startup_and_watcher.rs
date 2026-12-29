use super::*;

impl RoomCoordinator {
    pub fn emit_flow_status(&self, room_id: &str, status: impl Into<String>) {
        let status_str = status.into();
        {
            let mut guard = self
                .room_flow_logs
                .lock()
                .expect("room_flow_logs mutex poisoned");
            let q = guard.entry(room_id.to_string()).or_default();
            q.push_back(RoomFlowLogEntry {
                timestamp: Utc::now(),
                status: status_str.clone(),
            });
            while q.len() > 120 {
                q.pop_front();
            }
        }
        self.emit_room_event(ChatroomEvent::PeekRoundStatus {
            room_id: room_id.to_string(),
            status: status_str,
        });
    }

    pub fn get_room_flow_logs(&self, room_id: &str) -> Vec<RoomFlowLogEntry> {
        let guard = self
            .room_flow_logs
            .lock()
            .expect("room_flow_logs mutex poisoned");
        guard
            .get(room_id)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn subscribe_room_events(&self) -> broadcast::Receiver<ChatroomEvent> {
        self.room_event_tx.subscribe()
    }

    pub fn subscribe_inspector_events(&self) -> broadcast::Receiver<SessionEventEnvelope> {
        self.inspector_event_tx.subscribe()
    }

    pub fn emit_room_event(&self, event: ChatroomEvent) {
        if let ChatroomEvent::AgentActivity {
            ref agent_id,
            ref activity,
            ..
        } = event
        {
            let mut guard = self
                .last_agent_activity
                .lock()
                .expect("last_agent_activity mutex poisoned");
            if guard.get(agent_id).map(|s| s.as_str()) == Some(activity.as_str()) {
                return;
            }
            if activity.is_empty() {
                guard.remove(agent_id);
            } else {
                guard.insert(agent_id.clone(), activity.clone());
            }
        }
        let _ = self.room_event_tx.send(event);
    }

    pub fn room_tmp_dir(room_id: &str) -> String {
        format!("/tmp/ragents/rooms/{room_id}")
    }

    pub async fn sync_floating_room_node(
        &self,
        room_id: &str,
        target_node_id: &str,
        reason_banner: Option<String>,
    ) -> anyhow::Result<Room> {
        let room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
        if room.workspace_path.is_some() {
            anyhow::bail!("房间已绑定固定工作区目录，不支持浮动节点漂移");
        }
        let changed = room.node_id.as_deref() != Some(target_node_id);
        self.store
            .set_room_binding(room_id, Some(target_node_id), None)?;
        let updated_room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;

        let mut session_ids = Vec::new();
        if let Ok(agents) = self.store.list_room_agents(room_id) {
            for ag in agents {
                if ag.active_room_id.as_deref() == Some(room_id) {
                    session_ids.push(ag.active_session_id);
                }
            }
        }
        if let Ok(Some(mgr_ag)) = self.store.get_room_manager_agent(room_id) {
            session_ids.push(mgr_ag.active_session_id);
        }

        let target_nid = NodeId::new(target_node_id);
        let extra_tmp = vec![PathBuf::from(Self::room_tmp_dir(room_id))];
        for sid in session_ids {
            let _ = self
                .ragents_client
                .patch_session(
                    &sid,
                    PatchSessionRequest {
                        metadata: None,
                        mut_spec: Some(SessionMutSpecPatch {
                            bound_node_id: Some(Some(target_nid.clone())),
                            extra_tmp_dirs: Some(extra_tmp.clone()),
                            ..Default::default()
                        }),
                    },
                )
                .await;
        }

        if changed {
            if let Some(msg) = reason_banner {
                self.emit_flow_status(room_id, msg);
            }
            self.emit_room_event(ChatroomEvent::RoomUpdated {
                room_id: room_id.to_string(),
                room: updated_room.clone(),
            });
        }
        Ok(updated_room)
    }

    pub async fn sync_existing_rooms_on_startup(&self) {
        let Ok(rooms) = self.store.list_rooms() else {
            return;
        };
        let now = Utc::now();
        let mut detected_room_nodes: HashMap<String, String> = HashMap::new();

        // Sync each RoomManager against its own room, and each Standard agent ONLY against its `active_room_id`.
        for room in &rooms {
            if let Ok(Some(mgr)) = self.store.get_room_manager_agent(&room.room_id) {
                self.sync_single_session_on_startup(&mgr, room).await;
            }
        }

        if let Ok(all_standard) = self.store.list_all_standard_agents() {
            for ag in all_standard {
                let ag = self.reconcile_agent_runtime_and_processes(&ag).await;
                if self.is_agent_locked_at(&ag, now) {
                    self.known_locked_agents
                        .lock()
                        .expect("known_locked_agents mutex poisoned")
                        .insert(ag.agent_id.clone());
                }
                let Some(ref active_rid) = ag.active_room_id else {
                    continue;
                };
                if let Some(room) = rooms.iter().find(|r| &r.room_id == active_rid) {
                    if let Some(bn) = self.sync_single_session_on_startup(&ag, room).await {
                        if room.workspace_path.is_none() && room.node_id.is_none() {
                            detected_room_nodes
                                .entry(room.room_id.clone())
                                .or_insert(bn);
                        }
                    }
                }
            }
        }

        for room in rooms {
            if room.workspace_path.is_none() && room.node_id.is_none() {
                if let Some(bn) = detected_room_nodes.get(&room.room_id) {
                    let _ = self.sync_floating_room_node(&room.room_id, bn, None).await;
                }
            }
            if room.peek_enabled {
                self.schedule_room_peek_if_ready(&room.room_id);
            }
        }
    }

    pub(super) async fn sync_single_session_on_startup(
        &self,
        ag: &RoomAgent,
        room: &Room,
    ) -> Option<String> {
        let Ok(Some(sess)) = self.ragents_client.get_session(&ag.active_session_id).await else {
            return None;
        };
        let bound_node = sess
            .status
            .bound_node_id
            .as_ref()
            .map(|bn| bn.as_str().to_string());
        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let extra_tmp = vec![PathBuf::from(&room_tmp_dir)];
        let sess_hist_id = CanonicalExtensionId::parse("session_history").expect("valid id");
        let perms_id = CanonicalExtensionId::parse("permissions").expect("valid id");
        let chatroom_id = Self::chatroom_extension_id();
        let mut exts = sess.mut_spec.extensions.clone();
        let mut ext_changed = false;
        if !ag.is_manager() && !exts.iter().any(|e| e.id == sess_hist_id) {
            exts.push(SessionExtensionOverride {
                id: sess_hist_id,
                enabled: Some(true),
                config_patch: None,
            });
            ext_changed = true;
        }
        if !ag.is_manager() && !exts.iter().any(|e| e.id == perms_id) {
            exts.push(SessionExtensionOverride {
                id: perms_id,
                enabled: Some(true),
                config_patch: None,
            });
            ext_changed = true;
        }
        let desired_cfg = self.build_chatroom_extension_config(ag, room);
        let mut found_chatroom = false;
        for ext in &mut exts {
            if ext.id == chatroom_id {
                found_chatroom = true;
                if ext.enabled != Some(true) {
                    ext.enabled = Some(true);
                    ext_changed = true;
                }
                if ext.config_patch.as_ref() != Some(&desired_cfg) {
                    ext.config_patch = Some(desired_cfg.clone());
                    ext_changed = true;
                }
            }
        }
        if !found_chatroom {
            exts.push(SessionExtensionOverride {
                id: chatroom_id,
                enabled: Some(true),
                config_patch: Some(desired_cfg),
            });
            ext_changed = true;
        }
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let has_browser_ext = cluster_public
            .iter()
            .any(|e| e.id == Self::browser_extension_id());
        if !ag.is_manager()
            && has_browser_ext
            && self.apply_browser_extension_spec(
                &mut exts,
                &room.room_id,
                &ag.agent_id,
                &ag.name,
                &ag.agent_secret_token,
            )
        {
            ext_changed = true;
        }
        if sess.mut_spec.extra_tmp_dirs != extra_tmp || ext_changed {
            let _ = self
                .ragents_client
                .patch_session(
                    &ag.active_session_id,
                    PatchSessionRequest {
                        metadata: None,
                        mut_spec: Some(SessionMutSpecPatch {
                            extensions: if ext_changed { Some(exts) } else { None },
                            extra_tmp_dirs: Some(extra_tmp),
                            ..Default::default()
                        }),
                    },
                )
                .await;
        }
        bound_node
    }

    pub fn spawn_background_watcher(&self, cancel: CancellationToken) {
        let coord_init = self.clone();
        tokio::spawn(async move {
            coord_init.sync_existing_rooms_on_startup().await;
            if let Ok(all_agents) = coord_init.store.list_all_standard_agents() {
                coord_init.trigger_background_usage_hydration(all_agents);
            }
        });

        let coord_sched = self.clone();
        let cancel_sched = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {
                        coord_sched.poll_due_agent_schedules().await;
                        coord_sched.poll_free_agents_and_expirations().await;
                    }
                    _ = cancel_sched.cancelled() => return,
                }
            }
        });

        let coord = self.clone();
        tokio::spawn(async move {
            let mut after_rv = 0u64;
            loop {
                if cancel.is_cancelled() {
                    break;
                }
                match coord
                    .ragents_client
                    .watch_events_with_mode(None, after_rv, ContentFetchMode::View)
                    .await
                {
                    Ok(mut stream) => {
                        loop {
                            tokio::select! {
                                item = stream.next() => {
                                    match item {
                                        Some(Ok(env)) => {
                                            let rv = env.resource_version.value();
                                            if rv > after_rv {
                                                after_rv = rv;
                                            }
                                            // Skip historical events created before this `RoomCoordinator` process started
                                            // so restarting `ragents-chat` never replays old `ActivationFailed` / `ActivationInterrupted` events.
                                            if env.created_at < coord.started_at {
                                                continue;
                                            }
                                            let _ = coord.inspector_event_tx.send(env.clone());
                                            coord.handle_ragents_event(env).await;
                                        }
                                        Some(Err(_)) | None => break,
                                    }
                                }
                                _ = cancel.cancelled() => return,
                            }
                        }
                    }
                    Err(_) => {}
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(300)) => {}
                    _ = cancel.cancelled() => return,
                }
            }
        });
    }
}
