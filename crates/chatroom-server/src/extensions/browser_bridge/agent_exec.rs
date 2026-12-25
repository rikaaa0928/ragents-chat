use super::*;

impl BrowserBridgeExtension {
    pub(super) async fn handle_agent_exec(
        &self,
        bearer_token: &str,
        req: AgentBrowserExecRequest,
    ) -> Result<Response, (StatusCode, String)> {
        let agent = self
            .coordinator
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or((
                StatusCode::NOT_FOUND,
                format!("agent '{}' not found", req.agent_id),
            ))?;

        if !constant_time_eq(bearer_token, &agent.agent_secret_token) {
            return Err((
                StatusCode::UNAUTHORIZED,
                "Invalid agent_secret_token".to_string(),
            ));
        }

        let agent_room = if agent.is_manager() {
            agent.scope_room_id.as_deref()
        } else {
            agent.active_room_id.as_deref()
        };
        if agent_room != Some(req.room_id.as_str()) {
            return Err((
                StatusCode::FORBIDDEN,
                format!(
                    "agent '{}' is not active in room '{}'",
                    req.agent_id, req.room_id
                ),
            ));
        }

        let bindings = self
            .coordinator
            .store
            .list_room_browser_bindings(&req.room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        if req.action == "status" {
            let hydrated: Vec<Value> = bindings
                .iter()
                .map(|b| self.hydrate_binding_view(b, None, &req.agent_id))
                .collect();
            return Ok(Json(json!({
                "ok": true,
                "room_id": req.room_id,
                "browsers": hydrated,
            }))
            .into_response());
        }

        let target_binding = self.resolve_target_binding(&bindings, &req)?;
        let client_snapshot = {
            let guard = self.connected.lock().unwrap();
            guard.get(&target_binding.browser_id).cloned()
        };
        let Some(client) = client_snapshot else {
            return Ok(Json(json!({
                "ok": false,
                "browser_id": target_binding.browser_id,
                "device_name": target_binding.device_name,
                "error": format!(
                    "浏览器 '{}' ({}) 当前离线。请提醒用户在 Chrome 中打开扩展并确认已连接。",
                    target_binding.device_name, target_binding.browser_id
                ),
            }))
            .into_response());
        };

        if client.paused {
            return Ok(Json(json!({
                "ok": false,
                "browser_id": target_binding.browser_id,
                "device_name": target_binding.device_name,
                "error": "BrowserPausedByUser: 用户已在 Chrome 扩展中暂停 AI 浏览器接管。",
            }))
            .into_response());
        }

        let cmd_id = format!("cmd_{}", Uuid::new_v4().simple());
        let timeout_ms = req
            .timeout_ms
            .unwrap_or(DEFAULT_CMD_TIMEOUT_MS)
            .clamp(1_000, MAX_CMD_TIMEOUT_MS);

        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending_cmds.lock().unwrap();
            pending.insert(
                cmd_id.clone(),
                PendingCommand {
                    browser_id: client.browser_id.clone(),
                    conn_id: client.conn_id,
                    tx,
                },
            );
        }

        let outbound = json!({
            "type": "exec_command",
            "cmd_id": cmd_id,
            "room_id": req.room_id,
            "agent_id": agent.agent_id,
            "agent_name": agent.name,
            "action": req.action,
            "params": req.params,
            "timeout_ms": timeout_ms,
        })
        .to_string();

        if client.tx.send(outbound).is_err() {
            self.pending_cmds.lock().unwrap().remove(&cmd_id);
            return Ok(Json(json!({
                "ok": false,
                "browser_id": target_binding.browser_id,
                "device_name": target_binding.device_name,
                "error": "Failed to dispatch command to browser WebSocket",
            }))
            .into_response());
        }

        let started = Instant::now();
        let reply = match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => BrowserCommandReply {
                ok: false,
                result: Value::Null,
                error: Some("Browser command channel closed unexpectedly".to_string()),
                target_url: None,
            },
            Err(_) => {
                self.pending_cmds.lock().unwrap().remove(&cmd_id);
                let _ = client.tx.send(
                    json!({
                        "type": "cancel_command",
                        "cmd_id": cmd_id,
                        "reason": "timeout",
                    })
                    .to_string(),
                );
                BrowserCommandReply {
                    ok: false,
                    result: Value::Null,
                    error: Some(format!(
                        "Browser command '{}' timed out after {timeout_ms}ms",
                        req.action
                    )),
                    target_url: None,
                }
            }
        };

