export interface Room {
  room_id: string;
  name: string;
  description: string;
  node_id?: string | null;
  workspace_path?: string | null;
  room_prompts: string[];
  room_prompts_version: number;
  room_prompts_updated_at?: string | null;
  room_prompts_updated_by?: string | null;
  peek_enabled: boolean;
  peek_idle_mode: 'global' | 'per_agent';
  peek_idle_secs: number;
  peek_msg_interval: number;
  non_peek_context_limit: number;
  interject_enabled: boolean;
  mute_probability: number;
  max_agent_relay_depth: number;
  consecutive_agent_msgs: number;
  last_msg_seq: number;
  created_at?: string;
  updated_at?: string;
}

export interface RoomPromptMutationPayload {
  action:
    | 'set_members'
    | 'add'
    | 'update'
    | 'remove'
    | 'clear_announcements'
    | 'replace_all';
  content?: string;
  index?: number;
  room_prompts?: string[];
  expected_version?: number;
}

export interface CreateRoomPreset {
  nodeId: string;
  workspacePath: string;
}

export interface SessionChainEntry {
  generation: number;
  working_session_id: string;
  compaction_session_id?: string | null;
  tokens_before?: number | null;
  room_id?: string | null;
  room_name?: string | null;
  transition_reason?: string | null;
  created_at?: string;
}

export interface AgentRoomMembershipBadge {
  room_id: string;
  room_name: string;
  node_id?: string | null;
  workspace_path?: string | null;
  member_order: number;
  last_delivered_seq: number;
  room_last_seq: number;
  unread_count: number;
  waiting_mention_count: number;
  is_active_room: boolean;
  initial_context_synced: boolean;
  joined_at: string;
}

export type RuntimeState = 'idle' | 'thinking' | 'waiting_permission';

export interface AgentScheduling {
  mode: 'pinned' | 'floating';
  node_id?: string | null;
  workspace_path?: string | null;
  node_selector?: Record<string, string>;
}

export interface TokenUsageBreakdown {
  input_tokens: number;
  output_tokens: number;
  total_tokens: number;
  cached_tokens: number;
  reasoning_tokens: number;
}

export interface AgentTokenUsage {
  current_context_tokens: number;
  last_usage?: TokenUsageBreakdown | null;
  total_usage: TokenUsageBreakdown;
  turn_count: number;
}

export interface QueueToolPolicy {
  enabled_tools?: string[];
  disabled_tools?: string[];
}

export interface BaseQueuedMessageEntry {
  id: number;
  queue_kind: 'realtime' | 'pending';
  sender_label: string;
  preview: string;
  tool_policy?: QueueToolPolicy;
  metadata?: Record<string, string>;
  msg_seqs: number[];
  primary_msg_seq?: number | null;
  status_label: string;
  created_at: string;
}

export interface AgentMessageQueueSnapshot {
  realtime_messages: BaseQueuedMessageEntry[];
  pending_messages: BaseQueuedMessageEntry[];
}

export interface RoomPendingPoolMessageEntry {
  msg_seq: number;
  sender_name: string;
  sender_kind: 'human' | 'agent' | 'manager' | 'system';
  content: string;
  mentions: string[];
  is_realtime: boolean;
  can_withdraw: boolean;
  waiting_agent_names: string[];
  delivered_agent_names: string[];
  created_at: string;
}

export interface RoomPendingPoolAgentStatus {
  agent_id: string;
  agent_name: string;
  avatar: string;
  last_delivered_seq: number;
  unread_count: number;
  countable_unread_count: number;
  is_locked_elsewhere?: boolean;
  active_room_id?: string | null;
  active_room_name?: string | null;
  room_locked_until?: string | null;
}

export interface RoomPendingPoolResponse {
  room_id: string;
  room_last_seq: number;
  total_undelivered_messages: number;
  waiting_messages: RoomPendingPoolMessageEntry[];
  per_agent: RoomPendingPoolAgentStatus[];
}

