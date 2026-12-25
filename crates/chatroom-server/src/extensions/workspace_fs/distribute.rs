use super::*;

impl WorkspaceFsExtension {
    pub(super) async fn trigger_node_download(
        &self,
        entry: &Arc<DistributingFileEntry>,
    ) -> Result<(), String> {
        let download_url = format!(
            "{}/api/v1/ext/workspace_fs/internal-distribute/{}",
            self.coordinator.callback_base_url.trim_end_matches('/'),
            entry.dist_id
        );
        entry.distributed_bytes.store(0, Ordering::Relaxed);
        *entry.phase.lock().unwrap() = DistributePhase::Distributing;
        *entry.error.lock().unwrap() = None;

        let client = self.coordinator.ragents_client.clone();
        let entry_bg = entry.clone();
        tokio::spawn(async move {
            let primary_root = entry_bg.room_tmp_dir.clone();
            let res = client
                .node_extension_call(
                    &entry_bg.node_id,
                    &NodeExtensionCallRequest {
                        extension: "chatroom:chatroom".to_string(),
                        config: json!({
                            "primary_root": primary_root,
                            "preopen_dirs": [primary_root],
                            "create_preopen_dirs": true,
                        }),
                        payload: json!({
                            "op": "download_from_http",
                            "zone": "tmp",
                            "workspace_path": entry_bg.workspace_path,
                            "tmp_dir": entry_bg.room_tmp_dir,
                            "rel_path": entry_bg.rel_path,
                            "download_url": download_url,
                            "download_token": entry_bg.distribute_token,
                            "expected_size": entry_bg.total_bytes,
                        }),
                    },
                )
                .await;
            match res {
                Ok(r)
                    if r.ok
                        && r.output
                            .get("ok")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false) =>
                {
                    entry_bg
                        .distributed_bytes
                        .store(entry_bg.total_bytes, Ordering::Relaxed);
                    entry_bg
                        .completed_at_unix
                        .store(Utc::now().timestamp() as u64, Ordering::Relaxed);
                    *entry_bg.phase.lock().unwrap() = DistributePhase::Completed;
                    *entry_bg.error.lock().unwrap() = None;
                    entry_bg.notify.notify_waiters();
                }
                Ok(r) => {
                    let err = r
                        .error
                        .or_else(|| {
                            r.output
                                .get("error")
                                .and_then(|v| v.as_str())
                                .map(String::from)
                        })
                        .unwrap_or_else(|| "节点拉取分发文件失败".to_string());
                    *entry_bg.phase.lock().unwrap() = DistributePhase::Failed;
                    *entry_bg.error.lock().unwrap() = Some(err);
                    entry_bg.notify.notify_waiters();
                }
                Err(e) => {
                    *entry_bg.phase.lock().unwrap() = DistributePhase::Failed;
                    *entry_bg.error.lock().unwrap() = Some(e.to_string());
                    entry_bg.notify.notify_waiters();
                }
            }
        });

