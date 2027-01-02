use super::*;
use crate::schedule::ScheduleDeliveryMode;
use chrono::{DateTime, Utc};
use ragents_protocol::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SenderKind {
    Human,
    Agent,
    Manager,
    System,
}

impl SenderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Agent => "agent",
            Self::Manager => "manager",
            Self::System => "system",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "agent" => Self::Agent,
            "manager" => Self::Manager,
            "system" => Self::System,
            _ => Self::Human,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMessage {
    pub room_id: String,
    pub msg_seq: u64,
    pub message_id: String,
    pub sender_kind: SenderKind,
    pub sender_id: String,
    pub sender_name: String,
    pub content: String,
    pub mentions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_to: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to_seq: Option<u64>,
    #[serde(default)]
    pub is_realtime: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<SessionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_activation_id: Option<ActivationId>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostMessageRequest {
    #[serde(default = "default_human_name")]
    pub sender_name: String,
    pub content: String,
    #[serde(default)]
    pub mentions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_to: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to_seq: Option<u64>,
    #[serde(default = "default_is_realtime")]
    pub is_realtime: bool,
}

fn default_is_realtime() -> bool {
    true
}

fn default_human_name() -> String {
    "Human".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InternalAgentSpeakRequest {
    #[serde(default)]
    pub room_id: String,
    pub agent_id: String,
    pub content: String,
    #[serde(default)]
    pub mentions: Vec<String>,
    #[serde(default)]
    pub visible_to: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<ScheduleDeliveryMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InternalManagerAddAgentRequest {
    pub room_id: String,
    pub agent_id: String,
    pub name: String,
    pub role_title: String,
    #[serde(default)]
    pub avatar: String,
    pub persona_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InternalManagerRemoveAgentRequest {
    pub room_id: String,
    pub agent_id: String,
    pub target_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InternalManagerRoomInfoRequest {
    pub room_id: String,
    pub agent_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InternalRoomPromptRequest {
    #[serde(default)]
    pub room_id: String,
    pub agent_id: String,
    pub action: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub index: Option<usize>,
    #[serde(default)]
    pub expected_version: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InternalEnterRoomRequest {
    pub agent_id: String,
    pub room: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InternalSearchMessagesRequest {
    pub agent_id: String,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default)]
    pub start_time: Option<String>,
    #[serde(default)]
    pub end_time: Option<String>,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub page_size: Option<u32>,
    #[serde(default)]
    pub sort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InternalRoomContextRequest {
    pub agent_id: String,
    #[serde(default)]
    pub before_seq: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub start_seq: Option<u64>,
    #[serde(default)]
    pub end_seq: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatroomEvent {
    MessagePosted {
        room_id: String,
        message: RoomMessage,
    },
    MessageWithdrawn {
        room_id: String,
        msg_seq: u64,
        withdrawn_message: RoomMessage,
    },
    AgentUpdated {
        room_id: String,
        agent: RoomAgentPublic,
    },
    GlobalAgentUpdated {
        agent: RoomAgentPublic,
    },
    AgentRemoved {
        room_id: String,
        agent_id: String,
    },
    GlobalAgentRemoved {
        agent_id: String,
    },
    RoomUpdated {
        room_id: String,
        room: Room,
    },
    PermissionAlert {
        room_id: String,
        agent_id: String,
        agent_name: String,
        activation_id: ActivationId,
        request: PermissionRequest,
    },
    PeekRoundStatus {
        room_id: String,
        status: String,
    },
    AgentActivity {
        room_id: String,
        agent_id: String,
        activity: String,
    },
    AgentSchedulesUpdated {
        room_id: String,
        agent_id: String,
        schedules: Vec<AgentSchedule>,
    },
    AgentQueueUpdated {
        room_id: String,
        agent_id: String,
        realtime_count: usize,
        pending_count: usize,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRuleEntry {
    pub category: String,
    pub list_kind: String,
    pub rule: String,
    /// `builtin` | `node_base` | `node_grant` | `workspace_grant` | `session_grant`
    pub scope: String,
    pub scope_label: String,
    pub can_delete: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentPermissionSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
    #[serde(default)]
    pub rules: Vec<PermissionRuleEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevokeAgentPermissionRuleRequest {
    pub scope: String,
    pub category: String,
    pub list_kind: String,
    pub rule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectorResponse {
    pub agent: RoomAgentPublic,
    pub selected_session_id: SessionId,
    pub session: Option<Session>,
    pub context: Option<SessionContextResponse>,
    #[serde(default)]
    pub item_timestamps: Vec<String>,
    pub events: Vec<SessionEventEnvelope>,
    pub pending_permissions: Vec<PermissionRequest>,
    #[serde(default)]
    pub can_edit_prompt: bool,
    #[serde(default)]
    pub message_queues: AgentMessageQueueSnapshot,
    #[serde(default)]
    pub permission_summary: AgentPermissionSummary,
    #[serde(default)]
    pub schedules: Vec<AgentSchedule>,
    pub background_processes: ListSessionProcessesResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopAgentProcessResponse {
    pub stop_result: StopSessionProcessResponse,
    pub background_processes: ListSessionProcessesResponse,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApproveAgentPermissionRequest {
    pub activation_id: ActivationId,
    pub request_id: PermissionRequestId,
    pub decision: PermissionDecision,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub override_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WithdrawQueuedMessageResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn_message: Option<RoomMessage>,
    pub removed_queue_id: i64,
    pub message_queues: AgentMessageQueueSnapshot,
}