export interface RoomAgent {
  agent_id: string;
  room_id: string;
  agent_kind?: 'standard' | 'room_manager';
  scope_room_id?: string | null;
  active_room_id?: string | null;
  active_room_name?: string | null;
  room_lock_secs?: number | null;
  effective_room_lock_secs?: number;
  room_locked_until?: string | null;
  is_locked?: boolean;
  is_locked_here?: boolean;
  is_free?: boolean;
  running_background_process_count?: number;
  name: string;
  display_name?: string;
  role_title: string;
  avatar: string;
  model: string;
  persona_prompt: string;
  reasoning_effort?: string | null;
  reasoning_summary?: string | null;
  web_search?: boolean;
  prompt_hint?: boolean;
  scheduling?: AgentScheduling;
  runtime_state: RuntimeState;
  last_delivered_seq: number;
  active_session_id: string;
  active_activation_id?: string | null;
  session_chain: SessionChainEntry[];
  token_usage?: AgentTokenUsage;
  active_schedule_count?: number;
  waiting_here_count?: number;
  joined_rooms?: AgentRoomMembershipBadge[];
  realtime_queue_count?: number;
  pending_queue_count?: number;
}

export type SendShortcutMode = 'enter_send' | 'shift_enter_send';

export interface ChatMessage {
  msg_seq: number;
  room_id: string;
  sender_id: string;
  sender_name: string;
  sender_kind: 'human' | 'agent' | 'manager' | 'system';
  content: string;
  mentions: string[];
  visible_to?: string[];
  reply_to_seq?: number | null;
  is_realtime?: boolean;
  created_at: string;
}

export interface FlowLogEntry {
  timestamp: string;
  status: string;
}

export interface RoomListItem {
  room: Room;
  agents: RoomAgent[];
  last_message?: ChatMessage | null;
}

export interface RoomDetailResponse {
  room: Room;
  manager_agent?: RoomAgent | null;
  agents: RoomAgent[];
  messages: ChatMessage[];
  has_earlier_messages?: boolean;
  earliest_loaded_seq?: number | null;
  total_messages?: number;
  flow_logs: FlowLogEntry[];
  pending_pool?: RoomPendingPoolResponse;
}

export interface RoomMessagesPageResponse {
  room_id: string;
  messages: ChatMessage[];
  has_earlier: boolean;
  has_later: boolean;
  earliest_seq?: number | null;
  latest_seq?: number | null;
  total_messages: number;
}

export interface PendingPermission {
  id: string;
  activation_id?: string;
  extension_id?: string | null;
  capability: Record<string, unknown> | string;
  original_path?: string | null;
  reason?: string | null;
}

export interface ContextItem {
  id?: string;
  call_id?: string;
  created_at?: string;
  type:
    | 'message'
    | 'reasoning'
    | 'function_call'
    | 'function_call_output'
    | 'web_search_call'
    | string;
  role?: 'user' | 'assistant' | 'system';
  content?: Array<{ type?: string; text?: string }> | string;
  name?: string;
  arguments?: string;
  output?: unknown;
  status?: string;
  action?: Record<string, unknown>;
  duration_ms?: number;
  summary?: Array<{ type?: string; text?: string }> | string;
}

export interface InspectorEventEnvelope {
  seq?: number;
  event_seq?: number;
  event_id?: string;
  created_at?: string;
  timestamp?: string;
  event: {
    type?: string;
    kind?: string;
    name?: string;
    call_id?: string;
    delta?: string;
    error?: string;
    reason?: string;
    node_id?: string;
    count?: number;
    duration_ms?: number;
    items?: ContextItem[];
  };
}

export interface PromptParts {
  system_prompt: string;
  node_prompt: string;
  client_prompt: string;
  extension_prompts: Record<string, string>;
}

export interface PermissionRuleEntry {
  category: string;
  list_kind: string;
  rule: string;
  scope: 'builtin' | 'node_base' | 'node_grant' | 'workspace_grant' | 'session_grant' | string;
  scope_label: string;
  can_delete: boolean;
}

export interface AgentPermissionSummary {
  node_id?: string | null;
  workspace_path?: string | null;
  defaults: Record<string, string>;
  rules: PermissionRuleEntry[];
}

