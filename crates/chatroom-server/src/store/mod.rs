mod agents_and_reads;
mod agents_lifecycle;
mod messages;
pub use messages::{DeliveryPrefixItem, DirectMentionDeliveryPlan};
mod schedules_and_browser;
pub use schedules_and_browser::*;
mod settings_and_rooms;
#[cfg(test)]
mod tests;

use crate::schedule::*;
use crate::types::*;
use chrono::{DateTime, Utc};
use ragents_protocol::*;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum ChatStoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
}

pub struct MessageConsumptionStatus {
    pub waiting_agent_names: Vec<String>,
    pub waiting_agent_ids: Vec<String>,
    pub delivered_agent_names: Vec<String>,
    pub can_withdraw: bool,
}

pub struct RoomPendingPoolSnapshot {
    pub room: Room,
    pub agents: Vec<RoomAgent>,
    pub manager: Option<RoomAgent>,
    pub memberships: HashMap<String, RoomMembership>,
    pub messages: Vec<RoomMessage>,
    pub reads_map: HashMap<u64, Vec<(String, String)>>,
}

pub fn permission_key_for_room(room: &Room) -> (String, String) {
    match (&room.node_id, &room.workspace_path) {
        (Some(nid), Some(ws)) if !nid.trim().is_empty() && !ws.trim().is_empty() => (
            nid.trim().to_string(),
            normalize_and_resolve_workspace_path(Path::new(ws.trim()))
                .to_string_lossy()
                .into_owned(),
        ),
        _ => ("__floating__".to_string(), room.room_id.clone()),
    }
}

pub fn validate_standard_agent_name(raw: &str) -> Result<String, ChatStoreError> {
    let clean: String = raw
        .trim()
        .trim_start_matches('@')
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let lower = clean.to_ascii_lowercase();
    if clean.is_empty() || lower == "manager" || lower.ends_with("-manager") {
        return Err(ChatStoreError::InvalidInput(format!(
            "Agent 名称 '{raw}' 无效或为保留名（不允许使用 'Manager' 或以 '-Manager' 结尾）"
        )));
    }
    Ok(clean)
}

