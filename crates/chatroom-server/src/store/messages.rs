use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryPrefixItem {
    Omitted {
        count: usize,
        first_seq: u64,
        last_seq: u64,
    },
    EarlierMention(RoomMessage),
    ContextMessages(Vec<RoomMessage>),
}

#[derive(Debug, Clone)]
pub struct DirectMentionDeliveryPlan {
    pub prefix_items: Vec<DeliveryPrefixItem>,
    pub final_message: RoomMessage,
    pub delivered_messages: Vec<RoomMessage>,
}

pub fn build_direct_mention_plan(
    pool: &[RoomMessage],
    last_delivered_seq: u64,
    agent_name: &str,
    is_manager: bool,
    context_limit: usize,
) -> Option<DirectMentionDeliveryPlan> {
    let final_message = pool.last()?.clone();
    let preceding = &pool[..pool.len() - 1];
    let tail_ctx_start = preceding.len().saturating_sub(context_limit);
    let prefix_slice = &preceding[..tail_ctx_start];
    let tail_ctx = preceding[tail_ctx_start..].to_vec();

    let mut prefix_items = Vec::new();
    let mut delivered_messages = Vec::new();

    let mut omitted_count = 0usize;
    let mut omitted_first_seq = 0u64;
    let mut omitted_last_seq = 0u64;

    let flush_omitted = |items: &mut Vec<DeliveryPrefixItem>,
                         count: &mut usize,
                         first: &mut u64,
                         last: &mut u64| {
        if *count > 0 {
            items.push(DeliveryPrefixItem::Omitted {
                count: *count,
                first_seq: *first,
                last_seq: *last,
            });
            *count = 0;
            *first = 0;
            *last = 0;
        }
    };

    for m in prefix_slice {
        let is_unread_mention = m.msg_seq > last_delivered_seq
            && m.mentions.iter().any(|target| {
                target.eq_ignore_ascii_case(agent_name)
                    || (is_manager && target.eq_ignore_ascii_case("Manager"))
            });
        if is_unread_mention {
            flush_omitted(
                &mut prefix_items,
                &mut omitted_count,
                &mut omitted_first_seq,
                &mut omitted_last_seq,
            );
            delivered_messages.push(m.clone());
            prefix_items.push(DeliveryPrefixItem::EarlierMention(m.clone()));
        } else {
            if omitted_count == 0 {
                omitted_first_seq = m.msg_seq;
            }
            omitted_last_seq = m.msg_seq;
            omitted_count += 1;
        }
    }
    flush_omitted(
        &mut prefix_items,
        &mut omitted_count,
        &mut omitted_first_seq,
        &mut omitted_last_seq,
    );

    if !tail_ctx.is_empty() {
        delivered_messages.extend(tail_ctx.iter().cloned());
        prefix_items.push(DeliveryPrefixItem::ContextMessages(tail_ctx));
    }
    delivered_messages.push(final_message.clone());

    Some(DirectMentionDeliveryPlan {
        prefix_items,
        final_message,
        delivered_messages,
    })
}

