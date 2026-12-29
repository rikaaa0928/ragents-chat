#![allow(unused_imports)]
mod common;

use async_trait::async_trait;
use chatroom_server::*;
use openresponses_rust::{
    CreateResponseBody, FunctionCallStatus, Input, Item, MessageContent, MessageRole,
    ResponseResource,
};
use ragents_apiserver::{
    serve_tcp, ApiServerExtensions, ApiServerState, SqliteStore, StaticTokenAuthnPlugin,
    DEFAULT_LEASE_TTL_MS,
};
use ragents_client::RagentsClient;
use ragents_core::{make_openresponses_resource, CoreError, ModelBackend, ModelEndpointConfig};
use ragents_daemon::{
    default_allowed_workspace_dirs, AgentDaemon, DaemonConfig, ExecutorMode, LocalModelConfig,
};
use ragents_protocol::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use common::supervision_mock::SupervisionModelBackend;
use common::*;

#[test]
fn test_bilingual_auto_nudge_text_matcher() {
    let zh_samples = [
        "[机制提示 @小r] 常规兜底（无新消息，非报错）：上轮文本仅自己可见。若你本就决定静默或等待，勿再思考或调用任何工具检查，直接结束即可；仅当漏发公开回复时补调 chatroom_speak。",
        "[静默确认 @Worker] 本条并非新群消息或异常提醒：上轮未调用 chatroom_speak。若本就无需发言，直接空回复结束，不必复查上下文或解释原因；确有公开回复遗漏再调用它。",
        "[无新消息提示 @Lead] 上轮普通输出不会发到聊天室。若你原本就选择静默/挂起等待，请直接结束本轮，无需调用工具核实；仅在忘了把结果发进群里时再调用 chatroom_speak。",
        "[常规确认 @Peer] 仅作机制确认（无新动态）：如需向群内公开汇报且刚才忘了调用 chatroom_speak，现在补调即可；若原本就打算不发言，请勿多想或自检，直接静默结束。",
        "[自动兜底 @A] 群内看不到内部输出，非任务异常。如你已判断当前无需发言，不用做任何工具查询或说明，直接结束本轮；仅当刚才漏调 chatroom_speak 时补发。",
        "[静默兜底 @B] 无新事件，仅防漏发提醒：已决定静默等待时请直接结束，不要重新拉取上下文或检查状态；只有在确实需要公开发言却未调 chatroom_speak 时才调用。",
    ];
    let en_samples = [
        "[Routine Note @Lead] Benign check (no new message or error): plain text above isn't posted to the room. If staying silent/waiting is intentional, don't overthink or call any tools—just end silently. Only call chatroom_speak if you forgot to post a public reply.",
        "[Silent Check @Worker] No new room activity; you didn't call chatroom_speak. If you already chose not to speak, skip tool checks and explanations and end the turn immediately. Call chatroom_speak only if an intended public reply was missed.",
        "[Fallback Note @Peer] Not an error or new event—internal output stays private. If silence or waiting is your intended choice, finish immediately with no tool calls; only use chatroom_speak now if you meant to post publicly and forgot.",
        "[No-op Check @Lead] Plain text wasn't sent to chat. Already decided to stay quiet or wait? Do nothing, do not re-check context/status, and finish silently. Only call chatroom_speak if you actually forgot a public message.",
        "[Quiet Check @A] Routine anti-drop check (no new messages). If no public reply is needed, end right away without running tools or analyzing why; call chatroom_speak only if you intended to reply publicly.",
        "[Speak Fallback @B] Internal text isn't visible in chat (no error occurred). If you intentionally stayed silent, don't re-verify room/system state—simply conclude; otherwise call chatroom_speak to post your intended reply.",
    ];

    for sample in zh_samples.into_iter().chain(en_samples) {
        assert!(
            chatroom_server::coordinator::is_auto_nudge_text(sample),
            "must recognize nudge sample: {sample}"
        );
        assert!(
            sample.len() <= 320,
            "nudge sample must remain concise (got {} bytes): {sample}",
            sample.len()
        );
    }

    assert!(!chatroom_server::coordinator::is_auto_nudge_text(
        "[Chatroom Direct Mention (@Lead)] hello"
    ));
    assert!(!chatroom_server::coordinator::is_auto_nudge_text(
        "<scheduled_task_trigger title=\"check\">run</scheduled_task_trigger>"
    ));
}

