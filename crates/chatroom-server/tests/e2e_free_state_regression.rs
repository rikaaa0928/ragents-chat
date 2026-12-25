#![allow(unused_imports)]
mod common;

use async_trait::async_trait;
use chatroom_server::*;
use openresponses_rust::{
    CreateResponseBody, FunctionCallStatus, Input, Item, MessageContent, MessageRole,
    ResponseResource,
};
use ragents_apiserver::{
    serve_tcp, ApiServerExtensions, ApiServerState, ClusterExtensionCatalog, SqliteStore,
    StaticTokenAuthnPlugin, DEFAULT_LEASE_TTL_MS,
};
use ragents_client::RagentsClient;
use ragents_core::{make_openresponses_resource, CoreError, ModelBackend, ModelEndpointConfig};
use ragents_daemon::{
    default_allowed_workspace_dirs, parse_workspace_dirs_csv, AgentDaemon, DaemonConfig,
    ExecutorMode, LocalModelConfig,
};
use ragents_protocol::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use common::*;

struct FreeStateRegressionBackend {
    peek_entered: Arc<tokio::sync::Notify>,
    peek_release: Arc<tokio::sync::Notify>,
    peek_released: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl ModelBackend for FreeStateRegressionBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        let mut all_user_texts = Vec::new();
        let mut last_tool_name = String::new();
        let mut last_item_is_tool_output = false;

