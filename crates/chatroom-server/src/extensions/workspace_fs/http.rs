use super::*;

impl WorkspaceFsExtension {
    pub async fn handle_http(
        &self,
        method: Method,
        subpath: &str,
        query: &HashMap<String, String>,
        headers: &HeaderMap,
        principal: Option<&ChatPrincipal>,
        body: axum::body::Body,
    ) -> Result<Response, (StatusCode, String)> {
        let path = subpath.trim_start_matches('/');
        if method == Method::GET && path == "ui.js" {
            return Ok((
                [(
                    header::CONTENT_TYPE,
                    "application/javascript; charset=utf-8",
                )],
                WORKSPACE_FS_UI_JS,
            )
                .into_response());
        }

        // Internal Node -> Server raw binary stage upload endpoint: PUT/POST /internal-stage/{stage_id}
        if let Some(stage_id) = path.strip_prefix("internal-stage/") {
            let entry = self
                .staged_by_id
                .lock()
                .unwrap()
                .get(stage_id)
                .cloned()
                .ok_or_else(|| (StatusCode::NOT_FOUND, "stage_id not found".to_string()))?;

            let provided_tok = headers
                .get("x-upload-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if provided_tok != entry.upload_token {
                return Err((StatusCode::FORBIDDEN, "invalid upload token".to_string()));
            }

            if method == Method::POST {
                if query.get("failed").map(|s| s == "1").unwrap_or(false) {
                    *entry.phase.lock().unwrap() = StagePhase::Failed;
                    *entry.error.lock().unwrap() =
                        Some("节点分块上传文件到服务器缓存失败".to_string());
                    entry.notify.notify_waiters();
                    let _ = tokio::fs::remove_file(&entry.part_path).await;
                    return Ok(Json(json!({ "ok": false, "stage_id": stage_id })).into_response());
                }
                if query.get("complete").map(|s| s == "1").unwrap_or(false) {
                    if let Err(e) = tokio::fs::rename(&entry.part_path, &entry.bin_path).await {
                        *entry.phase.lock().unwrap() = StagePhase::Failed;
                        *entry.error.lock().unwrap() = Some(e.to_string());
                        entry.notify.notify_waiters();
                        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                    }
                    let new_exp = (Utc::now().timestamp() + STAGE_TTL_SECS) as u64;
                    entry.expires_at_unix.store(new_exp, Ordering::Relaxed);
                    *entry.phase.lock().unwrap() = StagePhase::Ready;
                    entry.notify.notify_waiters();
                    return Ok(Json(json!({ "ok": true, "stage_id": stage_id })).into_response());
                }
            }

            if method == Method::PUT {
                let offset_opt = query.get("offset").and_then(|s| s.parse::<u64>().ok());
                let mut file = match tokio::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .open(&entry.part_path)
                    .await
                {
                    Ok(f) => f,
                    Err(e) => {
                        *entry.phase.lock().unwrap() = StagePhase::Failed;
                        *entry.error.lock().unwrap() = Some(e.to_string());
                        entry.notify.notify_waiters();
                        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                    }
                };

                if let Some(off) = offset_opt {
                    if let Err(e) = file.seek(std::io::SeekFrom::Start(off)).await {
                        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                    }
                }

                let mut stream = body.into_data_stream();
                while let Some(chunk_res) = stream.next().await {
                    match chunk_res {
                        Ok(chunk) => {
                            if let Err(e) = file.write_all(&chunk).await {
                                return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                            }
                            entry
                                .uploaded_bytes
                                .fetch_add(chunk.len() as u64, Ordering::Relaxed);
                        }
                        Err(e) => {
                            return Err((StatusCode::BAD_REQUEST, e.to_string()));
                        }
                    }
                }

                let _ = file.flush().await;
                drop(file);

                // Single-shot PUT (without ?offset=...) finalizes immediately
                if offset_opt.is_none() {
                    if let Err(e) = tokio::fs::rename(&entry.part_path, &entry.bin_path).await {
                        *entry.phase.lock().unwrap() = StagePhase::Failed;
                        *entry.error.lock().unwrap() = Some(e.to_string());
                        entry.notify.notify_waiters();
                        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                    }
                    let new_exp = (Utc::now().timestamp() + STAGE_TTL_SECS) as u64;
                    entry.expires_at_unix.store(new_exp, Ordering::Relaxed);
                    *entry.phase.lock().unwrap() = StagePhase::Ready;
                    entry.notify.notify_waiters();
                }

                return Ok(Json(json!({ "ok": true, "stage_id": stage_id })).into_response());
            }
        }

        // Internal Server -> Node raw binary distribution endpoint: GET/POST /internal-distribute/{dist_id}
        if let Some(dist_id) = path.strip_prefix("internal-distribute/") {
            let entry = self
                .distributing_by_id
                .lock()
                .unwrap()
                .get(dist_id)
                .cloned()
                .ok_or_else(|| (StatusCode::NOT_FOUND, "dist_id not found".to_string()))?;

            let provided_tok = headers
                .get("x-distribute-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if provided_tok != entry.distribute_token {
                return Err((
                    StatusCode::FORBIDDEN,
                    "invalid distribute token".to_string(),
                ));
            }

            if method == Method::POST {
                if query.get("failed").map(|s| s == "1").unwrap_or(false) {
                    let bytes = axum::body::to_bytes(body, 64 * 1024)
                        .await
                        .unwrap_or_default();
                    let err_msg = String::from_utf8_lossy(&bytes).trim().to_string();
                    let err_msg = if err_msg.is_empty() {
                        "节点拉取缓存文件失败".to_string()
                    } else {
                        err_msg
                    };
                    *entry.phase.lock().unwrap() = DistributePhase::Failed;
                    *entry.error.lock().unwrap() = Some(err_msg);
                    entry.notify.notify_waiters();
                    return Ok(Json(json!({ "ok": false, "dist_id": dist_id })).into_response());
                }
                if query.get("complete").map(|s| s == "1").unwrap_or(false) {
                    entry
                        .distributed_bytes
                        .store(entry.total_bytes, Ordering::Relaxed);
                    entry
                        .completed_at_unix
                        .store(Utc::now().timestamp() as u64, Ordering::Relaxed);
                    *entry.phase.lock().unwrap() = DistributePhase::Completed;
                    *entry.error.lock().unwrap() = None;
                    entry.notify.notify_waiters();
                    return Ok(Json(json!({ "ok": true, "dist_id": dist_id })).into_response());
                }
            }

            if method == Method::GET {
                let file = tokio::fs::File::open(&entry.staged_path)
                    .await
                    .map_err(|e| (StatusCode::NOT_FOUND, format!("staged file missing: {e}")))?;
                entry.distributed_bytes.store(0, Ordering::Relaxed);
                *entry.phase.lock().unwrap() = DistributePhase::Distributing;
                let entry_for_stream = entry.clone();

                let stream =
                    futures::stream::unfold((file, entry_for_stream), |(mut f, ent)| async move {
                        let mut buf = vec![0u8; 128 * 1024];
                        match f.read(&mut buf).await {
                            Ok(0) => None,
                            Ok(n) => {
                                buf.truncate(n);
                                ent.distributed_bytes.fetch_add(n as u64, Ordering::Relaxed);
                                Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), (f, ent)))
                            }
                            Err(e) => Some((Err(e), (f, ent))),
                        }
                    });

