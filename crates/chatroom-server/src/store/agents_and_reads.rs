use super::*;

impl ChatroomStore {
    pub fn insert_agent_in_room(
        &self,
        mut agent: RoomAgent,
        room_id: &str,
        initial_context_limit: u32,
        lock_secs: Option<u64>,
        initial_context_synced: bool,
    ) -> Result<(RoomAgent, Room), ChatStoreError> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;

        let mut room = Self::load_room_from_conn(&tx, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;

        match agent.agent_kind {
            AgentKind::Standard => {
                agent.name = validate_standard_agent_name(&agent.name)?;
                agent.scope_room_id = None;
            }
            AgentKind::RoomManager => {
                agent.scope_room_id = Some(room_id.to_string());
                agent.name = Self::make_unique_manager_name_conn(
                    &tx,
                    &room.name,
                    room_id,
                    Some(&agent.agent_id),
                )?;
            }
        }

        let dup_exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM agents WHERE lower(name) = lower(?1) LIMIT 1",
                params![&agent.name],
                |r| r.get(0),
            )
            .optional()?;
        if dup_exists.is_some() {
            return Err(ChatStoreError::Conflict(format!(
                "Agent 名称 '{}' 已存在（全局唯一）",
                agent.name
            )));
        }

        let now = Utc::now();
        room.updated_at = now;
        agent.active_room_id = Some(room_id.to_string());
        agent.last_delivered_seq = room.last_msg_seq;
        if let Some(secs) = lock_secs {
            if secs > 0 {
                agent.room_locked_until = Some(now + chrono::Duration::seconds(secs as i64));
            }
        }

        tx.execute(
            "UPDATE rooms SET updated_at = ?1 WHERE room_id = ?2",
            params![room.updated_at.to_rfc3339(), &room.room_id],
        )?;