        let duration_ms = started.elapsed().as_millis() as u64;
        let inferred_url = reply
            .target_url
            .clone()
            .or_else(|| {
                req.params
                    .get("url")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .or_else(|| {
                client
                    .active_tab
                    .as_ref()
                    .and_then(|t| t.get("url"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            });
        let summary = if reply.ok {
            format_audit_summary(&req.action, &req.params, &reply.result)
        } else {
            reply
                .error
                .clone()
                .unwrap_or_else(|| format!("{} failed", req.action))
        };

        let _ = self
            .coordinator
            .store
            .insert_browser_audit_log(&NewBrowserAuditLog {
                room_id: &req.room_id,
                browser_id: &target_binding.browser_id,
                owner_user_id: &target_binding.owner_user_id,
                agent_id: &agent.agent_id,
                agent_name: &agent.name,
                action: &req.action,
                target_url: inferred_url.as_deref(),
                summary: &summary,
                ok: reply.ok,
                duration_ms,
            });
        self.notify_room(&req.room_id, "audit_logged");

        Ok(Json(json!({
            "ok": reply.ok,
            "browser_id": target_binding.browser_id,
            "device_name": target_binding.device_name,
            "result": reply.result,
            "error": reply.error,
            "duration_ms": duration_ms,
        }))
        .into_response())
    }

    fn resolve_target_binding<'a>(
        &self,
        bindings: &'a [RoomBrowserBindingWithDevice],
        req: &AgentBrowserExecRequest,
    ) -> Result<&'a RoomBrowserBindingWithDevice, (StatusCode, String)> {
        let eligible: Vec<&RoomBrowserBindingWithDevice> = bindings
            .iter()
            .filter(|b| {
                b.mode == "active"
                    && (b.allowed_agent_ids.is_empty()
                        || b.allowed_agent_ids.iter().any(|id| id == &req.agent_id))
            })
            .collect();

        if let Some(ref wanted_id) = req
            .browser_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(found) = eligible
                .iter()
                .copied()
                .find(|b| b.browser_id == *wanted_id)
            {
                return Ok(found);
            }
            if let Some(found_any) = bindings.iter().find(|b| b.browser_id == *wanted_id) {
                return Err((
                    StatusCode::FORBIDDEN,
                    format!(
                        "浏览器 '{}' ({}) 当前处于暂停状态或未授权给本 Agent",
                        found_any.device_name, found_any.browser_id
                    ),
                ));
            }
            return Err((
                StatusCode::NOT_FOUND,
                format!(
                    "browser_id '{wanted_id}' is not bound to room '{}'",
                    req.room_id
                ),
            ));
        }

        if eligible.is_empty() {
            if bindings.is_empty() {
                return Err((
                    StatusCode::CONFLICT,
                    "当前房间尚未挂载任何用户浏览器。请提醒用户在右侧「🌐 浏览器」工作台挂载 Chrome 扩展。".to_string(),
                ));
            }
            return Err((
                StatusCode::CONFLICT,
                "当前房间挂载的浏览器处于暂停状态或未授权给本 Agent。".to_string(),
            ));
        }

        if eligible.len() == 1 {
            return Ok(eligible[0]);
        }

        let online_eligible: Vec<&RoomBrowserBindingWithDevice> = {
            let guard = self.connected.lock().unwrap();
            eligible
                .iter()
                .copied()
                .filter(|b| guard.get(&b.browser_id).is_some_and(|c| !c.paused))
                .collect()
        };

        if online_eligible.len() == 1 {
            return Ok(online_eligible[0]);
        }

        let choices: Vec<String> = eligible
            .iter()
            .map(|b| {
                format!(
                    "{} ({}, owner={})",
                    b.browser_id, b.device_name, b.owner_display_name
                )
            })
            .collect();
        Err((
            StatusCode::CONFLICT,
            format!(
                "当前房间有多个已挂载浏览器，请在参数中传入 `browser_id` 指定目标：[{}]",
                choices.join("; ")
            ),
        ))
    }

