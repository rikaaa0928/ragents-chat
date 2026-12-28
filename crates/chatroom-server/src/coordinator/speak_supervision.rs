use super::speak_nudge::pick_auto_nudge_text;
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_QUEUE_TICKET_ID: AtomicU64 = AtomicU64::new(1);

const MAX_REMEMBERED_BOUND_ACTIVATIONS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SpeakTrackKind {
    Supervised,
    Unsupervised,
    AutoNudge,
}

#[derive(Debug, Clone)]
pub(super) struct QueuedSpeakTrack {
    pub(super) ticket_id: u64,
    pub(super) msg_id: Option<i64>,
    pub(super) fingerprints: Vec<u64>,
    pub(super) kind: SpeakTrackKind,
}

#[derive(Debug, Clone)]
pub(super) struct ActiveSpeakTrack {
    pub(super) activation_id: ActivationId,
    pub(super) kind: SpeakTrackKind,
    pub(super) spoke: bool,
    pub(super) nudged: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct AgentSpeakSupervision {
    pub(super) active: Option<ActiveSpeakTrack>,
    pub(super) pending_fifo: VecDeque<QueuedSpeakTrack>,
    pub(super) realtime_buf: Vec<QueuedSpeakTrack>,
    pub(super) saw_drain_while_rt_in_flight: Option<Option<ActivationId>>,
    pub(super) in_flight_resume_supervised: bool,
    pub(super) pre_supervised_activations: HashSet<ActivationId>,
    pub(super) early_spoke_activations: HashSet<ActivationId>,
    pub(super) bound_activations: VecDeque<ActivationId>,
    pub(super) last_nudge_idx: Option<usize>,
}

impl AgentSpeakSupervision {
    fn is_bound(&self, act_id: &ActivationId) -> bool {
        self.bound_activations.iter().any(|id| id == act_id)
    }

    fn record_bound(&mut self, act_id: ActivationId) {
        if self.is_bound(&act_id) {
            return;
        }
        self.bound_activations.push_back(act_id);
        while self.bound_activations.len() > MAX_REMEMBERED_BOUND_ACTIVATIONS {
            self.bound_activations.pop_front();
        }
    }

