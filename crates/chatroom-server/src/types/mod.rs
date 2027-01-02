mod agent;
mod message_events;

pub use agent::*;
pub use message_events::*;

use crate::schedule::AgentSchedule;
use chrono::{DateTime, Utc};
use openresponses_rust::{ReasoningConfig, ReasoningEffort, ReasoningSummary};
use ragents_protocol::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub fn build_reasoning_config(
    effort: Option<&str>,
    summary: Option<&str>,
) -> Option<ReasoningConfig> {
    let parsed_effort = match effort.map(str::trim) {
        Some("none") => Some(ReasoningEffort::None),
        Some("low") => Some(ReasoningEffort::Low),
        Some("medium") => Some(ReasoningEffort::Medium),
        Some("high") => Some(ReasoningEffort::High),
        Some("xhigh") => Some(ReasoningEffort::Xhigh),
        _ => None,
    };
    let parsed_summary = match summary.map(str::trim) {
        Some("concise") => Some(ReasoningSummary::Concise),
        Some("detailed") => Some(ReasoningSummary::Detailed),
        Some("auto") => Some(ReasoningSummary::Auto),
        _ => None,
    };
    if parsed_effort.is_none() && parsed_summary.is_none() {
        None
    } else {
        Some(ReasoningConfig {
            effort: parsed_effort,
            summary: parsed_summary,
        })
    }
}

pub fn build_built_in_tools(web_search: bool) -> Vec<String> {
    if web_search {
        vec!["web_search".to_string()]
    } else {
        Vec::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagerSettings {
    pub manager_model: String,
    pub manager_system_prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_workspace_root: Option<String>,
    pub default_agent_model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_reasoning_summary: Option<String>,
    #[serde(default)]
    pub default_web_search: bool,
    #[serde(default)]
    pub default_prompt_hint: bool,
    pub default_extensions: Vec<SessionExtensionOverride>,
    pub idle_peek_debounce_ms: u64,
    pub max_agent_relay_depth: u32,
    #[serde(default = "default_room_lock_secs")]
    pub default_agent_room_lock_secs: u64,
    #[serde(default = "default_non_peek_context_limit")]
    pub default_non_peek_context_limit: u32,
    #[serde(default = "default_room_page_size")]
    pub default_room_page_size: u32,
    pub updated_at: DateTime<Utc>,
}

pub fn default_room_lock_secs() -> u64 {
    3600
}

pub fn default_non_peek_context_limit() -> u32 {
    10
}

pub fn default_room_page_size() -> u32 {
    50
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateManagerSettingsRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manager_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manager_system_prompt: Option<String>,
    pub default_node_id: Option<Option<String>>,
    pub default_workspace_root: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_agent_model: Option<String>,
    pub default_reasoning_effort: Option<Option<String>>,
    pub default_reasoning_summary: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_web_search: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_prompt_hint: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_extensions: Option<Vec<SessionExtensionOverride>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_peek_debounce_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_agent_relay_depth: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_agent_room_lock_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_non_peek_context_limit: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_room_page_size: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeekIdleMode {
    Global,
    PerAgent,
}

impl Default for PeekIdleMode {
    fn default() -> Self {
        Self::Global
    }
}

impl PeekIdleMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::PerAgent => "per_agent",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "per_agent" => Self::PerAgent,
            _ => Self::Global,
        }
    }
}

pub const MAX_ROOM_PROMPTS_COUNT: usize = 20;
pub const MAX_ROOM_PROMPT_ITEM_CHARS: usize = 8_000;
pub const MAX_ROOM_PROMPTS_TOTAL_CHARS: usize = 32_000;

pub fn normalize_room_prompts(mut prompts: Vec<String>) -> Vec<String> {
    if prompts.is_empty() {
        return vec![String::new()];
    }
    let members = prompts.remove(0).trim().to_string();
    let mut normalized = Vec::with_capacity(prompts.len() + 1);
    normalized.push(members);
    for item in prompts {
        let trimmed = item.trim();
        if !trimmed.is_empty() {
            normalized.push(trimmed.to_string());
        }
    }
    normalized
}