    pub(super) fn hydrate_device_view(&self, d: &BrowserDeviceRecord) -> Value {
        let live = self.connected.lock().unwrap().get(&d.browser_id).cloned();
        let bound_rooms = self
            .coordinator
            .store
            .list_rooms_bound_to_browser(&d.browser_id)
            .unwrap_or_default();
        json!({
            "browser_id": d.browser_id,
            "user_id": d.user_id,
            "device_name": live.as_ref().map(|c| c.device_name.as_str()).unwrap_or(&d.device_name),
            "driver_type": d.driver_type,
            "online": live.is_some(),
            "paused": live.as_ref().map(|c| c.paused).unwrap_or(false),
            "engine_mode": live.as_ref().map(|c| c.engine_mode.as_str()).unwrap_or("dom"),
            "active_tab": live.as_ref().and_then(|c| c.active_tab.clone()),
            "tabs_count": live.as_ref().map(|c| c.tabs.len()).unwrap_or(0),
            "bound_rooms": bound_rooms,
            "created_at": d.created_at,
            "last_seen_at": live.as_ref().map(|c| c.last_seen_at.as_str()).unwrap_or(&d.last_seen_at),
        })
    }

    pub(super) fn hydrate_binding_view(
        &self,
        b: &RoomBrowserBindingWithDevice,
        viewer_user_id: Option<&str>,
        agent_id_filter: &str,
    ) -> Value {
        let live = self.connected.lock().unwrap().get(&b.browser_id).cloned();
        let allowed_for_agent = agent_id_filter.is_empty()
            || b.allowed_agent_ids.is_empty()
            || b.allowed_agent_ids.iter().any(|id| id == agent_id_filter);
        json!({
            "room_id": b.room_id,
            "browser_id": b.browser_id,
            "owner_user_id": b.owner_user_id,
            "owner_username": b.owner_username,
            "owner_display_name": b.owner_display_name,
            "is_mine": viewer_user_id.is_some_and(|u| u == b.owner_user_id),
            "device_name": live.as_ref().map(|c| c.device_name.as_str()).unwrap_or(&b.device_name),
            "driver_type": b.driver_type,
            "mode": b.mode,
            "allowed_agent_ids": b.allowed_agent_ids,
            "allowed_for_agent": allowed_for_agent,
            "online": live.is_some(),
            "paused": live.as_ref().map(|c| c.paused).unwrap_or(false),
            "engine_mode": live.as_ref().map(|c| c.engine_mode.as_str()).unwrap_or("dom"),
            "active_tab": live.as_ref().and_then(|c| c.active_tab.clone()),
            "tabs": live.as_ref().map(|c| c.tabs.clone()).unwrap_or_default(),
            "tabs_count": live.as_ref().map(|c| c.tabs.len()).unwrap_or(0),
            "updated_at": b.updated_at,
        })
    }

    pub(super) fn build_room_state_json(
        &self,
        principal: &ChatPrincipal,
        room_id: &str,
    ) -> Result<Value, (StatusCode, String)> {
        let my_devices = self
            .coordinator
            .store
            .list_user_browser_devices(&principal.user_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let my_device_views: Vec<Value> = my_devices
            .iter()
            .map(|d| self.hydrate_device_view(d))
            .collect();

        let bindings = self
            .coordinator
            .store
            .list_room_browser_bindings(room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let binding_views: Vec<Value> = bindings
            .iter()
            .map(|b| self.hydrate_binding_view(b, Some(&principal.user_id), ""))
            .collect();

        let audit_logs: Vec<BrowserAuditLogRecord> = self
            .coordinator
            .store
            .list_room_browser_audit_logs(room_id, 40)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        Ok(json!({
            "ok": true,
            "room_id": room_id,
            "my_devices": my_device_views,
            "bindings": binding_views,
            "audit_logs": audit_logs,
        }))
    }
}