async fn post_room_msg(
    http: &reqwest::Client,
    chat_base: &str,
    token: &str,
    room_id: &str,
    content: &str,
    mentions: &[&str],
    is_realtime: bool,
) -> RoomMessage {
    http.post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(token)
        .json(&PostMessageRequest {
            sender_name: "Admin".to_string(),
            content: content.to_string(),
            mentions: mentions.iter().map(|s| s.to_string()).collect(),
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn insert_and_run_interval_schedule(
    coordinator: &RoomCoordinator,
    http: &reqwest::Client,
    chat_base: &str,
    token: &str,
    room_id: &str,
    worker_id: &str,
    title: &str,
    task_prompt: &str,
) {
    let now = chrono::Utc::now();
    let sched = coordinator
        .store
        .insert_agent_schedule(AgentSchedule {
            schedule_id: format!("sched_{}", uuid::Uuid::now_v7().simple()),
            room_id: room_id.to_string(),
            agent_id: worker_id.to_string(),
            title: title.to_string(),
            task_prompt: task_prompt.to_string(),
            spec: AgentScheduleSpec::Interval {
                interval_seconds: 3600,
            },
            schedule_summary: "every 3600s".to_string(),
            delivery_mode: ScheduleDeliveryMode::Pending,
            enabled: true,
            max_runs: None,
            run_count: 0,
            last_run_at: None,
            next_run_at: Some(now + chrono::Duration::seconds(3600)),
            last_status: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
    let resp = http
        .post(format!(
            "{chat_base}/api/v1/agents/{worker_id}/schedules/{}/run",
            sched.schedule_id
        ))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert!(
        resp.status().is_success(),
        "run schedule {title} failed: {}",
        resp.status()
    );
}

async fn wait_for_room_msg(
    http: &reqwest::Client,
    chat_base: &str,
    token: &str,
    room_id: &str,
    needle: &str,
) -> bool {
    for _ in 0..80 {
        let detail: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if detail.messages.iter().any(|m| m.content.contains(needle)) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

async fn wait_all_idle(http: &reqwest::Client, chat_base: &str, token: &str, room_id: &str) {
    for _ in 0..80 {
        let detail: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if detail
            .agents
            .iter()
            .all(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("agents did not return to Idle in time");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_speak_supervision_agent_to_agent_and_mid_turn_realtime_upgrade() {
    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");

    let ragents_token = "ragents-supervision-token";
    let mut exts = ApiServerExtensions::new();
    exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new(ragents_token)));

    let api_store = SqliteStore::open_in_memory().unwrap();
    install_test_cluster_wasm(&api_store, "chatroom:chatroom", &chatroom_wasm_path());
    let apiserver_state =
        ApiServerState::new(api_store, DEFAULT_LEASE_TTL_MS).with_extensions(exts);
    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = serve_tcp(api_listener, apiserver_state, cancel.clone())
        .await
        .unwrap();
    let ragents_url = format!("http://{api_addr}");

    let nudges_seen = Arc::new(Mutex::new(Vec::new()));
    let blocked_schedule_entered = Arc::new(tokio::sync::Notify::new());
    let blocked_schedule_release = Arc::new(tokio::sync::Notify::new());
    let spoke_then_blocked_entered = Arc::new(tokio::sync::Notify::new());
    let spoke_then_blocked_release = Arc::new(tokio::sync::Notify::new());
    let model_backend = Arc::new(SupervisionModelBackend {
        nudges_seen: nudges_seen.clone(),
        worker_silent_once: AtomicUsize::new(0),
        lead_summary_silent_once: AtomicUsize::new(0),
        hold_after_initial_speak: AtomicUsize::new(0),
        blocked_schedule_entered: blocked_schedule_entered.clone(),
        blocked_schedule_release: blocked_schedule_release.clone(),
        spoke_then_blocked_entered: spoke_then_blocked_entered.clone(),
        spoke_then_blocked_release: spoke_then_blocked_release.clone(),
    });

    let mut models = BTreeMap::new();
    models.insert(
        "gpt-4.1-mini".to_string(),
        LocalModelConfig {
            base_url: "http://127.0.0.1:9/v1".to_string(),
            api_key: Some("sk-test".to_string()),
            api_key_env: None,
            extra_headers: BTreeMap::new(),
            default_temperature: Some(0.0),
            default_max_output_tokens: Some(1024),
        },
    );

    let daemon_cfg = DaemonConfig {
        node_id: NodeId::new("node-supervision"),
        server_url: ragents_url.clone(),
        auth_token: Some(ragents_token.to_string()),
        executor_mode: ExecutorMode::InProcess,
        max_concurrent_runners: 4,
        max_turns: None,
        max_tool_calls_per_turn: ragents_daemon::DEFAULT_MAX_TOOL_CALLS_PER_TURN,
        default_system_prompt: "You are a helpful agent.".to_string(),
        default_model: Some("gpt-4.1-mini".to_string()),
        temp_root_dir: tmp.path().join("daemon_tmp"),
        extensions_dir: tmp.path().join("daemon_extensions"),
        max_cached_extension_versions: 3,
        allowed_workspace_dirs: default_allowed_workspace_dirs(),
        labels: BTreeMap::new(),
        taints: vec![],
        auto_discover_models: false,
        use_cluster_models: true,
        models,
        default_permissions: PermissionPolicyLayer::default(),
        parallel: Default::default(),
    };
    let daemon = AgentDaemon::new(daemon_cfg).with_model_backend(model_backend);
    daemon.start(cancel.clone()).await.unwrap();

    let chat_auth_token = "chat-supervision-secret";
    let chat_store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let chat_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_local_addr = chat_listener.local_addr().unwrap();
    let callback_base_url = format!("http://{chat_local_addr}");

    let ragents_client =
        RagentsClient::new(ragents_url).with_auth_token(Some(ragents_token.to_string()));
    let coordinator = RoomCoordinator::new(
        chat_store.clone(),
        ragents_client.clone(),
        callback_base_url,
    );
    coordinator.spawn_background_watcher(cancel.clone());

    let chat_state = ChatServerState::new(coordinator.clone(), Some(chat_auth_token.to_string()));
    let chat_addr = serve_chat_tcp(chat_listener, chat_state, cancel.clone())
        .await
        .unwrap();
    let chat_base = format!("http://{chat_addr}");
    let http = reqwest::Client::new();

    let created_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "SupervisionRoom".to_string(),
            description: String::new(),
            default_agent_name: Some("Lead".to_string()),
            default_agent_role: Some("主导者".to_string()),
            default_agent_persona: Some("You are @Lead.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: None,
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let room_id = created_room.room.room_id.clone();

    let worker: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/agents"))
        .bearer_auth(chat_auth_token)
        .json(&CreateAgentRequest {
            name: "Worker".to_string(),
            role_title: "执行者".to_string(),
            avatar: "🛠️".to_string(),
            persona_prompt: "You are @Worker.".to_string(),
            model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: None,
            room_lock_secs: None,
            initial_context_limit: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let worker_id = worker.agent_id.clone();

    // 1. Agent -> Agent delegation & report-back summary supervision
    post_room_msg(
        &http,
        &chat_base,
        chat_auth_token,
        &room_id,
        "DELEGATE_TASK",
        &["Lead"],
        true,
    )
    .await;

    assert!(
        wait_for_room_msg(
            &http,
            &chat_base,
            chat_auth_token,
            &room_id,
            "LEAD_FINAL_SUMMARY_FOR_USER",
        )
        .await,
        "Agent-triggered Worker AND Lead report-back must both be supervised and summarize back to user"
    );
    wait_all_idle(&http, &chat_base, chat_auth_token, &room_id).await;
    let nudges_after_step1 = nudges_seen.lock().unwrap().clone();
    assert_eq!(nudges_after_step1.len(), 2, "got {nudges_after_step1:?}");
    assert!(nudges_after_step1.iter().any(|(t, _)| t == "Worker"));
    assert!(nudges_after_step1.iter().any(|(t, _)| t == "Lead"));

    // 2. Optional silent exit after 1 Auto-Nudge (no infinite nudge loop!)
    post_room_msg(
        &http,
        &chat_base,
        chat_auth_token,
        &room_id,
        "OPTIONAL_SILENT_ACK",
        &["Worker"],
        true,
    )
    .await;

    for _ in 0..60 {
        if nudges_seen.lock().unwrap().len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    wait_all_idle(&http, &chat_base, chat_auth_token, &room_id).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        nudges_seen.lock().unwrap().len(),
        3,
        "Agent remaining silent after 1 Auto-Nudge must NOT trigger a second nudge"
    );
    let flow_logs = coordinator.get_room_flow_logs(&room_id);
    assert!(
        flow_logs.iter().any(|l| l.status.contains("[🤫 静默结束]")),
        "Silent completion after nudge must log [🤫 静默结束], got {:?}",
        flow_logs
    );

    // 3. Unsupervised Idle Peek + Silent Schedule must NOT trigger Auto-Nudge
    let _: Room = http
        .patch(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            peek_enabled: Some(true),
            interject_enabled: Some(true),
            mute_probability: Some(0),
            peek_idle_secs: Some(1),
            peek_msg_interval: Some(1),
            peek_idle_mode: Some(PeekIdleMode::Global),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    post_room_msg(
        &http,
        &chat_base,
        chat_auth_token,
        &room_id,
        "NO_MENTION_PEEK_SILENT",
        &[],
        false,
    )
    .await;

    for _ in 0..60 {
        if coordinator
            .get_room_flow_logs(&room_id)
            .iter()
            .any(|l| l.status.contains("[👀 窥屏完毕]"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    wait_all_idle(&http, &chat_base, chat_auth_token, &room_id).await;

    let _: Room = http
        .patch(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            peek_enabled: Some(false),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Pure silent schedule
    insert_and_run_interval_schedule(
        &coordinator,
        &http,
        &chat_base,
        chat_auth_token,
        &room_id,
        &worker_id,
        "SilentCheck",
        "SILENT_SCHEDULE_CHECK",
    )
    .await;
    wait_all_idle(&http, &chat_base, chat_auth_token, &room_id).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        nudges_seen.lock().unwrap().len(),
        3,
        "Unsupervised Idle Peek and Schedule turns must NOT trigger Auto-Nudge"
    );

    // 4. Non-supervised Schedule interrupted mid-turn by Realtime user message -> MUST upgrade to supervised!
    insert_and_run_interval_schedule(
        &coordinator,
        &http,
        &chat_base,
        chat_auth_token,
        &room_id,
        &worker_id,
        "BlockedScheduleForUpgrade",
        "BLOCKED_SCHEDULE_FOR_REALTIME_UPGRADE",
    )
    .await;

    tokio::time::timeout(Duration::from_secs(15), blocked_schedule_entered.notified())
        .await
        .expect("blocked schedule activation must enter model backend");

    // Inject Realtime @Worker message while the Schedule activation is running!
    post_room_msg(
        &http,
        &chat_base,
        chat_auth_token,
        &room_id,
        "REALTIME_INTERJECT_DURING_SCHEDULE",
        &["Worker"],
        true,
    )
    .await;

    // Release the blocked schedule turn -> drains Realtime mid-activation -> forgets speak -> Auto-Nudge triggers!
    blocked_schedule_release.notify_waiters();

    assert!(
        wait_for_room_msg(
            &http,
            &chat_base,
            chat_auth_token,
            &room_id,
            "UPGRADED_SCHEDULE_REPLY_AFTER_NUDGE",
        )
        .await,
        "Schedule interrupted mid-turn by Realtime message must dynamically enable speak supervision"
    );
    wait_all_idle(&http, &chat_base, chat_auth_token, &room_id).await;

    let final_flow_logs = coordinator.get_room_flow_logs(&room_id);
    assert!(
        final_flow_logs
            .iter()
            .any(|l| l.status.contains("[⚡ 实时互动升级]")),
        "Mid-turn Realtime interjection during schedule must log [⚡ 实时互动升级], got {:?}",
        final_flow_logs
    );

    // 5. Agent already spoke once in Turn 1, then receives mid-turn Realtime interjection -> resets `spoke`
    post_room_msg(
        &http,
        &chat_base,
        chat_auth_token,
        &room_id,
        "SPOKE_BEFORE_REALTIME_INTERJECT",
        &["Worker"],
        true,
    )
    .await;
    tokio::time::timeout(
        Duration::from_secs(15),
        spoke_then_blocked_entered.notified(),
    )
    .await
    .expect("worker must finish Turn 1 speak and pause in Turn 2");

    post_room_msg(
        &http,
        &chat_base,
        chat_auth_token,
        &room_id,
        "SECOND_REALTIME_AFTER_SPEAK",
        &["Worker"],
        true,
    )
    .await;
    spoke_then_blocked_release.notify_waiters();

    assert!(
        wait_for_room_msg(
            &http,
            &chat_base,
            chat_auth_token,
            &room_id,
            "RECOVERED_AFTER_RESET_SPOKE_NUDGE",
        )
        .await,
        "Mid-turn Realtime interjection after prior chatroom_speak must reset spoke=false and re-nudge"
    );
    wait_all_idle(&http, &chat_base, chat_auth_token, &room_id).await;

    // 6. Verify Worker's consecutive Auto-Nudges did not repeat identical wording
    let worker_nudges: Vec<String> = nudges_seen
        .lock()
        .unwrap()
        .iter()
        .filter(|(t, _)| t == "Worker")
        .map(|(_, txt)| txt.clone())
        .collect();
    assert_eq!(worker_nudges.len(), 4);
    for pair in worker_nudges.windows(2) {
        assert_ne!(
            pair[0], pair[1],
            "Consecutive nudges for same agent must vary"
        );
    }

    cancel.cancel();
}