impl ChatroomStore {
    #[allow(clippy::too_many_arguments)]
    pub fn append_message(
        &self,
        room_id: &str,
        sender_kind: SenderKind,
        sender_id: &str,
        sender_name: &str,
        content: String,
        mentions: Vec<String>,
        visible_to: Vec<String>,
        reply_to_seq: Option<u64>,
        is_realtime: bool,
        source_session_id: Option<SessionId>,
        source_activation_id: Option<ActivationId>,
    ) -> Result<(RoomMessage, Room), ChatStoreError> {
        let mut conn = self.conn.lock().expect("store mutex poisoned");
        let tx = conn.transaction()?;

        let mut room = Self::load_room_from_conn(&tx, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;

        room.last_msg_seq += 1;
        room.updated_at = Utc::now();
        match sender_kind {
            SenderKind::Human => room.consecutive_agent_msgs = 0,
            SenderKind::Agent => room.consecutive_agent_msgs += 1,
            SenderKind::Manager | SenderKind::System => {}
        }

        tx.execute(
            "UPDATE rooms SET last_msg_seq = ?1, consecutive_agent_msgs = ?2, updated_at = ?3 WHERE room_id = ?4",
            params![
                room.last_msg_seq as i64,
                room.consecutive_agent_msgs as i64,
                room.updated_at.to_rfc3339(),
                room_id,
            ],
        )?;

        let msg = RoomMessage {
            room_id: room_id.to_string(),
            msg_seq: room.last_msg_seq,
            message_id: format!("msg_{}", Uuid::now_v7()),
            sender_kind,
            sender_id: sender_id.to_string(),
            sender_name: sender_name.to_string(),
            content,
            mentions,
            visible_to,
            reply_to_seq,
            is_realtime,
            source_session_id,
            source_activation_id,
            created_at: room.updated_at,
        };

        tx.execute(
            "INSERT INTO room_messages (
                room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                content, mentions_json, visible_to_json, reply_to_seq, is_realtime, source_session_id, source_activation_id, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                &msg.room_id,
                msg.msg_seq as i64,
                &msg.message_id,
                msg.sender_kind.as_str(),
                &msg.sender_id,
                &msg.sender_name,
                &msg.content,
                serde_json::to_string(&msg.mentions)?,
                serde_json::to_string(&msg.visible_to)?,
                msg.reply_to_seq.map(|s| s as i64),
                i64::from(msg.is_realtime),
                msg.source_session_id.as_ref().map(|s| s.as_str()),
                msg.source_activation_id.as_ref().map(|a| a.as_str()),
                msg.created_at.to_rfc3339(),
            ],
        )?;

        // If an Agent or Manager sent this message, advance its own membership `last_delivered_seq`
        // to `msg.msg_seq` whenever there are no deliverable unread messages in `(cur_seq, msg.msg_seq)`.
        if matches!(sender_kind, SenderKind::Agent | SenderKind::Manager) {
            let agent_row: Option<(String, String, i64)> = tx
                .query_row(
                    "SELECT a.name, a.agent_kind, m.last_delivered_seq
                     FROM agents a
                     JOIN room_memberships m ON m.agent_id = a.agent_id AND m.room_id = ?1
                     WHERE a.agent_id = ?2",
                    params![room_id, sender_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((agent_name, agent_kind_str, cur_seq)) = agent_row {
                let is_mgr = AgentKind::from_str(&agent_kind_str) == AgentKind::RoomManager;
                let cur_seq_u64 = cur_seq.max(0) as u64;
                if cur_seq_u64 < msg.msg_seq {
                    let mut has_unread_gap = false;
                    let mut stmt = tx.prepare(
                        "SELECT room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                                content, mentions_json, visible_to_json, reply_to_seq, is_realtime,
                                source_session_id, source_activation_id, created_at
                         FROM room_messages
                         WHERE room_id = ?1 AND msg_seq > ?2 AND msg_seq < ?3
                         ORDER BY msg_seq ASC",
                    )?;
                    let rows = stmt.query_map(
                        params![room_id, cur_seq_u64 as i64, msg.msg_seq as i64],
                        row_to_room_message,
                    )?;
                    for row in rows {
                        let gap_msg = row?;
                        if Self::is_message_deliverable_to_member(
                            &gap_msg,
                            sender_id,
                            &agent_name,
                            is_mgr,
                        ) {
                            has_unread_gap = true;
                            break;
                        }
                    }
                    drop(stmt);
                    if !has_unread_gap {
                        tx.execute(
                            "UPDATE room_memberships SET last_delivered_seq = MAX(last_delivered_seq, ?1)
                             WHERE room_id = ?2 AND agent_id = ?3",
                            params![msg.msg_seq as i64, room_id, sender_id],
                        )?;
                    }
                }
            }
        }

        tx.commit()?;
        Ok((msg, room))
    }

    pub(super) fn list_room_messages_conn(
        conn: &Connection,
        room_id: &str,
        after_seq: u64,
    ) -> Result<Vec<RoomMessage>, ChatStoreError> {
        let mut stmt = conn.prepare(
            "SELECT room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                    content, mentions_json, visible_to_json, reply_to_seq, is_realtime, source_session_id, source_activation_id, created_at
             FROM room_messages WHERE room_id = ?1 AND msg_seq > ?2 ORDER BY msg_seq ASC",
        )?;
        let rows = stmt.query_map(params![room_id, after_seq as i64], row_to_room_message)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_room_messages(
        &self,
        room_id: &str,
        after_seq: u64,
    ) -> Result<Vec<RoomMessage>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        Self::list_room_messages_conn(&conn, room_id, after_seq)
    }

    pub fn list_room_messages_page(
        &self,
        room_id: &str,
        before_seq: Option<u64>,
        limit: u32,
    ) -> Result<RoomMessagesPageResponse, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let room = Self::load_room_from_conn(&conn, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;
        let lim = limit.clamp(1, 200) as usize;
        let fetch_lim = (lim + 1) as i64;
        let mut rows_vec = Vec::new();
        if let Some(before) = before_seq {
            let mut stmt = conn.prepare(
                "SELECT room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                        content, mentions_json, visible_to_json, reply_to_seq, is_realtime, source_session_id, source_activation_id, created_at
                 FROM room_messages
                 WHERE room_id = ?1 AND msg_seq < ?2
                 ORDER BY msg_seq DESC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![room_id, before as i64, fetch_lim],
                row_to_room_message,
            )?;
            for r in rows {
                rows_vec.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                        content, mentions_json, visible_to_json, reply_to_seq, is_realtime, source_session_id, source_activation_id, created_at
                 FROM room_messages
                 WHERE room_id = ?1
                 ORDER BY msg_seq DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![room_id, fetch_lim], row_to_room_message)?;
            for r in rows {
                rows_vec.push(r?);
            }
        }
        let has_earlier = rows_vec.len() > lim;
        if has_earlier {
            rows_vec.truncate(lim);
        }
        rows_vec.reverse();
        let earliest_seq = rows_vec.first().map(|m| m.msg_seq);
        let latest_seq = rows_vec.last().map(|m| m.msg_seq);
        let total_messages = conn.query_row(
            "SELECT COUNT(1) FROM room_messages WHERE room_id = ?1",
            params![room_id],
            |r| r.get::<_, i64>(0),
        )? as u64;
        let has_later = match (before_seq, latest_seq) {
            (Some(_), Some(last)) => conn
                .query_row(
                    "SELECT 1 FROM room_messages WHERE room_id = ?1 AND msg_seq > ?2 LIMIT 1",
                    params![room_id, last as i64],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
                .is_some(),
            (Some(before), None) => conn
                .query_row(
                    "SELECT 1 FROM room_messages WHERE room_id = ?1 AND msg_seq >= ?2 LIMIT 1",
                    params![room_id, before as i64],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
                .is_some(),
            (None, _) => false,
        };
        Ok(RoomMessagesPageResponse {
            room_id: room.room_id,
            messages: rows_vec,
            has_earlier,
            has_later,
            earliest_seq,
            latest_seq,
            total_messages,
        })
    }

    pub fn is_message_deliverable_to_agent(
        msg: &RoomMessage,
        agent_id: &str,
        agent_name: &str,
    ) -> bool {
        Self::is_message_deliverable_to_member(msg, agent_id, agent_name, false)
    }

    pub fn is_message_deliverable_to_member(
        msg: &RoomMessage,
        agent_id: &str,
        agent_name: &str,
        is_manager: bool,
    ) -> bool {
        if msg.sender_kind == SenderKind::System {
            return false;
        }
        if msg.sender_id == agent_id
            || (matches!(msg.sender_kind, SenderKind::Agent | SenderKind::Manager)
                && (msg.sender_name.eq_ignore_ascii_case(agent_name)
                    || (is_manager && msg.sender_name.eq_ignore_ascii_case("Manager"))))
        {
            return false;
        }
        msg.visible_to.is_empty()
            || msg.visible_to.iter().any(|v| {
                v.eq_ignore_ascii_case(agent_name)
                    || (is_manager && v.eq_ignore_ascii_case("Manager"))
            })
    }

    pub fn is_message_visible_to_agent(
        msg: &RoomMessage,
        agent_id: &str,
        agent_name: &str,
        is_manager: bool,
    ) -> bool {
        if msg.sender_kind == SenderKind::System {
            return false;
        }
        if msg.sender_id == agent_id {
            return true;
        }
        msg.visible_to.is_empty()
            || msg.visible_to.iter().any(|v| {
                v.eq_ignore_ascii_case(agent_name)
                    || (is_manager && v.eq_ignore_ascii_case("Manager"))
            })
    }

    pub fn list_room_messages_for_agent(
        &self,
        room_id: &str,
        after_seq: u64,
        agent_id: &str,
        agent_name: &str,
    ) -> Result<Vec<RoomMessage>, ChatStoreError> {
        let all = self.list_room_messages(room_id, after_seq)?;
        Ok(all
            .into_iter()
            .filter(|m| Self::is_message_deliverable_to_agent(m, agent_id, agent_name))
            .collect())
    }

    pub fn list_room_messages_for_member(
        &self,
        room_id: &str,
        after_seq: u64,
        agent: &RoomAgent,
    ) -> Result<Vec<RoomMessage>, ChatStoreError> {
        let is_mgr = agent.is_manager();
        let all = self.list_room_messages(room_id, after_seq)?;
        Ok(all
            .into_iter()
            .filter(|m| {
                Self::is_message_deliverable_to_member(m, &agent.agent_id, &agent.name, is_mgr)
            })
            .collect())
    }

    /// Builds the unified segmented `Unread Context + Direct Mention` delivery plan for `agent` in `room_id`:
    /// - Caps trailing `Chatroom Unread Context` before the final trigger message to `context_limit`.
    /// - Preserves any earlier undelivered `@mention` targeting `agent` in full.
    /// - Summarizes omitted spans between kept blocks via `DeliveryPrefixItem::Omitted`.
    /// - For newly joined members (`!initial_context_synced`), includes pre-join visible history up to
    ///   `context_limit` as initial context while keeping pre-join messages out of unread `@mention` matching.
    pub fn collect_direct_mention_plan(
        &self,
        room_id: &str,
        agent: &RoomAgent,
        context_limit: u32,
    ) -> Result<Option<DirectMentionDeliveryPlan>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let membership =
            Self::get_membership_conn(&conn, room_id, &agent.agent_id)?.ok_or_else(|| {
                ChatStoreError::NotFound(format!("membership {room_id}/{}", agent.agent_id))
            })?;
        let is_mgr = agent.is_manager();
        let all_msgs = Self::list_room_messages_conn(&conn, room_id, 0)?;
        let visible: Vec<RoomMessage> = all_msgs
            .into_iter()
            .filter(|m| {
                Self::is_message_deliverable_to_member(m, &agent.agent_id, &agent.name, is_mgr)
            })
            .collect();
        if visible.is_empty() {
            return Ok(None);
        }

        let pool: Vec<RoomMessage> = if !membership.initial_context_synced {
            visible
        } else {
            visible
                .into_iter()
                .filter(|m| m.msg_seq > membership.last_delivered_seq)
                .collect()
        };

        Ok(build_direct_mention_plan(
            &pool,
            membership.last_delivered_seq,
            &agent.name,
            is_mgr,
            context_limit.min(200) as usize,
        ))
    }

    pub fn set_agent_last_delivered_seq(
        &self,
        room_id: &str,
        agent_id: &str,
        delivered_seq: u64,
    ) -> Result<RoomAgent, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "UPDATE room_memberships SET last_delivered_seq = ?1 WHERE room_id = ?2 AND agent_id = ?3",
            params![delivered_seq as i64, room_id, agent_id],
        )?;
        Self::get_agent_conn(&conn, agent_id, Some(room_id))?
            .ok_or_else(|| ChatStoreError::NotFound(format!("agent {agent_id}")))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn search_room_messages_for_agent(
        &self,
        room_id: &str,
        agent: &RoomAgent,
        query: Option<&str>,
        sender: Option<&str>,
        since_ts: Option<DateTime<Utc>>,
        until_ts: Option<DateTime<Utc>>,
        page: u32,
        page_size: u32,
        sort: Option<&str>,
    ) -> Result<RoomSearchResult, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let is_mgr = agent.is_manager();
        let q_lower = query
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let sender_lower = sender
            .map(|s| s.trim().trim_start_matches('@').to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let asc = sort
            .map(|s| s.trim().eq_ignore_ascii_case("asc"))
            .unwrap_or(false);
        let order_sql = if asc { "ASC" } else { "DESC" };

        let sql = format!(
            "SELECT room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                    content, mentions_json, visible_to_json, reply_to_seq, is_realtime, source_session_id, source_activation_id, created_at
             FROM room_messages
             WHERE room_id = ?1
             ORDER BY msg_seq {order_sql}"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![room_id], row_to_room_message)?;
        let mut matched = Vec::new();
        for r in rows {
            let msg = r?;
            if !Self::is_message_visible_to_agent(&msg, &agent.agent_id, &agent.name, is_mgr) {
                continue;
            }
            if let Some(since) = since_ts {
                if msg.created_at < since {
                    continue;
                }
            }
            if let Some(until) = until_ts {
                if msg.created_at > until {
                    continue;
                }
            }
            if let Some(ref s_filter) = sender_lower {
                let s_name_lower = msg.sender_name.to_ascii_lowercase();
                let matches_sender = s_name_lower == *s_filter
                    || (msg.sender_kind == SenderKind::Manager && s_filter == "manager");
                if !matches_sender {
                    continue;
                }
            }
            if let Some(ref q) = q_lower {
                let content_match = msg.content.to_ascii_lowercase().contains(q);
                let sender_match = msg.sender_name.to_ascii_lowercase().contains(q);
                if !content_match && !sender_match {
                    continue;
                }
            }
            matched.push(msg);
        }

        let total = matched.len();
        let eff_page = page.max(1);
        let eff_size = page_size.clamp(1, 100);
        let start = ((eff_page - 1) as usize).saturating_mul(eff_size as usize);
        let end = start.saturating_add(eff_size as usize).min(total);
        let slice = if start < total {
            matched[start..end].to_vec()
        } else {
            Vec::new()
        };
        let has_more = end < total;
        Ok(RoomSearchResult {
            total,
            page: eff_page,
            page_size: eff_size,
            has_more,
            results: slice,
        })
    }

    pub fn get_room_context_slice_for_agent(
        &self,
        room_id: &str,
        agent: &RoomAgent,
        start_seq: Option<u64>,
        end_seq: Option<u64>,
        before_seq: Option<u64>,
        limit: u32,
    ) -> Result<RoomContextSliceResult, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let room = Self::load_room_from_conn(&conn, room_id)?
            .ok_or_else(|| ChatStoreError::NotFound(format!("room {room_id}")))?;
        let is_mgr = agent.is_manager();
        let lim = limit.clamp(1, 100) as usize;

        let mut stmt = conn.prepare(
            "SELECT room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                    content, mentions_json, visible_to_json, reply_to_seq, is_realtime, source_session_id, source_activation_id, created_at
             FROM room_messages
             WHERE room_id = ?1
             ORDER BY msg_seq ASC",
        )?;
        let rows = stmt.query_map(params![room_id], row_to_room_message)?;
        let mut visible = Vec::new();
        for r in rows {
            let msg = r?;
            if Self::is_message_visible_to_agent(&msg, &agent.agent_id, &agent.name, is_mgr) {
                visible.push(msg);
            }
        }

        let filtered: Vec<RoomMessage> = if start_seq.is_some() || end_seq.is_some() {
            let s = start_seq.unwrap_or(1);
            let e = end_seq.unwrap_or(u64::MAX);
            if s > e {
                return Err(ChatStoreError::InvalidInput(format!(
                    "start_seq ({s}) 不能大于 end_seq ({e})"
                )));
            }
            let in_range: Vec<RoomMessage> = visible
                .iter()
                .filter(|m| m.msg_seq >= s && m.msg_seq <= e)
                .cloned()
                .collect();
            if in_range.len() > lim {
                in_range[..lim].to_vec()
            } else {
                in_range
            }
        } else if let Some(b) = before_seq {
            let candidates: Vec<RoomMessage> =
                visible.iter().filter(|m| m.msg_seq < b).cloned().collect();
            let start = candidates.len().saturating_sub(lim);
            candidates[start..].to_vec()
        } else {
            let start = visible.len().saturating_sub(lim);
            visible[start..].to_vec()
        };

        let returned_first_seq = filtered.first().map(|m| m.msg_seq);
        let returned_last_seq = filtered.last().map(|m| m.msg_seq);
        let has_earlier = returned_first_seq
            .map(|first| visible.iter().any(|m| m.msg_seq < first))
            .unwrap_or(false);
        let has_later = returned_last_seq
            .map(|last| visible.iter().any(|m| m.msg_seq > last))
            .unwrap_or(false);

        Ok(RoomContextSliceResult {
            room_id: room.room_id,
            room_name: room.name,
            room_last_seq: room.last_msg_seq,
            messages: filtered,
            returned_first_seq,
            returned_last_seq,
            has_earlier,
            has_later,
        })
    }

    pub fn get_room_message(
        &self,
        room_id: &str,
        msg_seq: u64,
    ) -> Result<Option<RoomMessage>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                    content, mentions_json, visible_to_json, reply_to_seq, is_realtime, source_session_id, source_activation_id, created_at
             FROM room_messages WHERE room_id = ?1 AND msg_seq = ?2",
            params![room_id, msg_seq as i64],
            row_to_room_message,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn delete_room_message(
        &self,
        room_id: &str,
        msg_seq: u64,
    ) -> Result<Option<RoomMessage>, ChatStoreError> {
        let existing = self.get_room_message(room_id, msg_seq)?;
        if existing.is_some() {
            let conn = self.conn.lock().expect("store mutex poisoned");
            conn.execute(
                "DELETE FROM room_messages WHERE room_id = ?1 AND msg_seq = ?2",
                params![room_id, msg_seq as i64],
            )?;
            conn.execute(
                "DELETE FROM room_message_reads WHERE room_id = ?1 AND msg_seq = ?2",
                params![room_id, msg_seq as i64],
            )?;
        }
        Ok(existing)
    }
}
