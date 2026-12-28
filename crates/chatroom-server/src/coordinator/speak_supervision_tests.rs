use super::*;
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use tokio::net::TcpListener;
use tokio::sync::Notify;

#[derive(Clone)]
struct MockRaceState {
    release_http: Arc<Notify>,
    sse_fired: Arc<Notify>,
}

async fn handle_enqueue(
    State(st): State<MockRaceState>,
    Path(_sid): Path<String>,
) -> Json<EnqueueSessionMessageResponse> {
    // Signal test harness to fire `RealtimeMessagesDrained` BEFORE this HTTP response returns
    st.sse_fired.notify_one();
    st.release_http.notified().await;
    Json(EnqueueSessionMessageResponse {
        message: SessionQueueMessage {
            id: 42,
            session_id: SessionId::new("sess_race"),
            queue_kind: QueueKind::Realtime,
            content: vec![MessageContent::InputText {
                text: "race-ping".to_string(),
            }],
            tool_policy: QueueToolPolicy::default(),
            metadata: BTreeMap::new(),
            created_at: Utc::now(),
        },
        target_session_id: SessionId::new("sess_race"),
        queue_kind: QueueKind::Realtime,
        realtime_count: 1,
        pending_count: 0,
        spawned_activation_id: None,
    })
}

async fn handle_list_queues(Path(_sid): Path<String>) -> Json<SessionQueuesResponse> {
    // Message id 42 is already drained and no longer in the realtime queue.
    Json(SessionQueuesResponse {
        session_id: SessionId::new("sess_race"),
        realtime: vec![],
        pending: vec![],
    })
}

#[tokio::test]
async fn test_enqueue_realtime_drain_before_http_reply_upgrades_lock_and_supervision() {
    let store = ChatroomStore::open_in_memory("gpt-4.1", vec![]).unwrap();
    let room = store.create_room("race-room", "").unwrap();
    let sess_id = SessionId::new("sess_race");
    let act_id = ActivationId::new("act_peek_race");
    let (agent, _) = store
        .insert_agent_in_room(
            RoomAgent {
                agent_id: "agt_race".into(),
                room_id: room.room_id.clone(),
                agent_kind: AgentKind::Standard,
                scope_room_id: None,
                active_room_id: Some(room.room_id.clone()),
                room_lock_secs: Some(3600),
                room_locked_until: None,
                pending_handoff_room_id: None,
                name: "Worker".into(),
                role_title: "Worker".into(),
                avatar: "W".into(),
                persona_prompt: String::new(),
                model: "gpt-4.1".into(),
                reasoning_effort: None,
                reasoning_summary: None,
                web_search: false,
                prompt_hint: true,
                scheduling: SchedulingMode::Floating {
                    node_selector: BTreeMap::new(),
                },
                root_session_id: sess_id.clone(),
                active_session_id: sess_id.clone(),
                session_chain: vec![],
                last_delivered_seq: 0,
                runtime_state: AgentRuntimeState::Idle,
                active_activation_id: None,
                agent_secret_token: "tok_worker".into(),
                created_by: "human".into(),
                created_at: Utc::now(),
            },
            &room.room_id,
            10,
            Some(3600),
            true,
        )
        .unwrap();

    let race_state = MockRaceState {
        release_http: Arc::new(Notify::new()),
        sse_fired: Arc::new(Notify::new()),
    };
    let app = Router::new()
        .route(
            "/api/v1/sessions/{id}/queues/realtime",
            post(handle_enqueue),
        )
        .route("/api/v1/sessions/{id}/queues", get(handle_list_queues))
        .with_state(race_state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = RagentsClient::new(format!("http://{addr}"));
    let coordinator = RoomCoordinator::new(store, client, "http://127.0.0.1:8090".into());

    // Seed an active unsupervised Idle Peek turn + silent peek lock snapshot
    coordinator
        .silent_peek_agents
        .lock()
        .unwrap()
        .insert(agent.agent_id.clone());
    coordinator.record_activation_started_lock_snapshot(&agent, false);
    coordinator.on_activation_submitted_for_supervision(
        &agent.agent_id,
        Some(&act_id),
        &[openresponses_rust::Item::Message {
            id: Some("item_1".into()),
            status: None,
            phase: None,
            role: openresponses_rust::MessageRole::User,
            content: vec![MessageContent::InputText {
                text: "idle peek".into(),
            }],
        }],
    );

    let coord_clone = coordinator.clone();
    let agent_id = agent.agent_id.clone();
    let sess_clone = sess_id.clone();
    let enqueue_task = tokio::spawn(async move {
        coord_clone
            .enqueue_agent_session_message(
                &agent_id,
                &sess_clone,
                QueueKind::Realtime,
                EnqueueSessionMessageRequest::from_text("race-ping"),
                SpeakTrackKind::Supervised,
            )
            .await
            .unwrap()
    });

    // Simulate `RealtimeMessagesDrained` arriving BEFORE HTTP `enqueue_session_message` returns
    race_state.sse_fired.notified().await;
    let upgraded_early =
        coordinator.on_realtime_drained_for_supervision(&agent.agent_id, Some(&act_id));
    assert!(
        !upgraded_early,
        "SSE before HTTP reply must defer until HTTP reply confirms msg_id"
    );
    assert!(
        coordinator
            .silent_peek_agents
            .lock()
            .unwrap()
            .contains(&agent.agent_id),
        "silent peek lock should still remain until drain race resolves"
    );

    race_state.release_http.notify_one();
    enqueue_task.await.unwrap();

    assert!(
        !coordinator
            .silent_peek_agents
            .lock()
            .unwrap()
            .contains(&agent.agent_id),
        "drain race recovery must clear silent_peek_agents via upgrade_activation_lock_to_real_task"
    );
    assert!(
        !coordinator
            .activation_lock_snapshots
            .lock()
            .unwrap()
            .get(&agent.agent_id)
            .unwrap()
            .is_silent_peek
    );
    assert!(
        coordinator
            .get_room_flow_logs(&room.room_id)
            .iter()
            .any(|l| l.status.contains("[⚡ 实时互动升级]")),
        "drain race recovery must emit [⚡ 实时互动升级] flow log"
    );
    assert!(matches!(
        coordinator.evaluate_supervision_on_activation_finished(
            &agent.agent_id,
            "Worker",
            Some(&act_id),
            false,
            true,
        ),
        SpeakFinishAction::SendNudge(_)
    ));
}
