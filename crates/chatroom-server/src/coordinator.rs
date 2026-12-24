use crate::schedule::*;
use crate::store::ChatroomStore;
use crate::types::*;
use chrono::Utc;
use futures::StreamExt;
use openresponses_rust::MessageContent;
use ragents_client::RagentsClient;
use ragents_protocol::*;
use rand::Rng;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone)]
struct DirectMentionState {
    from_human: bool,
    spoke: bool,
    nudged: bool,
}

#[derive(Debug, Clone, Copy)]
struct ActivationLockSnapshot {
    started_at: chrono::DateTime<Utc>,
    is_silent_peek: bool,
    preserved_locked_until: Option<chrono::DateTime<Utc>>,
}

#[derive(Debug, Default)]
struct RoomPeekState {
    /// Sorted queue of `(agent_id, roll)` waiting to peek with interjection permission (`roll >= mute_probability`)
    eligible_queue: VecDeque<(String, u8)>,
    /// Agents that rolled `< mute_probability` (or when `interject_enabled == false`) waiting for muted read-only sync
    muted_queue: VecDeque<(String, u8)>,
    /// Currently peeking agent ID in the sequential loop (tracks active interjection-capable peek)
    active_peeking_agent_id: Option<String>,
    /// Generation counter to cancel stale debounce timers when new messages arrive (Global mode)
    timer_generation: u64,
    /// Per-agent idle timer generation counters (PerAgent mode)
    per_agent_timer_gens: HashMap<String, u64>,
    /// Per-agent armed flags indicating an active countdown is running for that agent
    per_agent_armed: HashMap<String, bool>,
}

#[derive(Clone)]
pub struct RoomCoordinator {
    pub store: ChatroomStore,
    pub ragents_client: RagentsClient,
    pub callback_base_url: String,
    pub started_at: chrono::DateTime<Utc>,
    pub room_event_tx: broadcast::Sender<ChatroomEvent>,
    pub inspector_event_tx: broadcast::Sender<SessionEventEnvelope>,
    direct_mentions: Arc<Mutex<HashMap<String, DirectMentionState>>>,
    room_peek_states: Arc<Mutex<HashMap<String, RoomPeekState>>>,
    room_flow_logs: Arc<Mutex<HashMap<String, VecDeque<RoomFlowLogEntry>>>>,
    agent_token_usage: Arc<Mutex<HashMap<String, AgentTokenUsage>>>,
    seen_usage_rvs: Arc<Mutex<HashSet<u64>>>,
    hydrated_usage_agents: Arc<Mutex<HashSet<String>>>,
    hydrating_usage_agents: Arc<Mutex<HashSet<String>>>,
    last_agent_activity: Arc<Mutex<HashMap<String, String>>>,
    agent_switch_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    activation_lock_snapshots: Arc<Mutex<HashMap<String, ActivationLockSnapshot>>>,
    silent_peek_agents: Arc<Mutex<HashSet<String>>>,
    known_locked_agents: Arc<Mutex<HashSet<String>>>,
    running_background_processes: Arc<Mutex<HashMap<String, HashMap<String, ManagedProcessInfo>>>>,
}