                return Ok((
                    [
                        (header::CONTENT_TYPE, entry.mime_type.clone()),
                        (header::CONTENT_LENGTH, entry.total_bytes.to_string()),
                    ],
                    axum::body::Body::from_stream(stream),
                )
                    .into_response());
            }
        }

        let Some(p) = principal else {
            return Err((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()));
        };

        let Some(rest) = path.strip_prefix("rooms/") else {
            return Err((
                StatusCode::NOT_FOUND,
                format!("unknown workspace_fs path: /{path}"),
            ));
        };
        let Some((room_id, action)) = rest.split_once('/') else {
            return Err((
                StatusCode::NOT_FOUND,
                format!("invalid workspace_fs room path: /{path}"),
            ));
        };

        let (node_id, workspace_path) = self.resolve_room_node_and_workspace(room_id, p).await?;
        let room_tmp_dir = RoomCoordinator::room_tmp_dir(room_id);
        let zone_str = if workspace_path.is_none() {
            "tmp"
        } else {
            match query.get("zone").map(|s| s.as_str()) {
                Some("tmp") => "tmp",
                _ => "workspace",
            }
        };
        let tmp_dir_for_zone = if zone_str == "tmp" {
            Some(room_tmp_dir.clone())
        } else {
            None
        };
        let rel_path = query.get("path").cloned().unwrap_or_default();

        match (method, action) {
            (Method::GET, "list") => {
                self.purge_expired();
                let mut val = self
                    .call_node_fs_extension(
                        &node_id,
                        zone_str,
                        workspace_path,
                        tmp_dir_for_zone,
                        json!({
                            "op": "list_dir",
                            "rel_path": rel_path,
                        }),
                    )
                    .await
                    .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;

                let now_unix = Utc::now().timestamp();
                let mut staged_files = HashMap::new();
                {
                    let kmap = self.staged_by_key.lock().unwrap();
                    for entry in kmap.values() {
                        if entry.node_id == node_id.as_str() && entry.zone_str == zone_str {
                            let dto = entry.to_dto(now_unix);
                            if dto.phase == StagePhase::Uploading
                                || (dto.phase == StagePhase::Ready && entry.bin_path.is_file())
                            {
                                staged_files.insert(entry.rel_path.clone(), dto);
                            }
                        }
                    }
                }

                let distributing_files = self.list_room_distributing(room_id, false);
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "staged_files".to_string(),
                        serde_json::to_value(staged_files).unwrap_or_else(|_| json!({})),
                    );
                    obj.insert(
                        "distributing_files".to_string(),
                        serde_json::to_value(distributing_files).unwrap_or_else(|_| json!([])),
                    );
                }
                Ok(Json(val).into_response())
            }
            (Method::GET, "distribute-status") => {
                let distributing_files = self.list_room_distributing(room_id, true);
                Ok(Json(json!({
                    "ok": true,
                    "distributing_files": distributing_files,
                }))
                .into_response())
            }
            (Method::POST, "distribute-retry") => {
                let dist_id = query.get("dist_id").cloned().unwrap_or_default();
                let entry = self
                    .distributing_by_id
                    .lock()
                    .unwrap()
                    .get(&dist_id)
                    .cloned()
                    .ok_or_else(|| (StatusCode::NOT_FOUND, "分发任务不存在或已过期".to_string()))?;
                self.trigger_node_download(&entry)
                    .await
                    .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
                Ok(Json(entry.to_dto()).into_response())
            }
            (Method::POST, "stage") => {
                let entry = self
                    .start_or_get_stage(
                        &node_id,
                        zone_str,
                        workspace_path,
                        tmp_dir_for_zone,
                        &rel_path,
                    )
                    .await?;
                let dto = entry.to_dto(Utc::now().timestamp());
                Ok(Json(dto).into_response())
            }
            (Method::GET, "stage-status") => {
                self.purge_expired();
                let now_unix = Utc::now().timestamp();
                if let Some(stage_id) = query.get("stage_id") {
                    if let Some(entry) = self.staged_by_id.lock().unwrap().get(stage_id).cloned() {
                        return Ok(Json(entry.to_dto(now_unix)).into_response());
                    }
                }
                if let Some(entry) = self.find_valid_staged(&node_id, zone_str, &rel_path) {
                    return Ok(Json(entry.to_dto(now_unix)).into_response());
                }
                Err((StatusCode::NOT_FOUND, "预载任务不存在或已过期".to_string()))
            }
            (Method::GET, "read") => {
                let fs_resp = self
                    .call_node_fs_extension(
                        &node_id,
                        zone_str,
                        workspace_path,
                        tmp_dir_for_zone,
                        json!({
                            "op": "read_file",
                            "rel_path": rel_path,
                            "max_bytes": 512 * 1024,
                        }),
                    )
                    .await
                    .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
                Ok(Json(fs_resp).into_response())
            }
            (Method::GET, "raw") => {
                let filename = rel_path
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("file")
                    .replace('"', "");
                let is_download = query.get("download").map(|s| s == "1").unwrap_or(false);
                let disposition = if is_download {
                    format!("attachment; filename=\"{filename}\"")
                } else {
                    format!("inline; filename=\"{filename}\"")
                };

                // All file downloads/previews stage directly to ragents-chat Server disk over HTTP
                let entry = self
                    .start_or_get_stage(
                        &node_id,
                        zone_str,
                        workspace_path,
                        tmp_dir_for_zone,
                        &rel_path,
                    )
                    .await?;
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
                loop {
                    let phase = entry.phase.lock().unwrap().clone();
                    match phase {
                        StagePhase::Ready => {
                            let staged_mime = entry.mime_type.lock().unwrap().clone();
                            return Self::stream_local_file_response(
                                entry.bin_path.clone(),
                                staged_mime,
                                disposition,
                            )
                            .await;
                        }
                        StagePhase::Failed => {
                            let err = entry
                                .error
                                .lock()
                                .unwrap()
                                .clone()
                                .unwrap_or_else(|| "文件预载到服务器失败".to_string());
                            return Err((StatusCode::BAD_GATEWAY, err));
                        }
                        StagePhase::Uploading => {
                            if tokio::time::Instant::now() >= deadline {
                                return Err((
                                    StatusCode::GATEWAY_TIMEOUT,
                                    "大文件预载上传超时，请先在文件面板点击「☁️ 预载下载」"
                                        .to_string(),
                                ));
                            }
                            let _ = tokio::time::timeout(
                                std::time::Duration::from_millis(300),
                                entry.notify.notified(),
                            )
                            .await;
                        }
                    }
                }
            }
            (Method::PUT, "upload-raw") => {
                let filename = query
                    .get("filename")
                    .cloned()
                    .unwrap_or_else(|| "upload.bin".to_string());
                let sub_dir = query.get("sub_dir").map(|s| s.as_str());
                let dedupe = query.get("dedupe").map(|s| s == "1").unwrap_or(false);

                let stage_id = format!("stg_{}", Uuid::now_v7().simple());
                let part_path = self.stage_dir.join(format!("{stage_id}.part"));
                let bin_path = self.stage_dir.join(format!("{stage_id}.bin"));

                let mut file = tokio::fs::File::create(&part_path)
                    .await
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                let mut stream = body.into_data_stream();
                let mut total_bytes = 0u64;
                while let Some(chunk_res) = stream.next().await {
                    match chunk_res {
                        Ok(chunk) => {
                            if let Err(e) = file.write_all(&chunk).await {
                                let _ = tokio::fs::remove_file(&part_path).await;
                                return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                            }
                            total_bytes += chunk.len() as u64;
                        }
                        Err(e) => {
                            let _ = tokio::fs::remove_file(&part_path).await;
                            return Err((StatusCode::BAD_REQUEST, e.to_string()));
                        }
                    }
                }
                let _ = file.flush().await;
                drop(file);

                tokio::fs::rename(&part_path, &bin_path)
                    .await
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

                self.finalize_server_staged_upload(
                    room_id,
                    &node_id,
                    workspace_path,
                    room_tmp_dir,
                    &filename,
                    sub_dir,
                    dedupe,
                    stage_id,
                    bin_path,
                    part_path,
                    total_bytes,
                )
                .await
            }
            _ => Err((
                StatusCode::NOT_FOUND,
                format!("unknown workspace_fs room action: /{action}"),
            )),
        }
    }
}
