mod activation_and_ext_config;
mod agent_tools;
mod event_handler;
mod helpers;
mod human_and_manager_tools;
mod message_dispatch;
mod peek_and_interject;
mod private_room_and_patches;
mod prompts_and_schedules;
mod retry_and_permissions;
mod room_switch_and_free_poll;
mod rooms_and_agents;
mod speak_nudge;
mod speak_supervision;
#[cfg(test)]
mod speak_supervision_tests;
mod startup_and_watcher;
mod views_and_queues;

use crate::schedule::*;
use crate::store::ChatroomStore;
use crate::types::*;
use chrono::Utc;
use futures::StreamExt;
use helpers::*;
use openresponses_rust::MessageContent;
use ragents_client::RagentsClient;
use ragents_protocol::*;
use rand::Rng;
use speak_supervision::*;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub(super) struct ActivationLockSnapshot {
    pub(super) started_at: chrono::DateTime<Utc>,
    pub(super) is_silent_peek: bool,
    pub(super) preserved_locked_until: Option<chrono::DateTime<Utc>>,
}

#[derive(Debug, Default)]
pub(super) struct RoomPeekState {
    /// Sorted queue of `(agent_id, roll)` waiting to peek with interjection permission (`roll >= mute_probability`)
    pub(super) eligible_queue: VecDeque<(String, u8)>,
    /// Agents that rolled `< mute_probability` (or when `interject_enabled == false`) waiting for muted read-only sync
    pub(super) muted_queue: VecDeque<(String, u8)>,
    /// Currently peeking agent ID in the sequential loop (tracks active interjection-capable peek)
    pub(super) active_peeking_agent_id: Option<String>,
    /// Generation counter to cancel stale debounce timers when new messages arrive (Global mode)
    pub(super) timer_generation: u64,
    /// Per-agent idle timer generation counters (PerAgent mode)
    pub(super) per_agent_timer_gens: HashMap<String, u64>,
    /// Per-agent armed flags indicating an active countdown is running for that agent
    pub(super) per_agent_armed: HashMap<String, bool>,
}

#[derive(Clone)]
pub struct RoomCoordinator {
    pub store: ChatroomStore,
    pub ragents_client: RagentsClient,
    pub callback_base_url: String,
    pub started_at: chrono::DateTime<Utc>,
    pub room_event_tx: broadcast::Sender<ChatroomEvent>,
    pub inspector_event_tx: broadcast::Sender<SessionEventEnvelope>,
    pub(super) speak_supervision: Arc<Mutex<HashMap<String, AgentSpeakSupervision>>>,
    pub(super) agent_enqueue_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    pub(super) room_peek_states: Arc<Mutex<HashMap<String, RoomPeekState>>>,
    pub(super) room_flow_logs: Arc<Mutex<HashMap<String, VecDeque<RoomFlowLogEntry>>>>,
    pub(super) agent_token_usage: Arc<Mutex<HashMap<String, AgentTokenUsage>>>,
    pub(super) seen_usage_rvs: Arc<Mutex<HashSet<u64>>>,
    pub(super) hydrated_usage_agents: Arc<Mutex<HashSet<String>>>,
    pub(super) hydrating_usage_agents: Arc<Mutex<HashSet<String>>>,
    pub(super) last_agent_activity: Arc<Mutex<HashMap<String, String>>>,
    pub(super) agent_switch_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    pub(super) activation_lock_snapshots: Arc<Mutex<HashMap<String, ActivationLockSnapshot>>>,
    pub(super) silent_peek_agents: Arc<Mutex<HashSet<String>>>,
    pub(super) known_locked_agents: Arc<Mutex<HashSet<String>>>,
    pub(super) running_background_processes:
        Arc<Mutex<HashMap<String, HashMap<String, ManagedProcessInfo>>>>,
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
            speak_supervision: Arc::new(Mutex::new(HashMap::new())),
            agent_enqueue_locks: Arc::new(Mutex::new(HashMap::new())),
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

    pub(super) fn record_activation_started_lock_snapshot(
        &self,
        agent: &RoomAgent,
        force_real_task: bool,
    ) {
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

    pub(super) fn upgrade_activation_lock_to_real_task(&self, agent_id: &str) {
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

    pub(super) fn upsert_agent_running_background_process(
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

    pub(super) fn remove_agent_running_background_process(&self, agent_id: &str, process_id: &str) {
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

    pub(super) fn purge_activation_scoped_processes(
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

    pub(super) fn clear_agent_running_background_processes(&self, agent_id: &str) {
        self.running_background_processes
            .lock()
            .expect("running_background_processes mutex poisoned")
            .remove(agent_id);
    }

    pub(super) fn replace_agent_running_background_processes(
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

    pub(super) async fn reconcile_agent_runtime_and_processes(
        &self,
        agent: &RoomAgent,
    ) -> RoomAgent {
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

    pub(super) async fn finalize_agent_idle_lock(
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

    pub(super) fn agent_switch_lock(&self, agent_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self
            .agent_switch_locks
            .lock()
            .expect("agent_switch_locks mutex poisoned");
        guard
            .entry(agent_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    pub(super) fn effective_lock_timeout_secs(&self, agent: &RoomAgent) -> u64 {
        let default_secs = self
            .store
            .get_manager_settings()
            .map(|s| s.default_agent_room_lock_secs)
            .unwrap_or(3600);
        agent.room_lock_secs.unwrap_or(default_secs)
    }
}

pub use helpers::{
    constant_time_eq, parse_mentions, resolve_explicit_mentions, strip_leading_redundant_mentions,
};
pub use speak_nudge::is_auto_nudge_text;