impl RoomCoordinator {
    pub fn new(
        store: ChatroomStore,
        ragents_client: RagentsClient,
        callback_base_url: String,
    ) -> Self {
        let (room_event_tx, _) = broadcast::channel(1024);
        let (inspector_event_tx, _) = broadcast::channel(2048);
        Self {
            store,
            ragents_client,
            callback_base_url,
            started_at: Utc::now(),
            room_event_tx,
            inspector_event_tx,
            direct_mentions: Arc::new(Mutex::new(HashMap::new())),
            room_peek_states: Arc::new(Mutex::new(HashMap::new())),
            room_flow_logs: Arc::new(Mutex::new(HashMap::new())),
            agent_token_usage: Arc::new(Mutex::new(HashMap::new())),
            seen_usage_rvs: Arc::new(Mutex::new(HashSet::new())),
            hydrated_usage_agents: Arc::new(Mutex::new(HashSet::new())),
            hydrating_usage_agents: Arc::new(Mutex::new(HashSet::new())),
            last_agent_activity: Arc::new(Mutex::new(HashMap::new())),
            agent_switch_locks: Arc::new(Mutex::new(HashMap::new())),
            activation_lock_snapshots: Arc::new(Mutex::new(HashMap::new())),
            silent_peek_agents: Arc::new(Mutex::new(HashSet::new())),
            known_locked_agents: Arc::new(Mutex::new(HashSet::new())),
            running_background_processes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn agent_running_background_process_count(&self, agent_id: &str) -> usize {
        self.running_background_processes
            .lock()
            .expect("running_background_processes mutex poisoned")
            .get(agent_id)
            .map(|m| m.len())
            .unwrap_or(0)
    }

    pub fn agent_has_active_work(&self, agent: &RoomAgent) -> bool {
        if agent.is_manager() {
            return true;
        }
        agent.has_active_activation()
            || self.agent_running_background_process_count(&agent.agent_id) > 0
    }

    pub fn is_agent_locked_at(&self, agent: &RoomAgent, now: chrono::DateTime<Utc>) -> bool {
        if agent.is_manager() {
            return true;
        }
        self.agent_has_active_work(agent) || agent.is_locked_at(now)
    }

    fn record_activation_started_lock_snapshot(&self, agent: &RoomAgent, force_real_task: bool) {
        if agent.is_manager() {
            return;
        }
        let now = Utc::now();
        let had_bg = self.agent_running_background_process_count(&agent.agent_id) > 0;
        if force_real_task {
            self.silent_peek_agents
                .lock()
                .expect("silent_peek_agents mutex poisoned")
                .remove(&agent.agent_id);
        }
        let is_silent_peek = !force_real_task
            && !had_bg
            && self
                .silent_peek_agents
                .lock()
                .expect("silent_peek_agents mutex poisoned")
                .contains(&agent.agent_id);
        let preserved_locked_until = if is_silent_peek {
            agent.room_locked_until
        } else {
            None
        };
        let mut guard = self
            .activation_lock_snapshots
            .lock()
            .expect("activation_lock_snapshots mutex poisoned");
        if force_real_task {
            guard.insert(
                agent.agent_id.clone(),
                ActivationLockSnapshot {
                    started_at: now,
                    is_silent_peek: false,
                    preserved_locked_until: None,
                },
            );
        } else {
            guard
                .entry(agent.agent_id.clone())
                .or_insert(ActivationLockSnapshot {
                    started_at: now,
                    is_silent_peek,
                    preserved_locked_until,
                });
        }
        drop(guard);
        self.known_locked_agents
            .lock()
            .expect("known_locked_agents mutex poisoned")
            .insert(agent.agent_id.clone());
    }

    fn upgrade_activation_lock_to_real_task(&self, agent_id: &str) {
        self.silent_peek_agents
            .lock()
            .expect("silent_peek_agents mutex poisoned")
            .remove(agent_id);
        let mut guard = self
            .activation_lock_snapshots
            .lock()
            .expect("activation_lock_snapshots mutex poisoned");
        if let Some(snap) = guard.get_mut(agent_id) {
            snap.is_silent_peek = false;
            snap.preserved_locked_until = None;
        }
    }

    fn upsert_agent_running_background_process(
        &self,
        agent_id: &str,
        proc_info: ManagedProcessInfo,
    ) {
        if proc_info.phase != ManagedProcessPhase::Running {
            return;
        }
        let mut guard = self
            .running_background_processes
            .lock()
            .expect("running_background_processes mutex poisoned");
        guard
            .entry(agent_id.to_string())
            .or_default()
            .insert(proc_info.process_id.to_string(), proc_info);
    }

    fn remove_agent_running_background_process(&self, agent_id: &str, process_id: &str) {
        let mut guard = self
            .running_background_processes
            .lock()
            .expect("running_background_processes mutex poisoned");
        if let Some(map) = guard.get_mut(agent_id) {
            map.remove(process_id);
            if map.is_empty() {
                guard.remove(agent_id);
            }
        }
    }

    fn purge_activation_scoped_processes(
        &self,
        agent_id: &str,
        finished_act_id: Option<&ActivationId>,
    ) {
        let mut guard = self
            .running_background_processes
            .lock()
            .expect("running_background_processes mutex poisoned");
        if let Some(map) = guard.get_mut(agent_id) {
            map.retain(|_, info| {
                !(info.lifecycle == ProcessLifecycle::Activation
                    && finished_act_id
                        .map(|aid| &info.activation_id == aid)
                        .unwrap_or(true))
            });
            if map.is_empty() {
                guard.remove(agent_id);
            }
        }
    }

    fn clear_agent_running_background_processes(&self, agent_id: &str) {
        self.running_background_processes
            .lock()
            .expect("running_background_processes mutex poisoned")
            .remove(agent_id);
    }

    fn replace_agent_running_background_processes(
        &self,
        agent_id: &str,
        session_id: &SessionId,
        processes: Vec<ManagedProcessInfo>,
        started_after_cutoff: Option<chrono::DateTime<Utc>>,
    ) {
        let mut guard = self
            .running_background_processes
            .lock()
            .expect("running_background_processes mutex poisoned");
        let mut next_map: HashMap<String, ManagedProcessInfo> = HashMap::new();
        for p in processes {
            if p.phase == ManagedProcessPhase::Running && &p.session_id == session_id {
                next_map.insert(p.process_id.to_string(), p);
            }
        }
        if let Some(cutoff) = started_after_cutoff {
            if let Some(prev_map) = guard.get(agent_id) {
                for (pid, prev_info) in prev_map {
                    if &prev_info.session_id == session_id
                        && prev_info.phase == ManagedProcessPhase::Running
                        && prev_info.started_at >= cutoff
                    {
                        next_map
                            .entry(pid.clone())
                            .or_insert_with(|| prev_info.clone());
                    }
                }
            }
        }
        if next_map.is_empty() {
            guard.remove(agent_id);
        } else {
            guard.insert(agent_id.to_string(), next_map);
        }
    }

    pub async fn sync_agent_running_processes_from_snapshot(
        &self,
        agent: &RoomAgent,
        resp: &ListSessionProcessesResponse,
    ) {
        if agent.is_manager() || !resp.node_online || resp.error.is_some() {
            return;
        }
        let prev_count = self.agent_running_background_process_count(&agent.agent_id);
        let next_running_count = resp
            .processes
            .iter()
            .filter(|p| p.phase == ManagedProcessPhase::Running && p.session_id == resp.session_id)
            .count();
        if prev_count > 0 && next_running_count == 0 && !agent.has_active_activation() {
            if let Some(ref curr_rid) = agent.active_room_id {
                let lock_secs = self.effective_lock_timeout_secs(agent);
                if lock_secs > 0 {
                    let _ =
                        self.store
                            .refresh_agent_room_lock(&agent.agent_id, curr_rid, lock_secs);
                }
            }
        }
        self.replace_agent_running_background_processes(
            &agent.agent_id,
            &resp.session_id,
            resp.processes.clone(),
            None,
        );
        let now_count = self.agent_running_background_process_count(&agent.agent_id);

        if prev_count > 0 && now_count == 0 {
            let reconciled = self.reconcile_agent_runtime_and_processes(agent).await;
            if !self.agent_has_active_work(&reconciled) {
                let finalized = self.finalize_agent_idle_lock(&reconciled, true, None).await;
                if !self.is_agent_locked_at(&finalized, Utc::now()) {
                    let coord = self.clone();
                    let ag_clone = finalized.clone();
                    tokio::spawn(async move {
                        let _ = coord.evaluate_free_agent_dispatch(&ag_clone).await;
                    });
                }
            } else {
                self.emit_agent_updated_everywhere(&reconciled);
            }
        } else if prev_count != now_count {
            if now_count > 0 {
                self.known_locked_agents
                    .lock()
                    .expect("known_locked_agents mutex poisoned")
                    .insert(agent.agent_id.clone());
            }
            let latest = self
                .store
                .get_agent(&agent.agent_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| agent.clone());
            self.sync_agent_chatroom_context(&latest.agent_id).await;
            self.emit_agent_updated_everywhere(&latest);
        }
    }

    async fn reconcile_agent_runtime_and_processes(&self, agent: &RoomAgent) -> RoomAgent {
        if agent.is_manager() {
            return agent.clone();
        }
        let initial_act_id = agent.active_activation_id.clone();
        let initial_state = agent.runtime_state;
        let snapshot_started_at = Utc::now();
        let (sess_res, procs_res) = tokio::join!(
            self.ragents_client.get_session(&agent.active_session_id),
            self.ragents_client
                .list_session_processes(&agent.active_session_id),
        );

        let mut current = self
            .store
            .get_agent(&agent.agent_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| agent.clone());

        if current.active_session_id != agent.active_session_id {
            return current;
        }

        if let Ok(procs_resp) = procs_res {
            if procs_resp.node_online && procs_resp.error.is_none() {
                self.replace_agent_running_background_processes(
                    &current.agent_id,
                    &current.active_session_id,
                    procs_resp.processes,
                    Some(snapshot_started_at),
                );
            }
        }

        if let Ok(Some(sess)) = sess_res {
            if let Some(ref live_act_id) = sess.status.active_activation_id {
                let desired_state = match self.ragents_client.get_activation(live_act_id).await {
                    Ok(Some(act)) if act.status.phase == ActivationPhase::WaitingForInteraction => {
                        AgentRuntimeState::WaitingPermission
                    }
                    _ => AgentRuntimeState::Thinking,
                };
                if current.runtime_state != desired_state
                    || current.active_activation_id.as_ref() != Some(live_act_id)
                {
                    if let Ok(updated) = self.store.update_agent_runtime_state(
                        &current.agent_id,
                        desired_state,
                        Some(live_act_id.clone()),
                    ) {
                        current = updated;
                    }
                }
            } else if current.active_activation_id == initial_act_id
                && (initial_act_id.is_some() || initial_state != AgentRuntimeState::Idle)
                && (current.runtime_state != AgentRuntimeState::Idle
                    || current.active_activation_id.is_some())
            {
                if let Ok(updated) = self.store.update_agent_runtime_state(
                    &current.agent_id,
                    AgentRuntimeState::Idle,
                    None,
                ) {
                    current = updated;
                }
            }
        }

        current
    }

    async fn finalize_agent_idle_lock(
        &self,
        agent: &RoomAgent,
        start_fresh_idle_timer: bool,
        preserved_until: Option<chrono::DateTime<Utc>>,
    ) -> RoomAgent {
        if agent.is_manager() {
            self.emit_agent_updated_everywhere(agent);
            return agent.clone();
        }
        let now = Utc::now();
        let active_rid = agent
            .active_room_id
            .clone()
            .or_else(|| agent.scope_room_id.clone())
            .unwrap_or_else(|| agent.room_id.clone());

        if preserved_until.is_some_and(|u| u > now) {
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .insert(agent.agent_id.clone());
            self.sync_agent_chatroom_context(&agent.agent_id).await;
            self.emit_agent_updated_everywhere(agent);
            return agent.clone();
        }

        if start_fresh_idle_timer {
            if let Some(ref curr_rid) = agent.active_room_id {
                let lock_secs = self.effective_lock_timeout_secs(agent);
                if lock_secs > 0 {
                    if let Ok(Some(refreshed)) =
                        self.store
                            .refresh_agent_room_lock(&agent.agent_id, curr_rid, lock_secs)
                    {
                        self.known_locked_agents
                            .lock()
                            .expect("known_locked_agents mutex poisoned")
                            .insert(refreshed.agent_id.clone());
                        self.sync_agent_chatroom_context(&refreshed.agent_id).await;
                        self.emit_agent_updated_everywhere(&refreshed);
                        return refreshed;
                    }
                } else {
                    let released = self
                        .store
                        .release_agent_room_lock(&agent.agent_id)
                        .unwrap_or_else(|_| agent.clone());
                    let was_known = self
                        .known_locked_agents
                        .lock()
                        .expect("known_locked_agents mutex poisoned")
                        .remove(&released.agent_id);
                    if was_known && !active_rid.is_empty() {
                        self.emit_flow_status(
                            &active_rid,
                            format!(
                                "[🔓 锁定到期] @{} 已彻底空闲（锁定时长 0s），转为 Free 状态",
                                released.display_name()
                            ),
                        );
                    }
                    self.sync_agent_chatroom_context(&released.agent_id).await;
                    self.emit_agent_updated_everywhere(&released);
                    return released;
                }
            }
        }

        let was_known = self
            .known_locked_agents
            .lock()
            .expect("known_locked_agents mutex poisoned")
            .remove(&agent.agent_id);
        let settled = if agent.room_locked_until.is_some() {
            self.store
                .release_agent_room_lock(&agent.agent_id)
                .unwrap_or_else(|_| agent.clone())
        } else {
            agent.clone()
        };
        if was_known && !active_rid.is_empty() {
            self.emit_flow_status(
                &active_rid,
                format!(
                    "[🔓 锁定到期] @{} 静默窥屏后锁定已到期，转为 Free 状态",
                    settled.display_name()
                ),
            );
        }
        self.sync_agent_chatroom_context(&settled.agent_id).await;
        self.emit_agent_updated_everywhere(&settled);
        settled
    }

    fn agent_switch_lock(&self, agent_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self
            .agent_switch_locks
            .lock()
            .expect("agent_switch_locks mutex poisoned");
        guard
            .entry(agent_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    fn effective_lock_timeout_secs(&self, agent: &RoomAgent) -> u64 {
        let default_secs = self
            .store
            .get_manager_settings()
            .map(|s| s.default_agent_room_lock_secs)
            .unwrap_or(3600);
        agent.room_lock_secs.unwrap_or(default_secs)
    }

    fn build_agent_membership_badges(&self, agent: &RoomAgent) -> Vec<AgentRoomMembershipBadge> {
        if agent.is_manager() {
            return Vec::new();
        }
        let Ok(memberships) = self.store.list_agent_memberships(&agent.agent_id) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(memberships.len());
        for (m, room) in memberships {
            let unread = self
                .store
                .list_room_messages_for_member(&m.room_id, m.last_delivered_seq, agent)
                .unwrap_or_default();
            let unread_count = unread.len() as u64;
            let waiting_mention_count = unread
                .iter()
                .filter(|msg| {
                    msg.mentions
                        .iter()
                        .any(|target| target.eq_ignore_ascii_case(&agent.name))
                })
                .count() as u64;
            out.push(AgentRoomMembershipBadge {
                is_active_room: agent.active_room_id.as_deref() == Some(m.room_id.as_str()),
                room_id: m.room_id,
                room_name: room.name,
                node_id: room.node_id,
                workspace_path: room.workspace_path,
                member_order: m.member_order,
                last_delivered_seq: m.last_delivered_seq,
                room_last_seq: room.last_msg_seq,
                unread_count,
                waiting_mention_count,
                initial_context_limit: m.initial_context_limit,
                initial_context_synced: m.initial_context_synced,
                joined_at: m.joined_at,
            });
        }
        out
    }

    pub fn to_agent_public(&self, agent: RoomAgent) -> RoomAgentPublic {
        let usage = self
            .agent_token_usage
            .lock()
            .expect("agent_token_usage mutex poisoned")
            .get(&agent.agent_id)
            .cloned()
            .unwrap_or_default();
        let effective_lock_secs = self.effective_lock_timeout_secs(&agent);
        let memberships = self.build_agent_membership_badges(&agent);
        let active_room_name = agent.active_room_id.as_deref().and_then(|rid| {
            memberships
                .iter()
                .find(|m| m.room_id == rid)
                .map(|m| m.room_name.clone())
                .or_else(|| self.store.get_room(rid).ok().flatten().map(|r| r.name))
        });
        let waiting_here_count = memberships
            .iter()
            .find(|m| m.room_id == agent.room_id)
            .map(|m| m.unread_count)
            .unwrap_or(0);
        let now = Utc::now();
        let running_bg_count = self.agent_running_background_process_count(&agent.agent_id) as u32;
        let has_active_work = self.agent_has_active_work(&agent);
        let is_locked = self.is_agent_locked_at(&agent, now);
        let is_locked_here = if agent.is_manager() {
            agent.scope_room_id.as_deref() == Some(agent.room_id.as_str())
                || agent.room_id == agent.room_id
        } else {
            agent.active_room_id.as_deref() == Some(agent.room_id.as_str()) && is_locked
        };
        let mut pub_agent: RoomAgentPublic = agent.into();
        pub_agent.token_usage = usage;
        pub_agent.active_schedule_count = self
            .store
            .count_active_agent_schedules(&pub_agent.agent_id)
            .unwrap_or(0);
        pub_agent.effective_room_lock_secs = effective_lock_secs;
        pub_agent.active_room_name = active_room_name;
        pub_agent.waiting_here_count = waiting_here_count;
        pub_agent.joined_rooms = memberships;
        pub_agent.is_locked = is_locked;
        pub_agent.is_locked_here = is_locked_here;
        pub_agent.is_free = !is_locked;
        pub_agent.running_background_process_count = running_bg_count;
        if has_active_work {
            pub_agent.room_locked_until = None;
        }
        pub_agent
    }

    pub async fn to_agent_public_hydrated(&self, agent: RoomAgent) -> RoomAgentPublic {
        self.ensure_agent_usage_hydrated(&agent).await;
        self.to_agent_public(agent)
    }

    pub fn emit_agent_updated_everywhere(&self, agent: &RoomAgent) {
        if agent.is_manager() {
            if !agent.room_id.is_empty() {
                self.emit_room_event(ChatroomEvent::AgentUpdated {
                    room_id: agent.room_id.clone(),
                    agent: self.to_agent_public(agent.clone()),
                });
            }
            return;
        }
        let global_pub = self.to_agent_public(agent.clone());
        self.emit_room_event(ChatroomEvent::GlobalAgentUpdated { agent: global_pub });

        if let Ok(memberships) = self.store.list_agent_memberships(&agent.agent_id) {
            for (m, _) in memberships {
                if let Ok(Some(room_scoped)) =
                    self.store.get_agent_in_room(&m.room_id, &agent.agent_id)
                {
                    self.emit_room_event(ChatroomEvent::AgentUpdated {
                        room_id: m.room_id,
                        agent: self.to_agent_public(room_scoped),
                    });
                }
            }
        }
    }

    pub fn record_turn_usage(
        &self,
        agent_id: &str,
        is_active_session: bool,
        rv: u64,
        usage: &openresponses_rust::Usage,
    ) {
        {
            let mut seen = self
                .seen_usage_rvs
                .lock()
                .expect("seen_usage_rvs mutex poisoned");
            if !seen.insert(rv) {
                return;
            }
        }
        let input_tokens = i64::from(usage.input_tokens);
        let output_tokens = i64::from(usage.output_tokens);
        let total = if usage.total_tokens > 0 {
            i64::from(usage.total_tokens)
        } else {
            input_tokens + output_tokens
        };
        let bd = TokenUsageBreakdown {
            input_tokens,
            output_tokens,
            total_tokens: total,
            cached_tokens: i64::from(usage.input_tokens_details.cached_tokens),
            reasoning_tokens: i64::from(usage.output_tokens_details.reasoning_tokens),
        };
        let mut guard = self
            .agent_token_usage
            .lock()
            .expect("agent_token_usage mutex poisoned");
        let entry = guard.entry(agent_id.to_string()).or_default();
        if is_active_session || entry.current_context_tokens == 0 {
            entry.current_context_tokens = bd.total_tokens;
        }
        entry.last_usage = Some(bd.clone());
        entry.total_usage.input_tokens += bd.input_tokens;
        entry.total_usage.output_tokens += bd.output_tokens;
        entry.total_usage.total_tokens += bd.total_tokens;
        entry.total_usage.cached_tokens += bd.cached_tokens;
        entry.total_usage.reasoning_tokens += bd.reasoning_tokens;
        entry.turn_count += 1;
    }

    pub async fn ensure_agent_usage_hydrated(&self, agent: &RoomAgent) {
        let already_hydrated = {
            let guard = self
                .hydrated_usage_agents
                .lock()
                .expect("hydrated_usage_agents mutex poisoned");
            guard.contains(&agent.agent_id)
        };
        if already_hydrated {
            return;
        }

        let mut session_ids = Vec::new();
        for entry in &agent.session_chain {
            if let Some(ref c_sid) = entry.compaction_session_id {
                if !session_ids.contains(c_sid) {
                    session_ids.push(c_sid.clone());
                }
            }
            if !session_ids.contains(&entry.working_session_id) {
                session_ids.push(entry.working_session_id.clone());
            }
        }
        if !session_ids.contains(&agent.active_session_id) {
            session_ids.push(agent.active_session_id.clone());
        }

        let results = futures::future::join_all(session_ids.into_iter().map(|sid| async move {
            let events = self
                .ragents_client
                .read_events_with_mode(Some(&sid), 0, ContentFetchMode::View)
                .await
                .ok();
            (sid, events)
        }))
        .await;

        for (sid, maybe_events) in results {
            if let Some(events) = maybe_events {
                for env in events {
                    if let SessionEvent::TurnCompleted {
                        usage: Some(ref u), ..
                    } = env.event
                    {
                        self.record_turn_usage(
                            &agent.agent_id,
                            sid == agent.active_session_id,
                            env.resource_version.value(),
                            u,
                        );
                    }
                }
            }
        }

        let mut guard = self
            .hydrated_usage_agents
            .lock()
            .expect("hydrated_usage_agents mutex poisoned");
        guard.insert(agent.agent_id.clone());
    }

    pub fn trigger_background_usage_hydration(&self, agents: Vec<RoomAgent>) {
        if agents.is_empty() {
            return;
        }
        let mut to_hydrate = Vec::new();
        {
            let hydrated = self
                .hydrated_usage_agents
                .lock()
                .expect("hydrated_usage_agents mutex poisoned");
            let mut hydrating = self
                .hydrating_usage_agents
                .lock()
                .expect("hydrating_usage_agents mutex poisoned");
            for ag in agents {
                if !hydrated.contains(&ag.agent_id) && hydrating.insert(ag.agent_id.clone()) {
                    to_hydrate.push(ag);
                }
            }
        }
        if to_hydrate.is_empty() {
            return;
        }

        let coord = self.clone();
        tokio::spawn(async move {
            futures::stream::iter(to_hydrate)
                .for_each_concurrent(4, |ag| {
                    let coord = coord.clone();
                    async move {
                        let had_usage_before = {
                            let guard = coord
                                .agent_token_usage
                                .lock()
                                .expect("agent_token_usage mutex poisoned");
                            guard.contains_key(&ag.agent_id)
                        };
                        coord.ensure_agent_usage_hydrated(&ag).await;
                        {
                            let mut hydrating = coord
                                .hydrating_usage_agents
                                .lock()
                                .expect("hydrating_usage_agents mutex poisoned");
                            hydrating.remove(&ag.agent_id);
                        }
                        let has_usage_after = {
                            let guard = coord
                                .agent_token_usage
                                .lock()
                                .expect("agent_token_usage mutex poisoned");
                            guard.contains_key(&ag.agent_id)
                        };
                        if !had_usage_before && has_usage_after {
                            if let Ok(Some(fresh)) = coord.store.get_agent(&ag.agent_id) {
                                coord.emit_agent_updated_everywhere(&fresh);
                            }
                        }
                    }
                })
                .await;
        });
    }

    pub async fn build_agent_message_queues(&self, agent: &RoomAgent) -> AgentMessageQueueSnapshot {
        let Ok(resp) = self
            .ragents_client
            .list_session_queues(&agent.active_session_id)
            .await
        else {
            return AgentMessageQueueSnapshot::default();
        };

        let is_agent_idle =
            agent.runtime_state == AgentRuntimeState::Idle && agent.active_activation_id.is_none();

        let map_entry =
            |msg: SessionQueueMessage, idx: usize, total: usize| -> BaseQueuedMessageEntry {
                let msg_seqs: Vec<u64> = msg
                    .metadata
                    .get("msg_seqs")
                    .map(|raw| {
                        raw.split(',')
                            .filter_map(|s| s.trim().parse::<u64>().ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let primary_msg_seq = msg
                    .metadata
                    .get("primary_msg_seq")
                    .and_then(|s| s.trim().parse::<u64>().ok());

                let raw_text = msg
                    .content
                    .iter()
                    .filter_map(|c| match c {
                        MessageContent::InputText { text }
                        | MessageContent::OutputText { text, .. }
                        | MessageContent::PlainText { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");

                let sender_label = msg.metadata.get("sender_name").cloned().unwrap_or_else(|| {
                    if raw_text.contains("Background Process Exited") {
                        "⚙️ 后台进程通知".to_string()
                    } else if raw_text.contains("<scheduled_task_trigger") {
                        "⏰ 定时任务".to_string()
                    } else if raw_text.contains("[System Reminder") {
                        "🔔 系统提醒".to_string()
                    } else {
                        "System".to_string()
                    }
                });

                let preview = msg.metadata.get("preview").cloned().unwrap_or_else(|| {
                    let trimmed = raw_text.trim();
                    let mut out = String::new();
                    for ch in trimmed.chars().take(180) {
                        out.push(ch);
                    }
                    if trimmed.chars().count() > 180 {
                        out.push_str("...");
                    }
                    out
                });

                let status_label = match msg.queue_kind {
                    QueueKind::Realtime => {
                        if is_agent_idle {
                            "实时队列 · 待调度执行".to_string()
                        } else {
                            "实时队列 · 等待当前步骤间隙全量注入".to_string()
                        }
                    }
                    QueueKind::Pending => {
                        if idx == 0 {
                            if is_agent_idle {
                                "阻塞队首 · 待调度执行".to_string()
                            } else {
                                "阻塞队首 · 等待当前回合结束 (1-by-1)".to_string()
                            }
                        } else {
                            format!("阻塞队列 #{}/{} · 顺位独立执行", idx + 1, total)
                        }
                    }
                };

                BaseQueuedMessageEntry {
                    id: msg.id,
                    queue_kind: msg.queue_kind,
                    sender_label,
                    preview,
                    tool_policy: msg.tool_policy,
                    metadata: msg.metadata,
                    msg_seqs,
                    primary_msg_seq,
                    status_label,
                    created_at: msg.created_at,
                }
            };

        let rt_total = resp.realtime.len();
        let pd_total = resp.pending.len();
        AgentMessageQueueSnapshot {
            realtime_messages: resp
                .realtime
                .into_iter()
                .enumerate()
                .map(|(i, m)| map_entry(m, i, rt_total))
                .collect(),
            pending_messages: resp
                .pending
                .into_iter()
                .enumerate()
                .map(|(i, m)| map_entry(m, i, pd_total))
                .collect(),
        }
    }

    pub fn build_room_pending_pool(&self, room_id: &str) -> RoomPendingPoolResponse {
        let Ok(Some(snap)) = self.store.get_room_pending_pool_snapshot(room_id) else {
            return RoomPendingPoolResponse {
                room_id: room_id.to_string(),
                ..Default::default()
            };
        };
        let crate::store::RoomPendingPoolSnapshot {
            room,
            agents,
            manager,
            memberships,
            messages,
            reads_map,
        } = snap;

        let mut waiting_messages = Vec::new();
        let mut per_agent_unread: HashMap<String, (u64, u64)> = HashMap::new();
        for ag in &agents {
            per_agent_unread.insert(ag.agent_id.clone(), (0, 0));
        }

        for m in messages {
            if m.sender_kind == SenderKind::System {
                continue;
            }
            let reads_for_msg = reads_map.get(&m.msg_seq).map(Vec::as_slice).unwrap_or(&[]);
            let status = ChatroomStore::evaluate_message_consumption(
                &m,
                &agents,
                manager.as_ref(),
                &memberships,
                reads_for_msg,
            );
            for aid in &status.waiting_agent_ids {
                if let Some((total, countable)) = per_agent_unread.get_mut(aid) {
                    *total += 1;
                    if is_peek_countable_message(&m) {
                        *countable += 1;
                    }
                }
            }
            if !status.waiting_agent_names.is_empty() {
                waiting_messages.push(RoomPendingPoolMessageEntry {
                    msg_seq: m.msg_seq,
                    sender_name: m.sender_name,
                    sender_kind: m.sender_kind,
                    content: m.content,
                    mentions: m.mentions,
                    is_realtime: m.is_realtime,
                    can_withdraw: status.can_withdraw,
                    waiting_agent_names: status.waiting_agent_names,
                    delivered_agent_names: status.delivered_agent_names,
                    created_at: m.created_at,
                });
            }
        }

        let now = Utc::now();
        let per_agent = agents
            .into_iter()
            .map(|ag| {
                let (unread_count, countable_unread_count) = per_agent_unread
                    .get(&ag.agent_id)
                    .copied()
                    .unwrap_or((0, 0));
                let active_room_name = ag.active_room_id.as_deref().and_then(|rid| {
                    if rid == room_id {
                        Some(room.name.clone())
                    } else {
                        self.store.get_room(rid).ok().flatten().map(|r| r.name)
                    }
                });
                let is_locked_elsewhere = ag.active_room_id.as_deref() != Some(room_id)
                    && self.is_agent_locked_at(&ag, now);
                let room_locked_until = if self.agent_has_active_work(&ag) {
                    None
                } else {
                    ag.room_locked_until
                };
                RoomPendingPoolAgentStatus {
                    agent_id: ag.agent_id,
                    agent_name: ag.name,
                    avatar: ag.avatar,
                    last_delivered_seq: ag.last_delivered_seq,
                    unread_count,
                    countable_unread_count,
                    is_locked_elsewhere,
                    active_room_name,
                    room_locked_until,
                }
            })
            .collect();

        RoomPendingPoolResponse {
            room_id: room_id.to_string(),
            room_last_seq: room.last_msg_seq,
            total_undelivered_messages: waiting_messages.len(),
            waiting_messages,
            per_agent,
        }
    }

    pub async fn withdraw_room_pending_message(
        &self,
        room_id: &str,
        msg_seq: u64,
    ) -> Result<(RoomMessage, RoomPendingPoolResponse), crate::store::ChatStoreError> {
        let (msg, updated_room) = self
            .store
            .withdraw_room_pending_message_atomic(room_id, msg_seq)?;
        self.emit_room_event(ChatroomEvent::MessageWithdrawn {
            room_id: room_id.to_string(),
            msg_seq,
            withdrawn_message: msg.clone(),
        });
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: room_id.to_string(),
            room: updated_room,
        });
        self.emit_flow_status(
            room_id,
            format!("[↩️ 暂存撤回] 已从聊天室未投递暂存池撤回用户消息 #{msg_seq}"),
        );
        let pool = self.build_room_pending_pool(room_id);
        Ok((msg, pool))
    }

    pub async fn withdraw_agent_queued_message(
        &self,
        agent_id: &str,
        queue_msg_id: i64,
    ) -> anyhow::Result<WithdrawQueuedMessageResponse> {
        let agent = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("Agent {agent_id} 不存在"))?;

        let removed = self
            .ragents_client
            .withdraw_session_queue_message(&agent.active_session_id, queue_msg_id)
            .await
            .map_err(|e| anyhow::anyhow!("该排队消息已被 Agent 读取或不存在，无法撤回: {e}"))?;

        let meta = &removed.removed_message.metadata;
        let msg_seqs: Vec<u64> = meta
            .get("msg_seqs")
            .map(|raw| {
                raw.split(',')
                    .filter_map(|s| s.trim().parse::<u64>().ok())
                    .collect()
            })
            .unwrap_or_default();
        let primary_msg_seq = meta
            .get("primary_msg_seq")
            .and_then(|s| s.trim().parse::<u64>().ok());

        let active_room_id = agent
            .active_room_id
            .clone()
            .or_else(|| agent.scope_room_id.clone())
            .unwrap_or_else(|| agent.room_id.clone());

        if let Some(min_seq) = msg_seqs.iter().copied().min() {
            if !active_room_id.is_empty() && agent.last_delivered_seq >= min_seq {
                let _ = self.store.set_agent_last_delivered_seq(
                    &active_room_id,
                    &agent.agent_id,
                    min_seq.saturating_sub(1),
                );
            }
        }

        let mut withdrawn_room_msg: Option<RoomMessage> = None;
        if let Some(pseq) = primary_msg_seq {
            if !active_room_id.is_empty() {
                if let Ok(Some(existing)) = self.store.get_room_message(&active_room_id, pseq) {
                    let _ = self.store.delete_room_message(&active_room_id, pseq)?;
                    self.emit_room_event(ChatroomEvent::MessageWithdrawn {
                        room_id: active_room_id.clone(),
                        msg_seq: pseq,
                        withdrawn_message: existing.clone(),
                    });
                    withdrawn_room_msg = Some(existing);
                }
            }
        }

        let updated_agent = self
            .store
            .get_agent_in_room(&active_room_id, agent_id)?
            .unwrap_or(agent);
        let message_queues = self.build_agent_message_queues(&updated_agent).await;

        self.emit_agent_updated_everywhere(&updated_agent);
        if !active_room_id.is_empty() {
            self.emit_flow_status(
                &active_room_id,
                format!(
                    "[↩️ 队列撤回] 已从 @{} 的底层 {:?} 队列撤回条目 #{}",
                    updated_agent.display_name(),
                    removed.removed_message.queue_kind,
                    queue_msg_id
                ),
            );
        }

        Ok(WithdrawQueuedMessageResponse {
            withdrawn_message: withdrawn_room_msg,
            removed_queue_id: queue_msg_id,
            message_queues,
        })
    }

    pub async fn retry_agent_turn(
        &self,
        agent_id: &str,
        dismiss_msg_seq: Option<u64>,
    ) -> anyhow::Result<Activation> {
        let base_agent = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;
        let active_room_id = base_agent
            .active_room_id
            .clone()
            .or_else(|| base_agent.scope_room_id.clone())
            .ok_or_else(|| anyhow::anyhow!("Agent 当前未处于任何活跃房间"))?;
        let agent = self
            .store
            .get_agent_in_room(&active_room_id, agent_id)?
            .unwrap_or(base_agent);
        let room = self
            .store
            .get_room(&active_room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {active_room_id} not found"))?;

        if let Some(seq) = dismiss_msg_seq {
            if let Ok(Some(sys_msg)) = self.store.get_room_message(&room.room_id, seq) {
                if sys_msg.sender_kind == SenderKind::System {
                    let _ = self.store.delete_room_message(&room.room_id, seq);
                    self.emit_room_event(ChatroomEvent::MessageWithdrawn {
                        room_id: room.room_id.clone(),
                        msg_seq: seq,
                        withdrawn_message: sys_msg,
                    });
                }
            }
        }

        let room = self
            .store
            .get_room(&active_room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {active_room_id} not found"))?;
        let unread = self.store.list_room_messages_for_member(
            &room.room_id,
            agent.last_delivered_seq,
            &agent,
        )?;

        {
            let mut dm_guard = self
                .direct_mentions
                .lock()
                .expect("direct_mentions mutex poisoned");
            dm_guard.insert(
                agent.agent_id.clone(),
                DirectMentionState {
                    from_human: true,
                    spoke: false,
                    nudged: false,
                },
            );
        }

        if !agent.is_manager() {
            let lock_secs = self.effective_lock_timeout_secs(&agent);
            let _ = self
                .store
                .lock_agent_to_room(&agent.agent_id, &room.room_id, lock_secs);
            self.record_activation_started_lock_snapshot(&agent, true);
        }

        let (updated_agent, act) = if !unread.is_empty() {
            let max_seq = room.last_msg_seq;
            let formatted =
                format_delivery_payload(&room, &agent, &unread, DeliveryMode::DirectMention);
            let metadata = build_chatroom_queue_metadata(&unread, "chatroom_retry", true);
            let upd = self.store.advance_agent_delivery_cursor(
                &room.room_id,
                &agent.agent_id,
                max_seq,
            )?;
            let _ = self
                .store
                .mark_membership_synced(&room.room_id, &agent.agent_id, max_seq);
            let resp = self
                .ragents_client
                .enqueue_session_message(
                    &upd.active_session_id,
                    QueueKind::Pending,
                    EnqueueSessionMessageRequest {
                        content: vec![MessageContent::InputText { text: formatted }],
                        tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                        metadata,
                        model_override: None,
                    },
                )
                .await?;
            let act = if let Some(act_id) = resp.spawned_activation_id {
                self.ragents_client
                    .get_activation(&act_id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("spawned activation {act_id} missing"))?
            } else {
                let sess = self
                    .ragents_client
                    .get_session(&upd.active_session_id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("session missing"))?;
                if let Some(active_id) = sess.status.active_activation_id {
                    self.ragents_client
                        .get_activation(&active_id)
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("active activation missing"))?
                } else {
                    anyhow::bail!("重试消息已加入阻塞队列，等待当前绑定节点就绪后执行")
                }
            };
            (upd, act)
        } else {
            let upd = self.store.advance_agent_delivery_cursor(
                &room.room_id,
                &agent.agent_id,
                agent.last_delivered_seq,
            )?;
            let resumed = self
                .ragents_client
                .resume_session(&upd.active_session_id)
                .await?;
            (upd, resumed.activation)
        };

        let act_id = ActivationId::new(act.metadata.id.clone());
        let mut final_agent = updated_agent.clone();
        self.cancel_agent_per_agent_timer(&room.room_id, &updated_agent.agent_id);
        if act.status.phase.is_active() {
            if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                &updated_agent.agent_id,
                AgentRuntimeState::Thinking,
                Some(act_id),
            ) {
                final_agent = thinking_agent;
            }
        }
        self.emit_agent_updated_everywhere(&final_agent);
        self.emit_flow_status(
            &room.room_id,
            format!(
                "[🔄 异常重试] 已触发 @{} 直接重试中断/失败的回合",
                final_agent.display_name()
            ),
        );

        Ok(act)
    }

    pub async fn build_agent_permission_summary(
        &self,
        agent: &RoomAgent,
        session: Option<&Session>,
        events: &[SessionEventEnvelope],
    ) -> AgentPermissionSummary {
        let scheduling = session
            .map(|s| &s.spec.scheduling)
            .unwrap_or(&agent.scheduling);
        let (node_id, workspace_path) = match scheduling {
            SchedulingMode::Pinned {
                node_id,
                workspace_path,
            } => (
                Some(node_id.clone()),
                Some(workspace_path.to_string_lossy().into_owned()),
            ),
            SchedulingMode::Floating { .. } => {
                (session.and_then(|s| s.status.bound_node_id.clone()), None)
            }
        };

        let node = match &node_id {
            Some(nid) => self.ragents_client.get_node(nid).await.ok().flatten(),
            None => None,
        };

        let mut defaults = BTreeMap::new();
        for cat in ["file_read", "file_write", "command_work_dir", "http_hosts"] {
            defaults.insert(cat.to_string(), "ask".to_string());
        }

        fn apply_default(
            defaults: &mut BTreeMap<String, String>,
            cat: &str,
            rs: &Option<RuleSet<String>>,
        ) {
            if let Some(r) = rs {
                if let Some(d) = r.default {
                    let s = match d {
                        DefaultPermissionDecision::Allow => "allow",
                        DefaultPermissionDecision::Deny => "deny",
                        DefaultPermissionDecision::Ask => "ask",
                    };
                    defaults.insert(cat.to_string(), s.to_string());
                }
            }
        }

        fn collect_layer_rules(
            layer: &PermissionPolicyLayer,
            scope: &str,
            scope_label: &str,
            can_delete: bool,
            defaults: &mut BTreeMap<String, String>,
            out: &mut Vec<PermissionRuleEntry>,
        ) {
            let cats = [
                ("file_read", &layer.file_read),
                ("file_write", &layer.file_write),
                ("command_work_dir", &layer.command_work_dir),
                ("http_hosts", &layer.http_hosts),
            ];
            for (cat, rs_opt) in cats {
                apply_default(defaults, cat, rs_opt);
                let Some(rs) = rs_opt else { continue };
                if let Some(ref allow_list) = rs.allow {
                    for rule in allow_list {
                        if !can_delete
                            && scope == "node_base"
                            && (rule == "." || rule == "/tmp")
                            && matches!(cat, "file_read" | "file_write" | "command_work_dir")
                        {
                            continue;
                        }
                        out.push(PermissionRuleEntry {
                            category: cat.to_string(),
                            list_kind: "allow".to_string(),
                            rule: rule.clone(),
                            scope: scope.to_string(),
                            scope_label: scope_label.to_string(),
                            can_delete,
                        });
                    }
                }
                if let Some(ref deny_list) = rs.deny {
                    for rule in deny_list {
                        out.push(PermissionRuleEntry {
                            category: cat.to_string(),
                            list_kind: "deny".to_string(),
                            rule: rule.clone(),
                            scope: scope.to_string(),
                            scope_label: scope_label.to_string(),
                            can_delete,
                        });
                    }
                }
            }
        }

        let mut rules = Vec::new();
        let active_rid = agent
            .active_room_id
            .as_deref()
            .or(agent.scope_room_id.as_deref())
            .unwrap_or(&agent.room_id);
        let room_tmp_dir = Self::room_tmp_dir(active_rid);
        let sess_id_str = session
            .map(|s| s.metadata.id.as_str())
            .unwrap_or_else(|| agent.active_session_id.as_str());
        let sess_tmp_dir = format!("$TMPDIR (sessions/{sess_id_str})");
        let ws_display = workspace_path
            .as_deref()
            .map(|p| format!(". ({p})"))
            .unwrap_or_else(|| format!(". ({room_tmp_dir})"));
        for cat in ["file_read", "file_write", "command_work_dir"] {
            rules.push(PermissionRuleEntry {
                category: cat.to_string(),
                list_kind: "allow".to_string(),
                rule: ws_display.clone(),
                scope: "builtin".to_string(),
                scope_label: "内置默认 · 工作目录".to_string(),
                can_delete: false,
            });
            if workspace_path.is_some() {
                rules.push(PermissionRuleEntry {
                    category: cat.to_string(),
                    list_kind: "allow".to_string(),
                    rule: room_tmp_dir.clone(),
                    scope: "builtin".to_string(),
                    scope_label: "内置默认 · 附加临时目录".to_string(),
                    can_delete: false,
                });
            }
            rules.push(PermissionRuleEntry {
                category: cat.to_string(),
                list_kind: "allow".to_string(),
                rule: sess_tmp_dir.clone(),
                scope: "builtin".to_string(),
                scope_label: "内置默认 · Session临时目录".to_string(),
                can_delete: false,
            });
            if let Some(s) = session {
                for anc_sid in s.status.ancestor_session_ids.iter().take(3) {
                    if anc_sid.as_str() == sess_id_str {
                        continue;
                    }
                    rules.push(PermissionRuleEntry {
                        category: cat.to_string(),
                        list_kind: "allow".to_string(),
                        rule: format!("$TMPDIR (sessions/{anc_sid})"),
                        scope: "builtin".to_string(),
                        scope_label: "内置默认 · 历史Session临时目录 (最近3代)".to_string(),
                        can_delete: false,
                    });
                }
            }
        }

        if let Some(ref n) = node {
            collect_layer_rules(
                &n.spec.base_permissions,
                "node_base",
                "节点配置 (daemon.toml)",
                false,
                &mut defaults,
                &mut rules,
            );
            collect_layer_rules(
                &n.spec.granted_permissions,
                "node_grant",
                "节点全局授权 (AllowNode)",
                true,
                &mut defaults,
                &mut rules,
            );
            if let Some(ref ws_str) = workspace_path {
                let norm_ws = normalize_and_resolve_workspace_path(std::path::Path::new(ws_str))
                    .to_string_lossy()
                    .into_owned();
                let mut matched_keys = vec![norm_ws];
                if !matched_keys.contains(ws_str) {
                    matched_keys.push(ws_str.clone());
                }
                for key in matched_keys {
                    if let Some(ws_layer) = n.spec.workspace_permissions.get(&key) {
                        collect_layer_rules(
                            ws_layer,
                            "workspace_grant",
                            "当前项目授权 (AllowWorkspace)",
                            true,
                            &mut defaults,
                            &mut rules,
                        );
                    }
                }
            }
        }

        if let Some(s) = session {
            collect_layer_rules(
                &s.spec.permissions,
                "session_grant",
                "本 Agent 会话授权 (AllowSession)",
                true,
                &mut defaults,
                &mut rules,
            );
        }

        // Also extract `AllowActivation` grants for the currently active activation (if any)
        let active_act_id = session
            .and_then(|s| s.status.active_activation_id.clone())
            .or_else(|| {
                if agent.runtime_state != AgentRuntimeState::Idle {
                    agent.active_activation_id.clone()
                } else {
                    None
                }
            });

        if let Some(ref current_act_id) = active_act_id {
            let mut req_map: BTreeMap<PermissionRequestId, CapabilityRequest> = BTreeMap::new();
            for env in events {
                if let SessionEvent::PermissionRequested { ref request } = env.event {
                    let ev_act = env.activation_id.as_ref().unwrap_or(&request.activation_id);
                    if ev_act == current_act_id {
                        req_map.insert(request.id.clone(), request.capability.clone());
                    }
                }
            }

            let mut active_act_layer = PermissionPolicyLayer::default();
            for env in events {
                if let SessionEvent::PermissionResolved {
                    ref request_id,
                    decision: PermissionDecision::AllowActivation,
                    ref override_path,
                    ..
                } = env.event
                {
                    if let Some(base_cap) = req_map.get(request_id) {
                        let effective_cap = base_cap.with_override_path(override_path.as_deref());
                        active_act_layer.grant_capability(&effective_cap);
                    }
                }
            }

            collect_layer_rules(
                &active_act_layer,
                "activation_grant",
                "本轮回复激活 (AllowActivation)",
                false,
                &mut defaults,
                &mut rules,
            );
        }

        AgentPermissionSummary {
            node_id: node_id.map(|n| n.to_string()),
            workspace_path,
            defaults,
            rules,
        }
    }

    pub async fn revoke_agent_permission_rule(
        &self,
        agent_id: &str,
        req: RevokeAgentPermissionRuleRequest,
    ) -> anyhow::Result<AgentPermissionSummary> {
        let agent = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;
        let target_session_id = req
            .session_id
            .clone()
            .unwrap_or_else(|| agent.active_session_id.clone());
        let mut session = self
            .ragents_client
            .get_session(&target_session_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("session {target_session_id} not found"))?;

        let target_node_id = match &session.spec.scheduling {
            SchedulingMode::Pinned { node_id, .. } => Some(node_id.clone()),
            SchedulingMode::Floating { .. } => session.status.bound_node_id.clone(),
        };

        match req.scope.as_str() {
            "session_grant" => {
                let mut perms = session.spec.permissions.clone();
                if !perms.revoke_rule(&req.category, &req.list_kind, &req.rule) {
                    anyhow::bail!("未在当前会话权限中找到规则: {}", req.rule);
                }
                session = self
                    .ragents_client
                    .patch_session(
                        &target_session_id,
                        PatchSessionSpecRequest {
                            permissions: Some(perms),
                            ..Default::default()
                        },
                    )
                    .await?;
                if !agent.is_manager() {
                    if let Some(ref active_rid) = agent.active_room_id {
                        if let Ok(Some(active_room)) = self.store.get_room(active_rid) {
                            let (pk_node, pk_ws) =
                                crate::store::permission_key_for_room(&active_room);
                            let _ = self.store.save_agent_workspace_permissions(
                                &agent.agent_id,
                                &pk_node,
                                &pk_ws,
                                &session.spec.permissions,
                            );
                        }
                    }
                }
            }
            "workspace_grant" => {
                let nid = target_node_id
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("当前 Agent 未绑定节点"))?;
                let node = self
                    .ragents_client
                    .get_node(&nid)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("节点 {nid} 不存在"))?;
                let mut ws_map = node.spec.workspace_permissions.clone();
                let mut removed = false;
                if let SchedulingMode::Pinned {
                    ref workspace_path, ..
                } = session.spec.scheduling
                {
                    let raw_ws = workspace_path.to_string_lossy().into_owned();
                    let norm_ws = normalize_and_resolve_workspace_path(workspace_path)
                        .to_string_lossy()
                        .into_owned();
                    for k in [norm_ws, raw_ws] {
                        if let Some(layer) = ws_map.get_mut(&k) {
                            if layer.revoke_rule(&req.category, &req.list_kind, &req.rule) {
                                removed = true;
                            }
                        }
                    }
                }
                if !removed {
                    anyhow::bail!("未在项目工作区权限中找到规则: {}", req.rule);
                }
                self.ragents_client
                    .patch_node(
                        &nid,
                        PatchNodeSpecRequest {
                            workspace_permissions: Some(ws_map),
                            ..Default::default()
                        },
                    )
                    .await?;
            }
            "node_grant" => {
                let nid = target_node_id
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("当前 Agent 未绑定节点"))?;
                let node = self
                    .ragents_client
                    .get_node(&nid)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("节点 {nid} 不存在"))?;
                let mut granted = node.spec.granted_permissions.clone();
                if !granted.revoke_rule(&req.category, &req.list_kind, &req.rule) {
                    anyhow::bail!("未在节点全局授权中找到规则: {}", req.rule);
                }
                self.ragents_client
                    .patch_node(
                        &nid,
                        PatchNodeSpecRequest {
                            granted_permissions: Some(granted),
                            ..Default::default()
                        },
                    )
                    .await?;
            }
            other => {
                anyhow::bail!(
                    "该权限来源 ({other}) 属于系统默认或 daemon.toml 静态配置，不支持直接删除"
                );
            }
        }

        let active_rid = agent
            .active_room_id
            .as_deref()
            .or(agent.scope_room_id.as_deref())
            .unwrap_or(&agent.room_id);
        if !active_rid.is_empty() {
            self.emit_flow_status(
                active_rid,
                format!(
                    "[🔒 权限移除] 已删除 @{} 的 {} ({}) 权限规则 `{}`",
                    agent.display_name(),
                    req.category,
                    req.scope,
                    req.rule
                ),
            );
        }
        self.emit_agent_updated_everywhere(&agent);

        let events = self
            .ragents_client
            .read_events_with_mode(Some(&target_session_id), 0, ContentFetchMode::View)
            .await
            .unwrap_or_default();

        Ok(self
            .build_agent_permission_summary(&agent, Some(&session), &events)
            .await)
    }

    pub fn emit_flow_status(&self, room_id: &str, status: impl Into<String>) {
        let status_str = status.into();
        {
            let mut guard = self
                .room_flow_logs
                .lock()
                .expect("room_flow_logs mutex poisoned");
            let q = guard.entry(room_id.to_string()).or_default();
            q.push_back(RoomFlowLogEntry {
                timestamp: Utc::now(),
                status: status_str.clone(),
            });
            while q.len() > 120 {
                q.pop_front();
            }
        }
        self.emit_room_event(ChatroomEvent::PeekRoundStatus {
            room_id: room_id.to_string(),
            status: status_str,
        });
    }

    pub fn get_room_flow_logs(&self, room_id: &str) -> Vec<RoomFlowLogEntry> {
        let guard = self
            .room_flow_logs
            .lock()
            .expect("room_flow_logs mutex poisoned");
        guard
            .get(room_id)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn subscribe_room_events(&self) -> broadcast::Receiver<ChatroomEvent> {
        self.room_event_tx.subscribe()
    }

    pub fn subscribe_inspector_events(&self) -> broadcast::Receiver<SessionEventEnvelope> {
        self.inspector_event_tx.subscribe()
    }

    pub fn emit_room_event(&self, event: ChatroomEvent) {
        if let ChatroomEvent::AgentActivity {
            ref agent_id,
            ref activity,
            ..
        } = event
        {
            let mut guard = self
                .last_agent_activity
                .lock()
                .expect("last_agent_activity mutex poisoned");
            if guard.get(agent_id).map(|s| s.as_str()) == Some(activity.as_str()) {
                return;
            }
            if activity.is_empty() {
                guard.remove(agent_id);
            } else {
                guard.insert(agent_id.clone(), activity.clone());
            }
        }
        let _ = self.room_event_tx.send(event);
    }

    pub fn room_tmp_dir(room_id: &str) -> String {
        format!("/tmp/ragents/rooms/{room_id}")
    }

    pub async fn sync_floating_room_node(
        &self,
        room_id: &str,
        target_node_id: &str,
        reason_banner: Option<String>,
    ) -> anyhow::Result<Room> {
        let room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
        if room.workspace_path.is_some() {
            anyhow::bail!("房间已绑定固定工作区目录，不支持浮动节点漂移");
        }
        let changed = room.node_id.as_deref() != Some(target_node_id);
        self.store
            .set_room_binding(room_id, Some(target_node_id), None)?;
        let updated_room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;

        let mut session_ids = Vec::new();
        if let Ok(agents) = self.store.list_room_agents(room_id) {
            for ag in agents {
                if ag.active_room_id.as_deref() == Some(room_id) {
                    session_ids.push(ag.active_session_id);
                }
            }
        }
        if let Ok(Some(mgr_ag)) = self.store.get_room_manager_agent(room_id) {
            session_ids.push(mgr_ag.active_session_id);
        }

        let target_nid = NodeId::new(target_node_id);
        let extra_tmp = vec![PathBuf::from(Self::room_tmp_dir(room_id))];
        for sid in session_ids {
            let _ = self
                .ragents_client
                .patch_session(
                    &sid,
                    PatchSessionSpecRequest {
                        bound_node_id: Some(Some(target_nid.clone())),
                        extra_tmp_dirs: Some(extra_tmp.clone()),
                        ..Default::default()
                    },
                )
                .await;
        }

        if changed {
            if let Some(msg) = reason_banner {
                self.emit_flow_status(room_id, msg);
            }
            self.emit_room_event(ChatroomEvent::RoomUpdated {
                room_id: room_id.to_string(),
                room: updated_room.clone(),
            });
        }
        Ok(updated_room)
    }

    pub async fn sync_existing_rooms_on_startup(&self) {
        let Ok(rooms) = self.store.list_rooms() else {
            return;
        };
        let now = Utc::now();
        let mut detected_room_nodes: HashMap<String, String> = HashMap::new();

        // Sync each RoomManager against its own room, and each Standard agent ONLY against its `active_room_id`.
        for room in &rooms {
            if let Ok(Some(mgr)) = self.store.get_room_manager_agent(&room.room_id) {
                self.sync_single_session_on_startup(&mgr, room).await;
            }
        }

        if let Ok(all_standard) = self.store.list_all_standard_agents() {
            for ag in all_standard {
                let ag = self.reconcile_agent_runtime_and_processes(&ag).await;
                if self.is_agent_locked_at(&ag, now) {
                    self.known_locked_agents
                        .lock()
                        .expect("known_locked_agents mutex poisoned")
                        .insert(ag.agent_id.clone());
                }
                let Some(ref active_rid) = ag.active_room_id else {
                    continue;
                };
                if let Some(room) = rooms.iter().find(|r| &r.room_id == active_rid) {
                    if let Some(bn) = self.sync_single_session_on_startup(&ag, room).await {
                        if room.workspace_path.is_none() && room.node_id.is_none() {
                            detected_room_nodes
                                .entry(room.room_id.clone())
                                .or_insert(bn);
                        }
                    }
                }
            }
        }

        for room in rooms {
            if room.workspace_path.is_none() && room.node_id.is_none() {
                if let Some(bn) = detected_room_nodes.get(&room.room_id) {
                    let _ = self.sync_floating_room_node(&room.room_id, bn, None).await;
                }
            }
            if room.peek_enabled {
                self.schedule_room_peek_if_ready(&room.room_id);
            }
        }
    }

    async fn sync_single_session_on_startup(&self, ag: &RoomAgent, room: &Room) -> Option<String> {
        let Ok(Some(sess)) = self.ragents_client.get_session(&ag.active_session_id).await else {
            return None;
        };
        let bound_node = sess
            .status
            .bound_node_id
            .as_ref()
            .map(|bn| bn.as_str().to_string());
        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let extra_tmp = vec![PathBuf::from(&room_tmp_dir)];
        let sess_hist_id = CanonicalExtensionId::parse("session_history").expect("valid id");
        let perms_id = CanonicalExtensionId::parse("permissions").expect("valid id");
        let chatroom_id = Self::chatroom_extension_id();
        let mut exts = sess.spec.extensions.clone();
        let mut ext_changed = false;
        if !ag.is_manager() && !exts.iter().any(|e| e.id == sess_hist_id) {
            exts.push(SessionExtensionOverride {
                id: sess_hist_id,
                enabled: Some(true),
                config_patch: None,
            });
            ext_changed = true;
        }
        if !ag.is_manager() && !exts.iter().any(|e| e.id == perms_id) {
            exts.push(SessionExtensionOverride {
                id: perms_id,
                enabled: Some(true),
                config_patch: None,
            });
            ext_changed = true;
        }
        let desired_cfg = self.build_chatroom_extension_config(ag, room);
        for ext in &mut exts {
            if ext.id == chatroom_id && ext.config_patch.as_ref() != Some(&desired_cfg) {
                ext.config_patch = Some(desired_cfg.clone());
                ext_changed = true;
            }
        }
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let has_browser_ext = cluster_public
            .iter()
            .any(|e| e.id == Self::browser_extension_id());
        if !ag.is_manager()
            && has_browser_ext
            && self.apply_browser_extension_spec(
                &mut exts,
                &room.room_id,
                &ag.agent_id,
                &ag.name,
                &ag.agent_secret_token,
            )
        {
            ext_changed = true;
        }
        if sess.spec.extra_tmp_dirs != extra_tmp || ext_changed {
            let _ = self
                .ragents_client
                .patch_session(
                    &ag.active_session_id,
                    PatchSessionSpecRequest {
                        extensions: if ext_changed { Some(exts) } else { None },
                        extra_tmp_dirs: Some(extra_tmp),
                        ..Default::default()
                    },
                )
                .await;
        }
        bound_node
    }

    pub fn spawn_background_watcher(&self, cancel: CancellationToken) {
        let coord_init = self.clone();
        tokio::spawn(async move {
            coord_init.sync_existing_rooms_on_startup().await;
            if let Ok(all_agents) = coord_init.store.list_all_standard_agents() {
                coord_init.trigger_background_usage_hydration(all_agents);
            }
        });

        let coord_sched = self.clone();
        let cancel_sched = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {
                        coord_sched.poll_due_agent_schedules().await;
                        coord_sched.poll_free_agents_and_expirations().await;
                    }
                    _ = cancel_sched.cancelled() => return,
                }
            }
        });

        let coord = self.clone();
        tokio::spawn(async move {
            let mut after_rv = 0u64;
            loop {
                if cancel.is_cancelled() {
                    break;
                }
                match coord
                    .ragents_client
                    .watch_events_with_mode(None, after_rv, ContentFetchMode::View)
                    .await
                {
                    Ok(mut stream) => {
                        loop {
                            tokio::select! {
                                item = stream.next() => {
                                    match item {
                                        Some(Ok(env)) => {
                                            let rv = env.resource_version.value();
                                            if rv > after_rv {
                                                after_rv = rv;
                                            }
                                            // Skip historical events created before this `RoomCoordinator` process started
                                            // so restarting `ragents-chat` never replays old `ActivationFailed` / `ActivationInterrupted` events.
                                            if env.created_at < coord.started_at {
                                                continue;
                                            }
                                            let _ = coord.inspector_event_tx.send(env.clone());
                                            coord.handle_ragents_event(env).await;
                                        }
                                        Some(Err(_)) | None => break,
                                    }
                                }
                                _ = cancel.cancelled() => return,
                            }
                        }
                    }
                    Err(_) => {}
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(300)) => {}
                    _ = cancel.cancelled() => return,
                }
            }
        });
    }

    async fn handle_ragents_event(&self, env: SessionEventEnvelope) {
        match env.event {
            SessionEvent::ActivationScheduled { .. } | SessionEvent::ActivationStarted { .. } => {
                let scheduled_node_id = match &env.event {
                    SessionEvent::ActivationScheduled { node_id, .. } => Some(node_id.clone()),
                    _ => None,
                };
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if let Some(ref sched_nid) = scheduled_node_id {
                        if !active_rid.is_empty() {
                            if let Ok(Some(room)) = self.store.get_room(active_rid) {
                                if room.workspace_path.is_none()
                                    && room.node_id.as_deref() != Some(sched_nid.as_str())
                                {
                                    let _ = self
                                        .sync_floating_room_node(
                                            active_rid,
                                            sched_nid.as_str(),
                                            Some(format!(
                                                "[📌 节点固化] Floating 房间已绑定至节点 {sched_nid} (房间共享临时目录: {})",
                                                Self::room_tmp_dir(active_rid)
                                            )),
                                        )
                                        .await;
                                }
                            }
                        }
                    }
                    self.record_activation_started_lock_snapshot(&agent, false);
                    if let Ok(updated) = self.store.update_agent_runtime_state(
                        &agent.agent_id,
                        AgentRuntimeState::Thinking,
                        env.activation_id.clone(),
                    ) {
                        if !active_rid.is_empty() {
                            self.cancel_agent_per_agent_timer(active_rid, &updated.agent_id);
                            self.emit_room_event(ChatroomEvent::AgentActivity {
                                room_id: active_rid.to_string(),
                                agent_id: updated.agent_id.clone(),
                                activity: "🚀 已调度至节点，准备启动回合...".to_string(),
                            });
                        }
                        self.sync_agent_chatroom_context(&updated.agent_id).await;
                        self.emit_agent_updated_everywhere(&updated);
                    }
                }
            }
            SessionEvent::TurnStarted => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    self.emit_agent_updated_everywhere(&agent);
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: "🧠 模型正在思考/推理中...".to_string(),
                        });
                    }
                }
            }
            SessionEvent::SessionQueueUpdated {
                realtime_count,
                pending_count,
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentQueueUpdated {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id.clone(),
                            realtime_count,
                            pending_count,
                        });
                    }
                    self.emit_agent_updated_everywhere(&agent);
                }
            }
            SessionEvent::RealtimeMessagesDrained { count, .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    self.emit_agent_updated_everywhere(&agent);
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: format!("⚡ 已从实时队列读取 {count} 条消息并注入上下文"),
                        });
                    }
                }
            }
            SessionEvent::TurnCompleted { ref usage, .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    self.ensure_agent_usage_hydrated(&agent).await;
                    if let Some(u) = usage {
                        self.record_turn_usage(
                            &agent.agent_id,
                            true,
                            env.resource_version.value(),
                            u,
                        );
                    }
                    self.emit_agent_updated_everywhere(&agent);
                }
            }
            SessionEvent::ModelReasoningDelta { .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: "💭 正在输出思维链 (Reasoning)...".to_string(),
                        });
                    }
                }
            }
            SessionEvent::ModelTextDelta { .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: "✍️ 正在生成内部响应...".to_string(),
                        });
                    }
                }
            }
            SessionEvent::ToolCallStarted { name, .. } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: format!("🔧 正在调用工具: {name} ..."),
                        });
                    }
                }
            }
            SessionEvent::ToolCallFinished {
                name, duration_ms, ..
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: format!("✅ 工具 {name} 执行完成 ({duration_ms}ms)"),
                        });
                    }
                }
            }
            SessionEvent::PermissionRequested { request } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let act_id = env
                        .activation_id
                        .clone()
                        .unwrap_or_else(|| request.activation_id.clone());
                    if let Ok(updated) = self.store.update_agent_runtime_state(
                        &agent.agent_id,
                        AgentRuntimeState::WaitingPermission,
                        Some(act_id.clone()),
                    ) {
                        self.emit_agent_updated_everywhere(&updated);
                        let active_rid = updated
                            .active_room_id
                            .clone()
                            .or_else(|| updated.scope_room_id.clone())
                            .unwrap_or_else(|| updated.room_id.clone());
                        if !active_rid.is_empty() {
                            let agent_name = updated.display_name();
                            self.emit_room_event(ChatroomEvent::PermissionAlert {
                                room_id: active_rid,
                                agent_id: updated.agent_id,
                                agent_name,
                                activation_id: act_id,
                                request,
                            });
                        }
                    }
                }
            }
            SessionEvent::PermissionResolved {
                decision, message, ..
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    if decision == PermissionDecision::AllowSession && !agent.is_manager() {
                        if let Some(ref active_rid) = agent.active_room_id {
                            if let (Ok(Some(active_room)), Ok(Some(sess))) = (
                                self.store.get_room(active_rid),
                                self.ragents_client.get_session(&env.session_id).await,
                            ) {
                                let (pk_node, pk_ws) =
                                    crate::store::permission_key_for_room(&active_room);
                                let _ = self.store.save_agent_workspace_permissions(
                                    &agent.agent_id,
                                    &pk_node,
                                    &pk_ws,
                                    &sess.spec.permissions,
                                );
                            }
                        }
                    }
                    if let Ok(updated) = self.store.update_agent_runtime_state(
                        &agent.agent_id,
                        AgentRuntimeState::Thinking,
                        env.activation_id.clone().or(agent.active_activation_id),
                    ) {
                        self.emit_agent_updated_everywhere(&updated);
                        let active_rid = updated
                            .active_room_id
                            .clone()
                            .or_else(|| updated.scope_room_id.clone())
                            .unwrap_or_else(|| updated.room_id.clone());
                        let activity = match (decision, message.as_deref()) {
                            (PermissionDecision::Deny, Some(msg)) => {
                                let snippet: String = msg.chars().take(60).collect();
                                if msg.chars().count() > 60 {
                                    format!("🚫 权限已拒绝（附言：{snippet}…）")
                                } else {
                                    format!("🚫 权限已拒绝（附言：{snippet}）")
                                }
                            }
                            (PermissionDecision::Deny, None) => "🚫 权限已拒绝".to_string(),
                            _ => "🔓 权限已放行".to_string(),
                        };
                        if !active_rid.is_empty() {
                            self.emit_room_event(ChatroomEvent::AgentActivity {
                                room_id: active_rid,
                                agent_id: updated.agent_id,
                                activity,
                            });
                        }
                    }
                }
            }
            SessionEvent::SessionCompacted {
                from_session_id,
                compaction_session_id,
                continued_session_id,
                continued_activation_id,
                compaction_generation,
                tokens_before,
                ..
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&from_session_id) {
                    if let Ok(updated) = self.store.update_agent_compaction(
                        &agent.agent_id,
                        compaction_session_id,
                        continued_session_id,
                        continued_activation_id,
                        compaction_generation,
                        tokens_before,
                    ) {
                        self.emit_agent_updated_everywhere(&updated);
                    }
                }
            }
            SessionEvent::ActivationRescheduled {
                from_node,
                to_node,
                reason,
                ..
            } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        if let Ok(Some(room)) = self.store.get_room(active_rid) {
                            if room.workspace_path.is_none()
                                && room.node_id.as_deref() != Some(to_node.as_str())
                            {
                                let _ = self
                                    .sync_floating_room_node(active_rid, to_node.as_str(), None)
                                    .await;
                            }
                        }
                        self.emit_flow_status(
                            active_rid,
                            format!(
                                "[🔄 节点自动漂移] @{} 从 {} 自动漂移至 {}，已初始化房间临时目录 {} ({})",
                                agent.display_name(),
                                from_node,
                                to_node,
                                Self::room_tmp_dir(active_rid),
                                reason
                            ),
                        );
                        self.emit_room_event(ChatroomEvent::AgentActivity {
                            room_id: active_rid.to_string(),
                            agent_id: agent.agent_id,
                            activity: format!("🔄 节点已从 {from_node} 自动漂移至 {to_node}"),
                        });
                    }
                }
            }
            SessionEvent::BackgroundProcessStarted { process } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    if !agent.is_manager()
                        && process.session_id == agent.active_session_id
                        && process.phase == ManagedProcessPhase::Running
                    {
                        self.upsert_agent_running_background_process(
                            &agent.agent_id,
                            process.clone(),
                        );
                        if process.lifecycle == ProcessLifecycle::Session {
                            self.upgrade_activation_lock_to_real_task(&agent.agent_id);
                        }
                        self.known_locked_agents
                            .lock()
                            .expect("known_locked_agents mutex poisoned")
                            .insert(agent.agent_id.clone());
                        self.sync_agent_chatroom_context(&agent.agent_id).await;
                        self.emit_agent_updated_everywhere(&agent);
                    }
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        let pid_str = process
                            .pid
                            .map(|p| p.to_string())
                            .unwrap_or_else(|| "?".to_string());
                        self.emit_flow_status(
                            active_rid,
                            format!(
                                "[⚙️ 后台任务启动] @{} 启动异步命令 (id={}, pid={}, lifecycle={:?})",
                                agent.display_name(),
                                process.process_id,
                                pid_str,
                                process.lifecycle
                            ),
                        );
                    }
                }
            }
            SessionEvent::BackgroundProcessExited { process } => {
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    let active_rid = agent.active_room_id.as_deref().unwrap_or(&agent.room_id);
                    if !active_rid.is_empty() {
                        self.emit_flow_status(
                            active_rid,
                            format!(
                                "[✅ 后台任务结束] @{} 异步命令退出 (id={}, phase={:?}, exit_code={:?}, {}ms)",
                                agent.display_name(),
                                process.process_id,
                                process.phase,
                                process.exit_code,
                                process.duration_ms
                            ),
                        );
                    }
                    if !agent.is_manager() {
                        let prev_count =
                            self.agent_running_background_process_count(&agent.agent_id);
                        if prev_count == 1 && !agent.has_active_activation() {
                            if let Some(ref curr_rid) = agent.active_room_id {
                                let lock_secs = self.effective_lock_timeout_secs(&agent);
                                if lock_secs > 0 {
                                    let _ = self.store.refresh_agent_room_lock(
                                        &agent.agent_id,
                                        curr_rid,
                                        lock_secs,
                                    );
                                }
                            }
                        }
                        self.remove_agent_running_background_process(
                            &agent.agent_id,
                            process.process_id.as_str(),
                        );
                        let now_count =
                            self.agent_running_background_process_count(&agent.agent_id);
                        if prev_count > 0 && now_count == 0 {
                            let reconciled =
                                self.reconcile_agent_runtime_and_processes(&agent).await;
                            if !self.agent_has_active_work(&reconciled) {
                                let finalized =
                                    self.finalize_agent_idle_lock(&reconciled, true, None).await;
                                if !self.is_agent_locked_at(&finalized, Utc::now()) {
                                    let coord = self.clone();
                                    let ag_clone = finalized.clone();
                                    tokio::spawn(async move {
                                        let _ = coord.evaluate_free_agent_dispatch(&ag_clone).await;
                                    });
                                }
                            } else {
                                self.sync_agent_chatroom_context(&reconciled.agent_id).await;
                                self.emit_agent_updated_everywhere(&reconciled);
                            }
                        } else if prev_count != now_count {
                            self.sync_agent_chatroom_context(&agent.agent_id).await;
                            self.emit_agent_updated_everywhere(&agent);
                        }
                    }
                }
            }
            SessionEvent::ActivationCompleted { .. }
            | SessionEvent::ActivationFailed { .. }
            | SessionEvent::ActivationCancelled
            | SessionEvent::ActivationInterrupted { .. } => {
                let is_completed_ok = matches!(env.event, SessionEvent::ActivationCompleted { .. });
                let fail_err = match &env.event {
                    SessionEvent::ActivationFailed { error } => Some(error.clone()),
                    _ => None,
                };
                let interrupted_reason = match &env.event {
                    SessionEvent::ActivationInterrupted { reason } => Some(reason.clone()),
                    _ => None,
                };
                if let Ok(Some(agent)) = self.store.get_agent_by_session(&env.session_id) {
                    self.purge_activation_scoped_processes(
                        &agent.agent_id,
                        env.activation_id.as_ref(),
                    );
                    let lock_snapshot = self
                        .activation_lock_snapshots
                        .lock()
                        .expect("activation_lock_snapshots mutex poisoned")
                        .remove(&agent.agent_id);
                    let was_silent_peek = self
                        .silent_peek_agents
                        .lock()
                        .expect("silent_peek_agents mutex poisoned")
                        .remove(&agent.agent_id);
                    if let Ok(updated) = self.store.update_agent_runtime_state(
                        &agent.agent_id,
                        AgentRuntimeState::Idle,
                        None,
                    ) {
                        let active_rid = updated
                            .active_room_id
                            .clone()
                            .or_else(|| updated.scope_room_id.clone())
                            .unwrap_or_else(|| updated.room_id.clone());
                        if !active_rid.is_empty() {
                            let already_logged = env
                                .activation_id
                                .as_ref()
                                .and_then(|aid| {
                                    self.store
                                        .has_system_message_for_activation(&active_rid, aid)
                                        .ok()
                                })
                                .unwrap_or(false);
                            if let Some(err_msg) = fail_err {
                                self.emit_flow_status(
                                    &active_rid,
                                    format!(
                                        "[❌ 执行报错] @{} 内部执行报错: {}",
                                        updated.display_name(),
                                        err_msg
                                    ),
                                );
                                if !already_logged {
                                    if let Ok((sys_msg, updated_room)) = self.store.append_message(
                                        &active_rid,
                                        SenderKind::System,
                                        "system",
                                        "System",
                                        format!(
                                            "⚠️ @{} 内部执行报错：{}",
                                            updated.display_name(),
                                            err_msg
                                        ),
                                        vec![],
                                        vec![],
                                        None,
                                        false,
                                        Some(env.session_id.clone()),
                                        env.activation_id.clone(),
                                    ) {
                                        self.emit_room_event(ChatroomEvent::MessagePosted {
                                            room_id: active_rid.clone(),
                                            message: sys_msg,
                                        });
                                        self.emit_room_event(ChatroomEvent::RoomUpdated {
                                            room_id: active_rid.clone(),
                                            room: updated_room,
                                        });
                                    }
                                }
                            } else if let Some(reason) = interrupted_reason {
                                self.emit_flow_status(
                                    &active_rid,
                                    format!(
                                        "[⚠️ 任务中断] @{} 任务被中断: {}",
                                        updated.display_name(),
                                        reason
                                    ),
                                );
                                if !already_logged {
                                    if let Ok((sys_msg, updated_room)) = self.store.append_message(
                                        &active_rid,
                                        SenderKind::System,
                                        "system",
                                        "System",
                                        format!(
                                            "⚠️ @{} 任务执行已中断（Interrupted）：{}",
                                            updated.display_name(),
                                            reason
                                        ),
                                        vec![],
                                        vec![],
                                        None,
                                        false,
                                        Some(env.session_id.clone()),
                                        env.activation_id.clone(),
                                    ) {
                                        self.emit_room_event(ChatroomEvent::MessagePosted {
                                            room_id: active_rid.clone(),
                                            message: sys_msg,
                                        });
                                        self.emit_room_event(ChatroomEvent::RoomUpdated {
                                            room_id: active_rid.clone(),
                                            room: updated_room,
                                        });
                                    }
                                }
                            }
                            self.emit_room_event(ChatroomEvent::AgentActivity {
                                room_id: active_rid,
                                agent_id: updated.agent_id.clone(),
                                activity: String::new(),
                            });
                        }
                        self.on_agent_activation_finished(
                            &updated,
                            is_completed_ok,
                            lock_snapshot,
                            was_silent_peek,
                        )
                        .await;
                    }
                }
            }
            _ => {}
        }
    }

    async fn on_agent_activation_finished(
        &self,
        agent: &RoomAgent,
        completed_ok: bool,
        lock_snapshot: Option<ActivationLockSnapshot>,
        was_silent_peek: bool,
    ) {
        let active_rid = agent
            .active_room_id
            .clone()
            .or_else(|| agent.scope_room_id.clone())
            .unwrap_or_else(|| agent.room_id.clone());

        // Refresh latest agent state to inspect `pending_handoff_room_id`
        let latest_agent = self
            .store
            .get_agent(&agent.agent_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| agent.clone());
        let has_pending_handoff = latest_agent.pending_handoff_room_id.is_some();

        // 1. Check Direct-@ Auto-Nudge: if agent was explicitly @mentioned by a Human, completed without error,
        //    did NOT request a room handoff (`chatroom_enter_room`), and forgot to call `chatroom_speak`,
        //    send 1 lightweight reminder!
        let (should_nudge, silent_agent_mention) = {
            let mut dm_guard = self
                .direct_mentions
                .lock()
                .expect("direct_mentions mutex poisoned");
            if let Some(state) = dm_guard.get_mut(&agent.agent_id) {
                if !has_pending_handoff
                    && completed_ok
                    && state.from_human
                    && !state.spoke
                    && !state.nudged
                {
                    state.nudged = true;
                    (true, false)
                } else {
                    let was_silent = !has_pending_handoff && completed_ok && !state.spoke;
                    dm_guard.remove(&agent.agent_id);
                    (false, was_silent)
                }
            } else {
                (false, false)
            }
        };

        if should_nudge && !active_rid.is_empty() {
            self.emit_flow_status(
                &active_rid,
                format!(
                    "[🔔 漏调提醒] @{} 被人类点名后完成内部回合但未调用 chatroom_speak -> 系统发送 1 次 Auto-Nudge 提醒",
                    agent.display_name()
                ),
            );
            let nudge_text = format!(
                "[System Reminder for @{}]: You were explicitly @mentioned in the chatroom and finished your internal turn, \
                 but you did NOT call `chatroom_speak`. Nobody in the chatroom can see your internal output. \
                 Please call `chatroom_speak` now to post your reply or status update to the chatroom.",
                agent.display_name()
            );
            let mut metadata = BTreeMap::new();
            metadata.insert("source".to_string(), "auto_nudge".to_string());
            metadata.insert("sender_name".to_string(), "🔔 系统漏调提醒".to_string());
            metadata.insert(
                "preview".to_string(),
                "被人类点名后未调用 chatroom_speak 提醒".to_string(),
            );
            self.record_activation_started_lock_snapshot(&latest_agent, true);
            match self
                .ragents_client
                .enqueue_session_message(
                    &agent.active_session_id,
                    QueueKind::Realtime,
                    EnqueueSessionMessageRequest {
                        content: vec![MessageContent::InputText { text: nudge_text }],
                        tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                        metadata,
                        model_override: None,
                    },
                )
                .await
            {
                Ok(resp) => {
                    if let Some(spawned_act_id) = resp.spawned_activation_id {
                        if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                            &agent.agent_id,
                            AgentRuntimeState::Thinking,
                            Some(spawned_act_id),
                        ) {
                            self.emit_agent_updated_everywhere(&thinking_agent);
                            return;
                        }
                    }
                    self.emit_agent_updated_everywhere(&latest_agent);
                    return;
                }
                Err(_) => {
                    self.activation_lock_snapshots
                        .lock()
                        .expect("activation_lock_snapshots mutex poisoned")
                        .remove(&agent.agent_id);
                }
            }
        }

        if silent_agent_mention && !active_rid.is_empty() {
            self.emit_flow_status(
                &active_rid,
                format!(
                    "[🤫 静默已读] @{} 完成点名回合，判断无需公开发言，静默结束",
                    agent.display_name()
                ),
            );
        }

        // 2. Check if this agent was the active candidate in its room's sequential peek queue
        let advance_peek = if !active_rid.is_empty() {
            let mut peek_guard = self
                .room_peek_states
                .lock()
                .expect("room_peek_states mutex poisoned");
            if let Some(st) = peek_guard.get_mut(&active_rid) {
                if st.active_peeking_agent_id.as_deref() == Some(agent.agent_id.as_str()) {
                    st.active_peeking_agent_id = None;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if advance_peek && !active_rid.is_empty() {
            self.emit_flow_status(
                &active_rid,
                format!(
                    "[👀 窥屏完毕] @{} 完成本轮窥屏且未插话 -> 继续推进下一顺位",
                    agent.display_name()
                ),
            );
            self.step_sequential_peek_queue(&active_rid).await;
        }

        // 3. Execute pending `chatroom_enter_room` handoff if scheduled during this completed turn
        if let Some(target_room_id) = latest_agent.pending_handoff_room_id.clone() {
            if completed_ok {
                let _ = self
                    .switch_agent_to_room(
                        &latest_agent.agent_id,
                        &target_room_id,
                        "chatroom_enter_room",
                        true,
                    )
                    .await;
                return;
            } else {
                let _ = self
                    .store
                    .set_agent_pending_handoff(&latest_agent.agent_id, None);
            }
        }

        let latest_agent = self
            .store
            .get_agent(&agent.agent_id)
            .ok()
            .flatten()
            .unwrap_or(latest_agent);

        // 4. Only once BOTH active activation AND running background processes are gone should
        //    the `room_lock_secs` idle countdown run or transition to `Free`.
        if latest_agent.is_manager() {
            self.emit_agent_updated_everywhere(&latest_agent);
            return;
        }

        if self.agent_running_background_process_count(&latest_agent.agent_id) > 0 {
            let mut kept = latest_agent;
            if let Some(ref curr_rid) = kept.active_room_id {
                if kept.room_locked_until.is_some() {
                    if let Ok(Some(cleared)) =
                        self.store
                            .set_agent_room_locked_until(&kept.agent_id, curr_rid, None)
                    {
                        kept = cleared;
                    }
                }
            }
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .insert(kept.agent_id.clone());
            self.sync_agent_chatroom_context(&kept.agent_id).await;
            self.emit_agent_updated_everywhere(&kept);
            if !active_rid.is_empty() {
                self.schedule_room_peek_if_ready(&active_rid);
            }
            return;
        }

        if self.agent_has_active_work(&latest_agent) {
            self.sync_agent_chatroom_context(&latest_agent.agent_id)
                .await;
            self.emit_agent_updated_everywhere(&latest_agent);
            return;
        }

        let effective_silent_peek =
            was_silent_peek && lock_snapshot.map(|s| s.is_silent_peek).unwrap_or(true);
        let finalized = if !effective_silent_peek {
            self.finalize_agent_idle_lock(&latest_agent, true, None)
                .await
        } else {
            let paused_until = lock_snapshot.and_then(|snap| {
                snap.preserved_locked_until.and_then(|orig| {
                    if orig > snap.started_at {
                        Some(Utc::now() + (orig - snap.started_at))
                    } else {
                        None
                    }
                })
            });
            let mut base_agent = latest_agent;
            if let Some(resumed) = paused_until {
                if let Some(ref curr_rid) = base_agent.active_room_id {
                    if let Ok(Some(updated_until)) = self.store.set_agent_room_locked_until(
                        &base_agent.agent_id,
                        curr_rid,
                        Some(resumed),
                    ) {
                        base_agent = updated_until;
                    }
                }
            }
            self.finalize_agent_idle_lock(&base_agent, false, paused_until)
                .await
        };

        if !self.is_agent_locked_at(&finalized, Utc::now())
            && self.evaluate_free_agent_dispatch(&finalized).await
        {
            return;
        }
        if !active_rid.is_empty() {
            self.schedule_room_peek_if_ready(&active_rid);
        }
    }

    pub fn build_chatroom_extension_config(
        &self,
        agent: &RoomAgent,
        active_room: &Room,
    ) -> serde_json::Value {
        let base = self.callback_base_url.trim_end_matches('/');
        let room_tmp_dir = Self::room_tmp_dir(&active_room.room_id);
        let callback_url = format!("{base}/api/v1/internal/agent-speak");
        let schedule_url = format!("{base}/api/v1/internal/agent-schedule");
        let room_prompt_url = format!("{base}/api/v1/internal/room-prompt");
        let enter_room_url = format!("{base}/api/v1/internal/enter-room");
        let search_messages_url = format!("{base}/api/v1/internal/search-messages");
        let room_context_url = format!("{base}/api/v1/internal/room-context");
        let add_agent_url = format!("{base}/api/v1/internal/manager/add-agent");
        let remove_agent_url = format!("{base}/api/v1/internal/manager/remove-agent");
        let room_info_url = format!("{base}/api/v1/internal/manager/room-info");

        if agent.is_manager() {
            return serde_json::json!({
                "is_manager": true,
                "chatroom_callback_url": callback_url,
                "chatroom_add_agent_url": add_agent_url,
                "chatroom_remove_agent_url": remove_agent_url,
                "chatroom_room_prompt_url": room_prompt_url,
                "chatroom_room_info_url": room_info_url,
                "chatroom_search_messages_url": search_messages_url,
                "chatroom_room_context_url": room_context_url,
                "room_id": active_room.room_id,
                "room_name": active_room.name,
                "workspace_path": active_room.workspace_path,
                "room_tmp_dir": room_tmp_dir,
                "room_prompts": active_room.room_prompts,
                "agent_id": agent.agent_id,
                "agent_name": "Manager",
                "stored_agent_name": agent.name,
                "agent_role": agent.role_title,
                "agent_token": agent.agent_secret_token,
            });
        }

        let now = Utc::now();
        let has_active_work = self.agent_has_active_work(agent);
        let is_locked = self.is_agent_locked_at(agent, now);
        let lock_remaining_secs = if has_active_work {
            0
        } else {
            agent
                .room_locked_until
                .and_then(|u| (u - now).to_std().ok())
                .map(|d| d.as_secs())
                .unwrap_or(0)
        };
        let badges = self.build_agent_membership_badges(agent);
        let joined_rooms: Vec<serde_json::Value> = badges
            .into_iter()
            .map(|b| {
                serde_json::json!({
                    "room_id": b.room_id,
                    "room_name": b.room_name,
                    "node_id": b.node_id,
                    "workspace_path": b.workspace_path,
                    "is_active": b.is_active_room,
                    "unread_count": b.unread_count,
                    "unread_mentions": b.waiting_mention_count,
                    "last_delivered_seq": b.last_delivered_seq,
                    "room_last_seq": b.room_last_seq,
                    "is_locked": is_locked && b.is_active_room,
                    "lock_remaining_secs": if b.is_active_room { lock_remaining_secs } else { 0 },
                })
            })
            .collect();

        serde_json::json!({
            "is_manager": false,
            "chatroom_callback_url": callback_url,
            "chatroom_schedule_url": schedule_url,
            "chatroom_room_prompt_url": room_prompt_url,
            "chatroom_enter_room_url": enter_room_url,
            "chatroom_search_messages_url": search_messages_url,
            "chatroom_room_context_url": room_context_url,
            "room_id": active_room.room_id,
            "room_name": active_room.name,
            "workspace_path": active_room.workspace_path,
            "room_tmp_dir": room_tmp_dir,
            "room_prompts": active_room.room_prompts,
            "joined_rooms": joined_rooms,
            "is_free": !is_locked,
            "lock_remaining_secs": lock_remaining_secs,
            "agent_id": agent.agent_id,
            "agent_name": agent.name,
            "agent_role": agent.role_title,
            "agent_token": agent.agent_secret_token,
        })
    }

    fn build_browser_extension_config(
        &self,
        room_id: &str,
        agent_id: &str,
        agent_name: &str,
        agent_token: &str,
    ) -> serde_json::Value {
        let base = self.callback_base_url.trim_end_matches('/');
        let bridge_url = format!("{base}/api/v1/ext/browser_bridge/agent/exec");
        let bindings = self
            .store
            .list_room_browser_bindings(room_id)
            .unwrap_or_default();
        let attached_browsers: Vec<serde_json::Value> = bindings
            .into_iter()
            .filter(|b| {
                b.mode == "active"
                    && (b.allowed_agent_ids.is_empty()
                        || b.allowed_agent_ids.iter().any(|id| id == agent_id))
            })
            .map(|b| {
                serde_json::json!({
                    "browser_id": b.browser_id,
                    "device_name": b.device_name,
                    "driver_type": b.driver_type,
                    "owner_user_id": b.owner_user_id,
                    "owner_display_name": b.owner_display_name,
                })
            })
            .collect();
        serde_json::json!({
            "bridge_url": bridge_url,
            "room_id": room_id,
            "agent_id": agent_id,
            "agent_name": agent_name,
            "agent_token": agent_token,
            "browser_attached": !attached_browsers.is_empty(),
            "attached_browsers": attached_browsers,
        })
    }

    fn chatroom_extension_id() -> CanonicalExtensionId {
        CanonicalExtensionId::parse("chatroom:chatroom").expect("valid chatroom id")
    }

    fn browser_extension_id() -> CanonicalExtensionId {
        CanonicalExtensionId::parse("chatroom:browser").expect("valid browser id")
    }

    fn apply_browser_extension_spec(
        &self,
        extensions: &mut Vec<SessionExtensionOverride>,
        room_id: &str,
        agent_id: &str,
        agent_name: &str,
        agent_token: &str,
    ) -> bool {
        let browser_id = Self::browser_extension_id();
        let desired_cfg =
            self.build_browser_extension_config(room_id, agent_id, agent_name, agent_token);
        if let Some(ext) = extensions.iter_mut().find(|e| e.id == browser_id) {
            let mut changed = false;
            if ext.enabled != Some(true) {
                ext.enabled = Some(true);
                changed = true;
            }
            if ext.config_patch.as_ref() != Some(&desired_cfg) {
                ext.config_patch = Some(desired_cfg);
                changed = true;
            }
            return changed;
        }
        extensions.push(SessionExtensionOverride {
            id: browser_id,
            enabled: Some(true),
            config_patch: Some(desired_cfg),
        });
        true
    }

    pub async fn sync_room_browser_context(&self, room_id: &str) {
        let Ok(agents) = self.store.list_room_agents(room_id) else {
            return;
        };
        let targets: Vec<RoomAgent> = agents
            .into_iter()
            .filter(|a| !a.is_manager() && a.active_room_id.as_deref() == Some(room_id))
            .collect();
        let browser_id = Self::browser_extension_id();
        let cluster_has_browser = self
            .ragents_client
            .list_public_extensions()
            .await
            .map(|list| list.iter().any(|e| e.id == browser_id))
            .unwrap_or(false);
        let futs = targets.into_iter().map(|agent| {
            let client = self.ragents_client.clone();
            let room_id = room_id.to_string();
            let browser_id = browser_id.clone();
            async move {
                let Ok(Some(sess)) = client.get_session(&agent.active_session_id).await else {
                    return;
                };
                if !cluster_has_browser && !sess.spec.extensions.iter().any(|e| e.id == browser_id)
                {
                    return;
                }
                let mut exts = sess.spec.extensions.clone();
                if self.apply_browser_extension_spec(
                    &mut exts,
                    &room_id,
                    &agent.agent_id,
                    &agent.name,
                    &agent.agent_secret_token,
                ) {
                    let _ = client
                        .patch_session(
                            &agent.active_session_id,
                            PatchSessionSpecRequest {
                                extensions: Some(exts),
                                ..Default::default()
                            },
                        )
                        .await;
                }
            }
        });
        futures::future::join_all(futs).await;
    }

    pub async fn sync_agent_chatroom_context(&self, agent_id: &str) {
        let Ok(Some(agent)) = self.store.get_agent(agent_id) else {
            return;
        };
        let active_rid = agent
            .active_room_id
            .clone()
            .or_else(|| agent.scope_room_id.clone());
        let Some(rid) = active_rid else {
            return;
        };
        let Ok(Some(room)) = self.store.get_room(&rid) else {
            return;
        };
        let Ok(Some(sess)) = self
            .ragents_client
            .get_session(&agent.active_session_id)
            .await
        else {
            return;
        };
        let chatroom_id = Self::chatroom_extension_id();
        let desired_cfg = self.build_chatroom_extension_config(&agent, &room);
        let mut exts = sess.spec.extensions.clone();
        let mut changed = false;
        for ext in &mut exts {
            if ext.id == chatroom_id && ext.config_patch.as_ref() != Some(&desired_cfg) {
                ext.config_patch = Some(desired_cfg.clone());
                changed = true;
            }
        }
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let has_browser_ext = cluster_public
            .iter()
            .any(|e| e.id == Self::browser_extension_id());
        if !agent.is_manager()
            && has_browser_ext
            && self.apply_browser_extension_spec(
                &mut exts,
                &room.room_id,
                &agent.agent_id,
                &agent.name,
                &agent.agent_secret_token,
            )
        {
            changed = true;
        }
        if changed {
            let _ = self
                .ragents_client
                .patch_session(
                    &agent.active_session_id,
                    PatchSessionSpecRequest {
                        extensions: Some(exts),
                        ..Default::default()
                    },
                )
                .await;
        }
    }

    pub async fn create_room_with_default_agent(
        &self,
        req: CreateRoomRequest,
    ) -> anyhow::Result<RoomDetailResponse> {
        let mgr = self.store.get_manager_settings()?;
        let room =
            self.store
                .create_room_with_prompts(&req.name, &req.description, req.room_prompts)?;

        let default_name = match req
            .default_agent_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            Some(explicit) => explicit,
            None => {
                let base = format!(
                    "{}_Assistant",
                    crate::store::sanitize_room_name_for_manager(&room.name)
                );
                let mut candidate = base.clone();
                let mut suffix = 2u32;
                while self
                    .store
                    .get_agent_by_name_any_room(&candidate)
                    .ok()
                    .flatten()
                    .is_some()
                {
                    candidate = format!("{base}_{suffix}");
                    suffix += 1;
                }
                candidate
            }
        };
        let default_role = req
            .default_agent_role
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "全能 AI 研发助手".to_string());
        let default_persona = req
            .default_agent_persona
            .map(|s| s.trim().to_string())
            .unwrap_or_default();

        let manager_agent = self.ensure_room_manager_agent(&room.room_id).await?;
        let agent = self
            .create_agent_in_room(
                &room.room_id,
                CreateAgentRequest {
                    name: default_name,
                    role_title: default_role,
                    avatar: "🤖".to_string(),
                    persona_prompt: default_persona,
                    model: req.default_agent_model.or(Some(mgr.default_agent_model)),
                    reasoning_effort: req.reasoning_effort.or(mgr.default_reasoning_effort),
                    reasoning_summary: req.reasoning_summary.or(mgr.default_reasoning_summary),
                    web_search: req.web_search.or(Some(mgr.default_web_search)),
                    prompt_hint: req.prompt_hint.or(Some(mgr.default_prompt_hint)),
                    node_id: req.node_id.or(mgr.default_node_id),
                    workspace_path: req.workspace_path.or(mgr.default_workspace_root),
                    room_lock_secs: None,
                    initial_context_limit: None,
                },
                "system",
            )
            .await?;

        let updated_room = self.store.get_room(&room.room_id)?.unwrap_or(room);
        let pending_pool = self.build_room_pending_pool(&updated_room.room_id);
        Ok(RoomDetailResponse {
            room: updated_room,
            manager_agent: Some(self.to_agent_public(manager_agent)),
            agents: vec![self.to_agent_public(agent)],
            messages: vec![],
            has_earlier_messages: false,
            earliest_loaded_seq: None,
            total_messages: 0,
            flow_logs: vec![],
            pending_pool,
        })
    }

    pub async fn ensure_room_manager_agent(&self, room_id: &str) -> anyhow::Result<RoomAgent> {
        if let Some(existing) = self.store.get_room_manager_agent(room_id)? {
            return Ok(existing);
        }
        let room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
        let mgr = self.store.get_manager_settings()?;

        let agent_id = format!("agt_mgr_{}", Uuid::now_v7());
        let stored_mgr_name =
            self.store
                .make_unique_manager_name(&room.name, &room.room_id, Some(&agent_id))?;
        let agent_secret_token = format!("agtok_{}{}", Uuid::now_v7(), Uuid::new_v4());
        let model_name = mgr.manager_model.clone();
        let reasoning_effort = mgr.default_reasoning_effort.clone();
        let reasoning_summary = mgr.default_reasoning_summary.clone();
        let reasoning_cfg =
            build_reasoning_config(reasoning_effort.as_deref(), reasoning_summary.as_deref());

        let compaction_id = CanonicalExtensionId::parse("compaction").expect("valid id");
        let chatroom_id = Self::chatroom_extension_id();
        // Disable all cluster/default tools on Manager except `compaction` and `chatroom:chatroom`
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let has_compaction =
            cluster_public.is_empty() || cluster_public.iter().any(|c| c.id == compaction_id);

        let mut extensions = Vec::new();
        if has_compaction {
            if let Some(compact_ext) = mgr
                .default_extensions
                .iter()
                .find(|e| e.id == compaction_id && e.enabled != Some(false))
            {
                extensions.push(compact_ext.clone());
            }
        }

        for c_ext in cluster_public {
            if c_ext.id != compaction_id
                && c_ext.id != chatroom_id
                && !extensions.iter().any(|e| e.id == c_ext.id)
            {
                extensions.push(SessionExtensionOverride {
                    id: c_ext.id,
                    enabled: Some(false),
                    config_patch: None,
                });
            }
        }
        for d_ext in &mgr.default_extensions {
            if d_ext.id != compaction_id
                && d_ext.id != chatroom_id
                && !extensions.iter().any(|e| e.id == d_ext.id)
            {
                extensions.push(SessionExtensionOverride {
                    id: d_ext.id.clone(),
                    enabled: Some(false),
                    config_patch: None,
                });
            }
        }

        let base = self.callback_base_url.trim_end_matches('/');
        let callback_url = format!("{base}/api/v1/internal/agent-speak");
        let add_agent_url = format!("{base}/api/v1/internal/manager/add-agent");
        let remove_agent_url = format!("{base}/api/v1/internal/manager/remove-agent");
        let room_prompt_url = format!("{base}/api/v1/internal/room-prompt");
        let room_info_url = format!("{base}/api/v1/internal/manager/room-info");
        let search_messages_url = format!("{base}/api/v1/internal/search-messages");
        let room_context_url = format!("{base}/api/v1/internal/room-context");

        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let extra_tmp_dirs = vec![PathBuf::from(&room_tmp_dir)];

        extensions.push(SessionExtensionOverride {
            id: chatroom_id,
            enabled: Some(true),
            config_patch: Some(serde_json::json!({
                "is_manager": true,
                "chatroom_callback_url": callback_url,
                "chatroom_add_agent_url": add_agent_url,
                "chatroom_remove_agent_url": remove_agent_url,
                "chatroom_room_prompt_url": room_prompt_url,
                "chatroom_room_info_url": room_info_url,
                "chatroom_search_messages_url": search_messages_url,
                "chatroom_room_context_url": room_context_url,
                "room_id": room.room_id,
                "room_name": room.name,
                "workspace_path": room.workspace_path,
                "room_tmp_dir": room_tmp_dir,
                "room_prompts": room.room_prompts,
                "agent_id": agent_id,
                "agent_name": "Manager",
                "stored_agent_name": stored_mgr_name,
                "agent_role": "聊天室管家",
                "agent_token": agent_secret_token,
            })),
        });

        let mut labels = BTreeMap::new();
        labels.insert("ragents.chat.room_id".to_string(), room.room_id.clone());
        labels.insert("ragents.chat.room_name".to_string(), room.name.clone());
        labels.insert("ragents.chat.agent_id".to_string(), agent_id.clone());
        labels.insert("ragents.chat.agent_name".to_string(), "Manager".to_string());
        labels.insert(
            "ragents.chat.role".to_string(),
            "chatroom_manager".to_string(),
        );
        labels.insert(
            "ragents.chat.role_title".to_string(),
            "聊天室管家".to_string(),
        );
        if let Some(ref sticky_nid) = room.node_id {
            labels.insert("ragents.io/preferred-node".to_string(), sticky_nid.clone());
        }

        let permissions = PermissionPolicyLayer::default();

        let scheduling = SchedulingMode::Floating {
            node_selector: BTreeMap::new(),
        };

        let created_sess = self
            .ragents_client
            .create_session(CreateSessionRequest {
                session_id: None,
                labels,
                spec: SessionSpec {
                    scheduling: scheduling.clone(),
                    sources: vec![],
                    producer: None,
                    desired_phase: DesiredSessionPhase::Open,
                    system_prompt: Some(mgr.manager_system_prompt.clone()),
                    model: Some(ModelRequestSpec {
                        name: model_name.clone(),
                        temperature: None,
                        max_output_tokens: None,
                        reasoning: reasoning_cfg,
                        built_in_tools: build_built_in_tools(mgr.default_web_search),
                    }),
                    extensions,
                    permissions,
                    extra_tmp_dirs,
                    tolerations: vec![],
                    local_dev_extensions: vec![],
                },
                initial_message: None,
            })
            .await?;

        let sess_id = SessionId::new(created_sess.session.metadata.id);
        let now = Utc::now();
        let manager_agent = RoomAgent {
            agent_id,
            room_id: room.room_id.clone(),
            agent_kind: AgentKind::RoomManager,
            scope_room_id: Some(room.room_id.clone()),
            active_room_id: Some(room.room_id.clone()),
            room_lock_secs: None,
            room_locked_until: None,
            pending_handoff_room_id: None,
            name: stored_mgr_name,
            role_title: "聊天室管家".to_string(),
            avatar: "🎩".to_string(),
            persona_prompt: mgr.manager_system_prompt,
            model: model_name,
            reasoning_effort,
            reasoning_summary,
            web_search: mgr.default_web_search,
            prompt_hint: mgr.default_prompt_hint,
            scheduling,
            root_session_id: sess_id.clone(),
            active_session_id: sess_id.clone(),
            session_chain: vec![SessionChainEntry {
                generation: 0,
                working_session_id: sess_id,
                compaction_session_id: None,
                tokens_before: None,
                room_id: Some(room.room_id.clone()),
                room_name: Some(room.name.clone()),
                transition_reason: Some("init".to_string()),
                created_at: now,
            }],
            last_delivered_seq: room.last_msg_seq,
            runtime_state: AgentRuntimeState::Idle,
            active_activation_id: None,
            agent_secret_token,
            created_by: "system_manager".to_string(),
            created_at: now,
        };

        let (inserted, _) = self.store.insert_agent_in_room(
            manager_agent,
            &room.room_id,
            mgr.default_agent_join_context_limit,
            None,
            true,
        )?;
        Ok(inserted)
    }

    pub async fn create_agent_in_room(
        &self,
        room_id: &str,
        req: CreateAgentRequest,
        created_by: &str,
    ) -> anyhow::Result<RoomAgent> {
        let room = self
            .store
            .get_room(room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {room_id} not found"))?;
        let mgr = self.store.get_manager_settings()?;

        let clean_name = crate::store::validate_standard_agent_name(&req.name)?;
        if let Some(dup) = self.store.get_agent_by_name_any_room(&clean_name)? {
            anyhow::bail!(
                "Agent 名称 '{}' 已存在（全局唯一，agent_id={}）。请更换其他名称（建议加房间前缀，如 '{}_{}'）。",
                dup.name,
                dup.agent_id,
                crate::store::sanitize_room_name_for_manager(&room.name),
                clean_name
            );
        }

        let agent_id = format!("agt_{}", Uuid::now_v7());
        let agent_secret_token = format!("agtok_{}{}", Uuid::now_v7(), Uuid::new_v4());
        let model_name = req
            .model
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(mgr.default_agent_model);
        let reasoning_effort = req
            .reasoning_effort
            .filter(|s| !s.trim().is_empty())
            .or(mgr.default_reasoning_effort);
        let reasoning_summary = req
            .reasoning_summary
            .filter(|s| !s.trim().is_empty())
            .or(mgr.default_reasoning_summary);
        let reasoning_cfg =
            build_reasoning_config(reasoning_effort.as_deref(), reasoning_summary.as_deref());
        let web_search = req.web_search.unwrap_or(mgr.default_web_search);
        let prompt_hint = req.prompt_hint.unwrap_or(mgr.default_prompt_hint);

        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let extra_tmp_dirs = vec![PathBuf::from(&room_tmp_dir)];

        let force_floating = req.node_id.as_deref() == Some("__floating__");
        let existing_room_pinned = if !force_floating {
            room.node_id.clone().zip(room.workspace_path.clone())
        } else {
            None
        };

        let effective_node_id = if force_floating {
            None
        } else {
            req.node_id
                .filter(|s| !s.trim().is_empty())
                .or_else(|| existing_room_pinned.as_ref().map(|(n, _)| n.clone()))
                .or_else(|| mgr.default_node_id.filter(|s| !s.trim().is_empty()))
        };

        let effective_workspace_path = if force_floating {
            None
        } else {
            req.workspace_path
                .filter(|s| !s.trim().is_empty())
                .or_else(|| existing_room_pinned.as_ref().map(|(_, w)| w.clone()))
                .or_else(|| mgr.default_workspace_root.filter(|s| !s.trim().is_empty()))
        };

        let mut preferred_floating_node: Option<String> = None;
        let mut pinned_workspace_str: Option<String> = None;

        let scheduling = if force_floating || effective_workspace_path.is_none() {
            let sticky = effective_node_id.or_else(|| room.node_id.clone());
            if let Some(ref sn) = sticky {
                if room.node_id.as_deref() != Some(sn.as_str()) && room.workspace_path.is_none() {
                    let _ = self.store.set_room_binding(room_id, Some(sn), None);
                }
            }
            preferred_floating_node = sticky;
            SchedulingMode::Floating {
                node_selector: BTreeMap::new(),
            }
        } else {
            let nodes = self.ragents_client.list_nodes().await.unwrap_or_default();
            let target_node_id = effective_node_id
                .or_else(|| nodes.first().map(|n| n.metadata.id.clone()))
                .ok_or_else(|| {
                    anyhow::anyhow!("no active daemon nodes available for pinned scheduling")
                })?;

            let target_node = nodes.iter().find(|n| n.metadata.id == target_node_id);
            let abs_w = match effective_workspace_path {
                Some(w) => {
                    let trimmed = w.trim_end_matches('/');
                    let p = Path::new(if trimmed.is_empty() { "/" } else { trimmed });
                    if p == Path::new("/tmp") || p == Path::new("/private/tmp") {
                        PathBuf::from(&room_tmp_dir)
                    } else if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        std::env::current_dir()?.join(p)
                    }
                }
                None => PathBuf::from(&room_tmp_dir),
            };

            if let Some(node) = target_node {
                if !node.status.allowed_workspace_dirs.is_empty()
                    && !is_workspace_path_allowed(&abs_w, &node.status.allowed_workspace_dirs)
                {
                    anyhow::bail!(
                        "工作目录 '{}' 不在节点 '{}' 允许的目录白名单内 (允许目录: {:?})",
                        abs_w.display(),
                        target_node_id,
                        node.status.allowed_workspace_dirs
                    );
                }
            }
            let _ = std::fs::create_dir_all(&abs_w);
            let ws_str = abs_w.to_string_lossy().to_string();
            if room.node_id.is_none() || room.workspace_path.is_none() {
                let _ = self
                    .store
                    .set_room_binding(room_id, Some(&target_node_id), Some(&ws_str));
            }
            pinned_workspace_str = Some(ws_str);
            SchedulingMode::Pinned {
                node_id: NodeId::new(target_node_id),
                workspace_path: abs_w,
            }
        };

        let chatroom_id = Self::chatroom_extension_id();
        let browser_id = Self::browser_extension_id();
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let cluster_ids: HashSet<String> = cluster_public
            .iter()
            .map(|e| e.id.canonical_full())
            .collect();
        let has_browser_ext = cluster_ids.contains(&browser_id.canonical_full());
        let updated_room_snapshot = self.store.get_room(room_id)?.unwrap_or(room);
        let mut extensions = mgr.default_extensions;
        extensions.retain(|e| {
            e.id != chatroom_id
                && e.id != browser_id
                && (cluster_ids.is_empty() || cluster_ids.contains(&e.id.canonical_full()))
        });
        if has_browser_ext {
            self.apply_browser_extension_spec(
                &mut extensions,
                &updated_room_snapshot.room_id,
                &agent_id,
                &clean_name,
                &agent_secret_token,
            );
        }

        let base = self.callback_base_url.trim_end_matches('/');
        let callback_url = format!("{base}/api/v1/internal/agent-speak");
        let schedule_url = format!("{base}/api/v1/internal/agent-schedule");
        let room_prompt_url = format!("{base}/api/v1/internal/room-prompt");
        let enter_room_url = format!("{base}/api/v1/internal/enter-room");
        let search_messages_url = format!("{base}/api/v1/internal/search-messages");
        let room_context_url = format!("{base}/api/v1/internal/room-context");
        let now = Utc::now();
        let effective_lock_secs = req
            .room_lock_secs
            .unwrap_or(mgr.default_agent_room_lock_secs);
        let initial_ctx_limit = req
            .initial_context_limit
            .unwrap_or(mgr.default_agent_join_context_limit)
            .clamp(1, 200);
        let joined_rooms_init = vec![serde_json::json!({
            "room_id": updated_room_snapshot.room_id,
            "room_name": updated_room_snapshot.name,
            "node_id": updated_room_snapshot.node_id,
            "workspace_path": pinned_workspace_str,
            "is_active": true,
            "unread_count": 0,
            "unread_mentions": 0,
            "last_delivered_seq": updated_room_snapshot.last_msg_seq,
            "room_last_seq": updated_room_snapshot.last_msg_seq,
            "is_locked": effective_lock_secs > 0,
            "lock_remaining_secs": effective_lock_secs,
        })];

        extensions.push(SessionExtensionOverride {
            id: chatroom_id,
            enabled: Some(true),
            config_patch: Some(serde_json::json!({
                "is_manager": false,
                "chatroom_callback_url": callback_url,
                "chatroom_schedule_url": schedule_url,
                "chatroom_room_prompt_url": room_prompt_url,
                "chatroom_enter_room_url": enter_room_url,
                "chatroom_search_messages_url": search_messages_url,
                "chatroom_room_context_url": room_context_url,
                "room_id": updated_room_snapshot.room_id,
                "room_name": updated_room_snapshot.name,
                "workspace_path": pinned_workspace_str,
                "room_tmp_dir": room_tmp_dir,
                "room_prompts": updated_room_snapshot.room_prompts,
                "joined_rooms": joined_rooms_init,
                "is_free": effective_lock_secs == 0,
                "lock_remaining_secs": effective_lock_secs,
                "agent_id": agent_id,
                "agent_name": clean_name,
                "agent_role": req.role_title,
                "agent_token": agent_secret_token,
            })),
        });

        let mut labels = BTreeMap::new();
        labels.insert(
            "ragents.chat.room_id".to_string(),
            updated_room_snapshot.room_id.clone(),
        );
        labels.insert(
            "ragents.chat.room_name".to_string(),
            updated_room_snapshot.name.clone(),
        );
        labels.insert("ragents.chat.agent_id".to_string(), agent_id.clone());
        labels.insert("ragents.chat.agent_name".to_string(), clean_name.clone());
        labels.insert(
            "ragents.chat.role_title".to_string(),
            req.role_title.clone(),
        );
        if let Some(ref pref_nid) = preferred_floating_node {
            labels.insert("ragents.io/preferred-node".to_string(), pref_nid.clone());
        }

        let permissions = PermissionPolicyLayer::default();

        let created_sess = self
            .ragents_client
            .create_session(CreateSessionRequest {
                session_id: None,
                labels,
                spec: SessionSpec {
                    scheduling: scheduling.clone(),
                    sources: vec![],
                    producer: None,
                    desired_phase: DesiredSessionPhase::Open,
                    system_prompt: Some(req.persona_prompt.clone()),
                    model: Some(ModelRequestSpec {
                        name: model_name.clone(),
                        temperature: None,
                        max_output_tokens: None,
                        reasoning: reasoning_cfg,
                        built_in_tools: build_built_in_tools(web_search),
                    }),
                    extensions,
                    permissions,
                    extra_tmp_dirs,
                    tolerations: vec![],
                    local_dev_extensions: vec![],
                },
                initial_message: None,
            })
            .await?;

        let sess_id = SessionId::new(created_sess.session.metadata.id);
        let locked_until = if effective_lock_secs > 0 {
            Some(now + chrono::Duration::seconds(effective_lock_secs as i64))
        } else {
            None
        };
        let agent = RoomAgent {
            agent_id,
            room_id: updated_room_snapshot.room_id.clone(),
            agent_kind: AgentKind::Standard,
            scope_room_id: None,
            active_room_id: Some(updated_room_snapshot.room_id.clone()),
            room_lock_secs: req.room_lock_secs,
            room_locked_until: locked_until,
            pending_handoff_room_id: None,
            name: clean_name,
            role_title: req.role_title,
            avatar: if req.avatar.trim().is_empty() {
                "🤖".to_string()
            } else {
                req.avatar
            },
            persona_prompt: req.persona_prompt,
            model: model_name,
            reasoning_effort,
            reasoning_summary,
            web_search,
            prompt_hint,
            scheduling,
            root_session_id: sess_id.clone(),
            active_session_id: sess_id.clone(),
            session_chain: vec![SessionChainEntry {
                generation: 0,
                working_session_id: sess_id,
                compaction_session_id: None,
                tokens_before: None,
                room_id: Some(updated_room_snapshot.room_id.clone()),
                room_name: Some(updated_room_snapshot.name.clone()),
                transition_reason: Some("init".to_string()),
                created_at: now,
            }],
            last_delivered_seq: updated_room_snapshot.last_msg_seq,
            runtime_state: AgentRuntimeState::Idle,
            active_activation_id: None,
            agent_secret_token,
            created_by: created_by.to_string(),
            created_at: now,
        };

        let initial_synced = updated_room_snapshot.last_msg_seq == 0;
        let (inserted, updated_room) = self.store.insert_agent_in_room(
            agent,
            &updated_room_snapshot.room_id,
            initial_ctx_limit,
            Some(effective_lock_secs),
            initial_synced,
        )?;
        if self.is_agent_locked_at(&inserted, Utc::now()) {
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .insert(inserted.agent_id.clone());
        }
        self.emit_agent_updated_everywhere(&inserted);
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: updated_room.room_id.clone(),
            room: updated_room,
        });
        Ok(inserted)
    }

    pub async fn attach_existing_agent_to_room(
        &self,
        room_id: &str,
        req: AttachAgentToRoomRequest,
    ) -> anyhow::Result<RoomAgent> {
        let mgr = self.store.get_manager_settings()?;
        let limit = req
            .initial_context_limit
            .unwrap_or(mgr.default_agent_join_context_limit)
            .clamp(1, 200);
        let (attached, updated_room, _) =
            self.store
                .attach_existing_agent_to_room(room_id, &req.agent_id, limit)?;

        self.sync_agent_chatroom_context(&attached.agent_id).await;
        self.emit_agent_updated_everywhere(&attached);
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: updated_room.room_id.clone(),
            room: updated_room,
        });
        self.emit_flow_status(
            room_id,
            format!(
                "[➕ 邀请成员] 已将全局智能体 @{} ({}) 拉入本房间 (入群上下文窗口 {} 条)",
                attached.name, attached.role_title, limit
            ),
        );
        Ok(attached)
    }

    pub async fn create_private_room_for_agent(
        &self,
        agent_id: &str,
        req: CreatePrivateRoomRequest,
    ) -> Result<RoomDetailResponse, (u16, String)> {
        let agent = self
            .store
            .get_agent(agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {agent_id} not found")))?;

        if agent.is_manager() {
            return Err((
                400,
                "Room @Manager 绑定在所属房间，不支持创建独立私聊房".to_string(),
            ));
        }
        let agent = self.reconcile_agent_runtime_and_processes(&agent).await;
        let bg_count = self.agent_running_background_process_count(&agent.agent_id);
        if bg_count > 0 {
            return Err((
                409,
                format!(
                    "Agent @{} 当前仍有 {bg_count} 个后台进程正在运行，请先停止或等待其完成后再创建私聊房间",
                    agent.name
                ),
            ));
        }
        if agent.has_active_activation() {
            return Err((
                409,
                format!(
                    "Agent @{} 当前仍有回合正在执行，请等待其空闲后再创建私聊房间",
                    agent.name
                ),
            ));
        }
        if self.is_agent_locked_at(&agent, Utc::now()) {
            let locked_name = agent
                .active_room_id
                .as_deref()
                .and_then(|rid| self.store.get_room(rid).ok().flatten())
                .map(|r| r.name)
                .unwrap_or_else(|| "其他房间".to_string());
            return Err((
                409,
                format!(
                    "Agent @{} 当前仍锁定于「{}」，请先点击「释放」进入 Free 状态后再创建私聊房间",
                    agent.name, locked_name
                ),
            ));
        }

        // Resolve target node/workspace binding:
        // explicit request -> source_room -> current active_room -> agent's Pinned scheduling -> Floating
        let force_floating = req.node_id.as_deref() == Some("__floating__");
        let (target_node_id, target_ws) = if force_floating {
            (None, None)
        } else if req
            .node_id
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
            || req
                .workspace_path
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        {
            (
                req.node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                req.workspace_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            )
        } else {
            let candidate_room = req
                .source_room_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .filter(|rid| {
                    self.store
                        .is_agent_member_of_room(rid, agent_id)
                        .unwrap_or(false)
                })
                .and_then(|rid| self.store.get_room(rid).ok().flatten())
                .or_else(|| {
                    agent
                        .active_room_id
                        .as_deref()
                        .and_then(|rid| self.store.get_room(rid).ok().flatten())
                });
            if let Some(ref cr) = candidate_room {
                (cr.node_id.clone(), cr.workspace_path.clone())
            } else {
                match &agent.scheduling {
                    SchedulingMode::Pinned {
                        node_id,
                        workspace_path,
                    } => (
                        Some(node_id.as_str().to_string()),
                        Some(workspace_path.to_string_lossy().into_owned()),
                    ),
                    SchedulingMode::Floating { .. } => (None, None),
                }
            }
        };

        let existing_rooms = self.store.list_rooms().map_err(|e| (500, e.to_string()))?;
        let room_name = match req.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => explicit.to_string(),
            None => {
                let base = format!("私聊 · @{}", agent.name);
                let mut candidate = base.clone();
                let mut suffix = 2u32;
                while existing_rooms
                    .iter()
                    .any(|r| r.name.trim().eq_ignore_ascii_case(&candidate))
                {
                    candidate = format!("{base} #{suffix}");
                    suffix += 1;
                }
                candidate
            }
        };

        let desc = format!("1 对 1 私聊房间（仅用户与 @{}）", agent.name);
        let mgr_settings = self
            .store
            .get_manager_settings()
            .map_err(|e| (500, e.to_string()))?;
        let limit = req
            .initial_context_limit
            .unwrap_or(mgr_settings.default_agent_join_context_limit)
            .clamp(1, 200);

        let room = self
            .store
            .create_room_with_prompts(&room_name, &desc, None)
            .map_err(|e| (500, e.to_string()))?;
        if target_node_id.is_some() || target_ws.is_some() {
            if let Err(err) = self.store.set_room_binding(
                &room.room_id,
                target_node_id.as_deref(),
                target_ws.as_deref(),
            ) {
                let _ = self.store.delete_room(&room.room_id);
                return Err((500, err.to_string()));
            }
        }

        if let Err(err) = self
            .store
            .attach_existing_agent_to_room(&room.room_id, agent_id, limit)
        {
            let _ = self.store.delete_room(&room.room_id);
            return Err((400, err.to_string()));
        }
        let _ = self
            .store
            .mark_membership_synced(&room.room_id, agent_id, 0);

        let switched = match self
            .switch_agent_to_room(agent_id, &room.room_id, "private_room_created", false)
            .await
        {
            Ok(ag) => ag,
            Err(err) => {
                let _ = self.store.delete_room(&room.room_id);
                return Err((500, err.to_string()));
            }
        };

        let updated_room = self
            .store
            .get_room(&room.room_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(room);
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: updated_room.room_id.clone(),
            room: updated_room.clone(),
        });
        self.emit_flow_status(
            &updated_room.room_id,
            format!(
                "[💬 私聊建房] 已创建 1v1 私聊房间「{}」，@{} 已携带完整上下文切入并锁定",
                updated_room.name, switched.name
            ),
        );

        let hydrated_agent = self.to_agent_public_hydrated(switched).await;
        let flow_logs = self.get_room_flow_logs(&updated_room.room_id);
        let pending_pool = self.build_room_pending_pool(&updated_room.room_id);
        Ok(RoomDetailResponse {
            room: updated_room,
            manager_agent: None,
            agents: vec![hydrated_agent],
            messages: vec![],
            has_earlier_messages: false,
            earliest_loaded_seq: None,
            total_messages: 0,
            flow_logs,
            pending_pool,
        })
    }

    pub async fn release_agent_lock(
        &self,
        agent_id: &str,
        cancel_active: bool,
    ) -> anyhow::Result<RoomAgent> {
        let existing = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;
        if existing.is_manager() {
            anyhow::bail!("Room @Manager 绑定在所属房间，不支持解除锁定");
        }
        if cancel_active {
            if let Some(ref act_id) = existing.active_activation_id {
                let _ = self.ragents_client.cancel_activation(act_id).await;
            }
        }
        self.activation_lock_snapshots
            .lock()
            .expect("activation_lock_snapshots mutex poisoned")
            .remove(agent_id);
        self.silent_peek_agents
            .lock()
            .expect("silent_peek_agents mutex poisoned")
            .remove(agent_id);
        self.known_locked_agents
            .lock()
            .expect("known_locked_agents mutex poisoned")
            .remove(agent_id);

        let released = self.store.release_agent_room_lock(agent_id)?;
        let has_active_work = self.agent_has_active_work(&released);
        if has_active_work {
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .insert(released.agent_id.clone());
            if let Some(ref rid) = released.active_room_id {
                self.emit_flow_status(
                    rid,
                    format!(
                        "[🔓 清除空闲计时] @{} 仍在执行任务/后台进程中，待全部任务完成后将直接进入 Free 状态",
                        released.name
                    ),
                );
            }
        } else if let Some(ref rid) = released.active_room_id {
            self.emit_flow_status(
                rid,
                format!(
                    "[🔓 手动释放] @{} 已被手动解除当前房间锁定，进入 Free 状态",
                    released.name
                ),
            );
        }
        self.sync_agent_chatroom_context(&released.agent_id).await;
        self.emit_agent_updated_everywhere(&released);

        if !self.is_agent_locked_at(&released, Utc::now()) {
            let coord = self.clone();
            let ag_clone = released.clone();
            tokio::spawn(async move {
                let _ = coord.evaluate_free_agent_dispatch(&ag_clone).await;
            });
        }
        Ok(released)
    }

    pub async fn patch_agent_global(
        &self,
        agent_id: &str,
        patch: PatchAgentRequest,
    ) -> anyhow::Result<RoomAgent> {
        let existing = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;

        let prompt_changed = patch
            .persona_prompt
            .as_ref()
            .map(|p| p.trim() != existing.persona_prompt.trim())
            .unwrap_or(false);

        let updated = self
            .store
            .update_agent_model_and_reasoning(agent_id, patch)?;
        let reasoning_cfg = build_reasoning_config(
            updated.reasoning_effort.as_deref(),
            updated.reasoning_summary.as_deref(),
        );
        let _ = self
            .ragents_client
            .patch_session(
                &updated.active_session_id,
                PatchSessionSpecRequest {
                    desired_phase: None,
                    system_prompt: if prompt_changed {
                        Some(updated.persona_prompt.clone())
                    } else {
                        None
                    },
                    model: Some(ModelRequestSpec {
                        name: updated.model.clone(),
                        temperature: None,
                        max_output_tokens: None,
                        reasoning: reasoning_cfg,
                        built_in_tools: build_built_in_tools(updated.web_search),
                    }),
                    ..Default::default()
                },
            )
            .await;

        self.sync_agent_chatroom_context(&updated.agent_id).await;
        self.emit_agent_updated_everywhere(&updated);
        Ok(updated)
    }

    pub async fn patch_agent_in_room(
        &self,
        room_id: &str,
        agent_id: &str,
        patch: PatchAgentRequest,
    ) -> anyhow::Result<RoomAgent> {
        let existing = self
            .store
            .get_agent_in_room(room_id, agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} does not belong to room {room_id}"))?;
        let _ = existing;
        let updated = self.patch_agent_global(agent_id, patch).await?;
        Ok(self
            .store
            .get_agent_in_room(room_id, agent_id)?
            .unwrap_or(updated))
    }

    pub async fn patch_room_and_sync(
        &self,
        room_id: &str,
        patch: PatchRoomRequest,
    ) -> anyhow::Result<Room> {
        let name_changed = patch.name.is_some();
        let updated = self.store.patch_room(room_id, patch)?;
        if name_changed {
            if let Ok(Some(mgr)) = self.store.get_room_manager_agent(room_id) {
                self.sync_agent_chatroom_context(&mgr.agent_id).await;
                self.emit_agent_updated_everywhere(&mgr);
            }
            if let Ok(members) = self.store.list_room_agents(room_id) {
                for m in members {
                    self.sync_agent_chatroom_context(&m.agent_id).await;
                    self.emit_agent_updated_everywhere(&m);
                }
            }
        }
        Ok(updated)
    }

    pub async fn remove_agent_from_room(
        &self,
        room_id: &str,
        agent_id: &str,
    ) -> anyhow::Result<()> {
        if let Ok(Some(ag)) = self.store.get_agent(agent_id) {
            if ag.is_manager() {
                anyhow::bail!("cannot remove built-in @Manager agent");
            }
            // If this agent is currently active in `room_id`, save its session permissions first
            // so shared-workspace rooms keep their grants and cancel any running activation cleanly.
            if ag.active_room_id.as_deref() == Some(room_id) {
                if let Some(ref act_id) = ag.active_activation_id {
                    let _ = self.ragents_client.cancel_activation(act_id).await;
                }
                if let (Ok(Some(room)), Ok(Some(sess))) = (
                    self.store.get_room(room_id),
                    self.ragents_client.get_session(&ag.active_session_id).await,
                ) {
                    let (pk_node, pk_ws) = crate::store::permission_key_for_room(&room);
                    let _ = self.store.save_agent_workspace_permissions(
                        agent_id,
                        &pk_node,
                        &pk_ws,
                        &sess.spec.permissions,
                    );
                }
            }
        }

        let res = self.store.remove_agent_from_room(room_id, agent_id)?;
        if res.deleted_agent || res.removed_agent.active_room_id.is_none() {
            let _ = self
                .ragents_client
                .patch_session(
                    &res.removed_agent.active_session_id,
                    PatchSessionSpecRequest {
                        desired_phase: Some(DesiredSessionPhase::Closed),
                        ..Default::default()
                    },
                )
                .await;
        }
        self.emit_room_event(ChatroomEvent::AgentRemoved {
            room_id: room_id.to_string(),
            agent_id: agent_id.to_string(),
        });
        if res.deleted_agent {
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .remove(agent_id);
            self.activation_lock_snapshots
                .lock()
                .expect("activation_lock_snapshots mutex poisoned")
                .remove(agent_id);
            self.silent_peek_agents
                .lock()
                .expect("silent_peek_agents mutex poisoned")
                .remove(agent_id);
            self.clear_agent_running_background_processes(agent_id);
            self.emit_room_event(ChatroomEvent::GlobalAgentRemoved {
                agent_id: agent_id.to_string(),
            });
        } else {
            if res.removed_agent.active_room_id.is_none() {
                self.clear_agent_running_background_processes(agent_id);
                self.activation_lock_snapshots
                    .lock()
                    .expect("activation_lock_snapshots mutex poisoned")
                    .remove(agent_id);
                self.silent_peek_agents
                    .lock()
                    .expect("silent_peek_agents mutex poisoned")
                    .remove(agent_id);
            }
            self.sync_agent_chatroom_context(agent_id).await;
            self.emit_agent_updated_everywhere(&res.removed_agent);
            if res.removed_agent.active_room_id.is_none()
                && !self.is_agent_locked_at(&res.removed_agent, Utc::now())
            {
                let coord = self.clone();
                let ag_clone = res.removed_agent.clone();
                tokio::spawn(async move {
                    let _ = coord.evaluate_free_agent_dispatch(&ag_clone).await;
                });
            }
        }
        if let Ok(Some(room)) = self.store.get_room(room_id) {
            self.emit_room_event(ChatroomEvent::RoomUpdated {
                room_id: room_id.to_string(),
                room,
            });
        }
        Ok(())
    }

    pub async fn delete_room_and_sessions(&self, room_id: &str) -> anyhow::Result<()> {
        // Save session permissions for agents currently active in `room_id` before deleting.
        if let Ok(Some(room)) = self.store.get_room(room_id) {
            let (pk_node, pk_ws) = crate::store::permission_key_for_room(&room);
            if let Ok(members) = self.store.list_room_agents(room_id) {
                for ag in members {
                    if ag.active_room_id.as_deref() == Some(room_id) {
                        if let Some(ref act_id) = ag.active_activation_id {
                            let _ = self.ragents_client.cancel_activation(act_id).await;
                        }
                        if let Ok(Some(sess)) =
                            self.ragents_client.get_session(&ag.active_session_id).await
                        {
                            let _ = self.store.save_agent_workspace_permissions(
                                &ag.agent_id,
                                &pk_node,
                                &pk_ws,
                                &sess.spec.permissions,
                            );
                        }
                    }
                }
            }
        }

        let deleted = self.store.delete_room(room_id)?;
        if let Some(mgr) = deleted.manager_agent {
            let _ = self
                .ragents_client
                .patch_session(
                    &mgr.active_session_id,
                    PatchSessionSpecRequest {
                        desired_phase: Some(DesiredSessionPhase::Closed),
                        ..Default::default()
                    },
                )
                .await;
        }
        for res in deleted.affected_agents {
            let ag = res.removed_agent;
            if res.deleted_agent || ag.active_room_id.is_none() {
                let _ = self
                    .ragents_client
                    .patch_session(
                        &ag.active_session_id,
                        PatchSessionSpecRequest {
                            desired_phase: Some(DesiredSessionPhase::Closed),
                            ..Default::default()
                        },
                    )
                    .await;
            }
            if res.deleted_agent {
                self.known_locked_agents
                    .lock()
                    .expect("known_locked_agents mutex poisoned")
                    .remove(&ag.agent_id);
                self.activation_lock_snapshots
                    .lock()
                    .expect("activation_lock_snapshots mutex poisoned")
                    .remove(&ag.agent_id);
                self.silent_peek_agents
                    .lock()
                    .expect("silent_peek_agents mutex poisoned")
                    .remove(&ag.agent_id);
                self.clear_agent_running_background_processes(&ag.agent_id);
                self.emit_room_event(ChatroomEvent::GlobalAgentRemoved {
                    agent_id: ag.agent_id,
                });
            } else {
                if ag.active_room_id.is_none() {
                    self.clear_agent_running_background_processes(&ag.agent_id);
                    self.activation_lock_snapshots
                        .lock()
                        .expect("activation_lock_snapshots mutex poisoned")
                        .remove(&ag.agent_id);
                    self.silent_peek_agents
                        .lock()
                        .expect("silent_peek_agents mutex poisoned")
                        .remove(&ag.agent_id);
                }
                self.sync_agent_chatroom_context(&ag.agent_id).await;
                self.emit_agent_updated_everywhere(&ag);
                if ag.active_room_id.is_none() && !self.is_agent_locked_at(&ag, Utc::now()) {
                    let coord = self.clone();
                    tokio::spawn(async move {
                        let _ = coord.evaluate_free_agent_dispatch(&ag).await;
                    });
                }
            }
        }
        Ok(())
    }

    pub async fn switch_agent_to_room(
        &self,
        agent_id: &str,
        target_room_id: &str,
        reason: &str,
        deliver_entry_context: bool,
    ) -> anyhow::Result<RoomAgent> {
        let switch_lock = self.agent_switch_lock(agent_id);
        let _guard = switch_lock.lock().await;

        let agent = self
            .store
            .get_agent(agent_id)?
            .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?;
        if agent.is_manager() {
            anyhow::bail!("Room Manager 无法切换到其他房间");
        }
        let target_room = self
            .store
            .get_room(target_room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {target_room_id} not found"))?;
        if !self
            .store
            .is_agent_member_of_room(target_room_id, agent_id)?
        {
            anyhow::bail!(
                "Agent @{} 未加入目标房间「{}」，禁止进入",
                agent.name,
                target_room.name
            );
        }

        let mgr = self.store.get_manager_settings()?;
        let lock_secs = agent
            .room_lock_secs
            .unwrap_or(mgr.default_agent_room_lock_secs);

        if agent.active_room_id.as_deref() == Some(target_room_id) {
            let locked = self
                .store
                .lock_agent_to_room(agent_id, target_room_id, lock_secs)?;
            let _ = self.store.set_agent_pending_handoff(agent_id, None);
            if lock_secs > 0 {
                self.known_locked_agents
                    .lock()
                    .expect("known_locked_agents mutex poisoned")
                    .insert(agent_id.to_string());
            }
            self.sync_agent_chatroom_context(agent_id).await;
            self.emit_agent_updated_everywhere(&locked);
            if deliver_entry_context {
                let _ = self
                    .deliver_entry_batch_after_switch(&target_room, &locked, reason)
                    .await;
            }
            return Ok(self.store.get_agent(agent_id)?.unwrap_or(locked));
        }

        let old_room_id_opt = agent.active_room_id.clone();
        let old_sid = agent.active_session_id.clone();

        if let Some(ref old_rid) = old_room_id_opt {
            self.cancel_agent_per_agent_timer(old_rid, agent_id);
            {
                let mut peek_guard = self
                    .room_peek_states
                    .lock()
                    .expect("room_peek_states mutex poisoned");
                if let Some(st) = peek_guard.get_mut(old_rid) {
                    st.eligible_queue.retain(|(id, _)| id != agent_id);
                    st.muted_queue.retain(|(id, _)| id != agent_id);
                    if st.active_peeking_agent_id.as_deref() == Some(agent_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
            }
            let _ = self.store.discard_room_unpeeked_messages(old_rid, agent_id);
            self.emit_flow_status(
                old_rid,
                format!(
                    "[🚪 离开房间] @{} 离开本房间并进入「{}」({})，已丢弃未窥屏积压消息",
                    agent.name, target_room.name, reason
                ),
            );
        }

        let old_sess_opt = self
            .ragents_client
            .get_session(&old_sid)
            .await
            .ok()
            .flatten();
        if let Some(ref old_sess) = old_sess_opt {
            if let Some(ref old_rid) = old_room_id_opt {
                if let Ok(Some(old_room)) = self.store.get_room(old_rid) {
                    let (pk_node, pk_ws) = crate::store::permission_key_for_room(&old_room);
                    let _ = self.store.save_agent_workspace_permissions(
                        agent_id,
                        &pk_node,
                        &pk_ws,
                        &old_sess.spec.permissions,
                    );
                }
            }
        }

        let effective_count = old_sess_opt
            .as_ref()
            .map(|s| s.status.effective_context_item_count)
            .unwrap_or(0);
        let sources = if effective_count > 0 {
            vec![SessionSource {
                kind: SessionSourceKind::ContinuedFrom,
                session_id: old_sid.clone(),
                from_context_pos: ContextPos::new(0),
                through_context_pos: ContextPos::new(effective_count - 1),
            }]
        } else {
            vec![]
        };

        let target_scheduling = match (&target_room.node_id, &target_room.workspace_path) {
            (Some(nid), Some(ws)) => SchedulingMode::Pinned {
                node_id: NodeId::new(nid.clone()),
                workspace_path: PathBuf::from(ws),
            },
            _ => SchedulingMode::Floating {
                node_selector: BTreeMap::new(),
            },
        };

        let (target_pk_node, target_pk_ws) = crate::store::permission_key_for_room(&target_room);
        let restored_permissions = self
            .store
            .load_agent_workspace_permissions(agent_id, &target_pk_node, &target_pk_ws)?
            .unwrap_or_default();

        let target_tmp_dir = Self::room_tmp_dir(&target_room.room_id);
        let extra_tmp_dirs = vec![PathBuf::from(&target_tmp_dir)];

        let chatroom_id = Self::chatroom_extension_id();
        let browser_id = Self::browser_extension_id();
        let sess_hist_id = CanonicalExtensionId::parse("session_history").expect("valid id");
        let perms_id = CanonicalExtensionId::parse("permissions").expect("valid id");
        let cluster_public = self
            .ragents_client
            .list_public_extensions()
            .await
            .unwrap_or_default();
        let cluster_ids: HashSet<String> = cluster_public
            .iter()
            .map(|e| e.id.canonical_full())
            .collect();
        let mut base_extensions = old_sess_opt
            .as_ref()
            .map(|s| s.spec.extensions.clone())
            .unwrap_or_else(|| mgr.default_extensions.clone());
        base_extensions.retain(|e| {
            e.id != chatroom_id
                && e.id != browser_id
                && (cluster_ids.is_empty() || cluster_ids.contains(&e.id.canonical_full()))
        });
        if cluster_ids.contains(&browser_id.canonical_full()) {
            self.apply_browser_extension_spec(
                &mut base_extensions,
                &target_room.room_id,
                &agent.agent_id,
                &agent.name,
                &agent.agent_secret_token,
            );
        }
        if (cluster_ids.is_empty() || cluster_ids.contains(&sess_hist_id.canonical_full()))
            && !base_extensions.iter().any(|e| e.id == sess_hist_id)
        {
            base_extensions.push(SessionExtensionOverride {
                id: sess_hist_id,
                enabled: Some(true),
                config_patch: None,
            });
        }
        if (cluster_ids.is_empty() || cluster_ids.contains(&perms_id.canonical_full()))
            && !base_extensions.iter().any(|e| e.id == perms_id)
        {
            base_extensions.push(SessionExtensionOverride {
                id: perms_id,
                enabled: Some(true),
                config_patch: None,
            });
        }

        // Build chatroom config reflecting target room as active
        let mut preview_agent = agent.clone();
        preview_agent.active_room_id = Some(target_room.room_id.clone());
        preview_agent.room_locked_until = if lock_secs > 0 {
            Some(Utc::now() + chrono::Duration::seconds(lock_secs as i64))
        } else {
            None
        };
        let chatroom_cfg = self.build_chatroom_extension_config(&preview_agent, &target_room);
        base_extensions.push(SessionExtensionOverride {
            id: chatroom_id,
            enabled: Some(true),
            config_patch: Some(chatroom_cfg),
        });

        let mut labels = BTreeMap::new();
        labels.insert(
            "ragents.chat.room_id".to_string(),
            target_room.room_id.clone(),
        );
        labels.insert(
            "ragents.chat.room_name".to_string(),
            target_room.name.clone(),
        );
        labels.insert("ragents.chat.agent_id".to_string(), agent.agent_id.clone());
        labels.insert("ragents.chat.agent_name".to_string(), agent.name.clone());
        labels.insert(
            "ragents.chat.role_title".to_string(),
            agent.role_title.clone(),
        );
        if target_room.workspace_path.is_none() {
            if let Some(ref pref_nid) = target_room.node_id {
                labels.insert("ragents.io/preferred-node".to_string(), pref_nid.clone());
            }
        }

        let reasoning_cfg = build_reasoning_config(
            agent.reasoning_effort.as_deref(),
            agent.reasoning_summary.as_deref(),
        );
        let created_sess = self
            .ragents_client
            .create_session(CreateSessionRequest {
                session_id: None,
                labels,
                spec: SessionSpec {
                    scheduling: target_scheduling.clone(),
                    sources,
                    producer: None,
                    desired_phase: DesiredSessionPhase::Open,
                    system_prompt: Some(agent.persona_prompt.clone()),
                    model: Some(ModelRequestSpec {
                        name: agent.model.clone(),
                        temperature: None,
                        max_output_tokens: None,
                        reasoning: reasoning_cfg,
                        built_in_tools: build_built_in_tools(agent.web_search),
                    }),
                    extensions: base_extensions,
                    permissions: restored_permissions,
                    extra_tmp_dirs,
                    tolerations: vec![],
                    local_dev_extensions: vec![],
                },
                initial_message: None,
            })
            .await?;

        let new_sid = SessionId::new(created_sess.session.metadata.id);
        let _ = self
            .ragents_client
            .patch_session(
                &old_sid,
                PatchSessionSpecRequest {
                    desired_phase: Some(DesiredSessionPhase::Closed),
                    ..Default::default()
                },
            )
            .await;
        self.clear_agent_running_background_processes(agent_id);
        self.activation_lock_snapshots
            .lock()
            .expect("activation_lock_snapshots mutex poisoned")
            .remove(agent_id);
        self.silent_peek_agents
            .lock()
            .expect("silent_peek_agents mutex poisoned")
            .remove(agent_id);

        let switched_agent = self.store.record_agent_room_switch(
            agent_id,
            &target_room.room_id,
            &target_room.name,
            new_sid,
            target_scheduling,
            lock_secs,
            old_room_id_opt.as_deref(),
        )?;
        if lock_secs > 0 {
            self.known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .insert(agent_id.to_string());
        }

        self.emit_flow_status(
            &target_room.room_id,
            format!(
                "[🚪 进入房间] @{} 已切换进入「{}」({})，已继承 {} 条历史上下文并锁定 {}s",
                switched_agent.name, target_room.name, reason, effective_count, lock_secs
            ),
        );
        self.sync_agent_chatroom_context(agent_id).await;
        self.emit_agent_updated_everywhere(&switched_agent);

        if deliver_entry_context {
            let _ = self
                .deliver_entry_batch_after_switch(&target_room, &switched_agent, reason)
                .await;
        }
        Ok(self.store.get_agent(agent_id)?.unwrap_or(switched_agent))
    }

    async fn deliver_entry_batch_after_switch(
        &self,
        room: &Room,
        agent: &RoomAgent,
        reason: &str,
    ) -> anyhow::Result<()> {
        let mgr = self.store.get_manager_settings()?;
        let entry_msgs = self.store.collect_room_entry_messages(
            &room.room_id,
            agent,
            mgr.default_agent_join_context_limit,
        )?;
        let from_human = entry_msgs
            .iter()
            .any(|m| m.sender_kind == SenderKind::Human);
        let has_realtime = entry_msgs.iter().any(|m| m.is_realtime);
        let has_mention = entry_msgs.iter().any(|m| {
            m.mentions
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&agent.name))
        });

        let payload = if !entry_msgs.is_empty() {
            let mut s = format!(
                "=== [Entered Room \"{}\" (room_id={}, trigger={})] ===\n",
                room.name, room.room_id, reason
            );
            s.push_str(&format_delivery_payload(
                room,
                agent,
                &entry_msgs,
                DeliveryMode::DirectMention,
            ));
            s
        } else if reason == "chatroom_enter_room" {
            format!(
                "=== [Entered Room \"{}\" (room_id={}, trigger=chatroom_enter_room)] ===\n\
                 You have successfully switched into room \"{}\". There are currently no unread messages \
                 (latest seq: #{}). Use `chatroom_get_context` or `chatroom_search_messages` if you want to inspect history, \
                 or call `chatroom_speak` if you wish to post to this room.",
                room.name, room.room_id, room.name, room.last_msg_seq
            )
        } else {
            return Ok(());
        };

        let max_seq = room.last_msg_seq;
        if !entry_msgs.is_empty() {
            let _ = self
                .store
                .record_pending_human_reads(&room.room_id, &entry_msgs, agent);
        }
        self.store
            .mark_membership_synced(&room.room_id, &agent.agent_id, max_seq)?;

        if has_mention || reason == "chatroom_enter_room" {
            let mut dm_guard = self
                .direct_mentions
                .lock()
                .expect("direct_mentions mutex poisoned");
            dm_guard.insert(
                agent.agent_id.clone(),
                DirectMentionState {
                    from_human: from_human && has_mention,
                    spoke: false,
                    nudged: false,
                },
            );
        }

        let mut metadata = build_chatroom_queue_metadata(&entry_msgs, "room_entry", true);
        if entry_msgs.is_empty() {
            metadata.insert(
                "sender_name".to_string(),
                format!("🚪 进入房间: {}", room.name),
            );
            metadata.insert("preview".to_string(), format!("切换进入「{}」", room.name));
        }

        let queue_kind = if has_realtime {
            QueueKind::Realtime
        } else {
            QueueKind::Pending
        };
        self.record_activation_started_lock_snapshot(agent, true);
        let resp = self
            .ragents_client
            .enqueue_session_message(
                &agent.active_session_id,
                queue_kind,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: payload }],
                    tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                    metadata,
                    model_override: None,
                },
            )
            .await?;

        if let Some(spawned_act_id) = resp.spawned_activation_id {
            if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                &agent.agent_id,
                AgentRuntimeState::Thinking,
                Some(spawned_act_id),
            ) {
                self.sync_agent_chatroom_context(&thinking_agent.agent_id)
                    .await;
                self.emit_agent_updated_everywhere(&thinking_agent);
            }
        } else if let Ok(Some(refreshed)) = self.store.get_agent(&agent.agent_id) {
            self.emit_agent_updated_everywhere(&refreshed);
        }
        Ok(())
    }

    pub async fn evaluate_free_agent_dispatch(&self, agent: &RoomAgent) -> bool {
        if agent.is_manager() {
            return false;
        }
        let now = Utc::now();
        if self.is_agent_locked_at(agent, now) || self.agent_has_active_work(agent) {
            return false;
        }
        let Ok(memberships) = self.store.list_agent_memberships(&agent.agent_id) else {
            return false;
        };
        if memberships.is_empty() {
            return false;
        }
        let schedules = self
            .store
            .list_agent_schedules(&agent.agent_id)
            .unwrap_or_default();

        // Priority tier: 0 = realtime (@mention with is_realtime or Realtime schedule), 1 = pending
        #[derive(Debug, Clone)]
        struct RoomCandidate {
            room_id: String,
            tier: u8,
            unread_count: u64,
            earliest_ts: chrono::DateTime<Utc>,
            due_schedule_id: Option<String>,
        }

        let mut best: Option<RoomCandidate> = None;
        for (m, room) in memberships {
            let unread = self
                .store
                .list_room_messages_for_member(&room.room_id, m.last_delivered_seq, agent)
                .unwrap_or_default();
            let unread_count = unread.len() as u64;

            let mention_msgs: Vec<&RoomMessage> = unread
                .iter()
                .filter(|msg| {
                    msg.mentions
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(&agent.name))
                })
                .collect();

            let due_sched = schedules
                .iter()
                .filter(|s| {
                    s.enabled
                        && s.room_id == room.room_id
                        && s.next_run_at.map(|t| t <= now).unwrap_or(false)
                })
                .min_by_key(|s| s.next_run_at);

            if mention_msgs.is_empty() && due_sched.is_none() {
                continue;
            }

            let is_realtime_cand = mention_msgs.iter().any(|msg| msg.is_realtime)
                || due_sched
                    .map(|s| s.delivery_mode == ScheduleDeliveryMode::Realtime)
                    .unwrap_or(false);
            let tier = if is_realtime_cand { 0u8 } else { 1u8 };

            let earliest_msg_ts = mention_msgs
                .iter()
                .map(|msg| msg.created_at)
                .min()
                .or_else(|| unread.first().map(|msg| msg.created_at));
            let earliest_sched_ts = due_sched.and_then(|s| s.next_run_at);
            let earliest_ts = match (earliest_msg_ts, earliest_sched_ts) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => now,
            };

            let cand = RoomCandidate {
                room_id: room.room_id,
                tier,
                unread_count,
                earliest_ts,
                due_schedule_id: due_sched.map(|s| s.schedule_id.clone()),
            };
            let replaces = match &best {
                None => true,
                Some(cur) => {
                    cand.tier < cur.tier
                        || (cand.tier == cur.tier && cand.unread_count > cur.unread_count)
                        || (cand.tier == cur.tier
                            && cand.unread_count == cur.unread_count
                            && cand.earliest_ts < cur.earliest_ts)
                        || (cand.tier == cur.tier
                            && cand.unread_count == cur.unread_count
                            && cand.earliest_ts == cur.earliest_ts
                            && cand.room_id < cur.room_id)
                }
            };
            if replaces {
                best = Some(cand);
            }
        }

        let Some(winner) = best else {
            return false;
        };

        // Re-verify live daemon process snapshot immediately before migrating across rooms
        // (prevents killing `ProcessLifecycle::Session` processes if a start event raced).
        let fresh_agent = self
            .store
            .get_agent(&agent.agent_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| agent.clone());
        if self.is_agent_locked_at(&fresh_agent, Utc::now()) {
            return false;
        }
        let snapshot_at = Utc::now();
        if let Ok(procs_resp) = self
            .ragents_client
            .list_session_processes(&fresh_agent.active_session_id)
            .await
        {
            if procs_resp.node_online && procs_resp.error.is_none() {
                self.replace_agent_running_background_processes(
                    &fresh_agent.agent_id,
                    &fresh_agent.active_session_id,
                    procs_resp.processes,
                    Some(snapshot_at),
                );
                if self.agent_running_background_process_count(&fresh_agent.agent_id) > 0 {
                    self.known_locked_agents
                        .lock()
                        .expect("known_locked_agents mutex poisoned")
                        .insert(fresh_agent.agent_id.clone());
                    self.sync_agent_chatroom_context(&fresh_agent.agent_id)
                        .await;
                    self.emit_agent_updated_everywhere(&fresh_agent);
                    return false;
                }
            }
        }

        if let Some(sched_id) = winner.due_schedule_id {
            if fresh_agent.active_room_id.as_deref() != Some(winner.room_id.as_str())
                && self
                    .switch_agent_to_room(
                        &fresh_agent.agent_id,
                        &winner.room_id,
                        "free_priority_schedule",
                        false,
                    )
                    .await
                    .is_err()
            {
                return false;
            }
            let _ = self
                .trigger_agent_schedule(&fresh_agent.agent_id, &sched_id, false)
                .await;
            return true;
        }

        let reason = if fresh_agent.active_room_id.as_deref() == Some(winner.room_id.as_str()) {
            "free_same_room_mention"
        } else {
            "free_cross_room_mention"
        };
        self.switch_agent_to_room(&fresh_agent.agent_id, &winner.room_id, reason, true)
            .await
            .is_ok()
    }

    pub async fn poll_free_agents_and_expirations(&self) {
        let Ok(agents) = self.store.list_all_standard_agents() else {
            return;
        };
        let now = Utc::now();
        for mut ag in agents {
            if self.agent_running_background_process_count(&ag.agent_id) > 0
                && !ag.has_active_activation()
            {
                if let Ok(procs_resp) = self
                    .ragents_client
                    .list_session_processes(&ag.active_session_id)
                    .await
                {
                    self.sync_agent_running_processes_from_snapshot(&ag, &procs_resp)
                        .await;
                    ag = self
                        .store
                        .get_agent(&ag.agent_id)
                        .ok()
                        .flatten()
                        .unwrap_or(ag);
                }
            }
            if self.is_agent_locked_at(&ag, now) {
                self.known_locked_agents
                    .lock()
                    .expect("known_locked_agents mutex poisoned")
                    .insert(ag.agent_id.clone());
                continue;
            }
            let just_expired = self
                .known_locked_agents
                .lock()
                .expect("known_locked_agents mutex poisoned")
                .remove(&ag.agent_id);
            if just_expired {
                if let Some(ref active_rid) = ag.active_room_id {
                    self.emit_flow_status(
                        active_rid,
                        format!(
                            "[🔓 锁定到期] @{} 在本房间的锁定计时已过期，转为 Free 状态",
                            ag.name
                        ),
                    );
                }
                self.sync_agent_chatroom_context(&ag.agent_id).await;
                self.emit_agent_updated_everywhere(&ag);
            }
            if !self.agent_has_active_work(&ag) {
                let _ = self.evaluate_free_agent_dispatch(&ag).await;
            }
        }
    }

    pub async fn post_human_message(
        &self,
        room_id: &str,
        req: PostMessageRequest,
    ) -> anyhow::Result<RoomMessage> {
        let agents = self.store.list_room_agents(room_id)?;
        let mgr_name = self.store.get_room_manager_agent(room_id)?.map(|m| m.name);
        let mut mentions =
            parse_mentions(&req.content, &req.mentions, &agents, mgr_name.as_deref());

        // Single-chat rule: if the room has only 1 agent and the human didn't explicitly @Manager or @Agent,
        // automatically @ that sole agent!
        if mentions.is_empty() && agents.len() == 1 {
            mentions.push(agents[0].name.clone());
        }

        let visible_to =
            resolve_explicit_mentions(&req.visible_to, &agents, None, mgr_name.as_deref());
        // Realtime delivery only applies to explicitly @mentioned targets; unmentioned members (or broadcasts with no @mentions) always treat it as non-realtime.
        let has_agent_mention = mentions.iter().any(|m| !m.eq_ignore_ascii_case("Human"));
        let effective_is_realtime = req.is_realtime && has_agent_mention;
        let (msg, updated_room) = self.store.append_message(
            room_id,
            SenderKind::Human,
            "human",
            if req.sender_name.trim().is_empty() {
                "Human"
            } else {
                req.sender_name.trim()
            },
            req.content,
            mentions,
            visible_to,
            req.reply_to_seq,
            effective_is_realtime,
            None,
            None,
        )?;

        self.emit_room_event(ChatroomEvent::MessagePosted {
            room_id: room_id.to_string(),
            message: msg.clone(),
        });
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: room_id.to_string(),
            room: updated_room,
        });

        self.dispatch_after_message(msg.clone()).await;
        Ok(msg)
    }

    pub async fn handle_internal_manager_add_agent(
        &self,
        bearer_token: Option<&str>,
        req: InternalManagerAddAgentRequest,
    ) -> Result<RoomAgentPublic, (u16, String)> {
        let mgr_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("manager agent {} not found", req.agent_id)))?;

        if !mgr_agent.is_manager()
            || mgr_agent.scope_room_id.as_deref() != Some(req.room_id.as_str())
        {
            return Err((
                403,
                "only room @Manager can call chatroom_add_agent".to_string(),
            ));
        }

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &mgr_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let room = self
            .store
            .get_room(&req.room_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("room {} not found", req.room_id)))?;

        let clean_name = crate::store::validate_standard_agent_name(&req.name)
            .map_err(|e| (400, e.to_string()))?;

        let existing_agents = self
            .store
            .list_room_agents(&req.room_id)
            .map_err(|e| (500, e.to_string()))?;
        if let Some(existing) = existing_agents
            .into_iter()
            .find(|a| a.name.eq_ignore_ascii_case(&clean_name))
        {
            return Ok(self.to_agent_public(existing));
        }

        if let Some(dup) = self
            .store
            .get_agent_by_name_any_room(&clean_name)
            .map_err(|e| (500, e.to_string()))?
        {
            let prefix = crate::store::sanitize_room_name_for_manager(&room.name);
            return Err((
                409,
                format!(
                    "Agent name '{}' already exists globally (another room's agent). @Manager can only create new agents for its own room and cannot view or invite agents from other rooms. Please pick a unique room-prefixed name such as '{}_{}'.",
                    dup.name, prefix, clean_name
                ),
            ));
        }

        let available_models: Vec<String> = self
            .ragents_client
            .list_models()
            .await
            .map(|resp| resp.models.into_iter().map(|m| m.id).collect())
            .unwrap_or_default();
        let mgr_settings = self
            .store
            .get_manager_settings()
            .map_err(|e| (500, e.to_string()))?;

        let model_to_use = req
            .model
            .filter(|m| {
                !m.trim().is_empty()
                    && (available_models.is_empty() || available_models.contains(m))
            })
            .or_else(|| Some(mgr_settings.default_agent_model.clone()));

        let created = self
            .create_agent_in_room(
                &req.room_id,
                CreateAgentRequest {
                    name: clean_name,
                    role_title: req.role_title,
                    avatar: if req.avatar.trim().is_empty() {
                        "🤖".to_string()
                    } else {
                        req.avatar
                    },
                    persona_prompt: req.persona_prompt,
                    model: model_to_use,
                    reasoning_effort: mgr_settings.default_reasoning_effort,
                    reasoning_summary: mgr_settings.default_reasoning_summary,
                    web_search: Some(mgr_settings.default_web_search),
                    prompt_hint: Some(mgr_settings.default_prompt_hint),
                    node_id: None,
                    workspace_path: None,
                    room_lock_secs: None,
                    initial_context_limit: None,
                },
                "manager",
            )
            .await
            .map_err(|e| (400, e.to_string()))?;

        self.emit_flow_status(
            &req.room_id,
            format!(
                "[🎩 管家加人] @Manager 调用 chatroom_add_agent 创建了 @{} ({}, model={})",
                created.name, created.role_title, created.model
            ),
        );

        Ok(self.to_agent_public(created))
    }

    pub async fn handle_internal_manager_remove_agent(
        &self,
        bearer_token: Option<&str>,
        req: InternalManagerRemoveAgentRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let mgr_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("manager agent {} not found", req.agent_id)))?;

        if !mgr_agent.is_manager()
            || mgr_agent.scope_room_id.as_deref() != Some(req.room_id.as_str())
        {
            return Err((
                403,
                "only room @Manager can call chatroom_remove_agent".to_string(),
            ));
        }

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &mgr_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let target_clean = req.target_name.trim().trim_start_matches('@');
        let existing_agents = self
            .store
            .list_room_agents(&req.room_id)
            .map_err(|e| (500, e.to_string()))?;
        let target = existing_agents
            .into_iter()
            .find(|a| a.name.eq_ignore_ascii_case(target_clean) || a.agent_id == target_clean)
            .ok_or_else(|| {
                (
                    404,
                    format!("agent '{}' not found in room", req.target_name),
                )
            })?;

        self.remove_agent_from_room(&req.room_id, &target.agent_id)
            .await
            .map_err(|e| (400, e.to_string()))?;

        self.emit_flow_status(
            &req.room_id,
            format!(
                "[🎩 管家移人] @Manager 调用 chatroom_remove_agent 移除了 @{} ({})",
                target.name, target.role_title
            ),
        );

        Ok(serde_json::json!({
            "ok": true,
            "removed_agent_id": target.agent_id,
            "removed_name": target.name,
        }))
    }

    pub async fn handle_internal_manager_room_info(
        &self,
        bearer_token: Option<&str>,
        req: InternalManagerRoomInfoRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let mgr_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("manager agent {} not found", req.agent_id)))?;

        if !mgr_agent.is_manager()
            || mgr_agent.scope_room_id.as_deref() != Some(req.room_id.as_str())
        {
            return Err((
                403,
                "only room @Manager can call chatroom_room_info".to_string(),
            ));
        }

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &mgr_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let room = self
            .store
            .get_room(&req.room_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("room {} not found", req.room_id)))?;
        let agents = self
            .store
            .list_room_agents(&req.room_id)
            .map_err(|e| (500, e.to_string()))?;
        let mut schedules = Vec::new();
        for a in &agents {
            if let Ok(list) = self.store.list_agent_schedules(&a.agent_id) {
                for s in list {
                    if s.room_id == req.room_id {
                        schedules.push(s);
                    }
                }
            }
        }
        let pending_pool = self.build_room_pending_pool(&req.room_id);
        let mgr_settings = self
            .store
            .get_manager_settings()
            .map_err(|e| (500, e.to_string()))?;
        let available_models: Vec<String> = self
            .ragents_client
            .list_models()
            .await
            .map(|resp| resp.models.into_iter().map(|m| m.id).collect())
            .unwrap_or_default();
        let cluster_nodes: Vec<serde_json::Value> = self
            .ragents_client
            .list_nodes()
            .await
            .map(|nodes| {
                nodes
                    .into_iter()
                    .map(|n| {
                        let status = n.status;
                        serde_json::json!({
                            "node_id": n.metadata.id,
                            "phase": format!("{:?}", status.phase),
                            "hostname": status.hostname,
                            "os": status.os,
                            "arch": status.arch,
                            "default_model": status.default_model,
                            "supported_models": status.supported_models,
                            "allowed_workspace_dirs": status.allowed_workspace_dirs,
                            "installed_extensions": status.installed_extensions,
                            "active_runners": status.active_runners,
                            "max_concurrent_runners": status.max_concurrent_runners,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let agent_name_map: std::collections::HashMap<&str, &str> = agents
            .iter()
            .map(|a| (a.agent_id.as_str(), a.name.as_str()))
            .collect();
        let now = Utc::now();

        let agents_json: Vec<serde_json::Value> = agents
            .iter()
            .enumerate()
            .map(|(idx, a)| {
                let is_active_here = a.active_room_id.as_deref() == Some(room.room_id.as_str());
                let is_free = !self.is_agent_locked_at(a, now);
                let has_active_work = self.agent_has_active_work(a);
                let running_bg_count = self.agent_running_background_process_count(&a.agent_id);
                let room_locked_until = if has_active_work {
                    None
                } else {
                    a.room_locked_until
                };
                let active_room_name = a.active_room_id.as_deref().and_then(|rid| {
                    if rid == room.room_id {
                        Some(room.name.clone())
                    } else {
                        self.store.get_room(rid).ok().flatten().map(|r| r.name)
                    }
                });
                serde_json::json!({
                    "index": idx,
                    "is_default_lead": idx == 0,
                    "agent_id": a.agent_id,
                    "name": a.name,
                    "role_title": a.role_title,
                    "avatar": a.avatar,
                    "model": a.model,
                    "reasoning_effort": a.reasoning_effort,
                    "reasoning_summary": a.reasoning_summary,
                    "web_search": a.web_search,
                    "prompt_hint": a.prompt_hint,
                    "runtime_state": a.runtime_state.as_str(),
                    "is_active_here": is_active_here,
                    "active_room_id": a.active_room_id,
                    "active_room_name": active_room_name,
                    "is_free": is_free,
                    "room_locked_until": room_locked_until,
                    "running_background_process_count": running_bg_count,
                    "active_session_id": a.active_session_id.as_str(),
                    "active_activation_id": a.active_activation_id.as_ref().map(|x| x.as_str()),
                    "last_delivered_seq": a.last_delivered_seq,
                    "persona_prompt": a.persona_prompt,
                    "created_by": a.created_by,
                    "created_at": a.created_at,
                })
            })
            .collect();

        let schedules_json: Vec<serde_json::Value> = schedules
            .into_iter()
            .map(|s| {
                serde_json::json!({
                    "schedule_id": s.schedule_id,
                    "agent_id": s.agent_id,
                    "agent_name": agent_name_map.get(s.agent_id.as_str()).copied().unwrap_or(""),
                    "title": s.title,
                    "schedule_summary": s.schedule_summary,
                    "delivery_mode": s.delivery_mode,
                    "enabled": s.enabled,
                    "run_count": s.run_count,
                    "next_run_at": s.next_run_at,
                    "last_status": s.last_status,
                })
            })
            .collect();

        Ok(serde_json::json!({
            "room": {
                "room_id": room.room_id,
                "name": room.name,
                "suggested_agent_prefix": format!("{}_", crate::store::sanitize_room_name_for_manager(&room.name)),
                "description": room.description,
                "node_id": room.node_id,
                "workspace_path": room.workspace_path,
                "room_tmp_dir": room_tmp_dir,
                "last_msg_seq": room.last_msg_seq,
                "peek_enabled": room.peek_enabled,
                "peek_idle_mode": room.peek_idle_mode,
                "peek_idle_secs": room.peek_idle_secs,
                "peek_msg_interval": room.peek_msg_interval,
                "interject_enabled": room.interject_enabled,
                "mute_probability": room.mute_probability,
                "max_agent_relay_depth": room.max_agent_relay_depth,
                "consecutive_agent_msgs": room.consecutive_agent_msgs,
                "created_at": room.created_at,
                "updated_at": room.updated_at,
            },
            "room_prompts": format_room_prompts_response(&room),
            "manager_agent": {
                "agent_id": mgr_agent.agent_id,
                "name": "Manager",
                "stored_name": mgr_agent.name,
                "role_title": mgr_agent.role_title,
                "model": mgr_agent.model,
                "reasoning_effort": mgr_agent.reasoning_effort,
                "reasoning_summary": mgr_agent.reasoning_summary,
                "web_search": mgr_agent.web_search,
                "runtime_state": mgr_agent.runtime_state.as_str(),
                "last_delivered_seq": mgr_agent.last_delivered_seq,
                "active_session_id": mgr_agent.active_session_id.as_str(),
            },
            "agents": agents_json,
            "schedules": schedules_json,
            "pending_pool": {
                "total_undelivered_messages": pending_pool.total_undelivered_messages,
                "per_agent": pending_pool.per_agent,
            },
            "cluster_nodes": cluster_nodes,
            "available_models": available_models,
            "default_agent_model": mgr_settings.default_agent_model,
        }))
    }

    pub async fn handle_internal_agent_speak(
        &self,
        bearer_token: Option<&str>,
        req: InternalAgentSpeakRequest,
    ) -> Result<RoomMessage, (u16, String)> {
        let base_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &base_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let active_room_id = if base_agent.is_manager() {
            base_agent.scope_room_id.clone()
        } else {
            base_agent.active_room_id.clone()
        }
        .ok_or_else(|| (403, "agent has no active room".to_string()))?;

        if !req.room_id.trim().is_empty() && req.room_id != active_room_id {
            return Err((
                403,
                format!(
                    "agent is currently active in room '{active_room_id}', not '{}'; call chatroom_enter_room first if you want to switch rooms",
                    req.room_id
                ),
            ));
        }

        let agent = self
            .store
            .get_agent_in_room(&active_room_id, &base_agent.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(base_agent);

        let is_manager = agent.is_manager();
        let sender_kind = if is_manager {
            SenderKind::Manager
        } else {
            SenderKind::Agent
        };

        let agents = self
            .store
            .list_room_agents(&active_room_id)
            .map_err(|e| (500, e.to_string()))?;
        let mgr_name = self
            .store
            .get_room_manager_agent(&active_room_id)
            .ok()
            .flatten()
            .map(|m| m.name);
        let mut mentions = resolve_explicit_mentions(
            &req.mentions,
            &agents,
            Some(&agent.display_name()),
            mgr_name.as_deref(),
        );
        // Enforce Lead-Agent handoff discipline for @Manager: never wake multiple newly recruited agents simultaneously
        if is_manager && mentions.len() > 1 {
            if let Some(lead) = agents.first() {
                mentions = vec![lead.name.clone()];
            }
        }
        let mut visible_to =
            resolve_explicit_mentions(&req.visible_to, &agents, None, mgr_name.as_deref());
        // If `visible_to` is specified, ensure any explicitly @mentioned target can also see the message
        if !visible_to.is_empty() {
            for m in &mentions {
                if !visible_to.iter().any(|v| v.eq_ignore_ascii_case(m)) {
                    visible_to.push(m.clone());
                }
            }
        }
        let cleaned_content = strip_leading_redundant_mentions(&req.content, &mentions);
        let has_agent_mention = mentions.iter().any(|m| !m.eq_ignore_ascii_case("Human"));
        let effective_is_realtime = req.delivery_mode.unwrap_or_default()
            == ScheduleDeliveryMode::Realtime
            && has_agent_mention;

        // Mark that this agent has spoken in its current turn (and is not a silent peek)
        {
            let mut dm_guard = self
                .direct_mentions
                .lock()
                .expect("direct_mentions mutex poisoned");
            if let Some(st) = dm_guard.get_mut(&agent.agent_id) {
                st.spoke = true;
            }
        }
        self.upgrade_activation_lock_to_real_task(&agent.agent_id);

        if !is_manager {
            let lock_secs = self.effective_lock_timeout_secs(&agent);
            if lock_secs > 0 {
                let _ =
                    self.store
                        .refresh_agent_room_lock(&agent.agent_id, &active_room_id, lock_secs);
                self.known_locked_agents
                    .lock()
                    .expect("known_locked_agents mutex poisoned")
                    .insert(agent.agent_id.clone());
            }
        }

        // Interrupt any ongoing sequential peek queue for this room because a new message just arrived!
        let room_mode = self
            .store
            .get_room(&active_room_id)
            .ok()
            .flatten()
            .map(|r| r.peek_idle_mode)
            .unwrap_or_default();
        {
            let mut peek_guard = self
                .room_peek_states
                .lock()
                .expect("room_peek_states mutex poisoned");
            if let Some(st) = peek_guard.get_mut(&active_room_id) {
                st.eligible_queue.clear();
                st.muted_queue.clear();
                let active_is_speaker =
                    st.active_peeking_agent_id.as_deref() == Some(agent.agent_id.as_str());
                if room_mode == PeekIdleMode::Global || active_is_speaker {
                    st.active_peeking_agent_id = None;
                }
                st.timer_generation += 1;
            }
        }

        let (msg, updated_room) = self
            .store
            .append_message(
                &active_room_id,
                sender_kind,
                &agent.agent_id,
                &agent.name,
                cleaned_content,
                mentions,
                visible_to,
                req.reply_to_seq,
                effective_is_realtime,
                Some(agent.active_session_id.clone()),
                agent.active_activation_id.clone(),
            )
            .map_err(|e| (500, e.to_string()))?;

        self.emit_room_event(ChatroomEvent::MessagePosted {
            room_id: active_room_id.clone(),
            message: msg.clone(),
        });
        self.emit_room_event(ChatroomEvent::RoomUpdated {
            room_id: active_room_id.clone(),
            room: updated_room,
        });
        if let Ok(Some(updated_sender)) = self
            .store
            .get_agent_in_room(&active_room_id, &agent.agent_id)
        {
            self.emit_agent_updated_everywhere(&updated_sender);
        }

        let coord = self.clone();
        let msg_clone = msg.clone();
        tokio::spawn(async move {
            coord.dispatch_after_message(msg_clone).await;
        });

        Ok(msg)
    }

    pub async fn handle_internal_enter_room(
        &self,
        bearer_token: Option<&str>,
        req: InternalEnterRoomRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }
        if agent.is_manager() {
            return Err((
                403,
                "Room @Manager is permanently bound to its room and cannot switch rooms"
                    .to_string(),
            ));
        }

        let query_room = req.room.trim();
        if query_room.is_empty() {
            return Err((
                400,
                "missing target `room` (room_id or exact room name)".to_string(),
            ));
        }
        let memberships = self
            .store
            .list_agent_memberships(&agent.agent_id)
            .map_err(|e| (500, e.to_string()))?;
        let mut target_room: Option<Room> = None;
        for (_, r) in memberships {
            if r.room_id == query_room || r.name.eq_ignore_ascii_case(query_room) {
                target_room = Some(r);
                break;
            }
        }
        let target_room = target_room.ok_or_else(|| {
            (
                403,
                format!(
                    "Access denied: room '{query_room}' is not in @{}'s joined rooms (room_memberships). You may only enter rooms you have already joined.",
                    agent.name
                ),
            )
        })?;

        if agent.active_room_id.as_deref() == Some(target_room.room_id.as_str()) {
            let lock_secs = self.effective_lock_timeout_secs(&agent);
            if lock_secs > 0 {
                if let Ok(locked) =
                    self.store
                        .lock_agent_to_room(&agent.agent_id, &target_room.room_id, lock_secs)
                {
                    self.known_locked_agents
                        .lock()
                        .expect("known_locked_agents mutex poisoned")
                        .insert(agent.agent_id.clone());
                    self.emit_agent_updated_everywhere(&locked);
                }
            }
            return Ok(serde_json::json!({
                "ok": true,
                "already_active": true,
                "room_id": target_room.room_id,
                "room_name": target_room.name,
            }));
        }

        self.store
            .set_agent_pending_handoff(&agent.agent_id, Some(&target_room.room_id))
            .map_err(|e| (500, e.to_string()))?;
        self.upgrade_activation_lock_to_real_task(&agent.agent_id);

        let reason_note = req
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("agent requested switch");
        if let Some(ref cur_rid) = agent.active_room_id {
            self.emit_flow_status(
                cur_rid,
                format!(
                    "[🚪 请求切房] @{} 调用 chatroom_enter_room 准备前往「{}」({reason_note})",
                    agent.name, target_room.name
                ),
            );
        }
        self.emit_flow_status(
            &target_room.room_id,
            format!(
                "[🚪 准备迁入] @{} 请求切入本房间 ({reason_note})，当前回合结束后立即迁移会话",
                agent.name
            ),
        );

        Ok(serde_json::json!({
            "ok": true,
            "scheduled_switch": true,
            "target_room_id": target_room.room_id,
            "target_room_name": target_room.name,
            "message": format!(
                "Room switch to \"{}\" ({}) scheduled. Finish your current turn cleanly now (do NOT send empty @Manager messages); once this turn finishes, your session will switch to \"{}\" with full inherited context and deliver its recent/unread messages.",
                target_room.name, target_room.room_id, target_room.name
            ),
        }))
    }

    pub async fn handle_internal_search_messages(
        &self,
        bearer_token: Option<&str>,
        req: InternalSearchMessagesRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let base_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &base_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let active_room_id = if base_agent.is_manager() {
            base_agent.scope_room_id.clone()
        } else {
            base_agent.active_room_id.clone()
        }
        .ok_or_else(|| (403, "agent has no active room".to_string()))?;

        let agent = self
            .store
            .get_agent_in_room(&active_room_id, &base_agent.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(base_agent);

        let since_ts = match req
            .start_time
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => Some(parse_flexible_datetime(raw, false).map_err(|e| (400, e))?),
            None => None,
        };
        let until_ts = match req
            .end_time
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => Some(parse_flexible_datetime(raw, true).map_err(|e| (400, e))?),
            None => None,
        };

        let result = self
            .store
            .search_room_messages_for_agent(
                &active_room_id,
                &agent,
                req.query.as_deref(),
                req.sender_name.as_deref(),
                since_ts,
                until_ts,
                req.page.unwrap_or(1),
                req.page_size.unwrap_or(20),
                req.sort.as_deref(),
            )
            .map_err(|e| (500, e.to_string()))?;

        if let Ok(marked) =
            self.store
                .record_pending_human_reads(&active_room_id, &result.results, &agent)
        {
            if marked > 0 {
                if let Ok(Some(room)) = self.store.get_room(&active_room_id) {
                    self.emit_room_event(ChatroomEvent::RoomUpdated {
                        room_id: active_room_id.clone(),
                        room,
                    });
                }
            }
        }

        Ok(serde_json::json!({
            "ok": true,
            "room_id": active_room_id,
            "result": result,
        }))
    }

    pub async fn handle_internal_room_context(
        &self,
        bearer_token: Option<&str>,
        req: InternalRoomContextRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let base_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &base_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let active_room_id = if base_agent.is_manager() {
            base_agent.scope_room_id.clone()
        } else {
            base_agent.active_room_id.clone()
        }
        .ok_or_else(|| (403, "agent has no active room".to_string()))?;

        let agent = self
            .store
            .get_agent_in_room(&active_room_id, &base_agent.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(base_agent);

        let result = self
            .store
            .get_room_context_slice_for_agent(
                &active_room_id,
                &agent,
                req.before_seq,
                req.end_seq,
                req.start_seq,
                req.limit.unwrap_or(20),
            )
            .map_err(|e| (500, e.to_string()))?;

        if let Ok(marked) =
            self.store
                .record_pending_human_reads(&active_room_id, &result.messages, &agent)
        {
            if marked > 0 {
                if let Ok(Some(room)) = self.store.get_room(&active_room_id) {
                    self.emit_room_event(ChatroomEvent::RoomUpdated {
                        room_id: active_room_id.clone(),
                        room,
                    });
                }
            }
        }

        Ok(serde_json::json!({
            "ok": true,
            "room_id": result.room_id,
            "room_name": result.room_name,
            "room_last_seq": result.room_last_seq,
            "messages": result.messages,
            "has_earlier": result.has_earlier,
            "has_later": result.has_later,
            "returned_first_seq": result.returned_first_seq,
            "returned_last_seq": result.returned_last_seq,
        }))
    }

    pub async fn handle_internal_agent_schedule(
        &self,
        bearer_token: Option<&str>,
        req: InternalAgentScheduleRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let base_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &base_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let active_room_id = if base_agent.is_manager() {
            base_agent.scope_room_id.clone()
        } else {
            base_agent.active_room_id.clone()
        }
        .ok_or_else(|| (403, "agent has no active room".to_string()))?;

        if !req.room_id.trim().is_empty() && req.room_id != active_room_id {
            return Err((
                403,
                "agent is currently active in a different room".to_string(),
            ));
        }

        let agent = self
            .store
            .get_agent_in_room(&active_room_id, &base_agent.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(base_agent);

        let action = req.action.trim().to_ascii_lowercase();
        let now = Utc::now();
        let now_ms = now.timestamp_millis();

        match action.as_str() {
            "list" => {
                let schedules = self
                    .store
                    .list_agent_schedules(&agent.agent_id)
                    .map_err(|e| (500, e.to_string()))?;
                Ok(serde_json::json!({
                    "ok": true,
                    "action": "list",
                    "schedules": schedules,
                }))
            }
            "create" => {
                let existing = self
                    .store
                    .list_agent_schedules(&agent.agent_id)
                    .map_err(|e| (500, e.to_string()))?;
                if existing.len() >= MAX_SCHEDULES_PER_AGENT {
                    return Err((
                        400,
                        format!(
                            "maximum number of schedules per agent ({MAX_SCHEDULES_PER_AGENT}) reached; please delete or update an existing schedule"
                        ),
                    ));
                }
                let title = req
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (400, "missing `title` for schedule".to_string()))?
                    .to_string();
                let task_prompt = req
                    .task_prompt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (400, "missing `task_prompt` for schedule".to_string()))?
                    .to_string();
                let (spec, max_runs) =
                    parse_schedule_spec_from_request(&req, now_ms).map_err(|e| (400, e))?;
                let next_ms = compute_next_run_at_ms(&spec, now_ms, 0, max_runs)
                    .map_err(|e| (400, e))?;
                let summary = format_schedule_summary(&spec);
                let delivery_mode = req.delivery_mode.unwrap_or_default();
                let schedule = AgentSchedule {
                    schedule_id: format!("sched_{}", Uuid::now_v7().simple()),
                    room_id: agent.room_id.clone(),
                    agent_id: agent.agent_id.clone(),
                    title: title.clone(),
                    task_prompt,
                    spec,
                    schedule_summary: summary.clone(),
                    delivery_mode,
                    enabled: true,
                    max_runs,
                    run_count: 0,
                    last_run_at: None,
                    next_run_at: next_ms.and_then(chrono::DateTime::from_timestamp_millis),
                    last_status: None,
                    created_at: now,
                    updated_at: now,
                };
                let created = self
                    .store
                    .insert_agent_schedule(schedule)
                    .map_err(|e| (500, e.to_string()))?;
                self.broadcast_agent_schedules_updated(&agent.room_id, &agent.agent_id);
                self.emit_flow_status(
                    &agent.room_id,
                    format!(
                        "[⏰ 定时任务创建] @{} 创建了定时任务「{}」({}, 投递方式: {})",
                        agent.name,
                        title,
                        summary,
                        if delivery_mode == ScheduleDeliveryMode::Realtime {
                            "实时插队"
                        } else {
                            "阻塞排队"
                        }
                    ),
                );
                Ok(serde_json::json!({
                    "ok": true,
                    "action": "create",
                    "schedule": created,
                }))
            }
            "pause" | "resume" | "update" => {
                let schedule_id = req
                    .schedule_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (400, format!("missing `schedule_id` for action='{action}'")))?;
                let mut sched = self
                    .store
                    .get_agent_schedule(schedule_id)
                    .map_err(|e| (500, e.to_string()))?
                    .ok_or_else(|| (404, format!("schedule '{schedule_id}' not found")))?;
                if sched.agent_id != agent.agent_id {
                    return Err((403, "schedule belongs to another agent".to_string()));
                }

                if action == "pause" {
                    sched.enabled = false;
                } else if action == "resume" {
                    sched.enabled = true;
                } else {
                    if let Some(ref t) = req.title {
                        if !t.trim().is_empty() {
                            sched.title = t.trim().to_string();
                        }
                    }
                    if let Some(ref p) = req.task_prompt {
                        if !p.trim().is_empty() {
                            sched.task_prompt = p.trim().to_string();
                        }
                    }
                    if let Some(dm) = req.delivery_mode {
                        sched.delivery_mode = dm;
                    }
                    if req.kind.is_some() {
                        let (new_spec, new_max) =
                            parse_schedule_spec_from_request(&req, now_ms).map_err(|e| (400, e))?;
                        sched.spec = new_spec;
                        sched.schedule_summary = format_schedule_summary(&sched.spec);
                        sched.max_runs = new_max;
                        if matches!(sched.spec, AgentScheduleSpec::Once { .. }) {
                            sched.run_count = 0;
                            sched.enabled = true;
                        }
                    } else if req.max_runs.is_some() {
                        sched.max_runs = req.max_runs;
                    }
                }

                if sched.enabled {
                    let next_ms = compute_next_run_at_ms(
                        &sched.spec,
                        now_ms,
                        sched.run_count,
                        sched.max_runs,
                    )
                    .map_err(|e| (400, e))?;
                    sched.next_run_at = next_ms.and_then(chrono::DateTime::from_timestamp_millis);
                    if sched.next_run_at.is_none() {
                        sched.enabled = false;
                    }
                }
                sched.updated_at = now;
                let updated = self
                    .store
                    .update_agent_schedule(&sched)
                    .map_err(|e| (500, e.to_string()))?;
                self.broadcast_agent_schedules_updated(&agent.room_id, &agent.agent_id);
                self.emit_flow_status(
                    &agent.room_id,
                    format!(
                        "[⏰ 定时任务更新] @{} {}了定时任务「{}」({})",
                        agent.name,
                        if action == "pause" {
                            "暂停"
                        } else if action == "resume" {
                            "恢复"
                        } else {
                            "修改"
                        },
                        updated.title,
                        updated.schedule_summary
                    ),
                );
                Ok(serde_json::json!({
                    "ok": true,
                    "action": action,
                    "schedule": updated,
                }))
            }
            "delete" => {
                let schedule_id = req
                    .schedule_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| (400, "missing `schedule_id` for action='delete'".to_string()))?;
                let deleted = self
                    .store
                    .delete_agent_schedule(schedule_id, &agent.agent_id)
                    .map_err(|e| (500, e.to_string()))?
                    .ok_or_else(|| (404, format!("schedule '{schedule_id}' not found")))?;
                self.broadcast_agent_schedules_updated(&agent.room_id, &agent.agent_id);
                self.emit_flow_status(
                    &agent.room_id,
                    format!(
                        "[⏰ 定时任务删除] @{} 删除了定时任务「{}」",
                        agent.name, deleted.title
                    ),
                );
                Ok(serde_json::json!({
                    "ok": true,
                    "action": "delete",
                    "deleted_schedule_id": deleted.schedule_id,
                }))
            }
            other => Err((
                400,
                format!(
                    "unsupported action '{other}' (expected 'create', 'list', 'update', 'pause', 'resume', or 'delete')"
                ),
            )),
        }
    }

    pub async fn sync_room_prompts_to_sessions(
        &self,
        room_id: &str,
        room_prompts: &[String],
    ) -> anyhow::Result<()> {
        let mut session_ids = Vec::new();
        for ag in self.store.list_room_agents(room_id)? {
            if ag.active_room_id.as_deref() == Some(room_id)
                && !session_ids.contains(&ag.active_session_id)
            {
                session_ids.push(ag.active_session_id);
            }
        }
        if let Ok(Some(mgr)) = self.store.get_room_manager_agent(room_id) {
            if !session_ids.contains(&mgr.active_session_id) {
                session_ids.push(mgr.active_session_id);
            }
        }
        if session_ids.is_empty() {
            return Ok(());
        }

        let room_prompt_url = format!(
            "{}/api/v1/internal/room-prompt",
            self.callback_base_url.trim_end_matches('/')
        );
        let prompts_val = serde_json::json!(room_prompts);
        let futs = session_ids.into_iter().map(|sid| {
            let client = self.ragents_client.clone();
            let prompts_val = prompts_val.clone();
            let room_prompt_url = room_prompt_url.clone();
            async move {
                let Some(sess) = client.get_session(&sid).await? else {
                    return Ok::<(), anyhow::Error>(());
                };
                let chatroom_id = Self::chatroom_extension_id();
                let mut exts = sess.spec.extensions.clone();
                let mut changed = false;
                for ext in &mut exts {
                    if ext.id == chatroom_id {
                        let cfg_obj = ext
                            .config_patch
                            .get_or_insert_with(|| serde_json::json!({}));
                        if let Some(obj) = cfg_obj.as_object_mut() {
                            if obj.get("room_prompts") != Some(&prompts_val) {
                                obj.insert("room_prompts".to_string(), prompts_val.clone());
                                changed = true;
                            }
                            if obj.get("chatroom_room_prompt_url").and_then(|v| v.as_str())
                                != Some(room_prompt_url.as_str())
                            {
                                obj.insert(
                                    "chatroom_room_prompt_url".to_string(),
                                    serde_json::json!(room_prompt_url.clone()),
                                );
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    client
                        .patch_session(
                            &sid,
                            PatchSessionSpecRequest {
                                extensions: Some(exts),
                                ..Default::default()
                            },
                        )
                        .await?;
                }
                Ok(())
            }
        });

        for res in futures::future::join_all(futs).await {
            res?;
        }
        Ok(())
    }

    pub async fn mutate_room_prompts_by_user(
        &self,
        room_id: &str,
        req: RoomPromptMutationRequest,
        actor: &str,
    ) -> Result<Room, (u16, String)> {
        let action_for_log = req.action.clone();
        let index_for_log = req.index;
        let (updated, changed) = self
            .store
            .mutate_room_prompts(room_id, &req, actor)
            .map_err(|e| match e {
                crate::store::ChatStoreError::NotFound(m) => (404, m),
                crate::store::ChatStoreError::Conflict(m) => (409, m),
                crate::store::ChatStoreError::InvalidInput(m) => (400, m),
                other => (500, other.to_string()),
            })?;

        if changed {
            self.sync_room_prompts_to_sessions(room_id, &updated.room_prompts)
                .await
                .map_err(|e| (502, format!("同步房间公共 Prompt 到 Agent 会话失败: {e}")))?;

            self.emit_room_event(ChatroomEvent::RoomUpdated {
                room_id: room_id.to_string(),
                room: updated.clone(),
            });
            self.emit_flow_status(
                room_id,
                format!(
                    "[📌 公共 Prompt] {} {} (v{}, 公告 {} 条)",
                    actor,
                    describe_room_prompt_action(&action_for_log, index_for_log),
                    updated.room_prompts_version,
                    updated.room_prompts.len().saturating_sub(1)
                ),
            );
        }

        Ok(updated)
    }

    pub async fn handle_internal_room_prompt(
        &self,
        bearer_token: Option<&str>,
        req: InternalRoomPromptRequest,
    ) -> Result<serde_json::Value, (u16, String)> {
        let base_agent = self
            .store
            .get_agent(&req.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .ok_or_else(|| (404, format!("agent {} not found", req.agent_id)))?;

        let provided = bearer_token.unwrap_or("");
        if !constant_time_eq(provided, &base_agent.agent_secret_token) {
            return Err((401, "invalid agent_secret_token".to_string()));
        }

        let active_room_id = if base_agent.is_manager() {
            base_agent.scope_room_id.clone()
        } else {
            base_agent.active_room_id.clone()
        }
        .ok_or_else(|| (403, "agent has no active room".to_string()))?;

        if !req.room_id.trim().is_empty() && req.room_id != active_room_id {
            return Err((
                403,
                "agent is currently active in a different room".to_string(),
            ));
        }

        let agent = self
            .store
            .get_agent_in_room(&active_room_id, &base_agent.agent_id)
            .map_err(|e| (500, e.to_string()))?
            .unwrap_or(base_agent);

        let action = req.action.trim().to_ascii_lowercase();
        if action == "list" || action == "get" {
            let room = self
                .store
                .get_room(&active_room_id)
                .map_err(|e| (500, e.to_string()))?
                .ok_or_else(|| (404, format!("room {active_room_id} not found")))?;
            return Ok(format_room_prompts_response(&room));
        }

        let is_manager = agent.is_manager();
        let agents = self
            .store
            .list_room_agents(&active_room_id)
            .map_err(|e| (500, e.to_string()))?;
        let lead_agent = agents.first();
        let is_lead = !is_manager
            && lead_agent
                .map(|a| a.agent_id == agent.agent_id)
                .unwrap_or(false);

        match action.as_str() {
            "set_members" => {
                if !is_manager {
                    return Err((
                        403,
                        "Permission denied: only @Manager can call chatroom_room_prompt(action='set_members') to update [0] member roster info. Ask @Manager if team info needs updating.".to_string(),
                    ));
                }
            }
            "add" | "update" | "remove" | "clear_announcements" => {
                if !is_manager && !is_lead {
                    let lead_hint = lead_agent
                        .map(|a| format!("@{}", a.name))
                        .unwrap_or_else(|| "Default Room Lead".to_string());
                    return Err((
                        403,
                        format!(
                            "Permission denied: only @Manager or the Default Room Lead ({lead_hint}) can modify room announcements. Please ask them to update announcements."
                        ),
                    ));
                }
            }
            other => {
                return Err((
                    400,
                    format!(
                        "unsupported action '{other}' (expected 'list', 'set_members', 'add', 'update', 'remove', or 'clear_announcements')"
                    ),
                ));
            }
        }

        let mutation = RoomPromptMutationRequest {
            action: action.clone(),
            content: req.content,
            index: req.index,
            room_prompts: None,
            expected_version: req.expected_version,
        };
        let actor = format!("@{}", agent.display_name());
        let (updated, changed) = self
            .store
            .mutate_room_prompts(&active_room_id, &mutation, &actor)
            .map_err(|e| match e {
                crate::store::ChatStoreError::NotFound(m) => (404, m),
                crate::store::ChatStoreError::Conflict(m) => (409, m),
                crate::store::ChatStoreError::InvalidInput(m) => (400, m),
                other => (500, other.to_string()),
            })?;

        if changed {
            self.sync_room_prompts_to_sessions(&active_room_id, &updated.room_prompts)
                .await
                .map_err(|e| {
                    (
                        502,
                        format!("failed to propagate updated room_prompts to agent sessions: {e}"),
                    )
                })?;

            self.emit_room_event(ChatroomEvent::RoomUpdated {
                room_id: active_room_id.clone(),
                room: updated.clone(),
            });
            self.emit_flow_status(
                &active_room_id,
                format!(
                    "[📌 公共 Prompt] {} {} (v{}, 公告 {} 条)",
                    actor,
                    describe_room_prompt_action(&action, req.index),
                    updated.room_prompts_version,
                    updated.room_prompts.len().saturating_sub(1)
                ),
            );
        }

        Ok(format_room_prompts_response(&updated))
    }

    pub fn broadcast_agent_schedules_updated(&self, room_id: &str, agent_id: &str) {
        if let Ok(schedules) = self.store.list_agent_schedules(agent_id) {
            self.emit_room_event(ChatroomEvent::AgentSchedulesUpdated {
                room_id: room_id.to_string(),
                agent_id: agent_id.to_string(),
                schedules,
            });
        }
        if let Ok(Some(agent)) = self.store.get_agent(agent_id) {
            self.emit_agent_updated_everywhere(&agent);
        }
    }

    pub fn patch_agent_schedule_by_user(
        &self,
        agent_id: &str,
        schedule_id: &str,
        patch: PatchAgentScheduleRequest,
    ) -> anyhow::Result<AgentSchedule> {
        let mut sched = self
            .store
            .get_agent_schedule(schedule_id)?
            .ok_or_else(|| anyhow::anyhow!("schedule not found"))?;
        if sched.agent_id != agent_id {
            anyhow::bail!("schedule does not belong to target agent");
        }
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        if let Some(en) = patch.enabled {
            sched.enabled = en;
            if en && matches!(sched.spec, AgentScheduleSpec::Once { .. }) && sched.run_count > 0 {
                // Re-enabling a completed one-shot schedule runs it in 10 seconds
                sched.run_count = 0;
                sched.spec = AgentScheduleSpec::Once {
                    run_at_ms: now_ms + 10_000,
                };
            }
        }
        if let Some(t) = patch.title {
            if !t.trim().is_empty() {
                sched.title = t.trim().to_string();
            }
        }
        if let Some(p) = patch.task_prompt {
            if !p.trim().is_empty() {
                sched.task_prompt = p.trim().to_string();
            }
        }
        if let Some(dm) = patch.delivery_mode {
            sched.delivery_mode = dm;
        }
        if sched.enabled {
            let next_ms =
                compute_next_run_at_ms(&sched.spec, now_ms, sched.run_count, sched.max_runs)
                    .map_err(|e| anyhow::anyhow!(e))?;
            sched.next_run_at = next_ms.and_then(chrono::DateTime::from_timestamp_millis);
        }
        sched.updated_at = now;
        let updated = self.store.update_agent_schedule(&sched)?;
        self.broadcast_agent_schedules_updated(&sched.room_id, &sched.agent_id);
        Ok(updated)
    }

    pub fn delete_agent_schedule_by_user(
        &self,
        agent_id: &str,
        schedule_id: &str,
    ) -> anyhow::Result<Vec<AgentSchedule>> {
        let deleted = self
            .store
            .delete_agent_schedule(schedule_id, agent_id)?
            .ok_or_else(|| anyhow::anyhow!("schedule not found"))?;
        self.broadcast_agent_schedules_updated(&deleted.room_id, &deleted.agent_id);
        Ok(self.store.list_agent_schedules(agent_id)?)
    }

    pub async fn poll_due_agent_schedules(&self) {
        let now_ms = Utc::now().timestamp_millis();
        let Ok(due_list) = self.store.list_due_agent_schedules(now_ms) else {
            return;
        };
        for sched in due_list {
            let _ = self
                .trigger_agent_schedule(&sched.agent_id, &sched.schedule_id, false)
                .await;
        }
    }

    pub async fn trigger_agent_schedule(
        &self,
        agent_id: &str,
        schedule_id: &str,
        manual: bool,
    ) -> anyhow::Result<AgentSchedule> {
        let mut sched = self
            .store
            .get_agent_schedule(schedule_id)?
            .ok_or_else(|| anyhow::anyhow!("schedule not found"))?;
        if sched.agent_id != agent_id {
            anyhow::bail!("schedule does not belong to target agent");
        }
        let mut agent = self
            .store
            .get_agent_in_room(&sched.room_id, agent_id)?
            .or_else(|| self.store.get_agent(agent_id).ok().flatten())
            .ok_or_else(|| anyhow::anyhow!("agent not found"))?;
        let room = self
            .store
            .get_room(&sched.room_id)?
            .ok_or_else(|| anyhow::anyhow!("room {} not found", sched.room_id))?;

        let now = Utc::now();
        let now_ms = now.timestamp_millis();

        if !agent.is_manager() && agent.active_room_id.as_deref() != Some(room.room_id.as_str()) {
            if self.is_agent_locked_at(&agent, now) {
                if manual {
                    anyhow::bail!(
                        "Agent @{} 当前锁定于其他房间或仍有任务/后台进程运行中，请先等待完成或解除锁定后再手动跨房间执行此定时任务",
                        agent.name
                    );
                }
                return Ok(sched);
            }
            if self.agent_has_active_work(&agent) {
                return Ok(sched);
            }
            agent = self
                .switch_agent_to_room(&agent.agent_id, &room.room_id, "scheduled_task", false)
                .await?;
        }

        let is_busy = agent.has_active_activation();

        if is_busy && !manual && sched.delivery_mode == ScheduleDeliveryMode::Pending {
            if let Ok(queues) = self
                .ragents_client
                .list_session_queues(&agent.active_session_id)
                .await
            {
                let already_queued = queues.pending.iter().any(|m| {
                    m.metadata.get("schedule_id").map(String::as_str)
                        == Some(sched.schedule_id.as_str())
                });
                if already_queued {
                    let next_ms = compute_next_run_at_ms(
                        &sched.spec,
                        now_ms,
                        sched.run_count,
                        sched.max_runs,
                    )
                    .ok()
                    .flatten();
                    sched.next_run_at = next_ms.and_then(chrono::DateTime::from_timestamp_millis);
                    sched.last_status = Some("skipped_already_queued".to_string());
                    sched.updated_at = now;
                    let updated = self.store.update_agent_schedule(&sched)?;
                    self.broadcast_agent_schedules_updated(&room.room_id, &agent.agent_id);
                    self.emit_flow_status(
                        &room.room_id,
                        format!(
                            "[⏰ 定时任务跳过] @{} 阻塞队列中已存在「{}」的待执行副本，本轮跳过重复入队",
                            agent.name, sched.title
                        ),
                    );
                    return Ok(updated);
                }
            }
        }

        sched.run_count += 1;
        sched.last_run_at = Some(now);
        sched.last_status = Some("triggered".to_string());
        let next_ms = compute_next_run_at_ms(&sched.spec, now_ms, sched.run_count, sched.max_runs)
            .ok()
            .flatten();
        sched.next_run_at = next_ms.and_then(chrono::DateTime::from_timestamp_millis);
        if sched.next_run_at.is_none() {
            sched.enabled = false;
            sched.last_status = Some("completed".to_string());
        }
        sched.updated_at = now;
        let updated_sched = self.store.update_agent_schedule(&sched)?;
        self.broadcast_agent_schedules_updated(&room.room_id, &agent.agent_id);

        let queue_kind = match updated_sched.delivery_mode {
            ScheduleDeliveryMode::Realtime => QueueKind::Realtime,
            ScheduleDeliveryMode::Pending => QueueKind::Pending,
        };
        let queue_tag = if queue_kind == QueueKind::Realtime {
            "实时插队"
        } else {
            "阻塞排队"
        };

        self.emit_flow_status(
            &room.room_id,
            format!(
                "[⏰ 定时任务触发 #{}] 投递给 @{} ({queue_tag}) 执行「{}」({})",
                updated_sched.run_count,
                agent.name,
                updated_sched.title,
                if manual {
                    "手动立即触发"
                } else {
                    &updated_sched.schedule_summary
                }
            ),
        );

        let unread = self
            .store
            .list_room_messages_for_member(&room.room_id, agent.last_delivered_seq, &agent)
            .unwrap_or_default();
        let max_seq = room.last_msg_seq;

        let mut payload_text = if !unread.is_empty() {
            let mut s = format_delivery_payload(
                &room,
                &agent,
                &unread,
                DeliveryMode::PeekAllowed { roll: 100 },
            );
            s.push_str("\n\n");
            s
        } else {
            String::new()
        };

        let cst_offset = chrono::FixedOffset::east_opt(DEFAULT_TZ_OFFSET_MINUTES * 60)
            .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap());
        let local_time_str = now
            .with_timezone(&cst_offset)
            .format("%Y-%m-%d %H:%M:%S UTC+8")
            .to_string();

        payload_text.push_str(&format!(
            "<scheduled_task_trigger schedule_id=\"{}\" title=\"{}\" schedule=\"{}\" run_count=\"{}\" triggered_at=\"{}\">\n\
Task Instructions:\n\
{}\n\
\n\
(Note: This turn was triggered by your scheduled task above. Execute any required tools or inspections in your private session. If your task instructions or findings require reporting to @Human or the chatroom, call `chatroom_speak`; if no public message is needed, finish your turn silently.)\n\
</scheduled_task_trigger>",
            updated_sched.schedule_id,
            updated_sched.title,
            updated_sched.schedule_summary,
            updated_sched.run_count,
            local_time_str,
            updated_sched.task_prompt
        ));

        let mut metadata = build_chatroom_queue_metadata(&unread, "schedule", false);
        metadata.insert("schedule_id".to_string(), updated_sched.schedule_id.clone());
        metadata.insert(
            "sender_name".to_string(),
            format!("⏰ 定时任务: {}", updated_sched.title),
        );
        metadata.insert(
            "preview".to_string(),
            format!(
                "[#{}] {}",
                updated_sched.run_count,
                updated_sched
                    .task_prompt
                    .chars()
                    .take(160)
                    .collect::<String>()
            ),
        );

        let updated_agent =
            self.store
                .advance_agent_delivery_cursor(&room.room_id, &agent.agent_id, max_seq)?;
        let _ = self
            .store
            .mark_membership_synced(&room.room_id, &agent.agent_id, max_seq);
        if !updated_agent.is_manager() {
            let lock_secs = self.effective_lock_timeout_secs(&updated_agent);
            let _ =
                self.store
                    .lock_agent_to_room(&updated_agent.agent_id, &room.room_id, lock_secs);
            self.record_activation_started_lock_snapshot(&updated_agent, true);
        }

        let resp = self
            .ragents_client
            .enqueue_session_message(
                &updated_agent.active_session_id,
                queue_kind,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: payload_text }],
                    tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                    metadata,
                    model_override: None,
                },
            )
            .await?;

        let mut final_agent = self
            .store
            .get_agent_in_room(&room.room_id, &updated_agent.agent_id)?
            .unwrap_or(updated_agent);
        if let Some(act_id) = resp.spawned_activation_id {
            if final_agent.runtime_state == AgentRuntimeState::Idle {
                if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                    &agent.agent_id,
                    AgentRuntimeState::Thinking,
                    Some(act_id),
                ) {
                    final_agent = thinking_agent;
                }
            }
        }
        self.emit_agent_updated_everywhere(&final_agent);

        Ok(updated_sched)
    }

    pub fn dispatch_after_message<'a>(
        &'a self,
        msg: RoomMessage,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let Ok(Some(room)) = self.store.get_room(&msg.room_id) else {
                return;
            };
            let Ok(agents) = self.store.list_room_agents(&msg.room_id) else {
                return;
            };

            // Check relay depth guard when an Agent sends a message (0 means unlimited)
            if msg.sender_kind == SenderKind::Agent
                && room.max_agent_relay_depth > 0
                && room.consecutive_agent_msgs >= room.max_agent_relay_depth
            {
                if let Ok((sys_msg, updated_room)) = self.store.append_message(
                    &room.room_id,
                    SenderKind::System,
                    "system",
                    "System",
                    format!(
                        "群内 Agent 已连续发言达到上限 ({} 轮)，已自动暂停接力。人类发言或点击“继续讨论”即可恢复。",
                        room.max_agent_relay_depth
                    ),
                    vec![],
                    vec![],
                    None,
                    false,
                    None,
                    None,
                ) {
                    self.emit_room_event(ChatroomEvent::MessagePosted {
                        room_id: room.room_id.clone(),
                        message: sys_msg,
                    });
                    self.emit_room_event(ChatroomEvent::RoomUpdated {
                        room_id: room.room_id.clone(),
                        room: updated_room,
                    });
                }
                return;
            }

            // 1. Check if `@Manager` was mentioned (one step at a time: wake ONLY @Manager first,
            //    let @Manager execute chatroom_add_agent / chatroom_remove_agent and then call chatroom_speak
            //    to hand off to the Lead Agent!)
            if msg.sender_kind != SenderKind::Manager
                && msg
                    .mentions
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case("Manager"))
            {
                self.emit_flow_status(
                    &room.room_id,
                    format!(
                        "[#{} 路由] {} 点名 @Manager -> 唤醒 @Manager Agent 执行工具链 (先调加减人工具，再调 chatroom_speak 发言)",
                        msg.msg_seq, msg.sender_name
                    ),
                );
                let _ = self
                    .deliver_direct_mention_to_manager(&room, &agents, &msg)
                    .await;
                return;
            }

            // 2. Wake up or route any explicitly @mentioned members depending on active room lock / Free status
            let mut mentioned_agent_ids = HashSet::new();
            let mut woken_names = Vec::new();
            let mut deferred_locked_notes = Vec::new();
            let mut free_switch_targets = Vec::new();
            let from_human = msg.sender_kind == SenderKind::Human;
            let now = Utc::now();

            for mention_name in &msg.mentions {
                if let Some(target_agent) = agents
                    .iter()
                    .find(|a| a.name.eq_ignore_ascii_case(mention_name))
                {
                    if target_agent.agent_id == msg.sender_id {
                        continue;
                    }
                    mentioned_agent_ids.insert(target_agent.agent_id.clone());
                    if target_agent.active_room_id.as_deref() == Some(room.room_id.as_str()) {
                        woken_names.push(format!("@{}", target_agent.name));
                        let _ = self
                            .deliver_direct_mention_to_agent(
                                &room,
                                target_agent,
                                from_human,
                                msg.is_realtime,
                            )
                            .await;
                    } else if self.is_agent_locked_at(target_agent, now) {
                        let locked_room_name = target_agent
                            .active_room_id
                            .as_deref()
                            .and_then(|rid| self.store.get_room(rid).ok().flatten())
                            .map(|r| r.name)
                            .unwrap_or_else(|| "其他房间".to_string());
                        let note = if self
                            .agent_running_background_process_count(&target_agent.agent_id)
                            > 0
                        {
                            format!(
                                "@{} 正在「{}」执行后台任务",
                                target_agent.name, locked_room_name
                            )
                        } else if target_agent.has_active_activation() {
                            format!(
                                "@{} 正在「{}」执行回合中",
                                target_agent.name, locked_room_name
                            )
                        } else {
                            let rem_mins = target_agent
                                .room_locked_until
                                .and_then(|u| (u - now).to_std().ok())
                                .map(|d| d.as_secs().div_ceil(60))
                                .unwrap_or(0);
                            format!(
                                "@{} 锁定于「{}」(剩余~{}m)",
                                target_agent.name, locked_room_name, rem_mins
                            )
                        };
                        deferred_locked_notes.push(note);
                        self.sync_agent_chatroom_context(&target_agent.agent_id)
                            .await;
                        self.emit_agent_updated_everywhere(target_agent);
                    } else {
                        // Agent is Free in another room (or active_room_id is None): update context & summon via priority scheduler!
                        free_switch_targets.push(target_agent.clone());
                        woken_names.push(format!("@{}(Free切入)", target_agent.name));
                        self.sync_agent_chatroom_context(&target_agent.agent_id)
                            .await;
                        self.emit_agent_updated_everywhere(target_agent);
                    }
                }
            }

            if !deferred_locked_notes.is_empty() {
                self.emit_flow_status(
                    &room.room_id,
                    format!(
                        "[🔒 跨房间锁定] #{} 点名暂存未入队：{} (待解锁或 Free 后按优先级接取)",
                        msg.msg_seq,
                        deferred_locked_notes.join("、")
                    ),
                );
            }

            for free_target in free_switch_targets {
                let coord = self.clone();
                tokio::spawn(async move {
                    let _ = coord.evaluate_free_agent_dispatch(&free_target).await;
                });
            }

            // Refresh UI unread badges for non-active, unmentioned members of this room
            for ag in &agents {
                if !mentioned_agent_ids.contains(&ag.agent_id)
                    && ag.active_room_id.as_deref() != Some(room.room_id.as_str())
                {
                    self.emit_agent_updated_everywhere(ag);
                }
            }

            let vis_tag = if msg.visible_to.is_empty() {
                "公开广播".to_string()
            } else {
                format!("🔒 暗语(仅 {:?} 可见)", msg.visible_to)
            };
            let rt_tag = if msg.is_realtime {
                "⚡实时消息"
            } else {
                "常规消息"
            };

            if !woken_names.is_empty() {
                self.emit_flow_status(
                    &room.room_id,
                    format!(
                        "[#{} 路由] {} 发送{}({}) -> 显式点名唤醒 {}",
                        msg.msg_seq,
                        msg.sender_name,
                        vis_tag,
                        rt_tag,
                        woken_names.join(", ")
                    ),
                );
            } else if msg.sender_kind == SenderKind::Manager {
                self.emit_flow_status(
                    &room.room_id,
                    format!(
                        "[#{} 路由] Manager 发送{} (无点名唤醒 Agent，管家消息不触发空闲窥屏与插话)",
                        msg.msg_seq, vis_tag
                    ),
                );
                return;
            } else if deferred_locked_notes.is_empty()
                && !msg
                    .mentions
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case("Manager"))
            {
                if !room.peek_enabled {
                    self.emit_flow_status(
                        &room.room_id,
                        format!(
                            "[#{} 路由] {} 发送{} (无点名唤醒目标，空闲窥屏已关闭 peek_enabled=false)",
                            msg.msg_seq, msg.sender_name, vis_tag
                        ),
                    );
                } else {
                    let mode_label = match room.peek_idle_mode {
                        PeekIdleMode::Global => "全局静默",
                        PeekIdleMode::PerAgent => "单体静默",
                    };
                    self.emit_flow_status(
                        &room.room_id,
                        format!(
                            "[#{} 路由] {} 发送{} (无点名目标) -> 启动{}窥屏计时 ({}s 静默后检测，间隔阈值 ≥{} 条)",
                            msg.msg_seq,
                            msg.sender_name,
                            vis_tag,
                            mode_label,
                            room.peek_idle_secs,
                            room.peek_msg_interval
                        ),
                    );
                }
            }

            // 3. Schedule room peek:
            //    - Global mode: when no agents were explicitly @mentioned (and sender is not @Manager).
            //    - PerAgent mode: whenever any non-Manager message arrives so unmentioned idle agents stay armed.
            if (mentioned_agent_ids.is_empty() || room.peek_idle_mode == PeekIdleMode::PerAgent)
                && msg.sender_kind != SenderKind::Manager
            {
                self.schedule_room_peek_if_ready(&room.room_id);
            }
        })
    }

    async fn deliver_direct_mention_to_agent(
        &self,
        room: &Room,
        target_agent: &RoomAgent,
        from_human: bool,
        is_realtime: bool,
    ) -> anyhow::Result<()> {
        let mgr = self.store.get_manager_settings()?;
        let membership = self
            .store
            .get_membership(&room.room_id, &target_agent.agent_id)?;
        let needs_initial_window = membership
            .as_ref()
            .map(|m| !m.initial_context_synced)
            .unwrap_or(false);

        let unread = if needs_initial_window {
            self.store.collect_room_entry_messages(
                &room.room_id,
                target_agent,
                mgr.default_agent_join_context_limit,
            )?
        } else {
            self.store.list_room_messages_for_member(
                &room.room_id,
                target_agent.last_delivered_seq,
                target_agent,
            )?
        };
        if unread.is_empty() {
            return Ok(());
        }

        let max_seq = room.last_msg_seq;
        if needs_initial_window {
            let _ = self
                .store
                .record_pending_human_reads(&room.room_id, &unread, target_agent);
        }
        let formatted =
            format_delivery_payload(room, target_agent, &unread, DeliveryMode::DirectMention);
        let metadata = build_chatroom_queue_metadata(&unread, "chatroom_mention", true);

        let updated_agent = self.store.advance_agent_delivery_cursor(
            &room.room_id,
            &target_agent.agent_id,
            max_seq,
        )?;
        let _ = self
            .store
            .mark_membership_synced(&room.room_id, &target_agent.agent_id, max_seq);
        self.cancel_agent_per_agent_timer(&room.room_id, &target_agent.agent_id);

        if !updated_agent.is_manager() {
            let lock_secs = self.effective_lock_timeout_secs(&updated_agent);
            let _ =
                self.store
                    .lock_agent_to_room(&updated_agent.agent_id, &room.room_id, lock_secs);
            self.record_activation_started_lock_snapshot(&updated_agent, true);
        }

        {
            let mut dm_guard = self
                .direct_mentions
                .lock()
                .expect("direct_mentions mutex poisoned");
            dm_guard.insert(
                target_agent.agent_id.clone(),
                DirectMentionState {
                    from_human,
                    spoke: false,
                    nudged: false,
                },
            );
        }

        let queue_kind = if is_realtime {
            QueueKind::Realtime
        } else {
            QueueKind::Pending
        };
        let resp = self
            .ragents_client
            .enqueue_session_message(
                &updated_agent.active_session_id,
                queue_kind,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: formatted }],
                    tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                    metadata,
                    model_override: None,
                },
            )
            .await?;

        let mut final_agent = self
            .store
            .get_agent_in_room(&room.room_id, &updated_agent.agent_id)?
            .unwrap_or(updated_agent);
        if let Some(spawned_act_id) = resp.spawned_activation_id {
            if final_agent.runtime_state == AgentRuntimeState::Idle {
                if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                    &target_agent.agent_id,
                    AgentRuntimeState::Thinking,
                    Some(spawned_act_id),
                ) {
                    final_agent = thinking_agent;
                }
            }
        }
        self.emit_agent_updated_everywhere(&final_agent);
        Ok(())
    }

    async fn deliver_direct_mention_to_manager(
        &self,
        room: &Room,
        all_agents: &[RoomAgent],
        trigger_msg: &RoomMessage,
    ) -> anyhow::Result<()> {
        let mgr_agent = self.ensure_room_manager_agent(&room.room_id).await?;
        let unread = self.store.list_room_messages_for_member(
            &room.room_id,
            mgr_agent.last_delivered_seq,
            &mgr_agent,
        )?;
        if unread.is_empty() {
            return Ok(());
        }

        let mgr_settings = self.store.get_manager_settings()?;
        let available_models: Vec<String> = self
            .ragents_client
            .list_models()
            .await
            .map(|resp| resp.models.into_iter().map(|m| m.id).collect())
            .unwrap_or_default();

        let lead_agent_name = if trigger_msg.sender_kind == SenderKind::Agent {
            Some(trigger_msg.sender_name.clone())
        } else {
            all_agents.first().map(|a| a.name.clone())
        };

        let existing_summary: Vec<String> = all_agents
            .iter()
            .enumerate()
            .map(|(idx, a)| {
                let role_tag = if idx == 0 {
                    format!("{}, Default Room Lead", a.role_title)
                } else {
                    a.role_title.clone()
                };
                let loc_tag = if a.active_room_id.as_deref() == Some(room.room_id.as_str()) {
                    "active here".to_string()
                } else {
                    "locked/active in another room".to_string()
                };
                format!(
                    "@{} ({}, model={}, state={}, {})",
                    a.name,
                    role_tag,
                    a.model,
                    a.runtime_state.as_str(),
                    loc_tag
                )
            })
            .collect();

        let lead_hint = match &lead_agent_name {
            Some(lead) => format!(
                "Room Lead Coordinator: @{lead} (When you call `chatroom_speak` after adding new specialist agents, put ONLY `[\"{lead}\"]` in `mentions` to hand off coordination—never put all newly recruited agents in `mentions` at once!)"
            ),
            None => "Room currently has no participant agents; the first recruited agent will become the Default Room Lead.".to_string(),
        };

        let suggested_prefix = crate::store::sanitize_room_name_for_manager(&room.name);
        let room_tmp_dir = Self::room_tmp_dir(&room.room_id);
        let mut formatted =
            format_delivery_payload(room, &mgr_agent, &unread, DeliveryMode::DirectMention);
        formatted.push_str(&format!(
            "\n\n=== [Manager Room & Cluster Status] ===\n\
             - Room: \"{}\" (id={}, node={}, workspace={:?}, room_tmp_dir={}, room_prompts_v={})\n\
             - Suggested New Agent Name Prefix (globally unique): \"{}_\" (e.g. \"{}_Researcher\")\n\
             - Existing Participant Agents in Room: {:?}\n\
             - {}\n\
             - Available Models on Cluster: {:?} (default: {})\n\
             - Inspection Tool: Call `chatroom_room_info` anytime to inspect complete live details of this room.\n\
             - Scope Isolation: You can ONLY create new agents in THIS room (`{}`) and CANNOT view or invite agents from other rooms.\n\
             - Execution Order (when modifying roster): 1) Call `chatroom_add_agent` / `chatroom_remove_agent` FIRST. 2) Update `room_prompts[0]` via `chatroom_room_prompt(action=\"set_members\", ...)` if needed. 3) Call `chatroom_speak` ONCE to announce changes or answer the room question.",
            room.name,
            room.room_id,
            room.node_id.as_deref().unwrap_or("unassigned"),
            room.workspace_path,
            room_tmp_dir,
            room.room_prompts_version,
            suggested_prefix,
            suggested_prefix,
            existing_summary,
            lead_hint,
            available_models,
            mgr_settings.default_agent_model,
            room.name
        ));

        let max_seq = room.last_msg_seq;
        let metadata = build_chatroom_queue_metadata(&unread, "chatroom_mention", true);
        let updated_mgr = self.store.advance_agent_delivery_cursor(
            &room.room_id,
            &mgr_agent.agent_id,
            max_seq,
        )?;

        {
            let mut dm_guard = self
                .direct_mentions
                .lock()
                .expect("direct_mentions mutex poisoned");
            dm_guard.insert(
                mgr_agent.agent_id.clone(),
                DirectMentionState {
                    from_human: true,
                    spoke: false,
                    nudged: false,
                },
            );
        }

        let queue_kind = if trigger_msg.is_realtime {
            QueueKind::Realtime
        } else {
            QueueKind::Pending
        };
        let resp = self
            .ragents_client
            .enqueue_session_message(
                &updated_mgr.active_session_id,
                queue_kind,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: formatted }],
                    tool_policy: QueueToolPolicy::with_enabled(["chatroom_speak".to_string()]),
                    metadata,
                    model_override: None,
                },
            )
            .await?;

        let mut final_mgr = updated_mgr;
        if let Some(spawned_act_id) = resp.spawned_activation_id {
            if final_mgr.runtime_state == AgentRuntimeState::Idle {
                if let Ok(thinking_mgr) = self.store.update_agent_runtime_state(
                    &mgr_agent.agent_id,
                    AgentRuntimeState::Thinking,
                    Some(spawned_act_id),
                ) {
                    final_mgr = thinking_mgr;
                }
            }
        }
        self.emit_agent_updated_everywhere(&final_mgr);
        Ok(())
    }

    fn cancel_agent_per_agent_timer(&self, room_id: &str, agent_id: &str) {
        let mut guard = self
            .room_peek_states
            .lock()
            .expect("room_peek_states mutex poisoned");
        if let Some(st) = guard.get_mut(room_id) {
            let gen = st
                .per_agent_timer_gens
                .entry(agent_id.to_string())
                .or_insert(0);
            *gen += 1;
            st.per_agent_armed.remove(agent_id);
        }
    }

    pub fn on_room_peek_config_updated(&self, room: &Room) {
        {
            let mut guard = self
                .room_peek_states
                .lock()
                .expect("room_peek_states mutex poisoned");
            let st = guard.entry(room.room_id.clone()).or_default();
            st.timer_generation += 1;
            for gen in st.per_agent_timer_gens.values_mut() {
                *gen += 1;
            }
            st.per_agent_armed.clear();
            if !room.peek_enabled {
                st.eligible_queue.clear();
                st.muted_queue.clear();
                st.active_peeking_agent_id = None;
            }
        }
        if !room.peek_enabled {
            self.emit_flow_status(
                &room.room_id,
                "[🛑 窥屏已关闭] 已清空待触发窥屏计时器".to_string(),
            );
            return;
        }
        let mode_label = match room.peek_idle_mode {
            PeekIdleMode::Global => "全局静默",
            PeekIdleMode::PerAgent => "单体静默",
        };
        let interject_label = if room.interject_enabled {
            format!("允许主动插话 (禁言率 {}%)", room.mute_probability)
        } else {
            "仅只读窥屏".to_string()
        };
        self.emit_flow_status(
            &room.room_id,
            format!(
                "[⚙️ 窥屏配置] 已开启{} ({}s 静默, ≥{}条触发, {})",
                mode_label, room.peek_idle_secs, room.peek_msg_interval, interject_label
            ),
        );
        self.schedule_room_peek_if_ready(&room.room_id);
    }

    pub fn schedule_room_peek_if_ready(&self, room_id: &str) {
        let Ok(Some(room)) = self.store.get_room(room_id) else {
            return;
        };
        if !room.peek_enabled
            || (room.max_agent_relay_depth > 0
                && room.consecutive_agent_msgs >= room.max_agent_relay_depth)
        {
            return;
        }

        match room.peek_idle_mode {
            PeekIdleMode::Global => {
                let my_gen = {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    let st = guard.entry(room_id.to_string()).or_default();
                    if st.active_peeking_agent_id.is_some()
                        || !st.eligible_queue.is_empty()
                        || !st.muted_queue.is_empty()
                    {
                        return;
                    }
                    st.timer_generation += 1;
                    st.timer_generation
                };

                let delay_ms = (room.peek_idle_secs * 1000).max(200);
                let coord = self.clone();
                let room_id_owned = room_id.to_string();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let still_valid = {
                        let guard = coord
                            .room_peek_states
                            .lock()
                            .expect("room_peek_states mutex poisoned");
                        guard
                            .get(&room_id_owned)
                            .map(|st| {
                                st.timer_generation == my_gen
                                    && st.active_peeking_agent_id.is_none()
                            })
                            .unwrap_or(false)
                    };
                    if still_valid {
                        coord.start_peek_and_interject_round(&room_id_owned).await;
                    }
                });
            }
            PeekIdleMode::PerAgent => {
                let Ok(agents) = self.store.list_room_agents(room_id) else {
                    return;
                };
                let delay_ms = (room.peek_idle_secs * 1000).max(200);
                let threshold = u64::from(room.peek_msg_interval.max(1));
                let mut newly_armed = Vec::new();
                let mut to_spawn: Vec<(String, u64)> = Vec::new();

                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    let st = guard.entry(room_id.to_string()).or_default();

                    for ag in &agents {
                        if ag.active_room_id.as_deref() != Some(room_id) {
                            continue;
                        }
                        if ag.has_active_activation() {
                            let gen = st
                                .per_agent_timer_gens
                                .entry(ag.agent_id.clone())
                                .or_insert(0);
                            *gen += 1;
                            st.per_agent_armed.remove(&ag.agent_id);
                            continue;
                        }
                        if st.active_peeking_agent_id.as_deref() == Some(ag.agent_id.as_str())
                            || st.eligible_queue.iter().any(|(id, _)| id == &ag.agent_id)
                        {
                            continue;
                        }
                        if st
                            .per_agent_armed
                            .get(&ag.agent_id)
                            .copied()
                            .unwrap_or(false)
                        {
                            continue;
                        }

                        let unread_msgs = self
                            .store
                            .list_room_messages_for_member(room_id, ag.last_delivered_seq, ag)
                            .unwrap_or_default();
                        let countable_unread = unread_msgs
                            .iter()
                            .filter(|m| is_peek_countable_message(m))
                            .count() as u64;
                        if countable_unread < threshold {
                            continue;
                        }

                        let gen = {
                            let g = st
                                .per_agent_timer_gens
                                .entry(ag.agent_id.clone())
                                .or_insert(0);
                            *g += 1;
                            *g
                        };
                        st.per_agent_armed.insert(ag.agent_id.clone(), true);
                        newly_armed.push(format!("@{}({}条)", ag.name, countable_unread));
                        to_spawn.push((ag.agent_id.clone(), gen));
                    }
                }

                if !newly_armed.is_empty() {
                    self.emit_flow_status(
                        room_id,
                        format!(
                            "[⏳ 单体窥屏计时] 为 {} 启动 {}s 静默倒计时",
                            newly_armed.join("、"),
                            room.peek_idle_secs
                        ),
                    );
                }

                for (agent_id, my_gen) in to_spawn {
                    let coord = self.clone();
                    let room_id_owned = room_id.to_string();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        let should_fire = {
                            let mut guard = coord
                                .room_peek_states
                                .lock()
                                .expect("room_peek_states mutex poisoned");
                            if let Some(st) = guard.get_mut(&room_id_owned) {
                                let gen_ok =
                                    st.per_agent_timer_gens.get(&agent_id).copied() == Some(my_gen);
                                let armed_ok =
                                    st.per_agent_armed.get(&agent_id).copied().unwrap_or(false);
                                if gen_ok && armed_ok {
                                    st.per_agent_armed.remove(&agent_id);
                                    true
                                } else {
                                    false
                                }
                            } else {
                                false
                            }
                        };
                        if should_fire {
                            coord
                                .trigger_single_agent_peek(&room_id_owned, &agent_id)
                                .await;
                        }
                    });
                }
            }
        }
    }

    async fn trigger_single_agent_peek(&self, room_id: &str, agent_id: &str) {
        let Ok(Some(room)) = self.store.get_room(room_id) else {
            return;
        };
        if !room.peek_enabled
            || room.peek_idle_mode != PeekIdleMode::PerAgent
            || (room.max_agent_relay_depth > 0
                && room.consecutive_agent_msgs >= room.max_agent_relay_depth)
        {
            return;
        }

        let Ok(all_agents) = self.store.list_room_agents(room_id) else {
            return;
        };
        let Some(target_agent) = all_agents.iter().find(|a| a.agent_id == agent_id) else {
            return;
        };
        if target_agent.active_room_id.as_deref() != Some(room_id)
            || target_agent.has_active_activation()
        {
            return;
        }

        let Ok(unread) = self.store.list_room_messages_for_member(
            room_id,
            target_agent.last_delivered_seq,
            target_agent,
        ) else {
            return;
        };
        if unread.is_empty() {
            return;
        }

        let countable_unread = unread
            .iter()
            .filter(|m| is_peek_countable_message(m))
            .count() as u64;
        if countable_unread < u64::from(room.peek_msg_interval.max(1)) {
            return;
        }

        let roll: u8 = rand::thread_rng().gen_range(0..=100);
        let allow_speak = room.interject_enabled && roll >= room.mute_probability;
        let status_label = if allow_speak {
            format!("≥{}% 可主动插话", room.mute_probability)
        } else if room.interject_enabled {
            format!("<{}% 禁言只读", room.mute_probability)
        } else {
            "插话已关 禁言只读".to_string()
        };

        self.emit_flow_status(
            room_id,
            format!(
                "[🎲 单体窥屏掷骰] @{} 静默满 {}s (未读 {} 条) -> 🎲{} ({})",
                target_agent.name, room.peek_idle_secs, countable_unread, roll, status_label
            ),
        );

        if allow_speak {
            let can_dispatch_now = {
                let mut guard = self
                    .room_peek_states
                    .lock()
                    .expect("room_peek_states mutex poisoned");
                let st = guard.entry(room_id.to_string()).or_default();
                if st.active_peeking_agent_id.is_none() && st.eligible_queue.is_empty() {
                    st.active_peeking_agent_id = Some(target_agent.agent_id.clone());
                    true
                } else {
                    if !st
                        .eligible_queue
                        .iter()
                        .any(|(id, _)| id == &target_agent.agent_id)
                        && st.active_peeking_agent_id.as_deref()
                            != Some(target_agent.agent_id.as_str())
                    {
                        st.eligible_queue
                            .push_back((target_agent.agent_id.clone(), roll));
                        let mut vec: Vec<_> = st.eligible_queue.drain(..).collect();
                        vec.sort_by(|a, b| b.1.cmp(&a.1));
                        st.eligible_queue = vec.into_iter().collect();
                    }
                    false
                }
            };
            if can_dispatch_now {
                let dispatched = self
                    .dispatch_peek_to_agent(&room, target_agent, &unread, roll, true)
                    .await;
                if !dispatched {
                    {
                        let mut guard = self
                            .room_peek_states
                            .lock()
                            .expect("room_peek_states mutex poisoned");
                        if let Some(st) = guard.get_mut(room_id) {
                            if st.active_peeking_agent_id.as_deref()
                                == Some(target_agent.agent_id.as_str())
                            {
                                st.active_peeking_agent_id = None;
                            }
                        }
                    }
                    self.step_sequential_peek_queue(room_id).await;
                }
            }
        } else {
            self.dispatch_peek_to_agent(&room, target_agent, &unread, roll, false)
                .await;
        }
    }

    async fn dispatch_peek_to_agent(
        &self,
        room: &Room,
        target_agent: &RoomAgent,
        unread: &[RoomMessage],
        roll: u8,
        allow_speak: bool,
    ) -> bool {
        let Ok(Some(fresh_agent)) = self
            .store
            .get_agent_in_room(&room.room_id, &target_agent.agent_id)
        else {
            return false;
        };
        if fresh_agent.active_room_id.as_deref() != Some(room.room_id.as_str())
            || fresh_agent.has_active_activation()
        {
            return false;
        }
        if let Ok(queues) = self
            .ragents_client
            .list_session_queues(&fresh_agent.active_session_id)
            .await
        {
            if !queues.realtime.is_empty() || !queues.pending.is_empty() {
                return false;
            }
        }

        let max_seq = room.last_msg_seq;
        let mode = if allow_speak {
            DeliveryMode::PeekAllowed { roll }
        } else {
            DeliveryMode::PeekMuted { roll }
        };
        let formatted = format_delivery_payload(room, &fresh_agent, unread, mode);
        let source = if allow_speak {
            "chatroom_peek_allowed"
        } else {
            "chatroom_peek_muted"
        };
        let mut metadata = build_chatroom_queue_metadata(unread, source, false);
        metadata.insert(
            "sender_name".to_string(),
            if allow_speak {
                format!("👀 空闲窥屏 (roll={roll}, 可插话)")
            } else {
                format!("🤫 空闲窥屏 (roll={roll}, 禁言只读)")
            },
        );

        let Ok(updated_agent) =
            self.store
                .advance_agent_delivery_cursor(&room.room_id, &fresh_agent.agent_id, max_seq)
        else {
            return false;
        };
        let _ = self
            .store
            .mark_membership_synced(&room.room_id, &fresh_agent.agent_id, max_seq);
        self.cancel_agent_per_agent_timer(&room.room_id, &fresh_agent.agent_id);
        self.silent_peek_agents
            .lock()
            .expect("silent_peek_agents mutex poisoned")
            .insert(fresh_agent.agent_id.clone());
        self.record_activation_started_lock_snapshot(&fresh_agent, false);

        self.emit_flow_status(
            &room.room_id,
            format!(
                "[👀 正在窥屏] @{} 正在浏览 {} 条未读消息 (roll={}, {})",
                updated_agent.name,
                unread.len(),
                roll,
                if allow_speak {
                    "ALLOWED 可主动插话"
                } else {
                    "MUTED 本轮禁言只读(已剥夺发言工具)"
                }
            ),
        );

        let tool_policy = if allow_speak {
            QueueToolPolicy::with_enabled(["chatroom_speak".to_string()])
        } else {
            QueueToolPolicy::with_disabled(["chatroom_speak".to_string()])
        };

        match self
            .ragents_client
            .enqueue_session_message(
                &updated_agent.active_session_id,
                QueueKind::Pending,
                EnqueueSessionMessageRequest {
                    content: vec![MessageContent::InputText { text: formatted }],
                    tool_policy,
                    metadata,
                    model_override: None,
                },
            )
            .await
        {
            Ok(resp) => {
                if let Some(act_id) = resp.spawned_activation_id {
                    if let Ok(thinking_agent) = self.store.update_agent_runtime_state(
                        &fresh_agent.agent_id,
                        AgentRuntimeState::Thinking,
                        Some(act_id),
                    ) {
                        self.sync_agent_chatroom_context(&thinking_agent.agent_id)
                            .await;
                        self.emit_agent_updated_everywhere(&thinking_agent);
                    }
                }
                true
            }
            Err(_) => {
                self.silent_peek_agents
                    .lock()
                    .expect("silent_peek_agents mutex poisoned")
                    .remove(&fresh_agent.agent_id);
                self.activation_lock_snapshots
                    .lock()
                    .expect("activation_lock_snapshots mutex poisoned")
                    .remove(&fresh_agent.agent_id);
                false
            }
        }
    }

    async fn start_peek_and_interject_round(&self, room_id: &str) {
        let Ok(Some(room)) = self.store.get_room(room_id) else {
            return;
        };
        if !room.peek_enabled
            || room.peek_idle_mode != PeekIdleMode::Global
            || (room.max_agent_relay_depth > 0
                && room.consecutive_agent_msgs >= room.max_agent_relay_depth)
        {
            return;
        }

        let Ok(all_agents) = self.store.list_room_agents(room_id) else {
            return;
        };
        let active_here: Vec<&RoomAgent> = all_agents
            .iter()
            .filter(|a| a.active_room_id.as_deref() == Some(room_id))
            .collect();

        // Wait until all active agents in this room are Idle before starting a Global Peek & Interject round
        let busy_names: Vec<String> = active_here
            .iter()
            .filter(|a| a.has_active_activation())
            .map(|a| format!("@{}", a.name))
            .collect();
        if !busy_names.is_empty() {
            self.emit_flow_status(
                room_id,
                format!(
                    "[⏸️ 全局窥屏等待] 仍有成员运行中 ({})，待全员空闲后再重新计时",
                    busy_names.join("、")
                ),
            );
            return;
        }

        // Find all active agents in this room that have countable unread messages meeting `peek_msg_interval`
        let candidates: Vec<&RoomAgent> = active_here
            .into_iter()
            .filter(|a| {
                let unread_msgs = self
                    .store
                    .list_room_messages_for_member(room_id, a.last_delivered_seq, a)
                    .unwrap_or_default();
                let countable_unread = unread_msgs
                    .iter()
                    .filter(|m| is_peek_countable_message(m))
                    .count() as u64;
                countable_unread >= u64::from(room.peek_msg_interval.max(1))
            })
            .collect();

        if candidates.is_empty() {
            self.emit_flow_status(
                room_id,
                format!(
                    "[💤 全局窥屏跳过] 当前无成员满足 ≥{} 条未读阈值",
                    room.peek_msg_interval.max(1)
                ),
            );
            return;
        }

        // Roll 0..=100 for each candidate agent, filter by `mute_probability`, and sort eligible descending!
        let mut eligible = Vec::new();
        let mut muted = Vec::new();
        let mut roll_summary = Vec::new();
        {
            let mut rng = rand::thread_rng();
            for ag in candidates {
                let roll: u8 = rng.gen_range(0..=100);
                if room.interject_enabled && roll >= room.mute_probability {
                    eligible.push((ag.agent_id.clone(), roll));
                    roll_summary.push(format!(
                        "@{}=🎲{}(≥{}% 可插话)",
                        ag.name, roll, room.mute_probability
                    ));
                } else {
                    muted.push((ag.agent_id.clone(), roll));
                    roll_summary.push(format!(
                        "@{}=🎲{}({} 禁言只读)",
                        ag.name,
                        roll,
                        if room.interject_enabled {
                            format!("<{}%", room.mute_probability)
                        } else {
                            "插话已关".to_string()
                        }
                    ));
                }
            }
        }
        eligible.sort_by(|a, b| b.1.cmp(&a.1));

        self.emit_flow_status(
            room_id,
            format!(
                "[🎲 窥屏掷骰] 触发空闲窥屏轮次: {}",
                roll_summary.join(" | ")
            ),
        );

        {
            let mut guard = self
                .room_peek_states
                .lock()
                .expect("room_peek_states mutex poisoned");
            let st = guard.entry(room_id.to_string()).or_default();
            st.eligible_queue = eligible.into_iter().collect();
            st.muted_queue = muted.into_iter().collect();
            st.active_peeking_agent_id = None;
        }

        self.step_sequential_peek_queue(room_id).await;
    }

    fn step_sequential_peek_queue<'a>(
        &'a self,
        room_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let Ok(Some(room)) = self.store.get_room(room_id) else {
                return;
            };
            if !room.peek_enabled
                || (room.max_agent_relay_depth > 0
                    && room.consecutive_agent_msgs >= room.max_agent_relay_depth)
            {
                return;
            }
            let Ok(all_agents) = self.store.list_room_agents(room_id) else {
                return;
            };

            let next_pick: Option<(String, u8, bool)> = {
                let mut guard = self
                    .room_peek_states
                    .lock()
                    .expect("room_peek_states mutex poisoned");
                let Some(st) = guard.get_mut(room_id) else {
                    return;
                };
                if st.active_peeking_agent_id.is_some() {
                    return;
                }
                if let Some((aid, roll)) = st.eligible_queue.pop_front() {
                    st.active_peeking_agent_id = Some(aid.clone());
                    Some((aid, roll, true))
                } else if let Some((aid, roll)) = st.muted_queue.pop_front() {
                    st.active_peeking_agent_id = Some(aid.clone());
                    Some((aid, roll, false))
                } else {
                    None
                }
            };

            let Some((agent_id, roll, allow_speak)) = next_pick else {
                if room.peek_idle_mode == PeekIdleMode::Global {
                    self.emit_flow_status(
                        room_id,
                        "[✅ 窥屏轮次结束] 本轮所有候选 Agent 已完成窥屏，无人主动插话".to_string(),
                    );
                }
                return;
            };

            let Some(target_agent) = all_agents.iter().find(|a| a.agent_id == agent_id) else {
                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    if let Some(st) = guard.get_mut(room_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
                self.step_sequential_peek_queue(room_id).await;
                return;
            };
            if target_agent.active_room_id.as_deref() != Some(room_id)
                || target_agent.has_active_activation()
            {
                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    if let Some(st) = guard.get_mut(room_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
                self.step_sequential_peek_queue(room_id).await;
                return;
            }

            let Ok(unread) = self.store.list_room_messages_for_member(
                room_id,
                target_agent.last_delivered_seq,
                target_agent,
            ) else {
                return;
            };
            if unread.is_empty() {
                self.emit_flow_status(
                    room_id,
                    format!(
                        "[🙈 窥屏跳过] @{} 在 #{}..#{} 间无可见消息 (暗语已物理过滤) -> 推进游标并跳过",
                        target_agent.name,
                        target_agent.last_delivered_seq + 1,
                        room.last_msg_seq
                    ),
                );
                let _ = self.store.advance_agent_delivery_cursor(
                    room_id,
                    &target_agent.agent_id,
                    room.last_msg_seq,
                );
                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    if let Some(st) = guard.get_mut(room_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
                self.step_sequential_peek_queue(room_id).await;
                return;
            }

            let dispatched = self
                .dispatch_peek_to_agent(&room, target_agent, &unread, roll, allow_speak)
                .await;
            if !dispatched {
                {
                    let mut guard = self
                        .room_peek_states
                        .lock()
                        .expect("room_peek_states mutex poisoned");
                    if let Some(st) = guard.get_mut(room_id) {
                        st.active_peeking_agent_id = None;
                    }
                }
                self.step_sequential_peek_queue(room_id).await;
            }
        })
    }
}