export type ScheduleDeliveryMode = 'pending' | 'realtime';

export type ProcessLifecycle = 'activation' | 'session';
export type ManagedProcessPhase = 'running' | 'exited' | 'killed' | 'timed_out';

export interface ManagedProcessInfo {
  process_id: string;
  pid?: number | null;
  session_id: string;
  activation_id: string;
  command: string;
  lifecycle: ProcessLifecycle | string;
  phase: ManagedProcessPhase | string;
  exit_code?: number | null;
  started_at: string;
  finished_at?: string | null;
  duration_ms: number;
}

export interface ListSessionProcessesResponse {
  session_id: string;
  node_id?: string | null;
  node_online: boolean;
  processes: ManagedProcessInfo[];
  error?: string | null;
}

export interface AgentSchedule {
  schedule_id: string;
  room_id: string;
  agent_id: string;
  title: string;
  task_prompt: string;
  schedule_summary: string;
  delivery_mode: ScheduleDeliveryMode;
  enabled: boolean;
  max_runs?: number | null;
  run_count: number;
  last_run_at?: string | null;
  next_run_at?: string | null;
  last_status?: string | null;
  created_at: string;
  updated_at: string;
}

export interface InspectorSnapshot {
  agent: RoomAgent;
  selected_session_id: string;
  can_edit_prompt: boolean;
  session?: {
    status?: {
      latest_prompt_parts?: PromptParts | null;
      effective_tools?: string[];
    };
  } | null;
  pending_permissions: PendingPermission[];
  context: {
    effective_items: ContextItem[];
    local_batches?: Array<{
      batch_seq?: number;
      created_at?: string;
      items?: ContextItem[];
    }>;
  };
  item_timestamps?: string[];
  events: InspectorEventEnvelope[];
  message_queues?: AgentMessageQueueSnapshot;
  permission_summary?: AgentPermissionSummary;
  schedules?: AgentSchedule[];
  background_processes?: ListSessionProcessesResponse;
}

export interface ClusterModelInfo {
  id: string;
  source: 'cluster' | 'node_local' | 'cluster_and_node_local';
  available_on_nodes?: string[];
  capabilities?: string[];
  owned_by?: string | null;
  default_temperature?: number | null;
  default_max_output_tokens?: number | null;
  is_default?: boolean;
}

export interface ClusterModelsResponse {
  default_model?: string | null;
  models: ClusterModelInfo[];
  last_refreshed_at?: string | null;
  last_error?: string | null;
}

export interface ClusterNode {
  metadata: {
    id: string;
  };
  status: {
    phase: string;
    hostname?: string;
    os?: string;
    arch?: string;
    local_models?: string[];
    use_cluster_models?: boolean;
    supported_models?: string[];
    default_model?: string;
    allowed_workspace_dirs?: string[];
    active_runners?: number;
    max_concurrent_runners?: number;
    last_heartbeat_at?: string;
  };
}

export interface ChatPrincipal {
  user_id: string;
  username: string;
  display_name: string;
  is_admin: boolean;
  allowed_nodes?: string[] | null;
  node_workspace_prefixes?: Record<string, string[]>;
  max_approval_scope: string;
}

export interface UiContribution {
  plugin_id: string;
  id: string;
  slot: string;
  title: string;
  icon: string;
  require_admin: boolean;
  entry_url: string;
}

export interface ExtensionManifest {
  auth_required: boolean;
  auth_mode: string;
  auth_plugin_id?: string | null;
  contributions: UiContribution[];
}

export interface ManagerSettings {
  manager_model: string;
  default_agent_model: string;
  default_reasoning_effort?: string | null;
  default_reasoning_summary?: string | null;
  default_web_search?: boolean;
  default_prompt_hint?: boolean;
  default_node_id?: string | null;
  default_workspace_root?: string | null;
  max_agent_relay_depth: number;
  default_agent_room_lock_secs?: number;
  default_non_peek_context_limit?: number;
  default_room_page_size?: number;
  manager_system_prompt: string;
}
