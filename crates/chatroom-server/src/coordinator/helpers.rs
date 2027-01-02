use super::*;

pub(super) enum DeliveryMode {
    DirectMention,
    PeekAllowed { roll: u8 },
    PeekMuted { roll: u8 },
}

pub(super) fn format_direct_mention_plan(
    room: &Room,
    target_agent: &RoomAgent,
    plan: &crate::store::DirectMentionDeliveryPlan,
) -> String {
    let mut out = String::new();

    for item in &plan.prefix_items {
        match item {
            crate::store::DeliveryPrefixItem::Omitted {
                count,
                first_seq,
                last_seq,
            } => {
                let range = if first_seq == last_seq {
                    format!("#{first_seq}")
                } else {
                    format!("#{first_seq}..#{last_seq}")
                };
                out.push_str(&format!(
                    "[Notice: {count} earlier message(s) ({range}) omitted because room non_peek_context_limit={}. Call `chatroom_get_context` or `chatroom_search_messages` if you need earlier details.]\n\n",
                    room.non_peek_context_limit
                ));
            }
            crate::store::DeliveryPrefixItem::EarlierMention(m) => {
                out.push_str(&format!(
                    "=== [Chatroom Earlier Unread Mention (@{}) | Room: {}] ===\n",
                    target_agent.name, room.name
                ));
                out.push_str(&format_single_room_message(m));
                out.push_str("\n\n");
            }
            crate::store::DeliveryPrefixItem::ContextMessages(msgs) => {
                out.push_str(&format!(
                    "=== [Chatroom Unread Context | Room: {}] ===\n",
                    room.name
                ));
                for m in msgs {
                    out.push_str(&format_single_room_message(m));
                    out.push('\n');
                }
                out.push('\n');
            }
        }
    }

    let last_msg = &plan.final_message;
    out.push_str(&format!(
        "=== [Chatroom Direct Mention (@{}) | Action Required] ===\n",
        target_agent.name
    ));
    out.push_str(&format_single_room_message(last_msg));
    if target_agent.prompt_hint {
        if last_msg.sender_kind == SenderKind::Human {
            out.push_str(
                "\n\n(Hint: Complete any needed actions, then call `chatroom_speak` if a reply is expected; only `mentions` agents who must act next.)",
            );
        } else {
            out.push_str(
                "\n\n(Hint: Call `chatroom_speak` if you need to report results, summarize back to @Human, or hand off next steps; otherwise finish silently.)",
            );
        }
    }

    out
}

pub(super) fn format_delivery_payload(
    room: &Room,
    target_agent: &RoomAgent,
    unread_messages: &[RoomMessage],
    mode: DeliveryMode,
) -> String {
    let mut out = String::new();

    match mode {
        DeliveryMode::DirectMention => {
            if unread_messages.len() > 1 {
                out.push_str(&format!(
                    "=== [Chatroom Unread Context | Room: {}] ===\n",
                    room.name
                ));
                for m in &unread_messages[..unread_messages.len() - 1] {
                    out.push_str(&format_single_room_message(m));
                    out.push('\n');
                }
                out.push('\n');
            }
            let last_msg = unread_messages.last().unwrap();
            out.push_str(&format!(
                "=== [Chatroom Direct Mention (@{}) | Action Required] ===\n",
                target_agent.name
            ));
            out.push_str(&format_single_room_message(last_msg));
            if target_agent.prompt_hint {
                if last_msg.sender_kind == SenderKind::Human {
                    out.push_str(
                        "\n\n(Hint: Complete any needed actions, then call `chatroom_speak` if a reply is expected; only `mentions` agents who must act next.)",
                    );
                } else {
                    out.push_str(
                        "\n\n(Hint: Call `chatroom_speak` if you need to report results, summarize back to @Human, or hand off next steps; otherwise finish silently.)",
                    );
                }
            }
        }
        DeliveryMode::PeekAllowed { roll } => {
            out.push_str(&format!(
                "=== [Chatroom Unread Peek | Room: {} | Roll: {}] ===\n",
                room.name, roll
            ));
            for m in unread_messages {
                out.push_str(&format_single_room_message(m));
                out.push('\n');
            }
            if target_agent.prompt_hint {
                out.push_str(
                    "\n(Hint: Idle peek turn. Call `chatroom_speak` only if you have high-value incremental insight; otherwise finish silently.)",
                );
            }
        }
        DeliveryMode::PeekMuted { roll } => {
            out.push_str(&format!(
                "=== [Chatroom Unread Peek | Room: {} | Roll: {} (Muted - chatroom_speak disabled)] ===\n",
                room.name, roll
            ));
            for m in unread_messages {
                out.push_str(&format_single_room_message(m));
                out.push('\n');
            }
            if target_agent.prompt_hint {
                out.push_str(
                    "\n(Hint: Read-only observation turn (`chatroom_speak` disabled); absorb context and finish with a brief private note.)",
                );
            }
        }
    }

    out
}