enum DeliveryMode {
    DirectMention,
    PeekAllowed { roll: u8 },
    PeekMuted { roll: u8 },
}

fn format_delivery_payload(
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
                        "\n\n(Hint: Complete your tool actions, then call `chatroom_speak` to reply; only `mentions` agents who must act next.)",
                    );
                } else {
                    out.push_str(
                        "\n\n(Hint: Call `chatroom_speak` only if you have new task output to add; otherwise finish silently.)",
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

fn is_peek_countable_message(m: &RoomMessage) -> bool {
    if m.sender_kind == SenderKind::Manager || m.sender_kind == SenderKind::System {
        return false;
    }
    // Messages addressed exclusively to @Manager also do not count toward peek_msg_interval
    if !m.mentions.is_empty() && m.mentions.iter().all(|t| t.eq_ignore_ascii_case("Manager")) {
        return false;
    }
    true
}

fn format_single_room_message(m: &RoomMessage) -> String {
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

fn parse_flexible_datetime(raw: &str, is_end_bound: bool) -> Result<chrono::DateTime<Utc>, String> {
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

fn build_chatroom_queue_metadata(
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

fn format_room_prompts_response(room: &Room) -> serde_json::Value {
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

fn describe_room_prompt_action(action: &str, index: Option<usize>) -> String {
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
