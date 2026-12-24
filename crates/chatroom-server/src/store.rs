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
     r.room_prompts_json, r.room_prompts_version, r.room_prompts_updated_at, r.room_prompts_updated_by";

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
    conn: Arc<Mutex<Connection>>,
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

    fn from_connection(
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
                 default_agent_join_context_limit INTEGER NOT NULL DEFAULT 10,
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
                 initial_context_limit  INTEGER NOT NULL DEFAULT 10,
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
                 is_realtime             INTEGER NOT NULL DEFAULT 0,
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
                default_agent_room_lock_secs, default_agent_join_context_limit, default_room_page_size, updated_at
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

    pub fn get_manager_settings(&self) -> Result<ManagerSettings, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let row = conn.query_row(
            "SELECT manager_model, manager_system_prompt, default_node_id, default_workspace_root,
                    default_agent_model, default_reasoning_effort, default_reasoning_summary,
                    default_web_search, default_prompt_hint, default_extensions_json,
                    idle_peek_debounce_ms, max_agent_relay_depth,
                    default_agent_room_lock_secs, default_agent_join_context_limit, default_room_page_size,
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
            default_agent_join_context_limit: row.13.clamp(0, 200) as u32,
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
        if let Some(ctx_limit) = patch.default_agent_join_context_limit {
            current.default_agent_join_context_limit = ctx_limit.min(200);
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
                default_agent_join_context_limit = ?14,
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
                current.default_agent_join_context_limit as i64,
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
            default_agent_join_context_limit: None,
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
                peek_enabled, peek_idle_mode, peek_idle_secs, peek_msg_interval, interject_enabled,
                mute_probability, max_agent_relay_depth, consecutive_agent_msgs,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, NULL, ?4, ?5, ?6, ?7, 0, 0, 'global', 60, 20, 0, 40, ?8, 0, ?9, ?9)",
            params![
                &room.room_id,
                &room.name,
                &room.description,
                serde_json::to_string(&room.room_prompts)?,
                room.room_prompts_version as i64,
                room.room_prompts_updated_at.map(|dt| dt.to_rfc3339()),
                &room.room_prompts_updated_by,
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

    fn load_room_from_conn(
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
                interject_enabled = ?7,
                mute_probability = ?8,
                max_agent_relay_depth = ?9,
                updated_at = ?10
             WHERE room_id = ?11",
            params![
                &room.name,
                &room.description,
                i64::from(room.peek_enabled),
                room.peek_idle_mode.as_str(),
                room.peek_idle_secs as i64,
                room.peek_msg_interval as i64,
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

    const AGENT_SELECT_COLS: &str =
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

    fn row_to_agent(r: &rusqlite::Row<'_>) -> rusqlite::Result<RoomAgent> {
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

    fn get_agent_conn(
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

    fn list_room_agents_conn(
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

    fn get_room_manager_agent_conn(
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

    fn list_agent_joined_rooms_conn(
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

    fn get_membership_conn(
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

    fn list_room_memberships_conn(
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

    fn record_message_reads_conn(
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

    fn list_room_message_reads_conn(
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

    fn list_room_messages_conn(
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

    /// Collects the message batch when `agent` enters `room_id`:
    /// - Always delivers from the earliest unread `@` mention (if any) through the latest message.
    /// - When no unread `@` mention exists (or `@` is within the last N messages), truncates to
    ///   the latest `initial_context_limit` (default 10) visible/unread messages.
    pub fn collect_room_entry_messages(
        &self,
        room_id: &str,
        agent: &RoomAgent,
        fallback_limit: u32,
    ) -> Result<Vec<RoomMessage>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let membership =
            Self::get_membership_conn(&conn, room_id, &agent.agent_id)?.ok_or_else(|| {
                ChatStoreError::NotFound(format!("membership {room_id}/{}", agent.agent_id))
            })?;
        let is_mgr = agent.is_manager();
        let limit = if membership.initial_context_limit > 0 {
            membership.initial_context_limit as usize
        } else {
            fallback_limit.max(1) as usize
        };

        let mut stmt = conn.prepare(
            "SELECT room_id, msg_seq, message_id, sender_kind, sender_id, sender_name,
                    content, mentions_json, visible_to_json, reply_to_seq, is_realtime, source_session_id, source_activation_id, created_at
             FROM room_messages WHERE room_id = ?1 ORDER BY msg_seq ASC",
        )?;
        let rows = stmt.query_map(params![room_id], row_to_room_message)?;
        let mut all = Vec::new();
        for r in rows {
            let msg = r?;
            if Self::is_message_deliverable_to_member(&msg, &agent.agent_id, &agent.name, is_mgr) {
                all.push(msg);
            }
        }
        if all.is_empty() {
            return Ok(Vec::new());
        }

        let unread: Vec<RoomMessage> = all
            .iter()
            .filter(|m| m.msg_seq > membership.last_delivered_seq)
            .cloned()
            .collect();

        let first_mention_seq = unread
            .iter()
            .find(|m| {
                m.mentions.iter().any(|target| {
                    target.eq_ignore_ascii_case(&agent.name)
                        || (is_mgr && target.eq_ignore_ascii_case("Manager"))
                })
            })
            .map(|m| m.msg_seq);

        if !membership.initial_context_synced {
            // First time this agent enters `room_id`: show up to latest `limit` messages,
            // or from the earliest post-join unread @mention if earlier than that tail window.
            let tail_start_idx = all.len().saturating_sub(limit);
            let tail_start_seq = all[tail_start_idx].msg_seq;
            let effective_start_seq = match first_mention_seq {
                Some(m_seq) => m_seq.min(tail_start_seq),
                None => tail_start_seq,
            };
            return Ok(all
                .into_iter()
                .filter(|m| m.msg_seq >= effective_start_seq)
                .collect());
        }

        // Re-entering a previously visited room: look strictly at unread messages (> last_delivered_seq).
        if unread.is_empty() {
            return Ok(Vec::new());
        }
        let tail_start_idx = unread.len().saturating_sub(limit);
        let start_idx = match first_mention_seq {
            Some(m_seq) => unread
                .iter()
                .position(|m| m.msg_seq == m_seq)
                .unwrap_or(tail_start_idx)
                .min(tail_start_idx),
            None => tail_start_idx,
        };
        Ok(unread[start_idx..].to_vec())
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

    pub fn insert_agent_schedule(
        &self,
        schedule: AgentSchedule,
    ) -> Result<AgentSchedule, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let spec_json = serde_json::to_string(&schedule.spec)?;
        let last_ms = schedule.last_run_at.map(|d| d.timestamp_millis());
        let next_ms = schedule.next_run_at.map(|d| d.timestamp_millis());
        conn.execute(
            "INSERT INTO agent_schedules (
                schedule_id, room_id, agent_id, title, task_prompt, schedule_spec_json,
                delivery_mode, enabled, max_runs, run_count, last_run_at_ms, next_run_at_ms, last_status,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                schedule.schedule_id,
                schedule.room_id,
                schedule.agent_id,
                schedule.title,
                schedule.task_prompt,
                spec_json,
                schedule.delivery_mode.as_str(),
                if schedule.enabled { 1i64 } else { 0i64 },
                schedule.max_runs.map(|v| v as i64),
                schedule.run_count as i64,
                last_ms,
                next_ms,
                schedule.last_status,
                schedule.created_at.to_rfc3339(),
                schedule.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(schedule)
    }

    pub fn get_agent_schedule(
        &self,
        schedule_id: &str,
    ) -> Result<Option<AgentSchedule>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT schedule_id, room_id, agent_id, title, task_prompt, schedule_spec_json,
                    delivery_mode, enabled, max_runs, run_count, last_run_at_ms, next_run_at_ms, last_status,
                    created_at, updated_at
             FROM agent_schedules WHERE schedule_id = ?1",
            params![schedule_id],
            map_schedule_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_agent_schedules(
        &self,
        agent_id: &str,
    ) -> Result<Vec<AgentSchedule>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT schedule_id, room_id, agent_id, title, task_prompt, schedule_spec_json,
                    delivery_mode, enabled, max_runs, run_count, last_run_at_ms, next_run_at_ms, last_status,
                    created_at, updated_at
             FROM agent_schedules WHERE agent_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![agent_id], map_schedule_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn count_active_agent_schedules(&self, agent_id: &str) -> Result<u32, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM agent_schedules WHERE agent_id = ?1 AND enabled = 1",
            params![agent_id],
            |r| r.get(0),
        )?;
        Ok(count.max(0) as u32)
    }

    pub fn list_due_agent_schedules(
        &self,
        now_ms: i64,
    ) -> Result<Vec<AgentSchedule>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT schedule_id, room_id, agent_id, title, task_prompt, schedule_spec_json,
                    delivery_mode, enabled, max_runs, run_count, last_run_at_ms, next_run_at_ms, last_status,
                    created_at, updated_at
             FROM agent_schedules
             WHERE enabled = 1 AND next_run_at_ms IS NOT NULL AND next_run_at_ms <= ?1
             ORDER BY next_run_at_ms ASC",
        )?;
        let rows = stmt.query_map(params![now_ms], map_schedule_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn update_agent_schedule(
        &self,
        schedule: &AgentSchedule,
    ) -> Result<AgentSchedule, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let spec_json = serde_json::to_string(&schedule.spec)?;
        let last_ms = schedule.last_run_at.map(|d| d.timestamp_millis());
        let next_ms = schedule.next_run_at.map(|d| d.timestamp_millis());
        let changed = conn.execute(
            "UPDATE agent_schedules
             SET title = ?1, task_prompt = ?2, schedule_spec_json = ?3,
                 delivery_mode = ?4, enabled = ?5, max_runs = ?6, run_count = ?7,
                 last_run_at_ms = ?8, next_run_at_ms = ?9, last_status = ?10, updated_at = ?11
             WHERE schedule_id = ?12",
            params![
                schedule.title,
                schedule.task_prompt,
                spec_json,
                schedule.delivery_mode.as_str(),
                if schedule.enabled { 1i64 } else { 0i64 },
                schedule.max_runs.map(|v| v as i64),
                schedule.run_count as i64,
                last_ms,
                next_ms,
                schedule.last_status,
                schedule.updated_at.to_rfc3339(),
                schedule.schedule_id,
            ],
        )?;
        if changed == 0 {
            return Err(ChatStoreError::NotFound(format!(
                "schedule {}",
                schedule.schedule_id
            )));
        }
        Ok(schedule.clone())
    }

    pub fn delete_agent_schedule(
        &self,
        schedule_id: &str,
        agent_id: &str,
    ) -> Result<Option<AgentSchedule>, ChatStoreError> {
        let existing = self.get_agent_schedule(schedule_id)?;
        let Some(sched) = existing else {
            return Ok(None);
        };
        if sched.agent_id != agent_id {
            return Ok(None);
        }
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "DELETE FROM agent_schedules WHERE schedule_id = ?1 AND agent_id = ?2",
            params![schedule_id, agent_id],
        )?;
        Ok(Some(sched))
    }

    pub fn insert_browser_device(
        &self,
        device: &BrowserDeviceRecord,
    ) -> Result<(), ChatStoreError> {
        let caps_json = serde_json::to_string(&device.capabilities)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO browser_devices (
                    browser_id, user_id, device_name, driver_type, token_hash,
                    capabilities_json, created_at, last_seen_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    device.browser_id,
                    device.user_id,
                    device.device_name,
                    device.driver_type,
                    device.token_hash,
                    caps_json,
                    device.created_at,
                    device.last_seen_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn get_browser_device(
        &self,
        browser_id: &str,
    ) -> Result<Option<BrowserDeviceRecord>, ChatStoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT browser_id, user_id, device_name, driver_type, token_hash, capabilities_json, created_at, last_seen_at
                 FROM browser_devices WHERE browser_id = ?1",
                params![browser_id],
                row_to_browser_device,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn get_browser_device_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<BrowserDeviceRecord>, ChatStoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT browser_id, user_id, device_name, driver_type, token_hash, capabilities_json, created_at, last_seen_at
                 FROM browser_devices WHERE token_hash = ?1",
                params![token_hash],
                row_to_browser_device,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn list_user_browser_devices(
        &self,
        user_id: &str,
    ) -> Result<Vec<BrowserDeviceRecord>, ChatStoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT browser_id, user_id, device_name, driver_type, token_hash, capabilities_json, created_at, last_seen_at
                 FROM browser_devices WHERE user_id = ?1 ORDER BY created_at DESC",
            )?;
            let rows = stmt.query_map(params![user_id], row_to_browser_device)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn touch_browser_device(
        &self,
        browser_id: &str,
        device_name: Option<&str>,
        capabilities: Option<&serde_json::Value>,
    ) -> Result<(), ChatStoreError> {
        let now = Utc::now().to_rfc3339();
        let caps_json = capabilities.map(serde_json::to_string).transpose()?;
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE browser_devices
                 SET last_seen_at = ?1,
                     device_name = COALESCE(?2, device_name),
                     capabilities_json = COALESCE(?3, capabilities_json)
                 WHERE browser_id = ?4",
                params![now, device_name, caps_json, browser_id],
            )?;
            Ok(())
        })
    }

    pub fn delete_browser_device(&self, browser_id: &str) -> Result<Vec<String>, ChatStoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT room_id FROM room_browser_bindings WHERE browser_id = ?1",
            )?;
            let rows = stmt.query_map(params![browser_id], |r| r.get::<_, String>(0))?;
            let mut affected_rooms = Vec::new();
            for r in rows {
                affected_rooms.push(r?);
            }
            conn.execute(
                "DELETE FROM browser_devices WHERE browser_id = ?1",
                params![browser_id],
            )?;
            Ok(affected_rooms)
        })
    }

    pub fn upsert_room_browser_binding(
        &self,
        room_id: &str,
        owner_user_id: &str,
        browser_id: &str,
        mode: &str,
        allowed_agent_ids: &[String],
    ) -> Result<RoomBrowserBindingRecord, ChatStoreError> {
        let now = Utc::now().to_rfc3339();
        let allowed_json = serde_json::to_string(allowed_agent_ids)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO room_browser_bindings (
                    room_id, owner_user_id, browser_id, mode, allowed_agent_ids_json, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                ON CONFLICT(room_id, owner_user_id) DO UPDATE SET
                    browser_id = excluded.browser_id,
                    mode = excluded.mode,
                    allowed_agent_ids_json = excluded.allowed_agent_ids_json,
                    updated_at = excluded.updated_at",
                params![room_id, owner_user_id, browser_id, mode, allowed_json, now],
            )?;
            Ok(RoomBrowserBindingRecord {
                room_id: room_id.to_string(),
                owner_user_id: owner_user_id.to_string(),
                browser_id: browser_id.to_string(),
                mode: mode.to_string(),
                allowed_agent_ids: allowed_agent_ids.to_vec(),
                updated_at: now,
            })
        })
    }

    pub fn delete_room_browser_binding(
        &self,
        room_id: &str,
        owner_user_id: &str,
    ) -> Result<bool, ChatStoreError> {
        self.with_conn(|conn| {
            let n = conn.execute(
                "DELETE FROM room_browser_bindings WHERE room_id = ?1 AND owner_user_id = ?2",
                params![room_id, owner_user_id],
            )?;
            Ok(n > 0)
        })
    }

    pub fn list_room_browser_bindings(
        &self,
        room_id: &str,
    ) -> Result<Vec<RoomBrowserBindingWithDevice>, ChatStoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT b.room_id, b.owner_user_id, b.browser_id, b.mode, b.allowed_agent_ids_json, b.updated_at,
                        d.device_name, d.driver_type, d.last_seen_at,
                        COALESCE(u.username, b.owner_user_id), COALESCE(u.display_name, b.owner_user_id)
                 FROM room_browser_bindings b
                 JOIN browser_devices d ON d.browser_id = b.browser_id
                 LEFT JOIN chat_users_acl u ON u.user_id = b.owner_user_id
                 WHERE b.room_id = ?1
                 ORDER BY b.updated_at DESC",
            )?;
            let rows = stmt.query_map(params![room_id], |r| {
                let allowed_str: String = r.get(4)?;
                Ok(RoomBrowserBindingWithDevice {
                    room_id: r.get(0)?,
                    owner_user_id: r.get(1)?,
                    browser_id: r.get(2)?,
                    mode: r.get(3)?,
                    allowed_agent_ids: serde_json::from_str(&allowed_str).unwrap_or_default(),
                    updated_at: r.get(5)?,
                    device_name: r.get(6)?,
                    driver_type: r.get(7)?,
                    last_seen_at: r.get(8)?,
                    owner_username: r.get(9)?,
                    owner_display_name: r.get(10)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn list_rooms_bound_to_browser(
        &self,
        browser_id: &str,
    ) -> Result<Vec<String>, ChatStoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT room_id FROM room_browser_bindings WHERE browser_id = ?1",
            )?;
            let rows = stmt.query_map(params![browser_id], |r| r.get::<_, String>(0))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn insert_browser_audit_log(
        &self,
        entry: &NewBrowserAuditLog<'_>,
    ) -> Result<i64, ChatStoreError> {
        let now = Utc::now().to_rfc3339();
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO browser_audit_logs (
                    room_id, browser_id, owner_user_id, agent_id, agent_name,
                    action, target_url, summary, ok, duration_ms, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    entry.room_id,
                    entry.browser_id,
                    entry.owner_user_id,
                    entry.agent_id,
                    entry.agent_name,
                    entry.action,
                    entry.target_url,
                    entry.summary,
                    if entry.ok { 1 } else { 0 },
                    entry.duration_ms as i64,
                    now,
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })
    }

    pub fn list_room_browser_audit_logs(
        &self,
        room_id: &str,
        limit: usize,
    ) -> Result<Vec<BrowserAuditLogRecord>, ChatStoreError> {
        let lim = limit.clamp(1, 200) as i64;
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, room_id, browser_id, owner_user_id, agent_id, agent_name,
                        action, target_url, summary, ok, duration_ms, created_at
                 FROM browser_audit_logs
                 WHERE room_id = ?1
                 ORDER BY id DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![room_id, lim], |r| {
                Ok(BrowserAuditLogRecord {
                    id: r.get(0)?,
                    room_id: r.get(1)?,
                    browser_id: r.get(2)?,
                    owner_user_id: r.get(3)?,
                    agent_id: r.get(4)?,
                    agent_name: r.get(5)?,
                    action: r.get(6)?,
                    target_url: r.get(7)?,
                    summary: r.get(8)?,
                    ok: r.get::<_, i64>(9)? != 0,
                    duration_ms: r.get::<_, i64>(10).unwrap_or(0).max(0) as u64,
                    created_at: r.get(11)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserDeviceRecord {
    pub browser_id: String,
    pub user_id: String,
    pub device_name: String,
    pub driver_type: String,
    #[serde(skip_serializing)]
    pub token_hash: String,
    pub capabilities: serde_json::Value,
    pub created_at: String,
    pub last_seen_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomBrowserBindingRecord {
    pub room_id: String,
    pub owner_user_id: String,
    pub browser_id: String,
    pub mode: String,
    pub allowed_agent_ids: Vec<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomBrowserBindingWithDevice {
    pub room_id: String,
    pub owner_user_id: String,
    pub owner_username: String,
    pub owner_display_name: String,
    pub browser_id: String,
    pub device_name: String,
    pub driver_type: String,
    pub mode: String,
    pub allowed_agent_ids: Vec<String>,
    pub last_seen_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct NewBrowserAuditLog<'a> {
    pub room_id: &'a str,
    pub browser_id: &'a str,
    pub owner_user_id: &'a str,
    pub agent_id: &'a str,
    pub agent_name: &'a str,
    pub action: &'a str,
    pub target_url: Option<&'a str>,
    pub summary: &'a str,
    pub ok: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserAuditLogRecord {
    pub id: i64,
    pub room_id: String,
    pub browser_id: String,
    pub owner_user_id: String,
    pub agent_id: String,
    pub agent_name: String,
    pub action: String,
    pub target_url: Option<String>,
    pub summary: String,
    pub ok: bool,
    pub duration_ms: u64,
    pub created_at: String,
}

fn row_to_browser_device(r: &rusqlite::Row<'_>) -> rusqlite::Result<BrowserDeviceRecord> {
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

fn row_to_room_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<RoomMessage> {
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

fn map_schedule_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AgentSchedule> {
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

fn parse_dt(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn make_test_agent(
        id: &str,
        name: &str,
        kind: AgentKind,
        active_room_id: Option<&str>,
    ) -> RoomAgent {
        RoomAgent {
            agent_id: id.to_string(),
            room_id: active_room_id.unwrap_or_default().to_string(),
            agent_kind: kind,
            scope_room_id: if kind == AgentKind::RoomManager {
                active_room_id.map(ToString::to_string)
            } else {
                None
            },
            active_room_id: active_room_id.map(ToString::to_string),
            room_lock_secs: None,
            room_locked_until: None,
            pending_handoff_room_id: None,
            name: name.to_string(),
            role_title: "Lead".to_string(),
            avatar: "🤖".to_string(),
            persona_prompt: String::new(),
            model: "gpt-4.1-mini".to_string(),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: false,
            prompt_hint: false,
            scheduling: SchedulingMode::Floating {
                node_selector: BTreeMap::new(),
            },
            root_session_id: SessionId::new(format!("sess_{id}")),
            active_session_id: SessionId::new(format!("sess_{id}")),
            session_chain: vec![],
            last_delivered_seq: 0,
            runtime_state: AgentRuntimeState::Idle,
            active_activation_id: None,
            agent_secret_token: "tok".to_string(),
            created_by: "human".to_string(),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn test_manager_and_default_agent_model_persist_across_restarts() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("chatroom.sqlite");

        // 1. First startup seeds fallback model.
        let store1 = ChatroomStore::open(&db_path, "gemini-3.8-flash", vec![]).unwrap();
        store1
            .sync_startup_defaults("gemini-3.8-flash", vec![])
            .unwrap();
        let s1 = store1.get_manager_settings().unwrap();
        assert_eq!(s1.manager_model, "gemini-3.8-flash");
        assert_eq!(s1.default_agent_model, "gemini-3.8-flash");
        assert_eq!(s1.default_agent_room_lock_secs, 3600);
        assert_eq!(s1.default_agent_join_context_limit, 10);
        assert_eq!(s1.default_room_page_size, 50);

        // 2. User updates models in the Web UI.
        store1
            .update_manager_settings(UpdateManagerSettingsRequest {
                manager_model: Some("gemini-4-hydrogen".to_string()),
                manager_system_prompt: None,
                default_agent_model: Some("gemini-4-argon".to_string()),
                default_reasoning_effort: None,
                default_reasoning_summary: None,
                default_web_search: None,
                default_prompt_hint: None,
                default_extensions: None,
                default_node_id: None,
                default_workspace_root: None,
                idle_peek_debounce_ms: None,
                max_agent_relay_depth: None,
                default_agent_room_lock_secs: Some(1800),
                default_agent_join_context_limit: Some(15),
                default_room_page_size: Some(80),
            })
            .unwrap();
        drop(store1);

        // 3. Reopening with env/CLI fallback must NOT overwrite user-selected models.
        let store2 = ChatroomStore::open(&db_path, "gemini-3.8-flash", vec![]).unwrap();
        let s2 = store2
            .sync_startup_defaults("gemini-3.8-flash", vec![])
            .unwrap();
        assert_eq!(s2.manager_model, "gemini-4-hydrogen");
        assert_eq!(s2.default_agent_model, "gemini-4-argon");
        assert_eq!(s2.default_agent_room_lock_secs, 1800);
        assert_eq!(s2.default_agent_join_context_limit, 15);
        assert_eq!(s2.default_room_page_size, 80);
    }

    #[test]
    fn test_self_messages_excluded_from_agent_unread_and_cursor_advances_across_non_deliverable_gaps(
    ) {
        let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
        let room = store.create_room("amd-manager", "test").unwrap();

        let (moss, _) = store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_moss",
                    "MossLead",
                    AgentKind::Standard,
                    Some(&room.room_id),
                ),
                &room.room_id,
                10,
                Some(3600),
                true,
            )
            .unwrap();
        let (_gufo, _) = store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_gufo",
                    "GufoCore",
                    AgentKind::Standard,
                    Some(&room.room_id),
                ),
                &room.room_id,
                10,
                Some(3600),
                true,
            )
            .unwrap();

        // Scenario 1:
        let (m1, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Agent,
                "agt_gufo",
                "GufoCore",
                "handoff to MossLead".to_string(),
                vec!["MossLead".to_string()],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        store
            .advance_agent_delivery_cursor(&room.room_id, &moss.agent_id, m1.msg_seq)
            .unwrap();

        let (sys_msg, _) = store
            .append_message(
                &room.room_id,
                SenderKind::System,
                "system",
                "System",
                "⚠️ @MossLead 任务执行已中断".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        store
            .delete_room_message(&room.room_id, sys_msg.msg_seq)
            .unwrap();

        let (moss_reply, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Agent,
                "agt_moss",
                "MossLead",
                "已接棒启动 LoRA 微调".to_string(),
                vec![],
                vec![],
                Some(m1.msg_seq),
                false,
                None,
                None,
            )
            .unwrap();

        let moss_after_reply = store.get_agent("agt_moss").unwrap().unwrap();
        assert_eq!(moss_after_reply.last_delivered_seq, moss_reply.msg_seq);

        let (admin_q, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                "大概要多久".to_string(),
                vec!["MossLead".to_string()],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        let unread = store
            .list_room_messages_for_agent(
                &room.room_id,
                moss_after_reply.last_delivered_seq,
                &moss.agent_id,
                &moss.name,
            )
            .unwrap();
        assert_eq!(
            unread.iter().map(|m| m.msg_seq).collect::<Vec<_>>(),
            vec![admin_q.msg_seq]
        );
        store
            .advance_agent_delivery_cursor(&room.room_id, &moss.agent_id, admin_q.msg_seq)
            .unwrap();

        // Scenario 2: unread message (#5), MossLead self (#6), System (#7), Admin (#8).
        let (gufo_note, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Agent,
                "agt_gufo",
                "GufoCore",
                "顺便看下日志".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        let (_moss_self, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Agent,
                "agt_moss",
                "MossLead",
                "收到，进度正常".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        let moss_before_admin2 = store.get_agent("agt_moss").unwrap().unwrap();
        assert_eq!(moss_before_admin2.last_delivered_seq, admin_q.msg_seq);

        let (_sys2, _) = store
            .append_message(
                &room.room_id,
                SenderKind::System,
                "system",
                "System",
                "系统提示".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        let (admin_q2, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                "现在呢？".to_string(),
                vec!["MossLead".to_string()],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();

        let unread2 = store
            .list_room_messages_for_agent(
                &room.room_id,
                moss_before_admin2.last_delivered_seq,
                &moss.agent_id,
                &moss.name,
            )
            .unwrap();
        assert_eq!(
            unread2.iter().map(|m| m.msg_seq).collect::<Vec<_>>(),
            vec![gufo_note.msg_seq, admin_q2.msg_seq]
        );
    }

    #[test]
    fn test_decoupled_agent_naming_permissions_and_cleanup() {
        let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
        let r1 = store.create_room("alpha", "").unwrap();
        store
            .set_room_binding(&r1.room_id, Some("node-1"), Some("/tmp/ws-shared"))
            .unwrap();
        let r2 = store.create_room("beta", "").unwrap();
        store
            .set_room_binding(&r2.room_id, Some("node-1"), Some("/tmp/ws-shared"))
            .unwrap();
        let r3 = store.create_room("gamma", "").unwrap();

        // Standard agent cannot use reserved manager names.
        assert!(store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_bad1",
                    "Manager",
                    AgentKind::Standard,
                    Some(&r1.room_id)
                ),
                &r1.room_id,
                10,
                None,
                true,
            )
            .is_err());
        assert!(store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_bad2",
                    "foo-manager",
                    AgentKind::Standard,
                    Some(&r1.room_id)
                ),
                &r1.room_id,
                10,
                None,
                true,
            )
            .is_err());

        // Room manager gets unique {room_name}-Manager and renames with room rename.
        let (mgr1, _) = store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_mgr1",
                    "Manager",
                    AgentKind::RoomManager,
                    Some(&r1.room_id),
                ),
                &r1.room_id,
                10,
                None,
                true,
            )
            .unwrap();
        assert_eq!(mgr1.name, "alpha-Manager");

        store
            .patch_room(
                &r1.room_id,
                PatchRoomRequest {
                    name: Some("alpha v2".to_string()),
                    description: None,
                    node_id: None,
                    peek_enabled: None,
                    peek_idle_mode: None,
                    peek_idle_secs: None,
                    peek_msg_interval: None,
                    interject_enabled: None,
                    mute_probability: None,
                    max_agent_relay_depth: None,
                },
            )
            .unwrap();
        let mgr1_renamed = store.get_agent(&mgr1.agent_id).unwrap().unwrap();
        assert_eq!(mgr1_renamed.name, "alpha_v2-Manager");

        // Global unique name collision rejected across rooms.
        let (worker, _) = store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_w1",
                    "alpha_Coder",
                    AgentKind::Standard,
                    Some(&r1.room_id),
                ),
                &r1.room_id,
                10,
                Some(3600),
                true,
            )
            .unwrap();
        assert!(store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_w2",
                    "alpha_coder",
                    AgentKind::Standard,
                    Some(&r2.room_id)
                ),
                &r2.room_id,
                10,
                Some(3600),
                true,
            )
            .is_err());

        // Attach worker to r2 (shares /tmp/ws-shared) and r3 (floating).
        store
            .attach_existing_agent_to_room(&r2.room_id, &worker.agent_id, 10)
            .unwrap();
        store
            .attach_existing_agent_to_room(&r3.room_id, &worker.agent_id, 10)
            .unwrap();

        let shared_key = permission_key_for_room(&store.get_room(&r1.room_id).unwrap().unwrap());
        let float_key = permission_key_for_room(&store.get_room(&r3.room_id).unwrap().unwrap());
        store
            .save_agent_workspace_permissions(
                &worker.agent_id,
                &shared_key.0,
                &shared_key.1,
                &PermissionPolicyLayer::default(),
            )
            .unwrap();
        store
            .save_agent_workspace_permissions(
                &worker.agent_id,
                &float_key.0,
                &float_key.1,
                &PermissionPolicyLayer::default(),
            )
            .unwrap();

        // Removing from r1 leaves r2 sharing `shared_key`, so `shared_key` stays!
        let rem1 = store
            .remove_agent_from_room(&r1.room_id, &worker.agent_id)
            .unwrap();
        assert!(!rem1.deleted_agent);
        assert!(rem1.cleaned_permission_key.is_none());
        assert!(store
            .load_agent_workspace_permissions(&worker.agent_id, &shared_key.0, &shared_key.1)
            .unwrap()
            .is_some());

        // Removing from r3 (only floating room) cleans `float_key`.
        let rem3 = store
            .remove_agent_from_room(&r3.room_id, &worker.agent_id)
            .unwrap();
        assert!(!rem3.deleted_agent);
        assert_eq!(rem3.cleaned_permission_key, Some(float_key.clone()));
        assert!(store
            .load_agent_workspace_permissions(&worker.agent_id, &float_key.0, &float_key.1)
            .unwrap()
            .is_none());

        // Removing from final room r2 destroys the agent completely.
        let rem2 = store
            .remove_agent_from_room(&r2.room_id, &worker.agent_id)
            .unwrap();
        assert!(rem2.deleted_agent);
        assert!(store.get_agent(&worker.agent_id).unwrap().is_none());
    }

    #[test]
    fn test_room_entry_context_truncation_and_earliest_unread_mention() {
        let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
        let r1 = store.create_room("room1", "").unwrap();
        let r2 = store.create_room("room2", "").unwrap();
        let (agt, _) = store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_1",
                    "room1_Coder",
                    AgentKind::Standard,
                    Some(&r1.room_id),
                ),
                &r1.room_id,
                10,
                Some(3600),
                true,
            )
            .unwrap();
        store
            .attach_existing_agent_to_room(&r2.room_id, &agt.agent_id, 10)
            .unwrap();

        // Post 25 messages in r2 without mentioning room1_Coder -> entry should deliver latest 10.
        for i in 1..=25 {
            store
                .append_message(
                    &r2.room_id,
                    SenderKind::Human,
                    "human",
                    "Admin",
                    format!("msg {i}"),
                    vec![],
                    vec![],
                    None,
                    false,
                    None,
                    None,
                )
                .unwrap();
        }
        let slice_no_at = store
            .collect_room_entry_messages(&r2.room_id, &agt, 10)
            .unwrap();
        assert_eq!(slice_no_at.len(), 10);
        assert_eq!(slice_no_at.first().unwrap().msg_seq, 16);
        assert_eq!(slice_no_at.last().unwrap().msg_seq, 25);

        // Now mark synced at #25, leave r2, then post #26..#50 where #28 mentions room1_Coder.
        store
            .mark_membership_synced(&r2.room_id, &agt.agent_id, 25)
            .unwrap();
        for i in 26..=50 {
            let mentions = if i == 28 || i == 45 {
                vec!["room1_Coder".to_string()]
            } else {
                vec![]
            };
            store
                .append_message(
                    &r2.room_id,
                    SenderKind::Human,
                    "human",
                    "Admin",
                    format!("msg {i}"),
                    mentions,
                    vec![],
                    None,
                    false,
                    None,
                    None,
                )
                .unwrap();
        }
        let slice_with_at = store
            .collect_room_entry_messages(&r2.room_id, &agt, 10)
            .unwrap();
        assert_eq!(slice_with_at.first().unwrap().msg_seq, 28);
        assert_eq!(slice_with_at.last().unwrap().msg_seq, 50);
        assert_eq!(slice_with_at.len(), 23);
    }

    #[test]
    fn test_paginated_messages_search_and_context_slice() {
        let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
        let r = store.create_room("hist", "").unwrap();
        let (agt, _) = store
            .insert_agent_in_room(
                make_test_agent("agt_h", "hist_Dev", AgentKind::Standard, Some(&r.room_id)),
                &r.room_id,
                10,
                Some(3600),
                true,
            )
            .unwrap();

        for i in 1..=65 {
            let visible = if i == 10 {
                vec!["OtherOnly".to_string()]
            } else {
                vec![]
            };
            store
                .append_message(
                    &r.room_id,
                    SenderKind::Human,
                    "human",
                    "Admin",
                    if i == 10 || i == 20 {
                        format!("secret keyword item {i}")
                    } else {
                        format!("normal item {i}")
                    },
                    vec![],
                    visible,
                    None,
                    false,
                    None,
                    None,
                )
                .unwrap();
        }

        // Pagination: 50 latest + 15 older.
        let p1 = store.list_room_messages_page(&r.room_id, None, 50).unwrap();
        assert_eq!(p1.messages.len(), 50);
        assert!(p1.has_earlier);
        assert!(!p1.has_later);
        assert_eq!(p1.earliest_seq, Some(16));
        assert_eq!(p1.latest_seq, Some(65));
        assert_eq!(p1.total_messages, 65);

        let p2 = store
            .list_room_messages_page(&r.room_id, p1.earliest_seq, 50)
            .unwrap();
        assert_eq!(p2.messages.len(), 15);
        assert!(!p2.has_earlier);
        assert!(p2.has_later);
        assert_eq!(p2.earliest_seq, Some(1));
        assert_eq!(p2.latest_seq, Some(15));

        // Search excludes #10 (visible_to OtherOnly) and includes #20.
        let search = store
            .search_room_messages_for_agent(
                &r.room_id,
                &agt,
                Some("keyword"),
                None,
                None,
                None,
                1,
                20,
                None,
            )
            .unwrap();
        assert_eq!(search.total, 1);
        assert_eq!(search.results[0].msg_seq, 20);

        // Context slice excludes #10 as well.
        let ctx = store
            .get_room_context_slice_for_agent(&r.room_id, &agt, Some(9), Some(11), None, 20)
            .unwrap();
        assert_eq!(
            ctx.messages.iter().map(|m| m.msg_seq).collect::<Vec<_>>(),
            vec![9, 11]
        );
    }

    #[test]
    fn test_pending_pool_withdraw_requires_human_sender_and_unconsumed() {
        let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
        let room = store.create_room("pool-rules", "test").unwrap();

        let (alpha, _) = store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_alpha",
                    "Alpha",
                    AgentKind::Standard,
                    Some(&room.room_id),
                ),
                &room.room_id,
                10,
                Some(3600),
                true,
            )
            .unwrap();
        let (beta, _) = store
            .insert_agent_in_room(
                make_test_agent("agt_beta", "Beta", AgentKind::Standard, Some(&room.room_id)),
                &room.room_id,
                10,
                Some(3600),
                true,
            )
            .unwrap();
        let (mgr, _) = store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_mgr",
                    "pool-rules-Manager",
                    AgentKind::RoomManager,
                    Some(&room.room_id),
                ),
                &room.room_id,
                10,
                None,
                true,
            )
            .unwrap();

        // 1. Agent message (#1) cannot be withdrawn even when delivered_names is empty.
        let (ag_msg, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Agent,
                &alpha.agent_id,
                &alpha.name,
                "agent broadcast".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        let err = store
            .withdraw_room_pending_message_atomic(&room.room_id, ag_msg.msg_seq)
            .unwrap_err();
        assert!(
            matches!(err, ChatStoreError::InvalidInput(_)),
            "got {err:?}"
        );

        // 2. Manager message (#2) cannot be withdrawn.
        let (mgr_msg, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Manager,
                &mgr.agent_id,
                &mgr.name,
                "manager notice".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        let err = store
            .withdraw_room_pending_message_atomic(&room.room_id, mgr_msg.msg_seq)
            .unwrap_err();
        assert!(
            matches!(err, ChatStoreError::InvalidInput(_)),
            "got {err:?}"
        );

        // 3. Unconsumed Human broadcast (#3) CAN be withdrawn, and newly attached unsynced agent Gamma does NOT block it!
        let (h_unconsumed, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                "draft to withdraw".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        let (gamma, _) = store
            .insert_agent_in_room(
                make_test_agent(
                    "agt_gamma",
                    "Gamma",
                    AgentKind::Standard,
                    Some(&room.room_id),
                ),
                &room.room_id,
                10,
                Some(3600),
                false, // newly joined, not yet synced
            )
            .unwrap();
        let snap = store
            .get_room_pending_pool_snapshot(&room.room_id)
            .unwrap()
            .unwrap();
        let h_entry = snap
            .messages
            .iter()
            .find(|m| m.msg_seq == h_unconsumed.msg_seq)
            .unwrap();
        let status = ChatroomStore::evaluate_message_consumption(
            h_entry,
            &snap.agents,
            snap.manager.as_ref(),
            &snap.memberships,
            snap.reads_map
                .get(&h_entry.msg_seq)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        );
        assert!(status.can_withdraw);
        assert!(status.delivered_agent_names.is_empty());
        let (withdrawn, _) = store
            .withdraw_room_pending_message_atomic(&room.room_id, h_unconsumed.msg_seq)
            .unwrap();
        assert_eq!(withdrawn.msg_seq, h_unconsumed.msg_seq);

        // 4. Human broadcast (#4) read via chatroom_get_context (`record_pending_human_reads`) CANNOT be withdrawn.
        let (h_ctx_read, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                "human msg read via context".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        assert_eq!(
            store
                .record_pending_human_reads(
                    &room.room_id,
                    std::slice::from_ref(&h_ctx_read),
                    &alpha
                )
                .unwrap(),
            1
        );
        let err = store
            .withdraw_room_pending_message_atomic(&room.room_id, h_ctx_read.msg_seq)
            .unwrap_err();
        assert!(matches!(err, ChatStoreError::Conflict(_)), "got {err:?}");

        // 5. Human broadcast (#5) consumed by @Manager via later @Manager mention (`mgr.last_delivered_seq` advances) CANNOT be withdrawn.
        let (h_mgr_seen, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                "human msg later seen by manager".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        let (h_call_mgr, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                "@Manager check".to_string(),
                vec!["Manager".to_string()],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        store
            .advance_agent_delivery_cursor(&room.room_id, &mgr.agent_id, h_call_mgr.msg_seq)
            .unwrap();
        let err = store
            .withdraw_room_pending_message_atomic(&room.room_id, h_mgr_seen.msg_seq)
            .unwrap_err();
        assert!(matches!(err, ChatStoreError::Conflict(_)), "got {err:?}");

        // 6. Human broadcast (#7) consumed by Alpha and then Alpha is removed from room CANNOT be withdrawn while Beta remains.
        let (h_alpha_removed, _) = store
            .append_message(
                &room.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                "human msg seen before alpha removed".to_string(),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
        store
            .advance_agent_delivery_cursor(&room.room_id, &alpha.agent_id, h_alpha_removed.msg_seq)
            .unwrap();
        store
            .remove_agent_from_room(&room.room_id, &alpha.agent_id)
            .unwrap();
        let err = store
            .withdraw_room_pending_message_atomic(&room.room_id, h_alpha_removed.msg_seq)
            .unwrap_err();
        assert!(matches!(err, ChatStoreError::Conflict(_)), "got {err:?}");
        let _ = (&beta, &gamma);
    }
}