pub fn sanitize_room_name_for_manager(room_name: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in room_name.trim().trim_start_matches('@').chars() {
        let disallowed = ch.is_whitespace()
            || matches!(
                ch,
                ',' | '，' | ':' | '：' | ';' | '；' | '(' | ')' | '（' | '）' | '@' | '/' | '\\'
            );
        if disallowed {
            if !prev_underscore && !out.is_empty() {
                out.push('_');
                prev_underscore = true;
            }
        } else {
            out.push(ch);
            prev_underscore = false;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "Room".to_string()
    } else {
        trimmed
    }
}

#[derive(Debug, Clone)]
pub struct RemovedFromRoomResult {
    pub removed_agent: RoomAgent,
    pub remaining_memberships: usize,
    pub deleted_agent: bool,
    pub cleaned_permission_key: Option<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct DeletedRoomResult {
    pub manager_agent: Option<RoomAgent>,
    pub affected_agents: Vec<RemovedFromRoomResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomSearchResult {
    pub total: usize,
    pub page: u32,
    pub page_size: u32,
    pub has_more: bool,
    pub results: Vec<RoomMessage>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomContextSliceResult {
    pub room_id: String,
    pub room_name: String,
    pub room_last_seq: u64,
    pub messages: Vec<RoomMessage>,
    pub returned_first_seq: Option<u64>,
    pub returned_last_seq: Option<u64>,
    pub has_earlier: bool,
    pub has_later: bool,
}

const ROOM_SELECT_COLS: &str =
    "r.room_id, r.name, r.description, r.last_msg_seq,
     r.peek_enabled, r.peek_idle_secs, r.peek_msg_interval, r.interject_enabled,
     r.mute_probability, r.max_agent_relay_depth, r.consecutive_agent_msgs,
     r.created_at, r.updated_at, r.node_id, r.workspace_path, r.peek_idle_mode,
     r.room_prompts_json, r.room_prompts_version, r.room_prompts_updated_at, r.room_prompts_updated_by,
     r.non_peek_context_limit";

fn parse_room_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Room> {
    let mode_str: String = r.get(15)?;
    let prompts_raw: String = r.get(16)?;
    let prompts = normalize_room_prompts(
        serde_json::from_str::<Vec<String>>(&prompts_raw).unwrap_or_else(|_| vec![String::new()]),
    );
    let updated_at_opt: Option<String> = r.get(18)?;
    Ok(Room {
        room_id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        node_id: r.get(13)?,
        workspace_path: r.get(14)?,
        room_prompts: prompts,
        room_prompts_version: r.get::<_, i64>(17)? as u64,
        room_prompts_updated_at: updated_at_opt.as_deref().map(parse_dt),
        room_prompts_updated_by: r.get(19)?,
        last_msg_seq: r.get::<_, i64>(3)? as u64,
        peek_enabled: r.get::<_, i64>(4)? != 0,
        peek_idle_mode: PeekIdleMode::from_str(&mode_str),
        peek_idle_secs: r.get::<_, i64>(5)? as u64,
        peek_msg_interval: r.get::<_, i64>(6)? as u32,
        non_peek_context_limit: r.get::<_, i64>(20)?.clamp(0, 200) as u32,
        interject_enabled: r.get::<_, i64>(7)? != 0,
        mute_probability: (r.get::<_, i64>(8)?.clamp(0, 100)) as u8,
        max_agent_relay_depth: r.get::<_, i64>(9)? as u32,
        consecutive_agent_msgs: r.get::<_, i64>(10)? as u32,
        created_at: parse_dt(&r.get::<_, String>(11)?),
        updated_at: parse_dt(&r.get::<_, String>(12)?),
    })
}

#[derive(Clone)]
pub struct ChatroomStore {
    pub(super) conn: Arc<Mutex<Connection>>,
}

impl ChatroomStore {
    pub fn open(
        path: impl AsRef<Path>,
        default_model: &str,
        default_extensions: Vec<SessionExtensionOverride>,
    ) -> Result<Self, ChatStoreError> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let conn = Connection::open(path)?;
        Self::from_connection(conn, default_model, default_extensions)
    }

    pub fn open_in_memory(
        default_model: &str,
        default_extensions: Vec<SessionExtensionOverride>,
    ) -> Result<Self, ChatStoreError> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn, default_model, default_extensions)
    }

    pub(super) fn from_connection(
        conn: Connection,
        default_model: &str,
        default_extensions: Vec<SessionExtensionOverride>,
    ) -> Result<Self, ChatStoreError> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;

             CREATE TABLE IF NOT EXISTS manager_settings (
                 id                              INTEGER PRIMARY KEY CHECK (id = 1),
                 manager_model                   TEXT NOT NULL,
                 manager_system_prompt           TEXT NOT NULL,
                 default_node_id                 TEXT,
                 default_workspace_root          TEXT,
                 default_agent_model             TEXT NOT NULL,
                 default_reasoning_effort        TEXT,
                 default_reasoning_summary       TEXT,
                 default_web_search              INTEGER NOT NULL DEFAULT 0,
                 default_prompt_hint             INTEGER NOT NULL DEFAULT 0,
                 default_extensions_json         TEXT NOT NULL,
                 idle_peek_debounce_ms           INTEGER NOT NULL DEFAULT 800,
                 max_agent_relay_depth           INTEGER NOT NULL DEFAULT 0,
                 default_agent_room_lock_secs    INTEGER NOT NULL DEFAULT 3600,
                 default_non_peek_context_limit  INTEGER NOT NULL DEFAULT 10,
                 default_room_page_size          INTEGER NOT NULL DEFAULT 50,
                 updated_at                      TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS rooms (
                 room_id                 TEXT PRIMARY KEY,
                 name                    TEXT NOT NULL,
                 description             TEXT NOT NULL DEFAULT '',
                 node_id                 TEXT,
                 workspace_path          TEXT,
                 room_prompts_json       TEXT NOT NULL DEFAULT '[\"\"]',
                 room_prompts_version    INTEGER NOT NULL DEFAULT 0,
                 room_prompts_updated_at TEXT,
                 room_prompts_updated_by TEXT,
                 last_msg_seq            INTEGER NOT NULL DEFAULT 0,
                 peek_enabled            INTEGER NOT NULL DEFAULT 0,
                 peek_idle_mode          TEXT NOT NULL DEFAULT 'global',
                 peek_idle_secs          INTEGER NOT NULL DEFAULT 60,
                 peek_msg_interval       INTEGER NOT NULL DEFAULT 20,
                 non_peek_context_limit  INTEGER NOT NULL DEFAULT 10,
                 interject_enabled       INTEGER NOT NULL DEFAULT 0,
                 mute_probability        INTEGER NOT NULL DEFAULT 40,
                 max_agent_relay_depth   INTEGER NOT NULL DEFAULT 0,
                 consecutive_agent_msgs  INTEGER NOT NULL DEFAULT 0,
                 created_at              TEXT NOT NULL,
                 updated_at              TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS agents (
                 agent_id                TEXT PRIMARY KEY,
                 agent_kind              TEXT NOT NULL DEFAULT 'standard',
                 scope_room_id           TEXT REFERENCES rooms(room_id) ON DELETE CASCADE,
                 active_room_id          TEXT REFERENCES rooms(room_id) ON DELETE SET NULL,
                 room_lock_secs          INTEGER,
                 room_locked_until       TEXT,
                 pending_handoff_room_id TEXT,
                 name                    TEXT NOT NULL UNIQUE COLLATE NOCASE,
                 role_title              TEXT NOT NULL,
                 avatar                  TEXT NOT NULL,
                 persona_prompt          TEXT NOT NULL,
                 model                   TEXT NOT NULL,
                 reasoning_effort        TEXT,
                 reasoning_summary       TEXT,
                 web_search              INTEGER NOT NULL DEFAULT 0,
                 prompt_hint             INTEGER NOT NULL DEFAULT 0,
                 scheduling_json         TEXT NOT NULL,
                 root_session_id         TEXT NOT NULL,
                 active_session_id       TEXT NOT NULL,
                 session_chain_json      TEXT NOT NULL,
                 runtime_state           TEXT NOT NULL DEFAULT 'idle',
                 active_activation_id    TEXT,
                 agent_secret_token      TEXT NOT NULL,
                 created_by              TEXT NOT NULL,
                 created_at              TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_agents_active_session ON agents(active_session_id);
             CREATE INDEX IF NOT EXISTS idx_agents_active_room ON agents(active_room_id);
             CREATE INDEX IF NOT EXISTS idx_agents_scope_room ON agents(scope_room_id);

             CREATE TABLE IF NOT EXISTS room_memberships (
                 room_id                TEXT NOT NULL REFERENCES rooms(room_id) ON DELETE CASCADE,
                 agent_id               TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
                 member_order           INTEGER NOT NULL DEFAULT 0,
                 joined_at_seq          INTEGER NOT NULL DEFAULT 0,
                 initial_context_synced INTEGER NOT NULL DEFAULT 0,
                 last_delivered_seq     INTEGER NOT NULL DEFAULT 0,
                 joined_at              TEXT NOT NULL,
                 PRIMARY KEY (room_id, agent_id)
             );
             CREATE INDEX IF NOT EXISTS idx_room_memberships_agent ON room_memberships(agent_id);

             CREATE TABLE IF NOT EXISTS agent_workspace_permissions (
                 agent_id         TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
                 node_id          TEXT NOT NULL,
                 workspace_path   TEXT NOT NULL,
                 permissions_json TEXT NOT NULL,
                 updated_at       TEXT NOT NULL,
                 PRIMARY KEY (agent_id, node_id, workspace_path)
             );

             CREATE TABLE IF NOT EXISTS room_messages (
                 room_id                 TEXT NOT NULL REFERENCES rooms(room_id) ON DELETE CASCADE,
                 msg_seq                 INTEGER NOT NULL,
                 message_id              TEXT NOT NULL UNIQUE,
                 sender_kind             TEXT NOT NULL,
                 sender_id               TEXT NOT NULL,
                 sender_name             TEXT NOT NULL,
                 content                 TEXT NOT NULL,
                 mentions_json           TEXT NOT NULL DEFAULT '[]',
                 visible_to_json         TEXT NOT NULL DEFAULT '[]',
                 reply_to_seq            INTEGER,
                 is_realtime             INTEGER NOT NULL DEFAULT 1,
                 source_session_id       TEXT,
                 source_activation_id    TEXT,
                 created_at              TEXT NOT NULL,
                 PRIMARY KEY (room_id, msg_seq)
             );
             CREATE INDEX IF NOT EXISTS idx_room_messages_room_time ON room_messages(room_id, created_at, msg_seq);

             CREATE TABLE IF NOT EXISTS room_message_reads (
                 room_id    TEXT NOT NULL REFERENCES rooms(room_id) ON DELETE CASCADE,
                 msg_seq    INTEGER NOT NULL,
                 agent_id   TEXT NOT NULL,
                 agent_name TEXT NOT NULL,
                 read_at    TEXT NOT NULL,
                 PRIMARY KEY (room_id, msg_seq, agent_id)
             );
             CREATE INDEX IF NOT EXISTS idx_room_message_reads_room_seq ON room_message_reads(room_id, msg_seq);

             CREATE TABLE IF NOT EXISTS chat_users_acl (
                 user_id                 TEXT PRIMARY KEY,
                 username                TEXT NOT NULL UNIQUE,
                 display_name            TEXT NOT NULL,
                 token                   TEXT NOT NULL UNIQUE,
                 is_admin                INTEGER NOT NULL DEFAULT 0,
                 allowed_nodes_json      TEXT,
                 node_workspaces_json    TEXT NOT NULL DEFAULT '{}',
                 max_approval_scope      TEXT NOT NULL DEFAULT 'node',
                 created_at              TEXT NOT NULL,
                 updated_at              TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS agent_schedules (
                 schedule_id             TEXT PRIMARY KEY,
                 room_id                 TEXT NOT NULL REFERENCES rooms(room_id) ON DELETE CASCADE,
                 agent_id                TEXT NOT NULL REFERENCES agents(agent_id) ON DELETE CASCADE,
                 title                   TEXT NOT NULL,
                 task_prompt             TEXT NOT NULL,
                 schedule_spec_json      TEXT NOT NULL,
                 delivery_mode           TEXT NOT NULL DEFAULT 'pending',
                 enabled                 INTEGER NOT NULL DEFAULT 1,
                 max_runs                INTEGER,
                 run_count               INTEGER NOT NULL DEFAULT 0,
                 last_run_at_ms          INTEGER,
                 next_run_at_ms          INTEGER,
                 last_status             TEXT,
                 created_at              TEXT NOT NULL,
                 updated_at              TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_agent_schedules_agent ON agent_schedules(agent_id);
             CREATE INDEX IF NOT EXISTS idx_agent_schedules_due ON agent_schedules(enabled, next_run_at_ms);

             CREATE TABLE IF NOT EXISTS browser_devices (
                 browser_id         TEXT PRIMARY KEY,
                 user_id            TEXT NOT NULL,
                 device_name        TEXT NOT NULL,
                 driver_type        TEXT NOT NULL,
                 token_hash         TEXT NOT NULL UNIQUE,
                 capabilities_json  TEXT NOT NULL DEFAULT '{}',
                 created_at         TEXT NOT NULL,
                 last_seen_at       TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_browser_devices_user ON browser_devices(user_id);

             CREATE TABLE IF NOT EXISTS room_browser_bindings (
                 room_id                TEXT NOT NULL REFERENCES rooms(room_id) ON DELETE CASCADE,
                 owner_user_id          TEXT NOT NULL,
                 browser_id             TEXT NOT NULL REFERENCES browser_devices(browser_id) ON DELETE CASCADE,
                 mode                   TEXT NOT NULL DEFAULT 'active',
                 allowed_agent_ids_json TEXT NOT NULL DEFAULT '[]',
                 updated_at             TEXT NOT NULL,
                 PRIMARY KEY (room_id, owner_user_id)
             );
             CREATE INDEX IF NOT EXISTS idx_room_browser_bindings_browser ON room_browser_bindings(browser_id);

             CREATE TABLE IF NOT EXISTS browser_audit_logs (
                 id            INTEGER PRIMARY KEY AUTOINCREMENT,
                 room_id       TEXT NOT NULL REFERENCES rooms(room_id) ON DELETE CASCADE,
                 browser_id    TEXT NOT NULL,
                 owner_user_id TEXT NOT NULL,
                 agent_id      TEXT NOT NULL,
                 agent_name    TEXT NOT NULL,
                 action        TEXT NOT NULL,
                 target_url    TEXT,
                 summary       TEXT NOT NULL,
                 ok            INTEGER NOT NULL,
                 duration_ms   INTEGER NOT NULL,
                 created_at    TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_browser_audit_room_id ON browser_audit_logs(room_id, id DESC);",
        )?;

        let default_mgr_prompt = "You are @Manager, the AI Chatroom Butler, Team Architect, and Room Information Authority. \
You hold full visibility over the current room's configuration, workspace/node bindings, shared room prompts, schedules, cluster nodes, available models, and member profiles:\n\
1. Call `chatroom_room_info` whenever you need the complete live room state, member details (models, roles, persona_prompts, states), cluster nodes, or available models—especially when a working agent asks you for room or teammate information.\n\
2. When asked to recruit/add new specialist agents, call `chatroom_add_agent` for each required agent FIRST. Use the current room name + underscore `_` as a prefix for new agent names (e.g. `<RoomName>_Reviewer`, `<RoomName>_Coder`) to avoid global name collisions, and NEVER use 'Manager' or '-Manager'.\n\
3. When asked to remove/dismiss existing agents from this room, call `chatroom_remove_agent` FIRST.\n\
4. Keep `room_prompts[0]` (`chatroom_room_prompt(action='set_members')`) concise and accurate after team changes so working agents always see current member roles in their system prompt.\n\
5. Finally, call `chatroom_speak` ONCE to answer room questions, announce changes, or hand off task coordination ONLY to the Room Lead Agent (do not wake up all newly recruited agents simultaneously).";

        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT OR IGNORE INTO manager_settings (
                id, manager_model, manager_system_prompt, default_node_id, default_workspace_root,
                default_agent_model, default_extensions_json, idle_peek_debounce_ms, max_agent_relay_depth,
                default_agent_room_lock_secs, default_non_peek_context_limit, default_room_page_size, updated_at
            ) VALUES (1, ?1, ?2, NULL, NULL, ?1, ?3, 800, 0, 3600, 10, 50, ?4)",
            params![
                default_model,
                default_mgr_prompt,
                serde_json::to_string(&default_extensions)?,
                now,
            ],
        )?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn with_conn<F, R>(&self, f: F) -> Result<R, ChatStoreError>
    where
        F: FnOnce(&Connection) -> Result<R, ChatStoreError>,
    {
        let conn = self.conn.lock().expect("chatroom store mutex poisoned");
        f(&conn)
    }
}

pub(super) fn row_to_browser_device(
    r: &rusqlite::Row<'_>,
) -> rusqlite::Result<BrowserDeviceRecord> {
    let caps_str: String = r.get(5)?;
    Ok(BrowserDeviceRecord {
        browser_id: r.get(0)?,
        user_id: r.get(1)?,
        device_name: r.get(2)?,
        driver_type: r.get(3)?,
        token_hash: r.get(4)?,
        capabilities: serde_json::from_str(&caps_str).unwrap_or_else(|_| serde_json::json!({})),
        created_at: r.get(6)?,
        last_seen_at: r.get(7)?,
    })
}

pub(super) fn row_to_room_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<RoomMessage> {
    let mentions_str: String = r.get(7)?;
    let visible_str: String = r.get(8)?;
    Ok(RoomMessage {
        room_id: r.get(0)?,
        msg_seq: r.get::<_, i64>(1)? as u64,
        message_id: r.get(2)?,
        sender_kind: SenderKind::from_str(&r.get::<_, String>(3)?),
        sender_id: r.get(4)?,
        sender_name: r.get(5)?,
        content: r.get(6)?,
        mentions: serde_json::from_str(&mentions_str).unwrap_or_default(),
        visible_to: serde_json::from_str(&visible_str).unwrap_or_default(),
        reply_to_seq: r.get::<_, Option<i64>>(9)?.map(|s| s as u64),
        is_realtime: r.get::<_, i64>(10).unwrap_or(0) != 0,
        source_session_id: r.get::<_, Option<String>>(11)?.map(SessionId::new),
        source_activation_id: r.get::<_, Option<String>>(12)?.map(ActivationId::new),
        created_at: parse_dt(&r.get::<_, String>(13)?),
    })
}

pub(super) fn map_schedule_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AgentSchedule> {
    let spec_str: String = r.get(5)?;
    let spec: AgentScheduleSpec =
        serde_json::from_str(&spec_str).unwrap_or(AgentScheduleSpec::Interval {
            interval_seconds: 3600,
        });
    let summary = format_schedule_summary(&spec);
    let delivery_str: String = r.get(6)?;
    let delivery_mode = ScheduleDeliveryMode::parse(&delivery_str);
    let last_ms: Option<i64> = r.get(10)?;
    let next_ms: Option<i64> = r.get(11)?;
    Ok(AgentSchedule {
        schedule_id: r.get(0)?,
        room_id: r.get(1)?,
        agent_id: r.get(2)?,
        title: r.get(3)?,
        task_prompt: r.get(4)?,
        spec,
        schedule_summary: summary,
        delivery_mode,
        enabled: r.get::<_, i64>(7)? != 0,
        max_runs: r.get::<_, Option<i64>>(8)?.map(|v| v as u64),
        run_count: r.get::<_, i64>(9).unwrap_or(0) as u64,
        last_run_at: last_ms.and_then(DateTime::from_timestamp_millis),
        next_run_at: next_ms.and_then(DateTime::from_timestamp_millis),
        last_status: r.get(12)?,
        created_at: parse_dt(&r.get::<_, String>(13)?),
        updated_at: parse_dt(&r.get::<_, String>(14)?),
    })
}

pub(super) fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}
