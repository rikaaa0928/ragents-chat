use super::*;

impl ChatroomStore {
    pub fn get_agent_in_room(
        &self,
        room_id: &str,
        agent_id: &str,
    ) -> Result<Option<RoomAgent>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let sql = format!(
            "SELECT {}
             FROM room_memberships m
             JOIN agents a ON a.agent_id = m.agent_id
             WHERE m.room_id = ?1 AND m.agent_id = ?2",
            Self::AGENT_SELECT_COLS
        );
        conn.query_row(&sql, params![room_id, agent_id], Self::row_to_agent)
            .optional()
            .map_err(Into::into)
    }

    pub fn get_agent_by_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<RoomAgent>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let sql = format!(
            "SELECT {}
             FROM agents a
             LEFT JOIN room_memberships m
               ON m.agent_id = a.agent_id AND m.room_id = a.active_room_id
             WHERE a.active_session_id = ?1",
            Self::AGENT_SELECT_COLS
        );
        conn.query_row(&sql, params![session_id.as_str()], Self::row_to_agent)
            .optional()
            .map_err(Into::into)
    }

    pub fn list_agent_memberships(
        &self,
        agent_id: &str,
    ) -> Result<Vec<(RoomMembership, Room)>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let sql = format!(
            "SELECT m.room_id, m.agent_id, m.member_order, m.joined_at_seq,
                    m.initial_context_limit, m.initial_context_synced, m.last_delivered_seq, m.joined_at,
                    {ROOM_SELECT_COLS}
             FROM room_memberships m
             JOIN rooms r ON r.room_id = m.room_id
             WHERE m.agent_id = ?1
             ORDER BY m.joined_at ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![agent_id], |r| {
            let membership = RoomMembership {
                room_id: r.get(0)?,
                agent_id: r.get(1)?,
                member_order: r.get(2)?,
                joined_at_seq: r.get::<_, i64>(3)?.max(0) as u64,
                initial_context_limit: r.get::<_, i64>(4)?.clamp(0, 200) as u32,
                initial_context_synced: r.get::<_, i64>(5)? != 0,
                last_delivered_seq: r.get::<_, i64>(6)?.max(0) as u64,
                joined_at: parse_dt(&r.get::<_, String>(7)?),
            };
            let mode_str: String = r.get(23)?;
            let prompts_raw: String = r.get(24)?;
            let prompts = normalize_room_prompts(
                serde_json::from_str::<Vec<String>>(&prompts_raw)
                    .unwrap_or_else(|_| vec![String::new()]),
            );
            let updated_at_opt: Option<String> = r.get(26)?;
            let room = Room {
                room_id: r.get(8)?,
                name: r.get(9)?,
                description: r.get(10)?,
                node_id: r.get(21)?,
                workspace_path: r.get(22)?,
                room_prompts: prompts,
                room_prompts_version: r.get::<_, i64>(25)? as u64,
                room_prompts_updated_at: updated_at_opt.as_deref().map(parse_dt),
                room_prompts_updated_by: r.get(27)?,
                last_msg_seq: r.get::<_, i64>(11)? as u64,
                peek_enabled: r.get::<_, i64>(12)? != 0,
                peek_idle_mode: PeekIdleMode::from_str(&mode_str),
                peek_idle_secs: r.get::<_, i64>(13)? as u64,
                peek_msg_interval: r.get::<_, i64>(14)? as u32,
                interject_enabled: r.get::<_, i64>(15)? != 0,
                mute_probability: (r.get::<_, i64>(16)?.clamp(0, 100)) as u8,
                max_agent_relay_depth: r.get::<_, i64>(17)? as u32,
                consecutive_agent_msgs: r.get::<_, i64>(18)? as u32,
                created_at: parse_dt(&r.get::<_, String>(19)?),
                updated_at: parse_dt(&r.get::<_, String>(20)?),
            };
            Ok((membership, room))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn is_agent_member_of_room(
        &self,
        room_id: &str,
        agent_id: &str,
    ) -> Result<bool, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM room_memberships WHERE room_id = ?1 AND agent_id = ?2 LIMIT 1",
                params![room_id, agent_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn update_agent_model_and_reasoning(
        &self,
        agent_id: &str,
        patch: PatchAgentRequest,
    ) -> Result<RoomAgent, ChatStoreError> {
        let mut agent = self
            .get_agent(agent_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))?;
        if let Some(rt) = patch.role_title {
            if !rt.trim().is_empty() {
                agent.role_title = rt.trim().to_string();
            }
        }
        if let Some(pp) = patch.persona_prompt {
            agent.persona_prompt = pp.trim().to_string();
        }
        if let Some(m) = patch.model {
            if !m.trim().is_empty() {
                agent.model = m.trim().to_string();
            }
        }
        if let Some(eff) = patch.reasoning_effort {
            agent.reasoning_effort = eff.filter(|s| !s.trim().is_empty());
        }
        if let Some(sum) = patch.reasoning_summary {
            agent.reasoning_summary = sum.filter(|s| !s.trim().is_empty());
        }
        if let Some(ws) = patch.web_search {
            agent.web_search = ws;
        }
        if let Some(ph) = patch.prompt_hint {
            agent.prompt_hint = ph;
        }
        if let Some(lock_opt) = patch.room_lock_secs {
            agent.room_lock_secs = lock_opt;
        }
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE agents SET role_title = ?1, persona_prompt = ?2, model = ?3, reasoning_effort = ?4, reasoning_summary = ?5, web_search = ?6, prompt_hint = ?7, room_lock_secs = ?8 WHERE agent_id = ?9",
            params![
                &agent.role_title,
                &agent.persona_prompt,
                &agent.model,
                &agent.reasoning_effort,
                &agent.reasoning_summary,
                i64::from(agent.web_search),
                i64::from(agent.prompt_hint),
                agent.room_lock_secs.map(|s| s as i64),
                agent_id,
            ],
        )?;
        Ok(agent)
    }

    pub fn remove_agent_from_room(
        &self,
        room_id: &str,
        agent_id: &str,
    ) -> Result<RemovedFromRoomResult, ChatStoreError> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;

        let room = Self::load_room_from_conn(&tx, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;
        let mut agent = Self::get_agent_conn(&tx, agent_id, Some(room_id))?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))?;

        if agent.agent_kind == AgentKind::RoomManager {
            return Err(ChatStoreError::InvalidInput(
                "不能移除房间内置 @Manager".to_string(),
            ));
        }

        if let Some(mem) = Self::get_membership_conn(&tx, room_id, agent_id)? {
            let min_other_cursor: i64 = tx
                .query_row(
                    "SELECT COALESCE(MIN(m.last_delivered_seq), 0)
                     FROM room_memberships m
                     JOIN agents a ON a.agent_id = m.agent_id
                     WHERE m.room_id = ?1 AND m.agent_id != ?2 AND a.agent_kind = 'standard'",
                    params![room_id, agent_id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let min_other_u64 = min_other_cursor.max(0) as u64;
            if mem.last_delivered_seq > mem.joined_at_seq && mem.last_delivered_seq > min_other_u64
            {
                let floor_seq = mem.joined_at_seq.max(min_other_u64);
                let delivered_msgs = Self::list_room_messages_conn(&tx, room_id, floor_seq)?;
                let seqs: Vec<u64> = delivered_msgs
                    .into_iter()
                    .filter(|m| {
                        m.msg_seq <= mem.last_delivered_seq
                            && m.sender_kind == SenderKind::Human
                            && Self::is_message_deliverable_to_agent(m, agent_id, &agent.name)
                    })
                    .map(|m| m.msg_seq)
                    .collect();
                let _ = Self::record_message_reads_conn(&tx, room_id, &seqs, agent_id, &agent.name);
            }
        }

        let deleted_membership = tx.execute(
            "DELETE FROM room_memberships WHERE room_id = ?1 AND agent_id = ?2",
            params![room_id, agent_id],
        )?;
        if deleted_membership == 0 {
            return Err(ChatStoreError::NotFound(format!(
                "agent {agent_id} in room {room_id}"
            )));
        }

        tx.execute(
            "DELETE FROM agent_schedules WHERE room_id = ?1 AND agent_id = ?2",
            params![room_id, agent_id],
        )?;
        tx.execute(
            "UPDATE rooms SET updated_at = ?1 WHERE room_id = ?2",
            params![Utc::now().to_rfc3339(), room_id],
        )?;

        let remaining_rooms = Self::list_agent_joined_rooms_conn(&tx, agent_id)?;
        let remaining_memberships = remaining_rooms.len();
        let mut deleted_agent = false;
        let mut cleaned_permission_key = None;

        if remaining_memberships == 0 {
            tx.execute("DELETE FROM agents WHERE agent_id = ?1", params![agent_id])?;
            deleted_agent = true;
        } else {
            if agent.active_room_id.as_deref() == Some(room_id) {
                tx.execute(
                    "UPDATE agents SET active_room_id = NULL, room_locked_until = NULL, pending_handoff_room_id = NULL WHERE agent_id = ?1",
                    params![agent_id],
                )?;
                agent.active_room_id = None;
                agent.room_locked_until = None;
                agent.pending_handoff_room_id = None;
            }
            let perm_key = permission_key_for_room(&room);
            let still_shared = remaining_rooms
                .iter()
                .any(|r| permission_key_for_room(r) == perm_key);
            if !still_shared {
                let removed = tx.execute(
                    "DELETE FROM agent_workspace_permissions WHERE agent_id = ?1 AND node_id = ?2 AND workspace_path = ?3",
                    params![agent_id, &perm_key.0, &perm_key.1],
                )?;
                if removed > 0 {
                    cleaned_permission_key = Some(perm_key);
                }
            }
        }

        tx.commit()?;
        Ok(RemovedFromRoomResult {
            removed_agent: agent,
            remaining_memberships,
            deleted_agent,
            cleaned_permission_key,
        })
    }

    pub fn update_agent_runtime_state(
        &self,
        agent_id: &str,
        state: AgentRuntimeState,
        active_activation_id: Option<ActivationId>,
    ) -> Result<RoomAgent, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE agents SET runtime_state = ?1, active_activation_id = ?2 WHERE agent_id = ?3",
            params![
                state.as_str(),
                active_activation_id.as_ref().map(|a| a.as_str()),
                agent_id,
            ],
        )?;
        Self::get_agent_conn(&conn, agent_id, None)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))
    }

    pub fn lock_agent_to_room(
        &self,
        agent_id: &str,
        room_id: &str,
        lock_secs: u64,
    ) -> Result<RoomAgent, ChatStoreError> {
        let now = Utc::now();
        let locked_until = if lock_secs > 0 {
            Some((now + chrono::Duration::seconds(lock_secs as i64)).to_rfc3339())
        } else {
            None
        };
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE agents SET active_room_id = ?1, room_locked_until = ?2 WHERE agent_id = ?3",
            params![room_id, locked_until, agent_id],
        )?;
        Self::get_agent_conn(&conn, agent_id, Some(room_id))?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))
    }

    pub fn refresh_agent_room_lock(
        &self,
        agent_id: &str,
        expected_room_id: &str,
        lock_secs: u64,
    ) -> Result<Option<RoomAgent>, ChatStoreError> {
        let now = Utc::now();
        let locked_until = if lock_secs > 0 {
            Some((now + chrono::Duration::seconds(lock_secs as i64)).to_rfc3339())
        } else {
            None
        };
        let conn = self.conn.lock().expect("store mutex poisoned");
        let changed = conn.execute(
            "UPDATE agents SET room_locked_until = ?1 WHERE agent_id = ?2 AND active_room_id = ?3",
            params![locked_until, agent_id, expected_room_id],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        Self::get_agent_conn(&conn, agent_id, Some(expected_room_id))
    }

    pub fn set_agent_room_locked_until(
        &self,
        agent_id: &str,
        expected_room_id: &str,
        locked_until: Option<DateTime<Utc>>,
    ) -> Result<Option<RoomAgent>, ChatStoreError> {
        let locked_str = locked_until.map(|dt| dt.to_rfc3339());
        let conn = self.conn.lock().expect("store mutex poisoned");
        let changed = conn.execute(
            "UPDATE agents SET room_locked_until = ?1 WHERE agent_id = ?2 AND active_room_id = ?3",
            params![locked_str, agent_id, expected_room_id],
        )?;
        if changed == 0 {
            return Ok(None);
        }
        Self::get_agent_conn(&conn, agent_id, Some(expected_room_id))
    }

    pub fn release_agent_room_lock(&self, agent_id: &str) -> Result<RoomAgent, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE agents SET room_locked_until = NULL, pending_handoff_room_id = NULL WHERE agent_id = ?1",
            params![agent_id],
        )?;
        Self::get_agent_conn(&conn, agent_id, None)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))
    }

    pub fn set_agent_pending_handoff(
        &self,
        agent_id: &str,
        target_room_id: Option<&str>,
    ) -> Result<RoomAgent, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE agents SET pending_handoff_room_id = ?1 WHERE agent_id = ?2",
            params![target_room_id, agent_id],
        )?;
        Self::get_agent_conn(&conn, agent_id, None)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_agent_room_switch(
        &self,
        agent_id: &str,
        target_room_id: &str,
        target_room_name: &str,
        new_session_id: SessionId,
        new_scheduling: SchedulingMode,
        new_lock_secs: u64,
        from_room_id: Option<&str>,
    ) -> Result<RoomAgent, ChatStoreError> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;

        let mut agent = Self::get_agent_conn(&tx, agent_id, from_room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))?;
        let now = Utc::now();
        let locked_until = if new_lock_secs > 0 {
            Some(now + chrono::Duration::seconds(new_lock_secs as i64))
        } else {
            None
        };

        let generation = agent
            .session_chain
            .last()
            .map(|e| e.generation + 1)
            .unwrap_or(1);
        agent.session_chain.push(SessionChainEntry {
            generation,
            working_session_id: new_session_id.clone(),
            compaction_session_id: None,
            tokens_before: None,
            room_id: Some(target_room_id.to_string()),
            room_name: Some(target_room_name.to_string()),
            transition_reason: Some("room_switch".to_string()),
            created_at: now,
        });

        tx.execute(
            "UPDATE agents SET
                active_room_id = ?1,
                room_locked_until = ?2,
                pending_handoff_room_id = NULL,
                scheduling_json = ?3,
                active_session_id = ?4,
                session_chain_json = ?5,
                runtime_state = 'idle',
                active_activation_id = NULL
             WHERE agent_id = ?6",
            params![
                target_room_id,
                locked_until.map(|dt| dt.to_rfc3339()),
                serde_json::to_string(&new_scheduling)?,
                new_session_id.as_str(),
                serde_json::to_string(&agent.session_chain)?,
                agent_id,
            ],
        )?;

        tx.commit()?;
        Self::get_agent_conn(&conn, agent_id, Some(target_room_id))?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))
    }

    pub fn discard_room_unpeeked_messages(
        &self,
        room_id: &str,
        agent_id: &str,
    ) -> Result<(), ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE room_memberships
             SET last_delivered_seq = MAX(
                     last_delivered_seq,
                     COALESCE((SELECT last_msg_seq FROM rooms WHERE room_id = ?1), 0)
                 ),
                 initial_context_synced = 1
             WHERE room_id = ?1 AND agent_id = ?2",
            params![room_id, agent_id],
        )?;
        Ok(())
    }

    pub fn mark_membership_synced(
        &self,
        room_id: &str,
        agent_id: &str,
        delivered_seq: u64,
    ) -> Result<(), ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE room_memberships
             SET last_delivered_seq = MAX(last_delivered_seq, ?3),
                 initial_context_synced = 1
             WHERE room_id = ?1 AND agent_id = ?2",
            params![room_id, agent_id, delivered_seq as i64],
        )?;
        Ok(())
    }

    pub fn save_agent_workspace_permissions(
        &self,
        agent_id: &str,
        node_id: &str,
        workspace_path: &str,
        permissions: &PermissionPolicyLayer,
    ) -> Result<(), ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "INSERT INTO agent_workspace_permissions (agent_id, node_id, workspace_path, permissions_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(agent_id, node_id, workspace_path)
             DO UPDATE SET permissions_json = excluded.permissions_json, updated_at = excluded.updated_at",
            params![
                agent_id,
                node_id,
                workspace_path,
                serde_json::to_string(permissions)?,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn load_agent_workspace_permissions(
        &self,
        agent_id: &str,
        node_id: &str,
        workspace_path: &str,
    ) -> Result<Option<PermissionPolicyLayer>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let raw: Option<String> = conn
            .query_row(
                "SELECT permissions_json FROM agent_workspace_permissions
                 WHERE agent_id = ?1 AND node_id = ?2 AND workspace_path = ?3",
                params![agent_id, node_id, workspace_path],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(json) => Ok(Some(serde_json::from_str(&json)?)),
            None => Ok(None),
        }
    }

    pub fn update_agent_compaction(
        &self,
        agent_id: &str,
        compaction_session_id: SessionId,
        continued_session_id: SessionId,
        continued_activation_id: ActivationId,
        generation: u32,
        tokens_before: u64,
    ) -> Result<RoomAgent, ChatStoreError> {
        let mut agent = self
            .get_agent(agent_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))?;
        agent.active_session_id = continued_session_id.clone();
        agent.active_activation_id = Some(continued_activation_id.clone());
        let active_room_name = agent
            .active_room_id
            .as_deref()
            .and_then(|rid| self.get_room(rid).ok().flatten())
            .map(|r| r.name);
        agent.session_chain.push(SessionChainEntry {
            generation,
            working_session_id: continued_session_id.clone(),
            compaction_session_id: Some(compaction_session_id),
            tokens_before: Some(tokens_before),
            room_id: agent.active_room_id.clone(),
            room_name: active_room_name,
            transition_reason: Some("compaction".to_string()),
            created_at: Utc::now(),
        });

        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE agents SET active_session_id = ?1, active_activation_id = ?2, session_chain_json = ?3 WHERE agent_id = ?4",
            params![
                continued_session_id.as_str(),
                continued_activation_id.as_str(),
                serde_json::to_string(&agent.session_chain)?,
                agent_id,
            ],
        )?;
        Ok(agent)
    }

    pub fn advance_agent_delivery_cursor(
        &self,
        room_id: &str,
        agent_id: &str,
        delivered_seq: u64,
    ) -> Result<RoomAgent, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE room_memberships SET
                last_delivered_seq = MAX(last_delivered_seq, ?1)
             WHERE room_id = ?2 AND agent_id = ?3",
            params![delivered_seq as i64, room_id, agent_id],
        )?;
        Self::get_agent_conn(&conn, agent_id, Some(room_id))?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))
    }

    pub fn has_system_message_for_activation(
        &self,
        room_id: &str,
        activation_id: &ActivationId,
    ) -> Result<bool, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let count: i64 = conn.query_row(
            "SELECT COUNT(1) FROM room_messages WHERE room_id = ?1 AND sender_kind = 'system' AND source_activation_id = ?2",
            params![room_id, activation_id.as_str()],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }
}
