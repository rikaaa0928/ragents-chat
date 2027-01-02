use super::*;

impl ChatroomStore {
    pub fn get_manager_settings(&self) -> Result<ManagerSettings, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let row = conn.query_row(
            "SELECT manager_model, manager_system_prompt, default_node_id, default_workspace_root,
                    default_agent_model, default_reasoning_effort, default_reasoning_summary,
                    default_web_search, default_prompt_hint, default_extensions_json,
                    idle_peek_debounce_ms, max_agent_relay_depth,
                    default_agent_room_lock_secs, default_non_peek_context_limit, default_room_page_size,
                    updated_at
             FROM manager_settings WHERE id = 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, i64>(7)? != 0,
                    r.get::<_, i64>(8)? != 0,
                    r.get::<_, String>(9)?,
                    r.get::<_, i64>(10)?,
                    r.get::<_, i64>(11)?,
                    r.get::<_, i64>(12)?,
                    r.get::<_, i64>(13)?,
                    r.get::<_, i64>(14)?,
                    r.get::<_, String>(15)?,
                ))
            },
        )?;

        Ok(ManagerSettings {
            manager_model: row.0,
            manager_system_prompt: row.1,
            default_node_id: row.2,
            default_workspace_root: row.3,
            default_agent_model: row.4,
            default_reasoning_effort: row.5,
            default_reasoning_summary: row.6,
            default_web_search: row.7,
            default_prompt_hint: row.8,
            default_extensions: serde_json::from_str(&row.9).unwrap_or_default(),
            idle_peek_debounce_ms: row.10 as u64,
            max_agent_relay_depth: row.11 as u32,
            default_agent_room_lock_secs: row.12.max(0) as u64,
            default_non_peek_context_limit: row.13.clamp(0, 200) as u32,
            default_room_page_size: row.14.clamp(10, 200) as u32,
            updated_at: parse_dt(&row.15),
        })
    }

    pub fn update_manager_settings(
        &self,
        patch: UpdateManagerSettingsRequest,
    ) -> Result<ManagerSettings, ChatStoreError> {
        let mut current = self.get_manager_settings()?;
        if let Some(m) = patch.manager_model {
            let trimmed = m.trim();
            if !trimmed.is_empty() {
                current.manager_model = trimmed.to_string();
            }
        }
        if let Some(p) = patch.manager_system_prompt {
            current.manager_system_prompt = p;
        }
        if let Some(n) = patch.default_node_id {
            current.default_node_id = n.filter(|s| !s.trim().is_empty());
        }
        if let Some(w) = patch.default_workspace_root {
            current.default_workspace_root = w.filter(|s| !s.trim().is_empty());
        }
        if let Some(am) = patch.default_agent_model {
            let trimmed = am.trim();
            if !trimmed.is_empty() {
                current.default_agent_model = trimmed.to_string();
            }
        }
        if let Some(eff) = patch.default_reasoning_effort {
            current.default_reasoning_effort = eff.filter(|s| !s.trim().is_empty());
        }
        if let Some(sum) = patch.default_reasoning_summary {
            current.default_reasoning_summary = sum.filter(|s| !s.trim().is_empty());
        }
        if let Some(ws) = patch.default_web_search {
            current.default_web_search = ws;
        }
        if let Some(ph) = patch.default_prompt_hint {
            current.default_prompt_hint = ph;
        }
        if let Some(exts) = patch.default_extensions {
            current.default_extensions = exts;
        }
        if let Some(ms) = patch.idle_peek_debounce_ms {
            current.idle_peek_debounce_ms = ms;
        }
        if let Some(depth) = patch.max_agent_relay_depth {
            current.max_agent_relay_depth = depth;
        }
        if let Some(lock_secs) = patch.default_agent_room_lock_secs {
            current.default_agent_room_lock_secs = lock_secs;
        }
        if let Some(ctx_limit) = patch.default_non_peek_context_limit {
            current.default_non_peek_context_limit = ctx_limit.min(200);
        }
        if let Some(page_size) = patch.default_room_page_size {
            current.default_room_page_size = page_size.clamp(10, 200);
        }
        current.updated_at = Utc::now();

        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE manager_settings SET
                manager_model = ?1,
                manager_system_prompt = ?2,
                default_node_id = ?3,
                default_workspace_root = ?4,
                default_agent_model = ?5,
                default_reasoning_effort = ?6,
                default_reasoning_summary = ?7,
                default_web_search = ?8,
                default_prompt_hint = ?9,
                default_extensions_json = ?10,
                idle_peek_debounce_ms = ?11,
                max_agent_relay_depth = ?12,
                default_agent_room_lock_secs = ?13,
                default_non_peek_context_limit = ?14,
                default_room_page_size = ?15,
                updated_at = ?16
             WHERE id = 1",
            params![
                &current.manager_model,
                &current.manager_system_prompt,
                &current.default_node_id,
                &current.default_workspace_root,
                &current.default_agent_model,
                &current.default_reasoning_effort,
                &current.default_reasoning_summary,
                i64::from(current.default_web_search),
                i64::from(current.default_prompt_hint),
                serde_json::to_string(&current.default_extensions)?,
                current.idle_peek_debounce_ms as i64,
                current.max_agent_relay_depth as i64,
                current.default_agent_room_lock_secs as i64,
                current.default_non_peek_context_limit as i64,
                current.default_room_page_size as i64,
                current.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(current)
    }

    /// Synchronizes built-in extension defaults on startup without overwriting persisted
    /// `manager_model` or `default_agent_model` configured via the Web UI.
    pub fn sync_startup_defaults(
        &self,
        fallback_model: &str,
        default_extensions: Vec<SessionExtensionOverride>,
    ) -> Result<ManagerSettings, ChatStoreError> {
        let current = self.get_manager_settings()?;
        let fallback = fallback_model.trim();
        let manager_model = if current.manager_model.trim().is_empty() && !fallback.is_empty() {
            Some(fallback.to_string())
        } else {
            None
        };
        let default_agent_model =
            if current.default_agent_model.trim().is_empty() && !fallback.is_empty() {
                Some(fallback.to_string())
            } else {
                None
            };
        self.update_manager_settings(UpdateManagerSettingsRequest {
            manager_model,
            manager_system_prompt: None,
            default_agent_model,
            default_reasoning_effort: None,
            default_reasoning_summary: None,
            default_web_search: None,
            default_prompt_hint: None,
            default_extensions: Some(default_extensions),
            default_node_id: None,
            default_workspace_root: None,
            idle_peek_debounce_ms: None,
            max_agent_relay_depth: None,
            default_agent_room_lock_secs: None,
            default_non_peek_context_limit: None,
            default_room_page_size: None,
        })
    }

    pub fn create_room(&self, name: &str, description: &str) -> Result<Room, ChatStoreError> {
        self.create_room_with_prompts(name, description, None)
    }

    pub fn create_room_with_prompts(
        &self,
        name: &str,
        description: &str,
        initial_prompts: Option<Vec<String>>,
    ) -> Result<Room, ChatStoreError> {
        let mgr = self.get_manager_settings()?;
        let room_id = format!("room_{}", Uuid::now_v7());
        let now = Utc::now();
        let prompts = normalize_room_prompts(initial_prompts.unwrap_or_default());
        validate_room_prompts(&prompts).map_err(ChatStoreError::InvalidInput)?;
        let has_initial_prompt = prompts.iter().any(|p| !p.is_empty());
        let prompts_version = if has_initial_prompt { 1 } else { 0 };
        let prompts_updated_at = if has_initial_prompt { Some(now) } else { None };
        let prompts_updated_by = if has_initial_prompt {
            Some("@Human".to_string())
        } else {
            None
        };
        let room = Room {
            room_id: room_id.clone(),
            name: name.to_string(),
            description: description.to_string(),
            node_id: None,
            workspace_path: None,
            room_prompts: prompts,
            room_prompts_version: prompts_version,
            room_prompts_updated_at: prompts_updated_at,
            room_prompts_updated_by: prompts_updated_by,
            last_msg_seq: 0,
            peek_enabled: false,
            peek_idle_mode: PeekIdleMode::Global,
            peek_idle_secs: 60,
            peek_msg_interval: 20,
            non_peek_context_limit: mgr.default_non_peek_context_limit.min(200),
            interject_enabled: false,
            mute_probability: 40,
            max_agent_relay_depth: mgr.max_agent_relay_depth,
            consecutive_agent_msgs: 0,
            created_at: now,
            updated_at: now,
        };

        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO rooms (
                room_id, name, description, node_id, workspace_path,
                room_prompts_json, room_prompts_version, room_prompts_updated_at, room_prompts_updated_by,
                last_msg_seq,
                peek_enabled, peek_idle_mode, peek_idle_secs, peek_msg_interval, non_peek_context_limit, interject_enabled,
                mute_probability, max_agent_relay_depth, consecutive_agent_msgs,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?5, ?6, ?7, 0, 0, 'global', 60, 20, ?8, 0, 40, ?9, 0, ?10, ?10)",
            params![
                &room.room_id,
                &room.name,
                &room.description,
                serde_json::to_string(&room.room_prompts)?,
                room.room_prompts_version as i64,
                room.room_prompts_updated_at.map(|dt| dt.to_rfc3339()),
                &room.room_prompts_updated_by,
                room.non_peek_context_limit as i64,
                room.max_agent_relay_depth as i64,
                now.to_rfc3339(),
            ],
        )?;
        Ok(room)
    }

    pub fn set_room_binding(
        &self,
        room_id: &str,
        node_id: Option<&str>,
        workspace_path: Option<&str>,
    ) -> Result<(), ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE rooms SET node_id = ?1, workspace_path = ?2 WHERE room_id = ?3",
            params![node_id, workspace_path, room_id],
        )?;
        Ok(())
    }

    pub fn get_room(&self, room_id: &str) -> Result<Option<Room>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Self::load_room_from_conn(&conn, room_id)
    }

    pub(super) fn load_room_from_conn(
        conn: &Connection,
        room_id: &str,
    ) -> Result<Option<Room>, ChatStoreError> {
        let sql = format!("SELECT {ROOM_SELECT_COLS} FROM rooms r WHERE r.room_id = ?1");
        conn.query_row(&sql, params![room_id], parse_room_row)
            .optional()
            .map_err(Into::into)
    }

    pub fn list_rooms(&self) -> Result<Vec<Room>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let sql = format!("SELECT {ROOM_SELECT_COLS} FROM rooms r ORDER BY r.updated_at DESC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], parse_room_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_rooms_bound_to_node(&self, node_id: &str) -> Result<Vec<Room>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let sql = format!(
            "SELECT DISTINCT {ROOM_SELECT_COLS}
             FROM rooms r
             LEFT JOIN room_memberships m ON m.room_id = r.room_id
             LEFT JOIN agents a ON a.agent_id = m.agent_id
             WHERE r.node_id = ?1
                OR (a.active_room_id = r.room_id
                    AND json_extract(a.scheduling_json, '$.mode') = 'pinned'
                    AND json_extract(a.scheduling_json, '$.node_id') = ?1)
             ORDER BY r.updated_at DESC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![node_id], parse_room_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn mutate_room_prompts(
        &self,
        room_id: &str,
        req: &RoomPromptMutationRequest,
        actor: &str,
    ) -> Result<(Room, bool), ChatStoreError> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        let mut room = Self::load_room_from_conn(&tx, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;

        if let Some(expected_ver) = req.expected_version {
            if expected_ver != room.room_prompts_version {
                return Err(ChatStoreError::Conflict(format!(
                    "room_prompts 版本冲突：期望 v{expected_ver}，当前为 v{}。最新条目：{}",
                    room.room_prompts_version,
                    serde_json::to_string(&room.room_prompts).unwrap_or_default()
                )));
            }
        }

        let mut next = normalize_room_prompts(room.room_prompts.clone());
        let action = req.action.trim().to_ascii_lowercase();
        match action.as_str() {
            "set_members" => {
                next[0] = req.content.as_deref().unwrap_or("").trim().to_string();
            }
            "add" => {
                let text = req.content.as_deref().unwrap_or("").trim().to_string();
                if text.is_empty() {
                    return Err(ChatStoreError::InvalidInput("公告内容不能为空".to_string()));
                }
                next.push(text);
            }
            "update" => {
                let idx = req.index.ok_or_else(|| {
                    ChatStoreError::InvalidInput("update 需要指定公告 index (>= 1)".to_string())
                })?;
                if idx == 0 {
                    return Err(ChatStoreError::InvalidInput(
                        "第 [0] 项固定为成员信息，请使用 action='set_members' 修改".to_string(),
                    ));
                }
                if idx >= next.len() {
                    return Err(ChatStoreError::InvalidInput(format!(
                        "公告序号 [{idx}] 不存在（当前共 {} 条公告）",
                        next.len().saturating_sub(1)
                    )));
                }
                let text = req.content.as_deref().unwrap_or("").trim().to_string();
                if text.is_empty() {
                    return Err(ChatStoreError::InvalidInput(
                        "公告内容不能为空；如需删除请使用 action='remove'".to_string(),
                    ));
                }
                next[idx] = text;
            }
            "remove" => {
                let idx = req.index.ok_or_else(|| {
                    ChatStoreError::InvalidInput("remove 需要指定公告 index (>= 1)".to_string())
                })?;
                if idx == 0 {
                    return Err(ChatStoreError::InvalidInput(
                        "第 [0] 项固定为成员信息，不可删除（可通过 set_members 置空）".to_string(),
                    ));
                }
                if idx >= next.len() {
                    return Err(ChatStoreError::InvalidInput(format!(
                        "公告序号 [{idx}] 不存在（当前共 {} 条公告）",
                        next.len().saturating_sub(1)
                    )));
                }
                next.remove(idx);
            }
            "clear_announcements" => {
                next.truncate(1);
            }
            "replace_all" => {
                let raw = req.room_prompts.clone().ok_or_else(|| {
                    ChatStoreError::InvalidInput("replace_all 缺少 room_prompts 列表".to_string())
                })?;
                next = normalize_room_prompts(raw);
            }
            other => {
                return Err(ChatStoreError::InvalidInput(format!(
                    "不支持的 room_prompts action: {other}"
                )));
            }
        }

        let next = normalize_room_prompts(next);
        validate_room_prompts(&next).map_err(ChatStoreError::InvalidInput)?;

        if next == room.room_prompts {
            return Ok((room, false));
        }

        let now = Utc::now();
        room.room_prompts = next;
        room.room_prompts_version += 1;
        room.room_prompts_updated_at = Some(now);
        room.room_prompts_updated_by = Some(actor.to_string());
        room.updated_at = now;

        tx.execute(
            "UPDATE rooms SET
                room_prompts_json = ?1,
                room_prompts_version = ?2,
                room_prompts_updated_at = ?3,
                room_prompts_updated_by = ?4,
                updated_at = ?5
             WHERE room_id = ?6",
            params![
                serde_json::to_string(&room.room_prompts)?,
                room.room_prompts_version as i64,
                now.to_rfc3339(),
                actor,
                now.to_rfc3339(),
                room_id,
            ],
        )?;
        tx.commit()?;
        Ok((room, true))
    }

    pub fn make_unique_manager_name_conn(
        conn: &Connection,
        room_name: &str,
        room_id: &str,
        exclude_agent_id: Option<&str>,
    ) -> Result<String, ChatStoreError> {
        let base = sanitize_room_name_for_manager(room_name);
        let primary = format!("{base}-Manager");
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM agents WHERE lower(name) = lower(?1) AND (?2 IS NULL OR agent_id != ?2) LIMIT 1",
                params![&primary, exclude_agent_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(primary);
        }
        let short_room = room_id.strip_prefix("room_").unwrap_or(room_id);
        let short: String = short_room.chars().take(8).collect();
        for suffix in 0usize.. {
            let candidate = if suffix == 0 {
                format!("{base}_{short}-Manager")
            } else {
                format!("{base}_{short}_{suffix}-Manager")
            };
            let clash: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM agents WHERE lower(name) = lower(?1) AND (?2 IS NULL OR agent_id != ?2) LIMIT 1",
                    params![&candidate, exclude_agent_id],
                    |r| r.get(0),
                )
                .optional()?;
            if clash.is_none() {
                return Ok(candidate);
            }
        }
        unreachable!()
    }

    pub fn make_unique_manager_name(
        &self,
        room_name: &str,
        room_id: &str,
        exclude_agent_id: Option<&str>,
    ) -> Result<String, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Self::make_unique_manager_name_conn(&conn, room_name, room_id, exclude_agent_id)
    }

    pub fn patch_room(
        &self,
        room_id: &str,
        patch: PatchRoomRequest,
    ) -> Result<Room, ChatStoreError> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        let mut room = Self::load_room_from_conn(&tx, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;
        let old_name = room.name.clone();

        if let Some(name) = patch.name {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                room.name = trimmed.to_string();
            }
        }
        if let Some(desc) = patch.description {
            room.description = desc;
        }
        if let Some(pe) = patch.peek_enabled {
            room.peek_enabled = pe;
        }
        if let Some(mode) = patch.peek_idle_mode {
            room.peek_idle_mode = mode;
        }
        if let Some(secs) = patch.peek_idle_secs {
            room.peek_idle_secs = secs;
        }
        if let Some(interval) = patch.peek_msg_interval {
            room.peek_msg_interval = interval.max(1);
        }
        if let Some(limit) = patch.non_peek_context_limit {
            room.non_peek_context_limit = limit.min(200);
        }
        if let Some(ie) = patch.interject_enabled {
            room.interject_enabled = ie;
        }
        if let Some(mp) = patch.mute_probability {
            room.mute_probability = mp.min(100);
        }
        if let Some(depth) = patch.max_agent_relay_depth {
            room.max_agent_relay_depth = depth;
        }
        room.updated_at = Utc::now();

        tx.execute(
            "UPDATE rooms SET
                name = ?1,
                description = ?2,
                peek_enabled = ?3,
                peek_idle_mode = ?4,
                peek_idle_secs = ?5,
                peek_msg_interval = ?6,
                non_peek_context_limit = ?7,
                interject_enabled = ?8,
                mute_probability = ?9,
                max_agent_relay_depth = ?10,
                updated_at = ?11
             WHERE room_id = ?12",
            params![
                &room.name,
                &room.description,
                i64::from(room.peek_enabled),
                room.peek_idle_mode.as_str(),
                room.peek_idle_secs as i64,
                room.peek_msg_interval as i64,
                room.non_peek_context_limit as i64,
                i64::from(room.interject_enabled),
                room.mute_probability as i64,
                room.max_agent_relay_depth as i64,
                room.updated_at.to_rfc3339(),
                room_id,
            ],
        )?;

        if room.name != old_name {
            if let Some(mgr_id) = tx
                .query_row(
                    "SELECT agent_id FROM agents WHERE agent_kind = 'room_manager' AND scope_room_id = ?1 LIMIT 1",
                    params![room_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                let next_mgr_name =
                    Self::make_unique_manager_name_conn(&tx, &room.name, room_id, Some(&mgr_id))?;
                tx.execute(
                    "UPDATE agents SET name = ?1 WHERE agent_id = ?2",
                    params![next_mgr_name, mgr_id],
                )?;
            }
        }

        tx.commit()?;
        Ok(room)
    }

    pub fn reset_consecutive_agent_msgs(&self, room_id: &str) -> Result<Room, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE rooms SET consecutive_agent_msgs = 0, updated_at = ?1 WHERE room_id = ?2",
            params![Utc::now().to_rfc3339(), room_id],
        )?;
        Self::load_room_from_conn(&conn, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))
    }

    pub fn delete_room(&self, room_id: &str) -> Result<DeletedRoomResult, ChatStoreError> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;
        let room = Self::load_room_from_conn(&tx, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;
        let deleted_perm_key = permission_key_for_room(&room);

        let manager_agent = Self::get_room_manager_agent_conn(&tx, room_id)?;
        let member_agents = Self::list_room_agents_conn(&tx, room_id)?;

        // Deleting the room cascades room_memberships, room_messages, agent_schedules,
        // and the scoped room_manager agent, while setting active_room_id = NULL on agents
        // whose active room was this room.
        tx.execute("DELETE FROM rooms WHERE room_id = ?1", params![room_id])?;

        let mut affected_agents = Vec::with_capacity(member_agents.len());
        for mut agent in member_agents {
            let remaining_rooms = Self::list_agent_joined_rooms_conn(&tx, &agent.agent_id)?;
            let remaining_memberships = remaining_rooms.len();
            let mut deleted_agent = false;
            let mut cleaned_permission_key = None;

            if remaining_memberships == 0 {
                tx.execute(
                    "DELETE FROM agents WHERE agent_id = ?1",
                    params![&agent.agent_id],
                )?;
                deleted_agent = true;
            } else {
                if agent.active_room_id.as_deref() == Some(room_id) {
                    tx.execute(
                        "UPDATE agents SET active_room_id = NULL, room_locked_until = NULL, pending_handoff_room_id = NULL WHERE agent_id = ?1",
                        params![&agent.agent_id],
                    )?;
                    agent.active_room_id = None;
                    agent.room_locked_until = None;
                    agent.pending_handoff_room_id = None;
                }
                let still_uses_perm_key = remaining_rooms
                    .iter()
                    .any(|r| permission_key_for_room(r) == deleted_perm_key);
                if !still_uses_perm_key {
                    let removed = tx.execute(
                        "DELETE FROM agent_workspace_permissions WHERE agent_id = ?1 AND node_id = ?2 AND workspace_path = ?3",
                        params![&agent.agent_id, &deleted_perm_key.0, &deleted_perm_key.1],
                    )?;
                    if removed > 0 {
                        cleaned_permission_key = Some(deleted_perm_key.clone());
                    }
                }
            }

            affected_agents.push(RemovedFromRoomResult {
                removed_agent: agent,
                remaining_memberships,
                deleted_agent,
                cleaned_permission_key,
            });
        }

        tx.commit()?;
        Ok(DeletedRoomResult {
            manager_agent,
            affected_agents,
        })
    }
}