pub(super) fn is_peek_countable_message(m: &RoomMessage) -> bool {
    if m.sender_kind == SenderKind::Manager || m.sender_kind == SenderKind::System {
        return false;
    }
    // Messages addressed exclusively to @Manager also do not count toward peek_msg_interval
    if !m.mentions.is_empty() && m.mentions.iter().all(|t| t.eq_ignore_ascii_case("Manager")) {
        return false;
    }
    true
}

pub(super) fn format_single_room_message(m: &RoomMessage) -> String {
    let time_str = m.created_at.format("%H:%M:%S");
    let reply_part = match m.reply_to_seq {
        Some(r) => format!(" (reply to #{r})"),
        None => String::new(),
    };
    let mention_part = if m.mentions.is_empty() {
        String::new()
    } else {
        let tags: Vec<String> = m.mentions.iter().map(|n| format!("@{n}")).collect();
        format!(" -> {}", tags.join(" "))
    };
    let sender_label = if m.sender_kind == SenderKind::Manager {
        "Manager"
    } else {
        m.sender_name.as_str()
    };
    let visibility_part = if m.visible_to.is_empty() {
        String::new()
    } else {
        let mut vis_tags = vec![format!("@{sender_label}")];
        for v in &m.visible_to {
            if !v.eq_ignore_ascii_case(sender_label) {
                vis_tags.push(format!("@{v}"));
            }
        }
        format!(
            " [🔒 Private Whisper visible ONLY to: {}]",
            vis_tags.join(", ")
        )
    };
    format!(
        "[#{} | {} | {}{}{}{}]: {}",
        m.msg_seq, time_str, sender_label, mention_part, visibility_part, reply_part, m.content
    )
}

pub fn resolve_explicit_mentions(
    explicit_mentions: &[String],
    room_agents: &[RoomAgent],
    exclude_self_name: Option<&str>,
    manager_stored_name: Option<&str>,
) -> Vec<String> {
    let mut found = Vec::new();
    let mut push_unique = |canonical: String| {
        if let Some(self_name) = exclude_self_name {
            if canonical.eq_ignore_ascii_case(self_name) {
                return;
            }
        }
        if !found
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&canonical))
        {
            found.push(canonical);
        }
    };

    for exp in explicit_mentions {
        let cleaned = exp.trim().trim_start_matches('@');
        if cleaned.eq_ignore_ascii_case("Manager")
            || manager_stored_name
                .map(|mn| cleaned.eq_ignore_ascii_case(mn))
                .unwrap_or(false)
        {
            push_unique("Manager".to_string());
        } else if cleaned.eq_ignore_ascii_case("Human") {
            push_unique("Human".to_string());
        } else if let Some(ag) = room_agents
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(cleaned))
        {
            push_unique(ag.name.clone());
        }
    }

    found
}