        Ok(())
    }

    pub(super) async fn finalize_server_staged_upload(
        &self,
        room_id: &str,
        node_id: &NodeId,
        workspace_path: Option<String>,
        room_tmp_dir: String,
        raw_filename: &str,
        raw_sub_dir: Option<&str>,
        dedupe: bool,
        stage_id: String,
        bin_path: PathBuf,
        part_path: PathBuf,
        total_bytes: u64,
    ) -> Result<Response, (StatusCode, String)> {
        let clean_name: String = raw_filename
            .trim()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("upload.bin")
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let clean_name = if clean_name.is_empty() || clean_name == "." || clean_name == ".." {
            "upload.bin".to_string()
        } else {
            clean_name
        };

        let final_name = if dedupe {
            let short_id = &Uuid::now_v7().simple().to_string()[24..];
            if let Some((stem, ext)) = clean_name.rsplit_once('.') {
                format!("{stem}_{short_id}.{ext}")
            } else {
                format!("{clean_name}_{short_id}")
            }
        } else {
            clean_name
        };

        let sub_dir = raw_sub_dir
            .map(|s| s.trim().trim_matches('/'))
            .filter(|s| !s.is_empty())
            .unwrap_or("uploads");
        let target_rel_path = format!("{sub_dir}/{final_name}");
        let agent_path = format!("{}/{target_rel_path}", room_tmp_dir.trim_end_matches('/'));
        let mime = infer_mime_type_from_name(&final_name);
        let is_image = mime.starts_with("image/");
        let expires_at = (Utc::now().timestamp() + STAGE_TTL_SECS) as u64;

        // 1. Register in staged_by_id & staged_by_key as Ready immediately so /raw serves from local disk
        let (cache_key, zone_str) = Self::make_cache_key(node_id, "tmp", &target_rel_path);
        let staged_entry = Arc::new(StagedFileEntry {
            stage_id: stage_id.clone(),
            cache_key: cache_key.clone(),
            node_id: node_id.as_str().to_string(),
            zone_str,
            rel_path: target_rel_path.clone(),
            mime_type: Mutex::new(mime.clone()),
            total_bytes: AtomicU64::new(total_bytes),
            uploaded_bytes: AtomicU64::new(total_bytes),
            phase: Mutex::new(StagePhase::Ready),
            error: Mutex::new(None),
            upload_token: String::new(),
            part_path,
            bin_path: bin_path.clone(),
            expires_at_unix: AtomicU64::new(expires_at),
            notify: Notify::new(),
        });
        {
            self.staged_by_id
                .lock()
                .unwrap()
                .insert(stage_id, staged_entry.clone());
            self.staged_by_key
                .lock()
                .unwrap()
                .insert(cache_key, staged_entry);
        }

        // 2. Register in distributing_by_id and trigger background distribution to the node
        let dist_id = format!("dst_{}", Uuid::now_v7().simple());
        let distribute_token = format!(
            "dsttok_{}{}",
            Uuid::now_v7().simple(),
            Uuid::new_v4().simple()
        );
        let dist_entry = Arc::new(DistributingFileEntry {
            dist_id: dist_id.clone(),
            room_id: room_id.to_string(),
            node_id: node_id.clone(),
            workspace_path,
            room_tmp_dir,
            rel_path: target_rel_path.clone(),
            filename: final_name.clone(),
            agent_path: agent_path.clone(),
            mime_type: mime.clone(),
            total_bytes,
            distributed_bytes: AtomicU64::new(0),
            phase: Mutex::new(DistributePhase::Distributing),
            error: Mutex::new(None),
            distribute_token,
            staged_path: bin_path,
            completed_at_unix: AtomicU64::new(0),
            expires_at_unix: AtomicU64::new(expires_at),
            notify: Notify::new(),
        });
        {
            self.distributing_by_id
                .lock()
                .unwrap()
                .insert(dist_id.clone(), dist_entry.clone());
        }

        if let Err(err) = self.trigger_node_download(&dist_entry).await {
            *dist_entry.phase.lock().unwrap() = DistributePhase::Failed;
            *dist_entry.error.lock().unwrap() = Some(err);
        } else if total_bytes <= DIRECT_READ_THRESHOLD_BYTES as u64 {
            // For small files (<= 2MB, e.g. composer image pastes), wait up to 2.5s so they land on node before send
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(2500),
                dist_entry.notify.notified(),
            )
            .await;
        }

        let dto = dist_entry.to_dto();
        let raw_url = format!(
            "/api/v1/ext/workspace_fs/rooms/{room_id}/raw?zone=tmp&path={}",
            target_rel_path
        );

        Ok(Json(json!({
            "ok": true,
            "dist_id": dist_id,
            "distribute_phase": dto.phase,
            "distributed_bytes": dto.distributed_bytes,
            "filename": final_name,
            "rel_path": target_rel_path,
            "agent_path": agent_path,
            "raw_url": raw_url,
            "size": total_bytes,
            "mime_type": mime,
            "is_image": is_image,
        }))
        .into_response())
    }

    pub fn ui_contributions(&self) -> Vec<UiContribution> {
        vec![
            UiContribution {
                plugin_id: "workspace_fs".to_string(),
                id: "workspace_fs.panel".to_string(),
                slot: "room.right_column".to_string(),
                title: "文件".to_string(),
                icon: "FolderOpen".to_string(),
                require_admin: false,
                entry_url: "/api/v1/ext/workspace_fs/ui.js".to_string(),
            },
            UiContribution {
                plugin_id: "workspace_fs".to_string(),
                id: "workspace_fs.composer_image".to_string(),
                slot: "composer.toolbar".to_string(),
                title: "图片/文件".to_string(),
                icon: "ImagePlus".to_string(),
                require_admin: false,
                entry_url: "/api/v1/ext/workspace_fs/ui.js".to_string(),
            },
        ]
    }

    pub(super) async fn resolve_room_node_and_workspace(
        &self,
        room_id: &str,
        principal: &ChatPrincipal,
    ) -> Result<(NodeId, Option<String>), (StatusCode, String)> {
        let room = self
            .coordinator
            .store
            .get_room(room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("房间 {room_id} 不存在")))?;

        let agents = self
            .coordinator
            .store
            .list_room_agents(room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        if !principal.can_access_room(&room, &agents) {
            return Err((
                StatusCode::FORBIDDEN,
                "当前用户无权访问该聊天室绑定的节点或工作区目录".to_string(),
            ));
        }

        let active_here: Vec<&crate::types::RoomAgent> = agents
            .iter()
            .filter(|a| a.active_room_id.as_deref() == Some(room_id))
            .collect();

        let pinned_pair = active_here.iter().find_map(|a| match &a.scheduling {
            SchedulingMode::Pinned {
                node_id,
                workspace_path,
            } => Some((
                node_id.clone(),
                workspace_path.to_str().map(|s| s.to_string()),
            )),
            _ => None,
        });

        let eff_ws = room
            .workspace_path
            .clone()
            .or_else(|| pinned_pair.as_ref().and_then(|(_, w)| w.clone()));

        if let Some(nid_str) = room
            .node_id
            .clone()
            .or_else(|| pinned_pair.map(|(n, _)| n.to_string()))
        {
            return Ok((NodeId::new(nid_str), eff_ws));
        }

        // Floating room: check if an agent active in this room already has a bound node,
        // otherwise pick the first Ready node in the cluster and solidify the binding.
        if let Some(first_ag) = active_here.first() {
            if let Ok(Some(sess)) = self
                .coordinator
                .ragents_client
                .get_session(&first_ag.active_session_id)
                .await
            {
                if let Some(bound_nid) = sess.status.bound_node_id {
                    let _ = self
                        .coordinator
                        .sync_floating_room_node(room_id, bound_nid.as_str(), None)
                        .await;
                    return Ok((bound_nid, eff_ws));
                }
            }
        }

        let nodes = self
            .coordinator
            .ragents_client
            .list_nodes()
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
        let chosen = nodes
            .into_iter()
            .find(|n| {
                n.status.phase == NodePhase::Ready
                    && principal.can_access_node(Some(n.metadata.id.as_str()))
            })
            .ok_or_else(|| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "当前无在线且有权限访问的节点".to_string(),
                )
            })?;

        let chosen_nid = NodeId::new(chosen.metadata.id);
        let _ = self
            .coordinator
            .sync_floating_room_node(room_id, chosen_nid.as_str(), None)
            .await;

        Ok((chosen_nid, eff_ws))
    }
}
