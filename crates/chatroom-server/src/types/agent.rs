use super::*;
use chrono::{DateTime, Utc};
use ragents_protocol::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRuntimeState {
    Idle,
    Thinking,
    WaitingPermission,
}

impl AgentRuntimeState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Thinking => "thinking",
            Self::WaitingPermission => "waiting_permission",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "thinking" => Self::Thinking,
            "waiting_permission" => Self::WaitingPermission,
            _ => Self::Idle,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    #[default]
    Standard,
    RoomManager,
}

impl AgentKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::RoomManager => "room_manager",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "room_manager" => Self::RoomManager,
            _ => Self::Standard,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionChainEntry {
    pub generation: u32,
    pub working_session_id: SessionId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction_session_id: Option<SessionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_reason: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomMembership {
    pub room_id: String,
    pub agent_id: String,
    pub member_order: i64,
    pub joined_at_seq: u64,
    pub initial_context_limit: u32,
    pub initial_context_synced: bool,
    pub last_delivered_seq: u64,
    pub joined_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRoomMembershipBadge {
    pub room_id: String,
    pub room_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    pub member_order: i64,
    pub last_delivered_seq: u64,
    pub room_last_seq: u64,
    pub unread_count: u64,
    pub waiting_mention_count: u64,
    pub is_active_room: bool,
    pub initial_context_limit: u32,
    pub initial_context_synced: bool,
    pub joined_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomAgent {
    pub agent_id: String,
    /// Room context ID (for room-scoped calls, the membership's `room_id`; otherwise `active_room_id` or `scope_room_id`).
    pub room_id: String,
    #[serde(default)]
    pub agent_kind: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_room_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_room_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_lock_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_locked_until: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_handoff_room_id: Option<String>,
    pub name: String,
    pub role_title: String,
    pub avatar: String,
    pub persona_prompt: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_summary: Option<String>,
    #[serde(default)]
    pub web_search: bool,
    #[serde(default)]
    pub prompt_hint: bool,
    pub scheduling: SchedulingMode,
    pub root_session_id: SessionId,
    pub active_session_id: SessionId,
    pub session_chain: Vec<SessionChainEntry>,
    pub last_delivered_seq: u64,
    pub runtime_state: AgentRuntimeState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_activation_id: Option<ActivationId>,
    pub agent_secret_token: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

impl RoomAgent {
    pub fn is_manager(&self) -> bool {
        self.agent_kind == AgentKind::RoomManager
    }

    pub fn display_name(&self) -> String {
        if self.is_manager() {
            "Manager".to_string()
        } else {
            self.name.clone()
        }
    }

    pub fn has_active_activation(&self) -> bool {
        self.runtime_state != AgentRuntimeState::Idle
            || self.active_activation_id.is_some()
            || self.pending_handoff_room_id.is_some()
    }

    pub fn is_locked_at(&self, now: DateTime<Utc>) -> bool {
        if self.is_manager() {
            return true;
        }
        if self.has_active_activation() {
            return true;
        }
        self.active_room_id.is_some()
            && self
                .room_locked_until
                .map(|until| until > now)
                .unwrap_or(false)
    }

    pub fn is_locked_in_room(&self, room_id: &str, now: DateTime<Utc>) -> bool {
        if self.is_manager() {
            return self.scope_room_id.as_deref() == Some(room_id) || self.room_id == room_id;
        }
        self.active_room_id.as_deref() == Some(room_id) && self.is_locked_at(now)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsageBreakdown {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub cached_tokens: i64,
    pub reasoning_tokens: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTokenUsage {
    pub current_context_tokens: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_usage: Option<TokenUsageBreakdown>,
    pub total_usage: TokenUsageBreakdown,
    pub turn_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaseQueuedMessageEntry {
    pub id: i64,
    pub queue_kind: QueueKind,
    pub sender_label: String,
    pub preview: String,
    pub tool_policy: QueueToolPolicy,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
    #[serde(default)]
    pub msg_seqs: Vec<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_msg_seq: Option<u64>,
    pub status_label: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentMessageQueueSnapshot {
    pub realtime_messages: Vec<BaseQueuedMessageEntry>,
    pub pending_messages: Vec<BaseQueuedMessageEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomAgentPublic {
    pub agent_id: String,
    pub room_id: String,
    #[serde(default)]
    pub agent_kind: AgentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_room_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_room_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_room_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_lock_secs: Option<u64>,
    #[serde(default)]
    pub effective_room_lock_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_locked_until: Option<DateTime<Utc>>,
    #[serde(default)]
    pub is_locked: bool,
    #[serde(default)]
    pub is_locked_here: bool,
    #[serde(default)]
    pub is_free: bool,
    #[serde(default)]
    pub running_background_process_count: u32,
    pub name: String,
    pub display_name: String,
    pub role_title: String,
    pub avatar: String,
    pub persona_prompt: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_summary: Option<String>,
    #[serde(default)]
    pub web_search: bool,
    #[serde(default)]
    pub prompt_hint: bool,
    pub scheduling: SchedulingMode,
    pub root_session_id: SessionId,
    pub active_session_id: SessionId,
    pub session_chain: Vec<SessionChainEntry>,
    pub last_delivered_seq: u64,
    pub runtime_state: AgentRuntimeState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_activation_id: Option<ActivationId>,
    #[serde(default)]
    pub token_usage: AgentTokenUsage,
    #[serde(default)]
    pub active_schedule_count: u32,
    #[serde(default)]
    pub waiting_here_count: u64,
    #[serde(default)]
    pub joined_rooms: Vec<AgentRoomMembershipBadge>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

impl From<RoomAgent> for RoomAgentPublic {
    fn from(a: RoomAgent) -> Self {
        let now = Utc::now();
        let has_active = a.has_active_activation();
        let is_locked = a.is_locked_at(now);
        let is_locked_here = a.is_locked_in_room(&a.room_id, now);
        let display_name = a.display_name();
        Self {
            agent_id: a.agent_id,
            room_id: a.room_id,
            agent_kind: a.agent_kind,
            scope_room_id: a.scope_room_id,
            active_room_id: a.active_room_id,
            active_room_name: None,
            room_lock_secs: a.room_lock_secs,
            effective_room_lock_secs: a.room_lock_secs.unwrap_or_else(default_room_lock_secs),
            room_locked_until: if has_active {
                None
            } else {
                a.room_locked_until
            },
            is_locked,
            is_locked_here,
            is_free: !is_locked,
            running_background_process_count: 0,
            name: a.name,
            display_name,
            role_title: a.role_title,
            avatar: a.avatar,
            persona_prompt: a.persona_prompt,
            model: a.model,
            reasoning_effort: a.reasoning_effort,
            reasoning_summary: a.reasoning_summary,
            web_search: a.web_search,
            prompt_hint: a.prompt_hint,
            scheduling: a.scheduling,
            root_session_id: a.root_session_id,
            active_session_id: a.active_session_id,
            session_chain: a.session_chain,
            last_delivered_seq: a.last_delivered_seq,
            runtime_state: a.runtime_state,
            active_activation_id: a.active_activation_id,
            token_usage: AgentTokenUsage::default(),
            active_schedule_count: 0,
            waiting_here_count: 0,
            joined_rooms: Vec::new(),
            created_by: a.created_by,
            created_at: a.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateAgentRequest {
    pub name: String,
    pub role_title: String,
    #[serde(default = "default_avatar")]
    pub avatar: String,
    pub persona_prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_search: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_lock_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_context_limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachAgentToRoomRequest {
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_context_limit: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReleaseAgentLockRequest {
    #[serde(default)]
    pub cancel_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreatePrivateRoomRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_room_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_context_limit: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PatchAgentRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persona_prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub reasoning_effort: Option<Option<String>>,
    pub reasoning_summary: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_search: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_hint: Option<bool>,
    #[serde(default)]
    pub room_lock_secs: Option<Option<u64>>,
}

fn default_avatar() -> String {
    "🤖".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecruitAgentRequest {
    pub requirement: String,
}