pub fn strip_leading_redundant_mentions(content: &str, mentions: &[String]) -> String {
    if mentions.is_empty() {
        return content.to_string();
    }
    let mut rest = content.trim_start();
    loop {
        if !rest.starts_with('@') {
            break;
        }
        let after_at = &rest[1..];
        let mut matched_len = None;
        for m in mentions {
            if after_at.len() >= m.len() && after_at[..m.len()].eq_ignore_ascii_case(m) {
                let next_ch = after_at[m.len()..].chars().next();
                if next_ch
                    .map(|c| !c.is_alphanumeric() && c != '_' && c != '-')
                    .unwrap_or(true)
                {
                    matched_len = Some(m.len());
                    break;
                }
            }
        }
        if let Some(len) = matched_len {
            rest = after_at[len..].trim_start_matches(|c: char| {
                c.is_whitespace() || c == ',' || c == '，' || c == ':' || c == '：'
            });
        } else {
            break;
        }
    }
    if rest.is_empty() {
        content.to_string()
    } else {
        rest.to_string()
    }
}

pub fn parse_mentions(
    content: &str,
    explicit_mentions: &[String],
    room_agents: &[RoomAgent],
    manager_stored_name: Option<&str>,
) -> Vec<String> {
    let mut found = Vec::new();
    let mut push_unique = |canonical: String| {
        if !found
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&canonical))
        {
            found.push(canonical);
        }
    };

    for exp in explicit_mentions {
        let cleaned = exp.trim().trim_start_matches('@');
        if cleaned.eq_ignore_ascii_case("Manager")
            || manager_stored_name
                .map(|mn| cleaned.eq_ignore_ascii_case(mn))
                .unwrap_or(false)
        {
            push_unique("Manager".to_string());
        } else if cleaned.eq_ignore_ascii_case("Human") {
            push_unique("Human".to_string());
        } else if let Some(ag) = room_agents
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(cleaned))
        {
            push_unique(ag.name.clone());
        }
    }

    // Only extract @mentions from the LEADING prefix of `content` (e.g. "@Manager @Judge hello..."),
    // never from `@Name` references buried inside the body text or rule descriptions!
    let mut rest = content.trim_start();
    while rest.starts_with('@') {
        let after_at = &rest[1..];
        let token_len = after_at
            .find(|c: char| {
                c.is_whitespace()
                    || c == ','
                    || c == '，'
                    || c == ':'
                    || c == '：'
                    || c == ')'
                    || c == '）'
            })
            .unwrap_or(after_at.len());
        let candidate = &after_at[..token_len];
        if candidate.is_empty() {
            break;
        }
        if candidate.eq_ignore_ascii_case("Manager")
            || manager_stored_name
                .map(|mn| candidate.eq_ignore_ascii_case(mn))
                .unwrap_or(false)
        {
            push_unique("Manager".to_string());
        } else if candidate.eq_ignore_ascii_case("Human") {
            push_unique("Human".to_string());
        } else if let Some(ag) = room_agents
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(candidate))
        {
            push_unique(ag.name.clone());
        } else {
            break;
        }
        rest = after_at[token_len..].trim_start_matches(|c: char| {
            c.is_whitespace() || c == ',' || c == '，' || c == ':' || c == '：'
        });
    }

    found
}

