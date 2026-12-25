use super::*;

impl BrowserBridgeExtension {
    pub async fn handle_http(
        self: &Arc<Self>,
        method: Method,
        subpath: &str,
        query: &HashMap<String, String>,
        headers: &HeaderMap,
        principal: Option<&ChatPrincipal>,
        body: Bytes,
    ) -> Result<Response, (StatusCode, String)> {
        let sub = subpath.trim_start_matches('/');
        let parts: Vec<&str> = sub.split('/').filter(|s| !s.is_empty()).collect();

        match (method, parts.as_slice()) {
            (Method::GET, ["ui.js"]) => Ok((
                [(
                    header::CONTENT_TYPE,
                    "application/javascript; charset=utf-8",
                )],
                BROWSER_BRIDGE_UI_JS,
            )
                .into_response()),

            (Method::POST, ["pairing-codes"]) => {
                let p = principal.ok_or((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()))?;
                let req: CreatePairingCodeRequest = if body.is_empty() {
                    CreatePairingCodeRequest::default()
                } else {
                    serde_json::from_slice(&body)
                        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid json: {e}")))?
                };
                if let Some(ref rid) = req.room_id {
                    self.verify_room_access(Some(p), rid)?;
                }
                let code = generate_pairing_code();
                let code_norm = normalize_pairing_code(&code);
                let now_unix = Utc::now().timestamp();
                let ticket = PairingTicket {
                    user_id: p.user_id.clone(),
                    username: p.username.clone(),
                    display_name: p.display_name.clone(),
                    room_id: req.room_id.clone(),
                    expires_at_unix: now_unix + PAIRING_TTL_SECS,
                };
                {
                    let mut guard = self.pairing_codes.lock().unwrap();
                    guard.retain(|_, v| v.expires_at_unix > now_unix);
                    guard.insert(code_norm, ticket);
                }
                Ok(Json(json!({
                    "ok": true,
                    "code": code,
                    "expires_in_secs": PAIRING_TTL_SECS,
                    "room_id": req.room_id,
                    "ws_path": "/api/v1/ext/browser_bridge/client/ws",
                }))
                .into_response())
            }

            (Method::POST, ["client", "pair"]) => {
                let req: ClientPairRequest = serde_json::from_slice(&body)
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid json: {e}")))?;
                let code_norm = normalize_pairing_code(&req.code);
                if code_norm.is_empty() {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        "pairing code is required".to_string(),
                    ));
                }
                let now_unix = Utc::now().timestamp();
                let ticket = {
                    let mut guard = self.pairing_codes.lock().unwrap();
                    guard.retain(|_, v| v.expires_at_unix > now_unix);
                    guard.remove(&code_norm)
                }
                .ok_or((
                    StatusCode::UNAUTHORIZED,
                    "配对码无效或已过期，请在 Web UI 重新生成".to_string(),
                ))?;

                let browser_id = format!("brw_{}", Uuid::new_v4().simple());
                let device_token =
                    format!("rbt_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
                let token_hash = sha256_hex(&device_token);
                let now_str = Utc::now().to_rfc3339();
                let device_name = req
                    .device_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Chrome Browser")
                    .to_string();
                let driver_type = req
                    .driver_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("chrome_extension")
                    .to_string();

                let record = BrowserDeviceRecord {
                    browser_id: browser_id.clone(),
                    user_id: ticket.user_id.clone(),
                    device_name: device_name.clone(),
                    driver_type,
                    token_hash,
                    capabilities: req.capabilities.unwrap_or_else(|| json!({})),
                    created_at: now_str.clone(),
                    last_seen_at: now_str,
                };
                self.coordinator
                    .store
                    .insert_browser_device(&record)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

                if let Some(ref rid) = ticket.room_id {
                    if self
                        .coordinator
                        .store
                        .get_room(rid)
                        .ok()
                        .flatten()
                        .is_some()
                    {
                        let _ = self.coordinator.store.upsert_room_browser_binding(
                            rid,
                            &ticket.user_id,
                            &browser_id,
                            "active",
                            &[],
                        );
                        self.notify_room(rid, "device_paired");
                        self.coordinator.sync_room_browser_context(rid).await;
                    }
                }

                Ok(Json(json!({
                    "ok": true,
                    "browser_id": browser_id,
                    "device_token": device_token,
                    "device_name": device_name,
                    "user_id": ticket.user_id,
                    "username": ticket.username,
                    "display_name": ticket.display_name,
                    "room_id": ticket.room_id,
                }))
                .into_response())
            }

            (Method::GET, ["devices"]) => {
                let p = principal.ok_or((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()))?;
                let devices = self
                    .coordinator
                    .store
                    .list_user_browser_devices(&p.user_id)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                let views: Vec<Value> = devices
                    .into_iter()
                    .map(|d| self.hydrate_device_view(&d))
                    .collect();
                Ok(Json(json!({ "ok": true, "devices": views })).into_response())
            }

            (Method::DELETE, ["devices", browser_id]) => {
                let p = principal.ok_or((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()))?;
                let dev = self
                    .coordinator
                    .store
                    .get_browser_device(browser_id)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
                    .ok_or((
                        StatusCode::NOT_FOUND,
                        "browser device not found".to_string(),
                    ))?;
                if dev.user_id != p.user_id && !p.is_admin {
                    return Err((
                        StatusCode::FORBIDDEN,
                        "Forbidden: 无权删除其他用户的浏览器设备".to_string(),
                    ));
                }
                let affected_rooms = self
                    .coordinator
                    .store
                    .delete_browser_device(browser_id)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                if let Some(prev) = self.connected.lock().unwrap().remove(*browser_id) {
                    drop(prev.tx);
                }
                for rid in &affected_rooms {
                    self.notify_room(rid, "device_deleted");
                    self.coordinator.sync_room_browser_context(rid).await;
                }
                Ok(Json(json!({ "ok": true, "deleted": browser_id })).into_response())
            }

            (Method::GET, ["rooms", room_id, "state"]) => {
                let p = self.verify_room_access(principal, room_id)?;
                let state = self.build_room_state_json(&p, room_id)?;
                Ok(Json(state).into_response())
            }

            (Method::GET, ["rooms", room_id, "events"]) => {
                let _p = self.verify_room_access(principal, room_id)?;
                let mut rx = self.room_sender(room_id).subscribe();
                let (out_tx, out_rx) = mpsc::unbounded_channel::<Result<SseEvent, Infallible>>();
                let rid = room_id.to_string();
                tokio::spawn(async move {
                    if out_tx
                        .send(Ok(SseEvent::default()
                            .event("ready")
                            .data(json!({ "room_id": rid }).to_string())))
                        .is_err()
                    {
                        return;
                    }
                    loop {
                        match rx.recv().await {
                            Ok(payload) => {
                                if out_tx
                                    .send(Ok(SseEvent::default()
                                        .event("state_changed")
                                        .data(payload)))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                if out_tx
                                    .send(Ok(SseEvent::default().event("state_changed").data("{}")))
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                });
                let stream = futures::stream::unfold(out_rx, |mut r| async move {
                    r.recv().await.map(|item| (item, r))
                });
                Ok(Sse::new(stream)
                    .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
                    .into_response())
            }

            (Method::PUT, ["rooms", room_id, "binding"]) => {
                let p = self.verify_room_access(principal, room_id)?;
                let req: UpsertRoomBindingRequest = serde_json::from_slice(&body)
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid json: {e}")))?;
                let dev = self
                    .coordinator
                    .store
                    .get_browser_device(&req.browser_id)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
                    .ok_or((
                        StatusCode::NOT_FOUND,
                        format!("browser device '{}' not found", req.browser_id),
                    ))?;
                if dev.user_id != p.user_id {
                    return Err((
                        StatusCode::FORBIDDEN,
                        "Forbidden: 只能将您自己的浏览器设备挂载到房间".to_string(),
                    ));
                }
                let mode = match req.mode.as_deref().unwrap_or("active").trim() {
                    "active" => "active",
                    "paused" => "paused",
                    other => {
                        return Err((
                            StatusCode::BAD_REQUEST,
                            format!("invalid mode '{other}', expected 'active' or 'paused'"),
                        ))
                    }
                };
                let allowed_agent_ids = req.allowed_agent_ids.unwrap_or_default();
                self.coordinator
                    .store
                    .upsert_room_browser_binding(
                        room_id,
                        &p.user_id,
                        &req.browser_id,
                        mode,
                        &allowed_agent_ids,
                    )
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                self.notify_room(room_id, "binding_updated");
                self.coordinator.sync_room_browser_context(room_id).await;
                let state = self.build_room_state_json(&p, room_id)?;
                Ok(Json(state).into_response())
            }

            (Method::DELETE, ["rooms", room_id, "binding"]) => {
                let p = self.verify_room_access(principal, room_id)?;
                let owner_uid = if p.is_admin {
                    query
                        .get("owner_user_id")
                        .map(String::as_str)
                        .unwrap_or(&p.user_id)
                } else {
                    &p.user_id
                };
                self.coordinator
                    .store
                    .delete_room_browser_binding(room_id, owner_uid)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                self.notify_room(room_id, "binding_deleted");
                self.coordinator.sync_room_browser_context(room_id).await;
                let state = self.build_room_state_json(&p, room_id)?;
                Ok(Json(state).into_response())
            }

            (Method::POST, ["agent", "exec"]) => {
                let bearer = extract_bearer_token(headers).ok_or((
                    StatusCode::UNAUTHORIZED,
                    "Missing agent Authorization Bearer token".to_string(),
                ))?;
                let req: AgentBrowserExecRequest = serde_json::from_slice(&body)
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid json: {e}")))?;
                self.handle_agent_exec(&bearer, req).await
            }

            _ => Err((
                StatusCode::NOT_FOUND,
                format!("browser_bridge endpoint '/{sub}' not found"),
            )),
        }
    }
}