    fn activate(&mut self, act_id: ActivationId, kind: SpeakTrackKind) {
        self.record_bound(act_id.clone());
        self.pre_supervised_activations.remove(&act_id);
        let early_spoke = self.early_spoke_activations.remove(&act_id);
        self.active = Some(ActiveSpeakTrack {
            activation_id: act_id,
            kind,
            spoke: early_spoke,
            nudged: false,
        });
    }
}

pub(super) enum SpeakFinishAction {
    SendNudge(String),
    SilentEnd,
    None,
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn content_block_fingerprints(blocks: &[MessageContent]) -> Vec<u64> {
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

fn items_text_fingerprints(items: &[openresponses_rust::Item]) -> HashSet<u64> {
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

fn fold_realtime_kinds(kinds: impl IntoIterator<Item = SpeakTrackKind>) -> SpeakTrackKind {
    let mut saw_nudge = false;
    for k in kinds {
        match k {
            SpeakTrackKind::Supervised => return SpeakTrackKind::Supervised,
            SpeakTrackKind::AutoNudge => saw_nudge = true,
            SpeakTrackKind::Unsupervised => {}
        }
    }
    if saw_nudge {
        SpeakTrackKind::AutoNudge
    } else {
        SpeakTrackKind::Unsupervised
    }
}

impl RoomCoordinator {
    pub(super) fn agent_enqueue_lock(&self, agent_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self
            .agent_enqueue_locks
            .lock()
            .expect("agent_enqueue_locks mutex poisoned");
        guard
            .entry(agent_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    pub(super) fn reset_agent_speak_supervision(&self, agent_id: &str) {
        let mut guard = self
            .speak_supervision
            .lock()
            .expect("speak_supervision mutex poisoned");
        if let Some(st) = guard.get_mut(agent_id) {
            let last_idx = st.last_nudge_idx;
            *st = AgentSpeakSupervision {
                last_nudge_idx: last_idx,
                ..Default::default()
            };
        }
    }

    pub(super) fn on_queued_message_withdrawn(&self, agent_id: &str, queue_msg_id: i64) {
        let mut guard = self
            .speak_supervision
            .lock()
            .expect("speak_supervision mutex poisoned");
        if let Some(st) = guard.get_mut(agent_id) {
            st.pending_fifo.retain(|t| t.msg_id != Some(queue_msg_id));
            st.realtime_buf.retain(|t| t.msg_id != Some(queue_msg_id));
        }
    }

    pub(super) fn mark_agent_activation_spoke(
        &self,
        agent_id: &str,
        activation_id: Option<&ActivationId>,
    ) {
        let mut guard = self
            .speak_supervision
            .lock()
            .expect("speak_supervision mutex poisoned");
        let st = guard.entry(agent_id.to_string()).or_default();
        if let Some(ref mut active) = st.active {
            if activation_id.is_none() || activation_id == Some(&active.activation_id) {
                active.spoke = true;
                return;
            }
        }
        if let Some(aid) = activation_id {
            st.early_spoke_activations.insert(aid.clone());
        }
    }

    pub(super) fn on_activation_submitted_for_supervision(
        &self,
        agent_id: &str,
        activation_id: Option<&ActivationId>,
        items: &[openresponses_rust::Item],
    ) {
        let Some(act_id) = activation_id else {
            return;
        };
        let fps = items_text_fingerprints(items);
        let mut guard = self
            .speak_supervision
            .lock()
            .expect("speak_supervision mutex poisoned");
        let st = guard.entry(agent_id.to_string()).or_default();
        if st.is_bound(act_id) {
            return;
        }

        // Priority 1: `Realtime` batch (all committed realtime entries + any fingerprint-matched in-flight).
        let rt_matched = st
            .realtime_buf
            .iter()
            .any(|t| t.fingerprints.iter().any(|fp| fps.contains(fp)));
        if rt_matched {
            let mut consumed_kinds = Vec::new();
            let mut remaining = Vec::new();
            for t in st.realtime_buf.drain(..) {
                let is_match =
                    t.msg_id.is_some() || t.fingerprints.iter().any(|fp| fps.contains(fp));
                if is_match {
                    consumed_kinds.push(t.kind);
                } else {
                    remaining.push(t);
                }
            }
            st.realtime_buf = remaining;
            st.activate(act_id.clone(), fold_realtime_kinds(consumed_kinds));
            return;
        }

        // Priority 2: `Pending` FIFO head (1 item = 1 independent Activation).
        if let Some(head) = st
            .pending_fifo
            .pop_front_if(|front| front.fingerprints.iter().any(|fp| fps.contains(fp)))
        {
            st.activate(act_id.clone(), head.kind);
            return;
        }

        // Fallback: external wakeup (e.g., BackgroundProcessExited from daemon) or pre-registered.
        let pre_sup = st.pre_supervised_activations.remove(act_id);
        st.activate(
            act_id.clone(),
            if pre_sup {
                SpeakTrackKind::Supervised
            } else {
                SpeakTrackKind::Unsupervised
            },
        );
    }

    pub(super) fn on_activation_started_or_scheduled_for_supervision(
        &self,
        agent_id: &str,
        activation_id: Option<&ActivationId>,
    ) {
        let Some(act_id) = activation_id else {
            return;
        };
        let mut guard = self
            .speak_supervision
            .lock()
            .expect("speak_supervision mutex poisoned");
        let st = guard.entry(agent_id.to_string()).or_default();
        if st.is_bound(act_id) {
            return;
        }
        if st.pre_supervised_activations.remove(act_id)
            || std::mem::take(&mut st.in_flight_resume_supervised)
        {
            st.activate(act_id.clone(), SpeakTrackKind::Supervised);
        }
    }

    /// Returns `true` if a user/agent supervised realtime message was drained into `activation_id`.
    pub(super) fn on_realtime_drained_for_supervision(
        &self,
        agent_id: &str,
        activation_id: Option<&ActivationId>,
    ) -> bool {
        let mut guard = self
            .speak_supervision
            .lock()
            .expect("speak_supervision mutex poisoned");
        let st = guard.entry(agent_id.to_string()).or_default();

        let mut drained_kinds = Vec::new();
        let mut has_in_flight = false;
        let mut remaining = Vec::new();
        for t in st.realtime_buf.drain(..) {
            if t.msg_id.is_some() {
                drained_kinds.push(t.kind);
            } else {
                has_in_flight = true;
                remaining.push(t);
            }
        }
        st.realtime_buf = remaining;
        if has_in_flight {
            st.saw_drain_while_rt_in_flight = Some(activation_id.cloned());
        }

        if fold_realtime_kinds(drained_kinds) != SpeakTrackKind::Supervised {
            return false;
        }

        if let Some(ref mut active) = st.active {
            if activation_id.is_none() || activation_id == Some(&active.activation_id) {
                active.kind = SpeakTrackKind::Supervised;
                active.spoke = false;
                active.nudged = false;
                return true;
            }
        }
        if let Some(aid) = activation_id {
            st.activate(aid.clone(), SpeakTrackKind::Supervised);
        }
        true
    }

    pub(super) fn on_session_compacted_for_supervision(
        &self,
        agent_id: &str,
        from_activation_id: Option<&ActivationId>,
        continued_activation_id: &ActivationId,
    ) {
        let mut guard = self
            .speak_supervision
            .lock()
            .expect("speak_supervision mutex poisoned");
        let st = guard.entry(agent_id.to_string()).or_default();
        st.record_bound(continued_activation_id.clone());
        if let Some(ref mut active) = st.active {
            if from_activation_id.is_none() || from_activation_id == Some(&active.activation_id) {
                active.activation_id = continued_activation_id.clone();
                if st.early_spoke_activations.remove(continued_activation_id) {
                    active.spoke = true;
                }
            }
        } else if st
            .pre_supervised_activations
            .remove(continued_activation_id)
        {
            st.activate(continued_activation_id.clone(), SpeakTrackKind::Supervised);
        }
    }

    pub(super) fn evaluate_supervision_on_activation_finished(
        &self,
        agent_id: &str,
        agent_name: &str,
        finished_activation_id: Option<&ActivationId>,
        has_pending_handoff: bool,
        completed_ok: bool,
    ) -> SpeakFinishAction {
        let mut guard = self
            .speak_supervision
            .lock()
            .expect("speak_supervision mutex poisoned");
        let Some(st) = guard.get_mut(agent_id) else {
            return SpeakFinishAction::None;
        };

        let Some(active) = st.active.as_ref() else {
            return SpeakFinishAction::None;
        };
        if let Some(fid) = finished_activation_id {
            if &active.activation_id != fid {
                return SpeakFinishAction::None;
            }
        }
        let finished = st.active.take().expect("active checked");
        st.early_spoke_activations.remove(&finished.activation_id);

        match finished.kind {
            SpeakTrackKind::Supervised => {
                if !has_pending_handoff && completed_ok && !finished.spoke && !finished.nudged {
                    let text = pick_auto_nudge_text(agent_name, &mut st.last_nudge_idx);
                    SpeakFinishAction::SendNudge(text)
                } else {
                    SpeakFinishAction::None
                }
            }
            SpeakTrackKind::AutoNudge => {
                if !has_pending_handoff && completed_ok && !finished.spoke {
                    SpeakFinishAction::SilentEnd
                } else {
                    SpeakFinishAction::None
                }
            }
            SpeakTrackKind::Unsupervised => SpeakFinishAction::None,
        }
    }

    pub(super) async fn enqueue_agent_session_message(
        &self,
        agent_id: &str,
        session_id: &SessionId,
        queue_kind: QueueKind,
        req: EnqueueSessionMessageRequest,
        kind: SpeakTrackKind,
    ) -> Result<EnqueueSessionMessageResponse, ragents_client::ClientError> {
        let enqueue_lock = self.agent_enqueue_lock(agent_id);
        let _enqueue_guard = enqueue_lock.lock().await;

        let ticket_id = NEXT_QUEUE_TICKET_ID.fetch_add(1, Ordering::Relaxed);
        let fingerprints = content_block_fingerprints(&req.content);
        let track = QueuedSpeakTrack {
            ticket_id,
            msg_id: None,
            fingerprints,
            kind,
        };

        {
            let mut guard = self
                .speak_supervision
                .lock()
                .expect("speak_supervision mutex poisoned");
            let st = guard.entry(agent_id.to_string()).or_default();
            match queue_kind {
                QueueKind::Pending => st.pending_fifo.push_back(track),
                QueueKind::Realtime => {
                    st.saw_drain_while_rt_in_flight = None;
                    st.realtime_buf.push(track);
                }
            }
        }

        let res = self
            .ragents_client
            .enqueue_session_message(session_id, queue_kind, req)
            .await;

        let resp = match res {
            Ok(r) => r,
            Err(err) => {
                let mut guard = self
                    .speak_supervision
                    .lock()
                    .expect("speak_supervision mutex poisoned");
                if let Some(st) = guard.get_mut(agent_id) {
                    st.pending_fifo.retain(|t| t.ticket_id != ticket_id);
                    st.realtime_buf.retain(|t| t.ticket_id != ticket_id);
                    st.saw_drain_while_rt_in_flight = None;
                }
                return Err(err);
            }
        };

        let mut check_drain_race_msg_id = None;
        let mut drain_act_hint = None;

        {
            let mut guard = self
                .speak_supervision
                .lock()
                .expect("speak_supervision mutex poisoned");
            let st = guard.entry(agent_id.to_string()).or_default();
            let msg_id = resp.message.id;

            for t in &mut st.pending_fifo {
                if t.ticket_id == ticket_id {
                    t.msg_id = Some(msg_id);
                }
            }
            for t in &mut st.realtime_buf {
                if t.ticket_id == ticket_id {
                    t.msg_id = Some(msg_id);
                }
            }

            if let Some(ref act_id) = resp.spawned_activation_id {
                st.saw_drain_while_rt_in_flight = None;
                if !st.is_bound(act_id) {
                    match queue_kind {
                        QueueKind::Pending => {
                            if let Some(head) = st.pending_fifo.pop_front() {
                                st.activate(act_id.clone(), head.kind);
                            } else {
                                st.activate(act_id.clone(), kind);
                            }
                        }
                        QueueKind::Realtime => {
                            let mut drained_kinds = Vec::new();
                            let mut remaining = Vec::new();
                            for t in st.realtime_buf.drain(..) {
                                if t.msg_id.is_some() || t.ticket_id == ticket_id {
                                    drained_kinds.push(t.kind);
                                } else {
                                    remaining.push(t);
                                }
                            }
                            st.realtime_buf = remaining;
                            let folded = if drained_kinds.is_empty() {
                                kind
                            } else {
                                fold_realtime_kinds(drained_kinds)
                            };
                            st.activate(act_id.clone(), folded);
                        }
                    }
                }
            } else if queue_kind == QueueKind::Realtime {
                if let Some(drain_act_opt) = st.saw_drain_while_rt_in_flight.take() {
                    check_drain_race_msg_id = Some(msg_id);
                    drain_act_hint = drain_act_opt;
                }
            }
        }

        if let Some(msg_id) = check_drain_race_msg_id {
            if let Ok(queues) = self.ragents_client.list_session_queues(session_id).await {
                if !queues.realtime.iter().any(|m| m.id == msg_id) {
                    let mut guard = self
                        .speak_supervision
                        .lock()
                        .expect("speak_supervision mutex poisoned");
                    let st = guard.entry(agent_id.to_string()).or_default();
                    let was_in_buf = st.realtime_buf.iter().any(|t| t.ticket_id == ticket_id);
                    if was_in_buf {
                        st.realtime_buf.retain(|t| t.ticket_id != ticket_id);
                        if kind == SpeakTrackKind::Supervised {
                            let matched_active = st.active.as_mut().filter(|active| {
                                drain_act_hint
                                    .as_ref()
                                    .map(|da| da == &active.activation_id)
                                    .unwrap_or(true)
                            });
                            if let Some(active) = matched_active {
                                active.kind = SpeakTrackKind::Supervised;
                                active.spoke = false;
                                active.nudged = false;
                            } else if let Some(da) = drain_act_hint {
                                if !st.is_bound(&da) {
                                    st.activate(da, SpeakTrackKind::Supervised);
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(resp)
    }

    pub(super) async fn resume_supervised_agent_session(
        &self,
        agent_id: &str,
        session_id: &SessionId,
    ) -> Result<ResumeSessionResponse, ragents_client::ClientError> {
        let enqueue_lock = self.agent_enqueue_lock(agent_id);
        let _enqueue_guard = enqueue_lock.lock().await;

        {
            let mut guard = self
                .speak_supervision
                .lock()
                .expect("speak_supervision mutex poisoned");
            let st = guard.entry(agent_id.to_string()).or_default();
            st.in_flight_resume_supervised = true;
        }

        let res = self.ragents_client.resume_session(session_id).await;
        match res {
            Ok(resp) => {
                let act_id = ActivationId::new(resp.activation.metadata.id.clone());
                let mut guard = self
                    .speak_supervision
                    .lock()
                    .expect("speak_supervision mutex poisoned");
                let st = guard.entry(agent_id.to_string()).or_default();
                let consumed_in_flight = !st.in_flight_resume_supervised;
                st.in_flight_resume_supervised = false;
                if !consumed_in_flight && !st.is_bound(&act_id) {
                    st.pre_supervised_activations.insert(act_id.clone());
                    if st.active.is_none() {
                        st.activate(act_id, SpeakTrackKind::Supervised);
                    }
                }
                Ok(resp)
            }
            Err(err) => {
                let mut guard = self
                    .speak_supervision
                    .lock()
                    .expect("speak_supervision mutex poisoned");
                if let Some(st) = guard.get_mut(agent_id) {
                    st.in_flight_resume_supervised = false;
                }
                Err(err)
            }
        }
    }
}