pub fn validate_room_prompts(prompts: &[String]) -> Result<(), String> {
    if prompts.len() > MAX_ROOM_PROMPTS_COUNT {
        return Err(format!(
            "房间公共 Prompt 条目数超出上限 ({} > {MAX_ROOM_PROMPTS_COUNT})",
            prompts.len()
        ));
    }
    let mut total_chars = 0usize;
    for (idx, item) in prompts.iter().enumerate() {
        let chars = item.chars().count();
        if chars > MAX_ROOM_PROMPT_ITEM_CHARS {
            return Err(format!(
                "房间公共 Prompt 第 [{idx}] 条长度超出上限 ({chars} > {MAX_ROOM_PROMPT_ITEM_CHARS} 字符)"
            ));
        }
        total_chars += chars;
    }
    if total_chars > MAX_ROOM_PROMPTS_TOTAL_CHARS {
        return Err(format!(
            "房间公共 Prompt 总长度超出上限 ({total_chars} > {MAX_ROOM_PROMPTS_TOTAL_CHARS} 字符)"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub room_id: String,
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    pub room_prompts: Vec<String>,
    pub room_prompts_version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_prompts_updated_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_prompts_updated_by: Option<String>,
    pub last_msg_seq: u64,
    pub peek_enabled: bool,
    pub peek_idle_mode: PeekIdleMode,
    pub peek_idle_secs: u64,
    pub peek_msg_interval: u32,
    #[serde(default = "default_non_peek_context_limit")]
    pub non_peek_context_limit: u32,
    pub interject_enabled: bool,
    pub mute_probability: u8,
    pub max_agent_relay_depth: u32,
    pub consecutive_agent_msgs: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomSummary {
    pub room: Room,
    pub agents: Vec<RoomAgentPublic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_message: Option<RoomMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomFlowLogEntry {
    pub timestamp: DateTime<Utc>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomDetailResponse {
    pub room: Room,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager_agent: Option<RoomAgentPublic>,
    pub agents: Vec<RoomAgentPublic>,
    pub messages: Vec<RoomMessage>,
    #[serde(default)]
    pub has_earlier_messages: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest_loaded_seq: Option<u64>,
    #[serde(default)]
    pub total_messages: u64,
    #[serde(default)]
    pub flow_logs: Vec<RoomFlowLogEntry>,
    #[serde(default)]
    pub pending_pool: RoomPendingPoolResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomMessagesPageResponse {
    pub room_id: String,
    pub messages: Vec<RoomMessage>,
    pub has_earlier: bool,
    pub has_later: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub earliest_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_seq: Option<u64>,
    pub total_messages: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoomPendingPoolAgentStatus {
    pub agent_id: String,
    pub agent_name: String,
    pub avatar: String,
    pub last_delivered_seq: u64,
    pub unread_count: u64,
    pub countable_unread_count: u64,
    #[serde(default)]
    pub is_locked_elsewhere: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_room_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_room_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_locked_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomPendingPoolMessageEntry {
    pub msg_seq: u64,
    pub sender_name: String,
    pub sender_kind: SenderKind,
    pub content: String,
    pub mentions: Vec<String>,
    pub is_realtime: bool,
    pub waiting_agent_names: Vec<String>,
    pub delivered_agent_names: Vec<String>,
    pub can_withdraw: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoomPendingPoolResponse {
    pub room_id: String,
    pub room_last_seq: u64,
    pub total_undelivered_messages: usize,
    pub waiting_messages: Vec<RoomPendingPoolMessageEntry>,
    pub per_agent: Vec<RoomPendingPoolAgentStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRoomRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_agent_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_agent_role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_agent_persona: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_agent_model: Option<String>,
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
    pub room_prompts: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoomPromptMutationRequest {
    pub action: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub index: Option<usize>,
    #[serde(default)]
    pub room_prompts: Option<Vec<String>>,
    #[serde(default)]
    pub expected_version: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PatchRoomRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peek_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peek_idle_mode: Option<PeekIdleMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peek_idle_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peek_msg_interval: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub non_peek_context_limit: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interject_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mute_probability: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_agent_relay_depth: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
}