        if let Some(Input::Items(ref items)) = request.input {
            for item in items {
                match item {
                    Item::Message { role, content, .. } if *role == MessageRole::User => {
                        let mut txt = String::new();
                        for part in content {
                            match part {
                                MessageContent::InputText { text }
                                | MessageContent::OutputText { text, .. }
                                | MessageContent::PlainText { text } => txt.push_str(text),
                                _ => {}
                            }
                        }
                        all_user_texts.push(txt);
                        last_item_is_tool_output = false;
                    }
                    Item::FunctionCallOutput { call_id, .. } => {
                        last_item_is_tool_output = true;
                        for prev in items {
                            if let Item::FunctionCall {
                                call_id: fc_id,
                                name,
                                ..
                            } = prev
                            {
                                if fc_id == call_id {
                                    last_tool_name = name.clone();
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        let latest_user = all_user_texts.last().cloned().unwrap_or_default();

        if latest_user.contains("[Chatroom Unread Peek") && latest_user.contains("(Muted") {
            self.peek_entered.notify_waiters();
            while !self.peek_released.load(Ordering::SeqCst) {
                let notified = self.peek_release.notified();
                if self.peek_released.load(Ordering::SeqCst) {
                    break;
                }
                notified.await;
            }
            return Ok(make_openresponses_resource(
                "resp_free_reg_peek",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Silent peek observation complete.")],
                None,
            ));
        }

        if last_item_is_tool_output && last_tool_name == "shell" {
            let msg = if all_user_texts.iter().any(|t| t.contains("START_SHORT_BG")) {
                "SHORT_BG_LAUNCHED"
            } else {
                "LONG_BG_LAUNCHED"
            };
            return Ok(make_openresponses_resource(
                "resp_free_reg_speak_bg",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_speak_bg".into()),
                    call_id: format!("call_speak_bg_{}", uuid::Uuid::now_v7()),
                    name: "chatroom_speak".into(),
                    arguments: json!({ "content": msg }).to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        if last_item_is_tool_output && last_tool_name == "chatroom_speak" {
            return Ok(make_openresponses_resource(
                "resp_free_reg_done",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Turn finished.")],
                None,
            ));
        }

        if latest_user.contains("START_LONG_BG") {
            return Ok(make_openresponses_resource(
                "resp_free_reg_shell_long",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_shell_long".into()),
                    call_id: format!("call_shell_long_{}", uuid::Uuid::now_v7()),
                    name: "shell".into(),
                    arguments: json!({
                        "command": "sleep 30",
                        "wait": false,
                        "lifecycle": "session"
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        if latest_user.contains("START_SHORT_BG") {
            return Ok(make_openresponses_resource(
                "resp_free_reg_shell_short",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_shell_short".into()),
                    call_id: format!("call_shell_short_{}", uuid::Uuid::now_v7()),
                    name: "shell".into(),
                    arguments: json!({
                        "command": "sh -c 'sleep 2; echo NATURAL_BG_DONE'",
                        "wait": false,
                        "lifecycle": "session"
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        let reply = if latest_user.contains("Background Process Exited") {
            "NATURAL_BG_REPORTED"
        } else if latest_user.contains("ROOM_B_CHECK_BG") {
            "BG_ROOM_B_REPLY"
        } else if latest_user.contains("ROOM_B_CHECK_PEEK") {
            "PEEK_ROOM_B_REPLY"
        } else {
            "GENERIC_REPLY"
        };

        Ok(make_openresponses_resource(
            "resp_free_reg_speak",
            "gpt-4.1-mini",
            vec![Item::FunctionCall {
                id: Some("fc_speak_reply".into()),
                call_id: format!("call_speak_reply_{}", uuid::Uuid::now_v7()),
                name: "chatroom_speak".into(),
                arguments: json!({ "content": reply }).to_string(),
                status: Some(FunctionCallStatus::Completed),
            }],
            None,
        ))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_free_state_blocks_during_silent_peek_and_background_processes_and_counts_idle_after_exit(
) {
    let shell_wasm_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../ragents/extensions/shell/target/wasm32-wasip2/release/ragent_shell_extension.wasm");
    if !shell_wasm_path.exists() {
        return;
    }

    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws_root = tmp.path().join("ws");
    std::fs::create_dir_all(&ws_root).unwrap();

    let ragents_token = "ragents-free-reg-token";
    let mut exts = ApiServerExtensions::new();
    exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new(ragents_token)));

    let api_store = SqliteStore::open_in_memory().unwrap();
    install_test_cluster_wasm(&api_store, "chatroom:chatroom", &chatroom_wasm_path());
    install_test_cluster_wasm(&api_store, "shell", &shell_wasm_path);
    let apiserver_state =
        ApiServerState::new(api_store, DEFAULT_LEASE_TTL_MS).with_extensions(exts);
    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = serve_tcp(api_listener, apiserver_state, cancel.clone())
        .await
        .unwrap();
    let ragents_url = format!("http://{api_addr}");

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

    let mut allowed_dirs = default_allowed_workspace_dirs();
    allowed_dirs.push(ws_root.clone());

    let peek_entered = Arc::new(tokio::sync::Notify::new());
    let peek_release = Arc::new(tokio::sync::Notify::new());
    let peek_released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let daemon_cfg = DaemonConfig {
        node_id: NodeId::new("node-free-reg"),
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
        allowed_workspace_dirs: allowed_dirs,
        labels: BTreeMap::new(),
        taints: vec![],
        auto_discover_models: false,
        use_cluster_models: true,
        models,
        default_permissions: PermissionPolicyLayer::default(),
        parallel: Default::default(),
    };
    let daemon =
        AgentDaemon::new(daemon_cfg).with_model_backend(Arc::new(FreeStateRegressionBackend {
            peek_entered: peek_entered.clone(),
            peek_release: peek_release.clone(),
            peek_released: peek_released.clone(),
        }));
    daemon.start(cancel.clone()).await.unwrap();

    let chat_auth_token = "chat-free-reg-secret";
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
    let chat_state = ChatServerState::new(coordinator.clone(), Some(chat_auth_token.to_string()));
    let chat_addr = serve_chat_tcp(chat_listener, chat_state, cancel.clone())
        .await
        .unwrap();
    let chat_base = format!("http://{chat_addr}");
    let http = reqwest::Client::new();

    // =========================================================================
    // Part 1: Active activation without `@mention` and without `chatroom_speak`
    //         must NOT be reported or dispatched as `free`.
    // =========================================================================
    let room_peek_a: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "PeekRoomA".to_string(),
            description: String::new(),
            default_agent_name: Some("Sentinel".to_string()),
            default_agent_role: Some("观察者".to_string()),
            default_agent_persona: Some("You are @Sentinel.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-free-reg".to_string()),
            workspace_path: Some(ws_root.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let peek_room_a_id = room_peek_a.room.room_id.clone();
    let sentinel_id = room_peek_a.agents[0].agent_id.clone();

    // Add a second agent (`Anchor`) so unmentioned Human messages stay unmentioned (no single-chat auto-mention)
    let _anchor: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/rooms/{peek_room_a_id}/agents"))
        .bearer_auth(chat_auth_token)
        .json(&CreateAgentRequest {
            name: "Anchor".to_string(),
            role_title: "锚点".to_string(),
            avatar: "⚓".to_string(),
            persona_prompt: "You are @Anchor.".to_string(),
            model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: None,
            room_lock_secs: Some(60),
            initial_context_limit: Some(10),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let room_peek_b: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "PeekRoomB".to_string(),
            description: String::new(),
            default_agent_name: Some("HelperB".to_string()),
            default_agent_role: Some("助手".to_string()),
            default_agent_persona: Some("You are @HelperB.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-free-reg".to_string()),
            workspace_path: Some(ws_root.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let peek_room_b_id = room_peek_b.room.room_id.clone();

    let attach_resp = http
        .post(format!(
            "{chat_base}/api/v1/rooms/{peek_room_b_id}/agents/attach"
        ))
        .bearer_auth(chat_auth_token)
        .json(&AttachAgentToRoomRequest {
            agent_id: sentinel_id.clone(),
            initial_context_limit: Some(10),
        })
        .send()
        .await
        .unwrap();
    assert!(attach_resp.status().is_success());

    // Release Sentinel first so Sentinel starts Free (`room_locked_until = None`),
    // then enable muted PerAgent peek in PeekRoomA so Anchor stays silent (locked to Anchor's message? No, Anchor didn't receive it? Wait: Anchor gets peeked too, so lock Anchor or let both peek).
    let _: serde_json::Value = http
        .patch(format!("{chat_base}/api/v1/rooms/{peek_room_a_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            name: None,
            description: None,
            node_id: None,
            peek_enabled: Some(true),
            peek_idle_mode: Some(PeekIdleMode::PerAgent),
            peek_idle_secs: Some(1),
            peek_msg_interval: Some(1),
            interject_enabled: Some(false),
            mute_probability: Some(100),
            max_agent_relay_depth: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let released_sentinel: RoomAgentPublic = http
        .post(format!(
            "{chat_base}/api/v1/agents/{sentinel_id}/release-lock"
        ))
        .bearer_auth(chat_auth_token)
        .json(&ReleaseAgentLockRequest {
            cancel_active: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(released_sentinel.is_free);

    // Post unmentioned broadcast -> Sentinel enters muted peek activation without @Sentinel and without speaking
    let _: RoomMessage = http
        .post(format!(
            "{chat_base}/api/v1/rooms/{peek_room_a_id}/messages"
        ))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "Broadcast without mention while Sentinel is free".to_string(),
            mentions: vec![],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(15), peek_entered.notified())
        .await
        .expect("Sentinel should enter muted peek activation");

    let mut sentinel_mid_peek: Option<RoomAgentPublic> = None;
    for _ in 0..80 {
        let ag: RoomAgentPublic = http
            .get(format!("{chat_base}/api/v1/agents/{sentinel_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if ag.runtime_state == AgentRuntimeState::Thinking && ag.active_activation_id.is_some() {
            sentinel_mid_peek = Some(ag);
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let sentinel_mid_peek =
        sentinel_mid_peek.expect("Sentinel must reach Thinking during muted peek");
    assert_eq!(sentinel_mid_peek.runtime_state, AgentRuntimeState::Thinking);
    assert!(sentinel_mid_peek.active_activation_id.is_some());
    assert!(
        sentinel_mid_peek.is_locked && !sentinel_mid_peek.is_free,
        "Agent with live non-@ non-speaking activation MUST NOT be free: {sentinel_mid_peek:?}"
    );
    assert!(
        sentinel_mid_peek.room_locked_until.is_none(),
        "room_locked_until must be masked while activation is running"
    );

    // While live activation is running, @mentioning Sentinel in PeekRoomB and polling free dispatch
    // MUST NOT migrate Sentinel away from PeekRoomA!
    let _: RoomMessage = http
        .post(format!(
            "{chat_base}/api/v1/rooms/{peek_room_b_id}/messages"
        ))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Sentinel ROOM_B_CHECK_PEEK".to_string(),
            mentions: vec!["Sentinel".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    coordinator.poll_free_agents_and_expirations().await;
    let sentinel_still_here: RoomAgentPublic = http
        .get(format!("{chat_base}/api/v1/agents/{sentinel_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        sentinel_still_here.active_room_id.as_deref(),
        Some(peek_room_a_id.as_str())
    );
    assert!(!sentinel_still_here.is_free);

    let dm_during_peek = http
        .post(format!(
            "{chat_base}/api/v1/agents/{sentinel_id}/private-room"
        ))
        .bearer_auth(chat_auth_token)
        .json(&CreatePrivateRoomRequest::default())
        .send()
        .await
        .unwrap();
    assert_eq!(dm_during_peek.status().as_u16(), 409);

    // Let muted peek finish -> Sentinel is now completely idle + Free -> auto-dispatches to PeekRoomB!
    peek_released.store(true, Ordering::SeqCst);
    peek_release.notify_waiters();
    let mut moved_to_peek_b = false;
    for _ in 0..120 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{peek_room_b_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.messages
            .iter()
            .any(|m| m.content.contains("PEEK_ROOM_B_REPLY"))
        {
            moved_to_peek_b = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    assert!(
        moved_to_peek_b,
        "After silent peek activation completes, pre-existing Free Sentinel should dispatch to PeekRoomB"
    );

    // =========================================================================
    // Part 2: Running `ProcessLifecycle::Session` background process with NO
    //         active activation (`Idle`) MUST prevent `free` even after
    //         `room_lock_secs` elapses, defer idle countdown until exit, and
    //         only transition to `Free` after process exits + `room_lock_secs` idle!
    // =========================================================================
    let room_bg_a: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "BgRoomA".to_string(),
            description: String::new(),
            default_agent_name: Some("Runner".to_string()),
            default_agent_role: Some("后台执行者".to_string()),
            default_agent_persona: Some("You are @Runner.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-free-reg".to_string()),
            workspace_path: Some(ws_root.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bg_room_a_id = room_bg_a.room.room_id.clone();
    let runner_id = room_bg_a.agents[0].agent_id.clone();

    // Configure 2-second idle lock timeout on Runner
    let patched_runner: RoomAgentPublic = http
        .patch(format!("{chat_base}/api/v1/agents/{runner_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchAgentRequest {
            role_title: None,
            model: None,
            persona_prompt: None,
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            room_lock_secs: Some(Some(2)),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patched_runner.effective_room_lock_secs, 2);

    let room_bg_b: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "BgRoomB".to_string(),
            description: String::new(),
            default_agent_name: Some("HelperBgB".to_string()),
            default_agent_role: Some("助手".to_string()),
            default_agent_persona: Some("You are @HelperBgB.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-free-reg".to_string()),
            workspace_path: Some(ws_root.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bg_room_b_id = room_bg_b.room.room_id.clone();

    let attach_bg_b = http
        .post(format!(
            "{chat_base}/api/v1/rooms/{bg_room_b_id}/agents/attach"
        ))
        .bearer_auth(chat_auth_token)
        .json(&AttachAgentToRoomRequest {
            agent_id: runner_id.clone(),
            initial_context_limit: Some(10),
        })
        .send()
        .await
        .unwrap();
    assert!(attach_bg_b.status().is_success());

    // Start `sleep 30` background process (Session lifecycle) in BgRoomA
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{bg_room_a_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Runner START_LONG_BG".to_string(),
            mentions: vec!["Runner".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let mut long_bg_launched = false;
    for _ in 0..120 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{bg_room_a_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.messages
            .iter()
            .any(|m| m.content.contains("LONG_BG_LAUNCHED"))
            && d.agents[0].runtime_state == AgentRuntimeState::Idle
        {
            long_bg_launched = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    assert!(
        long_bg_launched,
        "Runner must launch sleep 30 and return activation to Idle"
    );

    // Sleep longer than `room_lock_secs = 2` while background process is STILL running (no live activation)
    tokio::time::sleep(Duration::from_millis(2400)).await;

    // Also post @Runner in BgRoomB and trigger poll_free_agents_and_expirations!
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{bg_room_b_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Runner ROOM_B_CHECK_BG".to_string(),
            mentions: vec!["Runner".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    coordinator.poll_free_agents_and_expirations().await;

    let runner_with_bg: RoomAgentPublic = http
        .get(format!("{chat_base}/api/v1/agents/{runner_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(runner_with_bg.runtime_state, AgentRuntimeState::Idle);
    assert!(runner_with_bg.active_activation_id.is_none());
    assert_eq!(runner_with_bg.running_background_process_count, 1);
    assert!(
        runner_with_bg.is_locked && !runner_with_bg.is_free,
        "Agent with running background process MUST NOT become Free even with no active activation and elapsed > room_lock_secs: {runner_with_bg:?}"
    );
    assert!(
        runner_with_bg.room_locked_until.is_none(),
        "Idle lock countdown MUST NOT start while background process is still running: {:?}",
        runner_with_bg.room_locked_until
    );
    assert_eq!(
        runner_with_bg.active_room_id.as_deref(),
        Some(bg_room_a_id.as_str()),
        "Runner must NOT migrate to BgRoomB while background process is running"
    );

    let dm_during_bg = http
        .post(format!(
            "{chat_base}/api/v1/agents/{runner_id}/private-room"
        ))
        .bearer_auth(chat_auth_token)
        .json(&CreatePrivateRoomRequest::default())
        .send()
        .await
        .unwrap();
    assert_eq!(dm_during_bg.status().as_u16(), 409);

    // Stop the background process -> idle timer (2s) MUST start ONLY NOW (NOT immediately Free!)
    let procs_resp: ListSessionProcessesResponse = http
        .get(format!("{chat_base}/api/v1/agents/{runner_id}/processes"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(procs_resp.processes.len(), 1);
    let bg_pid = procs_resp.processes[0].process_id.clone();

    let stop_resp: StopAgentProcessResponse = http
        .post(format!(
            "{chat_base}/api/v1/agents/{runner_id}/processes/{bg_pid}/stop"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(stop_resp.stop_result.ok);

    let runner_just_stopped: RoomAgentPublic = http
        .get(format!("{chat_base}/api/v1/agents/{runner_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(runner_just_stopped.running_background_process_count, 0);
    assert!(
        runner_just_stopped.is_locked && !runner_just_stopped.is_free,
        "Agent must remain locked for configured room_lock_secs=2 immediately after background process stops"
    );
    assert!(
        runner_just_stopped.room_locked_until.is_some(),
        "room_locked_until countdown must begin once background process finishes"
    );

    // Wait for the 2s complete-idle countdown to expire, then poll -> Runner becomes Free and dispatches to BgRoomB!
    tokio::time::sleep(Duration::from_millis(2300)).await;
    coordinator.poll_free_agents_and_expirations().await;

    let mut runner_replied_b = false;
    for _ in 0..120 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{bg_room_b_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.messages
            .iter()
            .any(|m| m.content.contains("BG_ROOM_B_REPLY"))
            && d.agents
                .iter()
                .find(|a| a.agent_id == runner_id)
                .is_some_and(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            runner_replied_b = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    assert!(
        runner_replied_b,
        "Runner should transition to Free and auto-dispatch to BgRoomB once background process exits and room_lock_secs elapses"
    );

    // =========================================================================
    // Part 3: Natural exit of a `ProcessLifecycle::Session` background process
    //         stays locked during execution + follow-up activation, then starts
    //         `room_lock_secs = 2` idle timer only after natural exit + follow-up!
    // =========================================================================
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{bg_room_b_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Runner START_SHORT_BG".to_string(),
            mentions: vec!["Runner".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Wait for Turn 1 to finish while short background process (`sleep 2`) is still running
    let mut short_launched = false;
    for _ in 0..120 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{bg_room_b_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.messages
            .iter()
            .any(|m| m.content.contains("SHORT_BG_LAUNCHED"))
            && d.agents
                .iter()
                .find(|a| a.agent_id == runner_id)
                .is_some_and(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            short_launched = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(short_launched);

    let runner_mid_short: RoomAgentPublic = http
        .get(format!("{chat_base}/api/v1/agents/{runner_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    if runner_mid_short.running_background_process_count > 0 {
        assert!(runner_mid_short.is_locked && !runner_mid_short.is_free);
        assert!(runner_mid_short.room_locked_until.is_none());
    }

    // Wait for natural background process exit + post-exit follow-up activation completion
    let mut natural_reported = false;
    for _ in 0..160 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{bg_room_b_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.messages
            .iter()
            .any(|m| m.content.contains("NATURAL_BG_REPORTED"))
            && d.agents
                .iter()
                .find(|a| a.agent_id == runner_id)
                .is_some_and(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            natural_reported = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    assert!(
        natural_reported,
        "natural background exit should trigger follow-up turn"
    );

    // Immediately after natural exit + follow-up turn finishes: locked with fresh 2s countdown
    let runner_after_natural: RoomAgentPublic = http
        .get(format!("{chat_base}/api/v1/agents/{runner_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(runner_after_natural.running_background_process_count, 0);
    assert!(runner_after_natural.is_locked && !runner_after_natural.is_free);
    assert!(runner_after_natural.room_locked_until.is_some());

    // After 2.3s of complete idle + poll -> Free!
    tokio::time::sleep(Duration::from_millis(2300)).await;
    coordinator.poll_free_agents_and_expirations().await;
    let runner_final: RoomAgentPublic = http
        .get(format!("{chat_base}/api/v1/agents/{runner_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        runner_final.is_free && !runner_final.is_locked,
        "Runner must become Free after complete idle > room_lock_secs: {runner_final:?}"
    );

    cancel.cancel();
}