pub(super) fn parse_flexible_datetime(
    raw: &str,
    is_end_bound: bool,
) -> Result<chrono::DateTime<Utc>, String> {
    let trimmed = raw.trim();
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&Utc));
    }
    let cst = chrono::FixedOffset::east_opt(DEFAULT_TZ_OFFSET_MINUTES * 60)
        .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
    if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
        if let Some(dt) = ndt.and_local_timezone(cst).single() {
            return Ok(dt.with_timezone(&Utc));
        }
    }
    if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M") {
        if let Some(dt) = ndt.and_local_timezone(cst).single() {
            return Ok(dt.with_timezone(&Utc));
        }
    }
    if let Ok(nd) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let time = if is_end_bound {
            chrono::NaiveTime::from_hms_opt(23, 59, 59).unwrap()
        } else {
            chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap()
        };
        let ndt = nd.and_time(time);
        if let Some(dt) = ndt.and_local_timezone(cst).single() {
            return Ok(dt.with_timezone(&Utc));
        }
    }
    Err(format!(
        "invalid datetime '{raw}' (expected RFC3339, 'YYYY-MM-DD HH:MM:SS', 'YYYY-MM-DD HH:MM', or 'YYYY-MM-DD')"
    ))
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    if a_bytes.len() != b_bytes.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a_bytes.iter().zip(b_bytes.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(super) fn build_chatroom_queue_metadata(
    unread: &[RoomMessage],
    source: &str,
    include_primary_msg_seq: bool,
) -> BTreeMap<String, String> {
    let mut meta = BTreeMap::new();
    meta.insert("source".to_string(), source.to_string());
    if !unread.is_empty() {
        let seqs = unread
            .iter()
            .map(|m| m.msg_seq.to_string())
            .collect::<Vec<_>>()
            .join(",");
        meta.insert("msg_seqs".to_string(), seqs);
        if let Some(last) = unread.last() {
            meta.insert("sender_name".to_string(), last.sender_name.clone());
            if include_primary_msg_seq {
                meta.insert("primary_msg_seq".to_string(), last.msg_seq.to_string());
            }
            let preview_raw = if unread.len() == 1 {
                last.content.clone()
            } else {
                format!("({} 条未读) {}", unread.len(), last.content)
            };
            let trimmed = preview_raw.trim();
            let mut preview: String = trimmed.chars().take(180).collect();
            if trimmed.chars().count() > 180 {
                preview.push_str("...");
            }
            meta.insert("preview".to_string(), preview);
        }
    }
    meta
}

pub(super) fn format_room_prompts_response(room: &Room) -> serde_json::Value {
    let announcements: Vec<serde_json::Value> = room
        .room_prompts
        .iter()
        .enumerate()
        .skip(1)
        .map(|(idx, text)| {
            serde_json::json!({
                "index": idx,
                "content": text,
            })
        })
        .collect();
    serde_json::json!({
        "ok": true,
        "room_id": room.room_id,
        "version": room.room_prompts_version,
        "members_info": room.room_prompts.first().cloned().unwrap_or_default(),
        "announcements": announcements,
        "room_prompts": room.room_prompts,
        "updated_at": room.room_prompts_updated_at,
        "updated_by": room.room_prompts_updated_by,
    })
}

pub(super) fn describe_room_prompt_action(action: &str, index: Option<usize>) -> String {
    match action.trim().to_ascii_lowercase().as_str() {
        "set_members" => "更新了 [0] 成员信息".to_string(),
        "add" => "追加了一条房间公告".to_string(),
        "update" => format!("更新了第 [{}] 条公告", index.unwrap_or(0)),
        "remove" => format!("删除了第 [{}] 条公告", index.unwrap_or(0)),
        "clear_announcements" => "清空了全部房间公告".to_string(),
        "replace_all" => "更新了房间公共 Prompt 列表".to_string(),
        other => format!("执行了 {other}"),
    }
}

pub(super) fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub(super) fn content_block_fingerprints(blocks: &[MessageContent]) -> Vec<u64> {
    blocks
        .iter()
        .filter_map(|b| match b {
            MessageContent::InputText { text }
            | MessageContent::OutputText { text, .. }
            | MessageContent::PlainText { text } => Some(fnv1a_64(text.as_bytes())),
            _ => None,
        })
        .collect()
}

pub(super) fn items_text_fingerprints(items: &[openresponses_rust::Item]) -> HashSet<u64> {
    let mut out = HashSet::new();
    for item in items {
        if let openresponses_rust::Item::Message { content, .. } = item {
            for fp in content_block_fingerprints(content) {
                out.insert(fp);
            }
        }
    }
    out
}