        tx.execute(
            "INSERT INTO agents (
                agent_id, agent_kind, scope_room_id, active_room_id,
                room_lock_secs, room_locked_until, pending_handoff_room_id,
                name, role_title, avatar, persona_prompt,
                model, reasoning_effort, reasoning_summary, web_search, prompt_hint, scheduling_json,
                root_session_id, active_session_id,
                session_chain_json, runtime_state, active_activation_id,
                agent_secret_token, created_by, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)",
            params![
                &agent.agent_id,
                agent.agent_kind.as_str(),
                &agent.scope_room_id,
                &agent.active_room_id,
                agent.room_lock_secs.map(|s| s as i64),
                agent.room_locked_until.map(|dt| dt.to_rfc3339()),
                &agent.pending_handoff_room_id,
                &agent.name,
                &agent.role_title,
                &agent.avatar,
                &agent.persona_prompt,
                &agent.model,
                &agent.reasoning_effort,
                &agent.reasoning_summary,
                i64::from(agent.web_search),
                i64::from(agent.prompt_hint),
                serde_json::to_string(&agent.scheduling)?,
                agent.root_session_id.as_str(),
                agent.active_session_id.as_str(),
                serde_json::to_string(&agent.session_chain)?,
                agent.runtime_state.as_str(),
                agent.active_activation_id.as_ref().map(|a| a.as_str()),
                &agent.agent_secret_token,
                &agent.created_by,
                agent.created_at.to_rfc3339(),
            ],
        )?;

        let next_order: i64 = tx.query_row(
            "SELECT COALESCE(MAX(member_order), 0) + 1 FROM room_memberships WHERE room_id = ?1",
            params![room_id],
            |r| r.get(0),
        )?;
        let synced_flag = if initial_context_synced || agent.agent_kind == AgentKind::RoomManager {
            1i64
        } else {
            0i64
        };
        tx.execute(
            "INSERT INTO room_memberships (
                room_id, agent_id, member_order, joined_at_seq,
                initial_context_limit, initial_context_synced, last_delivered_seq, joined_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                room_id,
                &agent.agent_id,
                next_order,
                room.last_msg_seq as i64,
                initial_context_limit.min(200) as i64,
                synced_flag,
                room.last_msg_seq as i64,
                now.to_rfc3339(),
            ],
        )?;

        tx.commit()?;
        Ok((agent, room))
    }

    pub fn attach_existing_agent_to_room(
        &self,
        room_id: &str,
        agent_id: &str,
        initial_context_limit: u32,
    ) -> Result<(RoomAgent, Room, RoomMembership), ChatStoreError> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;

        let mut room = Self::load_room_from_conn(&tx, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;
        let agent = Self::get_agent_conn(&tx, agent_id, Some(room_id))?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))?;
        if agent.agent_kind != AgentKind::Standard {
            return Err(ChatStoreError::InvalidInput(
                "Room Manager 不可跨房间加入其他房间".to_string(),
            ));
        }

        let already_member: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM room_memberships WHERE room_id = ?1 AND agent_id = ?2 LIMIT 1",
                params![room_id, agent_id],
                |r| r.get(0),
            )
            .optional()?;
        if already_member.is_some() {
            return Err(ChatStoreError::Conflict(format!(
                "Agent '{}' 已经在该房间中",
                agent.name
            )));
        }

        let now = Utc::now();
        room.updated_at = now;
        tx.execute(
            "UPDATE rooms SET updated_at = ?1 WHERE room_id = ?2",
            params![now.to_rfc3339(), room_id],
        )?;

        let next_order: i64 = tx.query_row(
            "SELECT COALESCE(MAX(member_order), 0) + 1 FROM room_memberships WHERE room_id = ?1",
            params![room_id],
            |r| r.get(0),
        )?;
        let limit = initial_context_limit.min(200);
        tx.execute(
            "INSERT INTO room_memberships (
                room_id, agent_id, member_order, joined_at_seq,
                initial_context_limit, initial_context_synced, last_delivered_seq, joined_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)",
            params![
                room_id,
                agent_id,
                next_order,
                room.last_msg_seq as i64,
                limit as i64,
                room.last_msg_seq as i64,
                now.to_rfc3339(),
            ],
        )?;

        let membership = Self::get_membership_conn(&tx, room_id, agent_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("membership {room_id}/{agent_id}")))?;
        let refreshed_agent = Self::get_agent_conn(&tx, agent_id, Some(room_id))?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))?;
        tx.commit()?;
        Ok((refreshed_agent, room, membership))
    }

    pub(super) const AGENT_SELECT_COLS: &str =
        "a.agent_id, a.agent_kind, a.scope_room_id, a.active_room_id,
         a.room_lock_secs, a.room_locked_until, a.pending_handoff_room_id,
         a.name, a.role_title, a.avatar, a.persona_prompt,
         a.model, a.reasoning_effort, a.reasoning_summary, a.web_search, a.prompt_hint, a.scheduling_json,
         a.root_session_id, a.active_session_id,
         a.session_chain_json,
         COALESCE(m.last_delivered_seq, 0),
         a.runtime_state, a.active_activation_id,
         a.agent_secret_token, a.created_by, a.created_at,
         COALESCE(m.room_id, a.active_room_id, a.scope_room_id, '')";

    pub(super) fn row_to_agent(r: &rusqlite::Row<'_>) -> rusqlite::Result<RoomAgent> {
        let kind_str: String = r.get(1)?;
        let lock_secs: Option<i64> = r.get(4)?;
        let locked_until_str: Option<String> = r.get(5)?;
        let scheduling_str: String = r.get(16)?;
        let chain_str: String = r.get(19)?;
        let state_str: String = r.get(21)?;
        let act_opt: Option<String> = r.get(22)?;
        let created_str: String = r.get(25)?;
        Ok(RoomAgent {
            agent_id: r.get(0)?,
            room_id: r.get(26)?,
            agent_kind: AgentKind::from_str(&kind_str),
            scope_room_id: r.get(2)?,
            active_room_id: r.get(3)?,
            room_lock_secs: lock_secs.map(|v| v.max(0) as u64),
            room_locked_until: locked_until_str.as_deref().map(parse_dt),
            pending_handoff_room_id: r.get(6)?,
            name: r.get(7)?,
            role_title: r.get(8)?,
            avatar: r.get(9)?,
            persona_prompt: r.get(10)?,
            model: r.get(11)?,
            reasoning_effort: r.get(12)?,
            reasoning_summary: r.get(13)?,
            web_search: r.get::<_, i64>(14)? != 0,
            prompt_hint: r.get::<_, i64>(15)? != 0,
            scheduling: serde_json::from_str(&scheduling_str).unwrap_or(SchedulingMode::Floating {
                node_selector: Default::default(),
            }),
            root_session_id: SessionId::new(r.get::<_, String>(17)?),
            active_session_id: SessionId::new(r.get::<_, String>(18)?),
            session_chain: serde_json::from_str(&chain_str).unwrap_or_default(),
            last_delivered_seq: r.get::<_, i64>(20)?.max(0) as u64,
            runtime_state: AgentRuntimeState::from_str(&state_str),
            active_activation_id: act_opt.map(ActivationId::new),
            agent_secret_token: r.get(23)?,
            created_by: r.get(24)?,
            created_at: parse_dt(&created_str),
        })
    }

    pub(super) fn get_agent_conn(
        conn: &Connection,
        agent_id: &str,
        context_room_id: Option<&str>,
    ) -> Result<Option<RoomAgent>, ChatStoreError> {
        let sql = format!(
            "SELECT {}
             FROM agents a
             LEFT JOIN room_memberships m
               ON m.agent_id = a.agent_id
              AND m.room_id = COALESCE(?2, a.active_room_id)
             WHERE a.agent_id = ?1",
            Self::AGENT_SELECT_COLS
        );
        conn.query_row(&sql, params![agent_id, context_room_id], Self::row_to_agent)
            .optional()
            .map_err(Into::into)
    }

    pub(super) fn list_room_agents_conn(
        conn: &Connection,
        room_id: &str,
    ) -> Result<Vec<RoomAgent>, ChatStoreError> {
        let sql = format!(
            "SELECT {}
             FROM room_memberships m
             JOIN agents a ON a.agent_id = m.agent_id
             WHERE m.room_id = ?1 AND a.agent_kind = 'standard'
             ORDER BY m.member_order ASC, m.joined_at ASC",
            Self::AGENT_SELECT_COLS
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![room_id], Self::row_to_agent)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub(super) fn get_room_manager_agent_conn(
        conn: &Connection,
        room_id: &str,
    ) -> Result<Option<RoomAgent>, ChatStoreError> {
        let sql = format!(
            "SELECT {}
             FROM agents a
             LEFT JOIN room_memberships m
               ON m.agent_id = a.agent_id AND m.room_id = ?1
             WHERE a.agent_kind = 'room_manager' AND a.scope_room_id = ?1
             LIMIT 1",
            Self::AGENT_SELECT_COLS
        );
        conn.query_row(&sql, params![room_id], Self::row_to_agent)
            .optional()
            .map_err(Into::into)
    }

    pub(super) fn list_agent_joined_rooms_conn(
        conn: &Connection,
        agent_id: &str,
    ) -> Result<Vec<Room>, ChatStoreError> {
        let sql = format!(
            "SELECT {ROOM_SELECT_COLS}
             FROM room_memberships m
             JOIN rooms r ON r.room_id = m.room_id
             WHERE m.agent_id = ?1
             ORDER BY m.joined_at ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![agent_id], parse_room_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub(super) fn get_membership_conn(
        conn: &Connection,
        room_id: &str,
        agent_id: &str,
    ) -> Result<Option<RoomMembership>, ChatStoreError> {
        conn.query_row(
            "SELECT room_id, agent_id, member_order, joined_at_seq,
                    initial_context_limit, initial_context_synced, last_delivered_seq, joined_at
             FROM room_memberships WHERE room_id = ?1 AND agent_id = ?2",
            params![room_id, agent_id],
            |r| {
                Ok(RoomMembership {
                    room_id: r.get(0)?,
                    agent_id: r.get(1)?,
                    member_order: r.get(2)?,
                    joined_at_seq: r.get::<_, i64>(3)?.max(0) as u64,
                    initial_context_limit: r.get::<_, i64>(4)?.clamp(0, 200) as u32,
                    initial_context_synced: r.get::<_, i64>(5)? != 0,
                    last_delivered_seq: r.get::<_, i64>(6)?.max(0) as u64,
                    joined_at: parse_dt(&r.get::<_, String>(7)?),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_room_agents(&self, room_id: &str) -> Result<Vec<RoomAgent>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Self::list_room_agents_conn(&conn, room_id)
    }

    pub fn get_room_manager_agent(
        &self,
        room_id: &str,
    ) -> Result<Option<RoomAgent>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Self::get_room_manager_agent_conn(&conn, room_id)
    }

    pub fn list_all_standard_agents(&self) -> Result<Vec<RoomAgent>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let sql = format!(
            "SELECT {}
             FROM agents a
             LEFT JOIN room_memberships m
               ON m.agent_id = a.agent_id AND m.room_id = a.active_room_id
             WHERE a.agent_kind = 'standard'
             ORDER BY a.created_at ASC",
            Self::AGENT_SELECT_COLS
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], Self::row_to_agent)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_agent(&self, agent_id: &str) -> Result<Option<RoomAgent>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Self::get_agent_conn(&conn, agent_id, None)
    }

    pub fn get_agent_by_name_any_room(
        &self,
        name: &str,
    ) -> Result<Option<RoomAgent>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let sql = format!(
            "SELECT {}
             FROM agents a
             LEFT JOIN room_memberships m
               ON m.agent_id = a.agent_id AND m.room_id = a.active_room_id
             WHERE lower(a.name) = lower(?1)
             LIMIT 1",
            Self::AGENT_SELECT_COLS
        );
        conn.query_row(
            &sql,
            params![name.trim().trim_start_matches('@')],
            Self::row_to_agent,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn get_membership(
        &self,
        room_id: &str,
        agent_id: &str,
    ) -> Result<Option<RoomMembership>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Self::get_membership_conn(&conn, room_id, agent_id)
    }

    pub(super) fn list_room_memberships_conn(
        conn: &Connection,
        room_id: &str,
    ) -> Result<HashMap<String, RoomMembership>, ChatStoreError> {
        let mut stmt = conn.prepare(
            "SELECT room_id, agent_id, member_order, joined_at_seq,
                    initial_context_limit, initial_context_synced, last_delivered_seq, joined_at
             FROM room_memberships WHERE room_id = ?1",
        )?;
        let rows = stmt.query_map(params![room_id], |r| {
            Ok(RoomMembership {
                room_id: r.get(0)?,
                agent_id: r.get(1)?,
                member_order: r.get(2)?,
                joined_at_seq: r.get::<_, i64>(3)?.max(0) as u64,
                initial_context_limit: r.get::<_, i64>(4)?.clamp(0, 200) as u32,
                initial_context_synced: r.get::<_, i64>(5)? != 0,
                last_delivered_seq: r.get::<_, i64>(6)?.max(0) as u64,
                joined_at: parse_dt(&r.get::<_, String>(7)?),
            })
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let mem = row?;
            out.insert(mem.agent_id.clone(), mem);
        }
        Ok(out)
    }

    pub(super) fn record_message_reads_conn(
        conn: &Connection,
        room_id: &str,
        msg_seqs: &[u64],
        agent_id: &str,
        agent_name: &str,
    ) -> Result<usize, ChatStoreError> {
        if msg_seqs.is_empty() {
            return Ok(0);
        }
        let now = Utc::now().to_rfc3339();
        let mut inserted = 0usize;
        let mut stmt = conn.prepare(
            "INSERT OR IGNORE INTO room_message_reads (room_id, msg_seq, agent_id, agent_name, read_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for &seq in msg_seqs {
            inserted += stmt.execute(params![room_id, seq as i64, agent_id, agent_name, &now])?;
        }
        Ok(inserted)
    }

    pub fn record_message_reads(
        &self,
        room_id: &str,
        msg_seqs: &[u64],
        agent_id: &str,
        agent_name: &str,
    ) -> Result<usize, ChatStoreError> {
        if msg_seqs.is_empty() {
            return Ok(0);
        }
        let conn = self.conn.lock().expect("store mutex poisoned");
        Self::record_message_reads_conn(&conn, room_id, msg_seqs, agent_id, agent_name)
    }

    pub fn record_pending_human_reads(
        &self,
        room_id: &str,
        msgs: &[RoomMessage],
        agent: &RoomAgent,
    ) -> Result<usize, ChatStoreError> {
        if msgs.is_empty() {
            return Ok(0);
        }
        let conn = self.conn.lock().expect("store mutex poisoned");
        let (min_cursor, has_unsynced): (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(MIN(m.last_delivered_seq), 0),
                        COALESCE(MAX(CASE WHEN m.initial_context_synced = 0 THEN 1 ELSE 0 END), 0)
                 FROM room_memberships m
                 JOIN agents a ON a.agent_id = m.agent_id
                 WHERE m.room_id = ?1 AND a.agent_kind = 'standard'",
                params![room_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let min_cursor_u64 = min_cursor.max(0) as u64;
        let seqs: Vec<u64> = msgs
            .iter()
            .filter(|m| {
                m.sender_kind == SenderKind::Human
                    && (has_unsynced != 0
                        || m.msg_seq > min_cursor_u64
                        || m.msg_seq > agent.last_delivered_seq)
            })
            .map(|m| m.msg_seq)
            .collect();
        if seqs.is_empty() {
            return Ok(0);
        }
        let display_name = if agent.is_manager() {
            "Manager"
        } else {
            agent.name.as_str()
        };
        Self::record_message_reads_conn(&conn, room_id, &seqs, &agent.agent_id, display_name)
    }

    pub(super) fn list_room_message_reads_conn(
        conn: &Connection,
        room_id: &str,
        min_seq_exclusive: u64,
    ) -> Result<HashMap<u64, Vec<(String, String)>>, ChatStoreError> {
        let mut stmt = conn.prepare(
            "SELECT msg_seq, agent_id, agent_name
             FROM room_message_reads
             WHERE room_id = ?1 AND msg_seq > ?2
             ORDER BY msg_seq ASC, read_at ASC",
        )?;
        let rows = stmt.query_map(params![room_id, min_seq_exclusive as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?.max(0) as u64,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out: HashMap<u64, Vec<(String, String)>> = HashMap::new();
        for row in rows {
            let (seq, aid, aname) = row?;
            out.entry(seq).or_default().push((aid, aname));
        }
        Ok(out)
    }

    pub fn evaluate_message_consumption(
        msg: &RoomMessage,
        agents: &[RoomAgent],
        manager: Option<&RoomAgent>,
        memberships: &HashMap<String, RoomMembership>,
        reads_for_msg: &[(String, String)],
    ) -> MessageConsumptionStatus {
        let mut waiting_agent_names = Vec::new();
        let mut waiting_agent_ids = Vec::new();
        let mut delivered_agent_names = Vec::new();
        let mut seen_delivered_ids = HashSet::new();

        if msg.sender_kind != SenderKind::System {
            if let Some(mgr) = manager {
                if Self::is_message_deliverable_to_member(msg, &mgr.agent_id, &mgr.name, true) {
                    let joined_at_seq = memberships
                        .get(&mgr.agent_id)
                        .map(|m| m.joined_at_seq)
                        .unwrap_or(0);
                    let explicit_read = reads_for_msg.iter().any(|(id, _)| id == &mgr.agent_id);
                    let delivered_by_cursor =
                        msg.msg_seq > joined_at_seq && mgr.last_delivered_seq >= msg.msg_seq;
                    if delivered_by_cursor || explicit_read {
                        delivered_agent_names.push("Manager".to_string());
                        seen_delivered_ids.insert(mgr.agent_id.clone());
                    } else if msg
                        .mentions
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case("Manager"))
                        && mgr.last_delivered_seq < msg.msg_seq
                    {
                        waiting_agent_names.push("Manager".to_string());
                    }
                }
            }

            for ag in agents {
                if !Self::is_message_deliverable_to_agent(msg, &ag.agent_id, &ag.name) {
                    continue;
                }
                let mentions_mgr_only = msg
                    .mentions
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case("Manager"))
                    && !msg
                        .mentions
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case(&ag.name));
                let joined_at_seq = memberships
                    .get(&ag.agent_id)
                    .map(|m| m.joined_at_seq)
                    .unwrap_or(0);
                let explicit_read = reads_for_msg.iter().any(|(id, _)| id == &ag.agent_id);
                let delivered_by_cursor =
                    msg.msg_seq > joined_at_seq && ag.last_delivered_seq >= msg.msg_seq;

                if delivered_by_cursor {
                    delivered_agent_names.push(ag.name.clone());
                    seen_delivered_ids.insert(ag.agent_id.clone());
                } else if msg.msg_seq <= joined_at_seq {
                    if explicit_read {
                        delivered_agent_names.push(ag.name.clone());
                        seen_delivered_ids.insert(ag.agent_id.clone());
                    }
                } else {
                    if !mentions_mgr_only && msg.msg_seq > ag.last_delivered_seq {
                        waiting_agent_names.push(ag.name.clone());
                        waiting_agent_ids.push(ag.agent_id.clone());
                    }
                    if explicit_read {
                        delivered_agent_names.push(format!("{} (已查历史)", ag.name));
                        seen_delivered_ids.insert(ag.agent_id.clone());
                    }
                }
            }

            for (reader_id, reader_name) in reads_for_msg {
                if !seen_delivered_ids.contains(reader_id) {
                    delivered_agent_names.push(format!("{reader_name} (已离房)"));
                    seen_delivered_ids.insert(reader_id.clone());
                }
            }
        }

        let can_withdraw = msg.sender_kind == SenderKind::Human && delivered_agent_names.is_empty();
        MessageConsumptionStatus {
            waiting_agent_names,
            waiting_agent_ids,
            delivered_agent_names,
            can_withdraw,
        }
    }

    pub fn get_room_pending_pool_snapshot(
        &self,
        room_id: &str,
    ) -> Result<Option<RoomPendingPoolSnapshot>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let Some(room) = Self::load_room_from_conn(&conn, room_id)? else {
            return Ok(None);
        };
        let agents = Self::list_room_agents_conn(&conn, room_id)?;
        let manager = Self::get_room_manager_agent_conn(&conn, room_id)?;
        let memberships = Self::list_room_memberships_conn(&conn, room_id)?;

        let mut min_cursor = agents
            .iter()
            .map(|a| a.last_delivered_seq)
            .min()
            .unwrap_or(room.last_msg_seq);
        if let Some(ref mgr) = manager {
            if mgr.last_delivered_seq < min_cursor {
                let has_undelivered_mgr_mention: Option<i64> = conn
                    .query_row(
                        "SELECT msg_seq FROM room_messages
                         WHERE room_id = ?1 AND msg_seq > ?2 AND msg_seq <= ?3
                         ORDER BY msg_seq ASC",
                        params![room_id, mgr.last_delivered_seq as i64, min_cursor as i64],
                        |r| r.get(0),
                    )
                    .optional()?;
                if has_undelivered_mgr_mention.is_some() {
                    // Inspect messages only as low as needed if a @Manager message lagged
                    let all_after_mgr =
                        Self::list_room_messages_conn(&conn, room_id, mgr.last_delivered_seq)?;
                    if let Some(first_lagged_mgr) = all_after_mgr.iter().find(|m| {
                        m.sender_kind != SenderKind::System
                            && m.sender_id != mgr.agent_id
                            && m.mentions.iter().any(|x| x.eq_ignore_ascii_case("Manager"))
                    }) {
                        min_cursor = min_cursor.min(first_lagged_mgr.msg_seq.saturating_sub(1));
                    }
                }
            }
        }

        let messages = Self::list_room_messages_conn(&conn, room_id, min_cursor)?;
        let reads_map = Self::list_room_message_reads_conn(&conn, room_id, min_cursor)?;
        Ok(Some(RoomPendingPoolSnapshot {
            room,
            agents,
            manager,
            memberships,
            messages,
            reads_map,
        }))
    }

    pub fn withdraw_room_pending_message_atomic(
        &self,
        room_id: &str,
        msg_seq: u64,
    ) -> Result<(RoomMessage, Room), ChatStoreError> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;

        let room = Self::load_room_from_conn(&tx, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;
        let msg = tx
            .query_row(
                "SELECT room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                        content, mentions_json, visible_to_json, reply_to_seq, is_realtime,
                        source_session_id, source_activation_id, created_at
                 FROM room_messages WHERE room_id = ?1 AND msg_seq = ?2",
                params![room_id, msg_seq as i64],
                row_to_room_message,
            )
            .optional()?
            .ok_or_else(|| ChatStoreError::NotFound(format!("消息 #{msg_seq} 不存在或已被撤回")))?;

        if msg.sender_kind != SenderKind::Human {
            return Err(ChatStoreError::InvalidInput(
                "仅用户发出的消息支持从暂存池撤回".to_string(),
            ));
        }

        let agents = Self::list_room_agents_conn(&tx, room_id)?;
        let manager = Self::get_room_manager_agent_conn(&tx, room_id)?;
        let memberships = Self::list_room_memberships_conn(&tx, room_id)?;
        let reads_map =
            Self::list_room_message_reads_conn(&tx, room_id, msg_seq.saturating_sub(1))?;
        let reads_for_msg = reads_map.get(&msg_seq).map(Vec::as_slice).unwrap_or(&[]);

        let status = Self::evaluate_message_consumption(
            &msg,
            &agents,
            manager.as_ref(),
            &memberships,
            reads_for_msg,
        );
        if !status.delivered_agent_names.is_empty() {
            return Err(ChatStoreError::Conflict(format!(
                "消息 #{msg_seq} 已被以下成员消费或投递，无法从暂存池撤回：{}",
                status.delivered_agent_names.join("、")
            )));
        }

        tx.execute(
            "DELETE FROM room_messages WHERE room_id = ?1 AND msg_seq = ?2",
            params![room_id, msg_seq as i64],
        )?;
        tx.execute(
            "DELETE FROM room_message_reads WHERE room_id = ?1 AND msg_seq = ?2",
            params![room_id, msg_seq as i64],
        )?;
        tx.commit()?;
        Ok((msg, room))
    }
}
