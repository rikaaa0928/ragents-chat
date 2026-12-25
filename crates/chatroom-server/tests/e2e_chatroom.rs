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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_end_to_end_chatroom_single_and_group_chat_peek_interject_and_inspector() {
    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");

    // 1. Start `ragents-apiserver` protected by `StaticTokenAuthnPlugin`
    let ragents_token = "ragents-cluster-secret-token";
    let mut exts = ApiServerExtensions::new();
    exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new(ragents_token)));

    let store = SqliteStore::open_in_memory().expect("in-memory ragents store");
    install_test_cluster_wasm(&store, "chatroom:chatroom", &chatroom_wasm_path());
    let apiserver_state =
        ApiServerState::new(store.clone(), DEFAULT_LEASE_TTL_MS).with_extensions(exts);
    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = serve_tcp(api_listener, apiserver_state, cancel.clone())
        .await
        .unwrap();
    let ragents_url = format!("http://{api_addr}");

    // 2. Start `ragents-daemon` connected to `ragents-apiserver` with `ExecutorMode::InProcess`
    let seen_tools = Arc::new(Mutex::new(Vec::new()));
    let forgot_speak_once = Arc::new(AtomicUsize::new(0));
    let model_backend = Arc::new(ChatroomTestModelBackend {
        seen_tools_by_prompt: seen_tools.clone(),
        forgot_speak_once: forgot_speak_once.clone(),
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
        node_id: NodeId::new("node-chat-test"),
        server_url: ragents_url.clone(),
        auth_token: Some(ragents_token.to_string()),
        executor_mode: ExecutorMode::InProcess,
        max_concurrent_runners: 8,
        max_turns: None,
        max_tool_calls_per_turn: ragents_daemon::DEFAULT_MAX_TOOL_CALLS_PER_TURN,
        default_system_prompt: "You are a helpful agent.".to_string(),
        default_model: Some("gpt-4.1-mini".to_string()),
        temp_root_dir: tmp.path().join("daemon_tmp"),
        extensions_dir: tmp.path().join("daemon_extensions"),
        max_cached_extension_versions: 3,
        allowed_workspace_dirs: parse_workspace_dirs_csv("/a/b/c,/a/b/d"),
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

    // 3. Start `chatroom-server` protected by `chat_auth_token`
    let chat_auth_token = "chat-web-secret-888";
    let chat_store =
        ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).expect("chatroom in-memory store");
    let chat_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_local_addr = chat_listener.local_addr().unwrap();
    let callback_base_url = format!("http://{chat_local_addr}");

    let ragents_client =
        RagentsClient::new(ragents_url).with_auth_token(Some(ragents_token.to_string()));
    let coordinator = RoomCoordinator::new(
        chat_store.clone(),
        ragents_client.clone(),
        callback_base_url.clone(),
    );
    let chat_state = ChatServerState::new(coordinator.clone(), Some(chat_auth_token.to_string()));
    let chat_addr = serve_chat_tcp(chat_listener, chat_state, cancel.clone())
        .await
        .unwrap();
    let chat_base = format!("http://{chat_addr}");
    let http = reqwest::Client::new();

    // 4. Verify Tier-1 Auth on `chatroom-server`: unauthenticated request returns 401
    let unauth_resp = http
        .get(format!("{chat_base}/api/v1/rooms"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_resp.status().as_u16(), 401);

    // Verify centralized model catalog endpoints on `chatroom-server`
    let models_list: ragents_protocol::ClusterModelsResponse = http
        .get(format!("{chat_base}/api/v1/models"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(models_list.models.iter().any(|m| m.id == "gpt-4.1-mini"));

    let models_refreshed: ragents_protocol::ClusterModelsResponse = http
        .post(format!("{chat_base}/api/v1/models/refresh"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(models_refreshed
        .models
        .iter()
        .any(|m| m.id == "gpt-4.1-mini"));

    // 5. Create a room with 1 default agent (`@Assistant`)
    let created_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "研发协作室".to_string(),
            description: "测试单聊与群聊".to_string(),
            default_agent_name: Some("Assistant".to_string()),
            default_agent_role: Some("主力研发助手".to_string()),
            default_agent_persona: Some("You are @Assistant.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: Some("high".to_string()),
            reasoning_summary: Some("concise".to_string()),
            web_search: Some(true),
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
    assert_eq!(created_room.agents.len(), 1);
    let assistant_id = created_room.agents[0].agent_id.clone();

    // 6. Single-Chat Mode: Send a message without explicit `@` mentions.
    //    `chatroom-server` should auto-mention `@Assistant`, wake its Session, and `@Assistant`
    //    should call `chatroom_speak` via WASI 0.2 HTTP to post its reply!
    let human_msg: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "你好，请帮我看看架构设计！".to_string(),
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

    // Verify single-chat auto-mention
    assert_eq!(human_msg.mentions, vec!["Assistant".to_string()]);

    // Wait for `@Assistant` to reply in the chatroom via `chatroom_speak`
    let mut assistant_replied = false;
    for _ in 0..250 {
        let detail: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if detail.messages.len() >= 2 {
            let reply = &detail.messages[1];
            assert_eq!(reply.sender_kind, SenderKind::Agent);
            assert_eq!(reply.sender_name, "Assistant");
            assert!(reply.content.contains("收到你的点名提问"));
            // Ensure private thoughts did NOT leak into the chatroom
            assert!(!reply
                .content
                .contains("INTERNAL_PRIVATE_THOUGHT_DO_NOT_LEAK"));
            assistant_replied = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        assistant_replied,
        "@Assistant should reply via chatroom_speak"
    );

    // 7. Verify Read-Only Session Inspector CAN see `INTERNAL_PRIVATE_THOUGHT_DO_NOT_LEAK`
    let inspector: InspectorResponse = http
        .get(format!(
            "{chat_base}/api/v1/agents/{assistant_id}/inspector"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ctx_json = serde_json::to_string(&inspector.context).unwrap();
    assert!(
        ctx_json.contains("INTERNAL_PRIVATE_THOUGHT_DO_NOT_LEAK"),
        "Inspector must show private inner thoughts"
    );
    let eff_len = inspector
        .context
        .as_ref()
        .map(|c| c.effective_items.len())
        .unwrap_or(0);
    assert_eq!(
        inspector.item_timestamps.len(),
        eff_len,
        "Inspector item_timestamps must align 1-to-1 with effective_items"
    );
    assert!(
        inspector.item_timestamps.iter().any(|ts| !ts.is_empty()),
        "Inspector item_timestamps must preserve item timestamps even when events items are stripped"
    );

    // 8. Test Direct-@ Forgotten-Speak Auto-Nudge:
    //    Send `TEST_FORGET_SPEAK` to `@Assistant`. On turn 1 it forgets to call `chatroom_speak`,
    //    then `RoomCoordinator` sends 1 `[System Reminder for @Assistant]` nudge and it replies!
    let _ = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "TEST_FORGET_SPEAK 请回答这个问题".to_string(),
            mentions: vec!["Assistant".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: true,
        })
        .send()
        .await
        .unwrap();

    let mut nudge_succeeded = false;
    for _ in 0..50 {
        let detail: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if detail
            .messages
            .iter()
            .any(|m| m.content.contains("抱歉刚才忘了调用发言工具"))
        {
            nudge_succeeded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        nudge_succeeded,
        "Auto-nudge should remind silent @mentioned agent to speak"
    );

    // 9. Test `@Manager` Recruitment to upgrade from Single-Chat (1 Agent) to Group-Chat (2 Agents)
    let mgr_msg: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/recruit"))
        .bearer_auth(chat_auth_token)
        .json(&RecruitAgentRequest {
            requirement: "请招募一个安全审计专家 SecAuditor".to_string(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mgr_msg.sender_kind, SenderKind::Manager);
    assert!(mgr_msg.content.contains("@SecAuditor"));

    let detail_after_recruit: RoomDetailResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail_after_recruit.agents.len(), 2);
    assert!(detail_after_recruit
        .agents
        .iter()
        .any(|a| a.name == "SecAuditor"));

    // 10. Test Muted Peek (`mute_probability = 100`):
    //     Configure room with `peek_idle_secs = 1`, `mute_probability = 100`.
    //     When human posts a message without `@`, idle agents peek in MUTED mode (`chatroom_speak` stripped!).
    let _: Room = http
        .patch(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            peek_enabled: Some(true),
            peek_idle_secs: Some(1),
            peek_msg_interval: Some(1),
            interject_enabled: Some(true),
            mute_probability: Some(100),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Wait for agents to settle to Idle
    for _ in 0..30 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.agents
            .iter()
            .all(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    seen_tools.lock().unwrap().clear();

    let _ = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "这是一条不点名任何人的群公告（测试全员禁言窥屏）".to_string(),
            mentions: vec![],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap();

    // Wait for muted peek turns to execute
    let mut saw_muted_peek_without_speak_tool = false;
    let mut saw_manager_msg_inside_peek_context = false;
    for _ in 0..40 {
        {
            let guard = seen_tools.lock().unwrap();
            for (prompt, tools) in guard.iter() {
                if prompt.contains("[Chatroom Unread Peek") && prompt.contains("(Muted") {
                    assert!(
                        !tools.contains(&"chatroom_speak".to_string()),
                        "disabled_tools must strip chatroom_speak tool when muted!"
                    );
                    saw_muted_peek_without_speak_tool = true;
                    if prompt.contains("我已经为您招募了安全审计专家 @SecAuditor 入群！")
                    {
                        saw_manager_msg_inside_peek_context = true;
                    }
                }
            }
        }
        if saw_muted_peek_without_speak_tool && saw_manager_msg_inside_peek_context {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        saw_muted_peek_without_speak_tool,
        "Muted peek must strip chatroom_speak tool via ActivationSpec.disabled_tools"
    );
    assert!(
        saw_manager_msg_inside_peek_context,
        "Manager messages must not trigger peek by themselves, but must be included when a peek occurs"
    );

    // 11. Test Sequential Peek & Active Interjection (`mute_probability = 0`):
    //     Now set `mute_probability = 0` and send `TRIGGER_INTERJECT` without `@` mentions.
    //     The highest-rolling idle agent will peek with `[Chatroom Speak Permission: ALLOWED]`
    //     and call `chatroom_speak` to interject into the chatroom!
    for _ in 0..30 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.agents
            .iter()
            .all(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let _: Room = http
        .patch(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            mute_probability: Some(0),
            peek_idle_secs: Some(1),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let _ = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "TRIGGER_INTERJECT 大家觉得这个方案有没有安全隐患？（未点名任何人的自由讨论）"
                .to_string(),
            mentions: vec![],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap();

    let mut interjected = false;
    for _ in 0..50 {
        let detail: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if detail
            .messages
            .iter()
            .any(|m| m.content.contains("主动插嘴补充一点安全建议"))
        {
            interjected = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        interjected,
        "Peeking agent with roll >= mute_probability should actively interject via chatroom_speak"
    );

    // 11b. Test `PeekIdleMode::PerAgent` (单体静默):
    //      Keep `@SecAuditor` busy for 2.5s while `@Assistant` is Idle.
    //      `@Assistant` must still trigger an independent muted peek after 1s without waiting for `@SecAuditor`!
    for _ in 0..30 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.agents
            .iter()
            .all(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let updated_per_agent: Room = http
        .patch(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            peek_enabled: Some(true),
            peek_idle_mode: Some(PeekIdleMode::PerAgent),
            peek_idle_secs: Some(1),
            peek_msg_interval: Some(1),
            interject_enabled: Some(true),
            mute_probability: Some(100),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated_per_agent.peek_idle_mode, PeekIdleMode::PerAgent);

    seen_tools.lock().unwrap().clear();

    // Wake ONLY `@SecAuditor` for 2.5s using `is_realtime: true`; `@Assistant` stays Idle and unmentioned.
    // Verify that for unmentioned `@Assistant`, this realtime message appears in `normal_messages` (`is_realtime: false`).
    let rt_msg: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "HOLD_BUSY_FOR_PER_AGENT_PEEK 请审计一下当前状态".to_string(),
            mentions: vec!["SecAuditor".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: true,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(rt_msg.is_realtime);

    let unmentioned_insp: InspectorResponse = http
        .get(format!(
            "{chat_base}/api/v1/agents/{assistant_id}/inspector"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        unmentioned_insp
            .message_queues
            .realtime_messages
            .is_empty(),
        "Realtime message must NOT appear in ragent-base realtime_messages for unmentioned @Assistant"
    );
    assert!(
        unmentioned_insp
            .message_queues
            .pending_messages
            .is_empty(),
        "Unpushed room message must stay in Room Pending Pool rather than ragent-base pending_messages until peek triggers"
    );

    let pending_pool: RoomPendingPoolResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}/pending-pool"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pool_entry = pending_pool
        .waiting_messages
        .iter()
        .find(|w| w.msg_seq == rt_msg.msg_seq)
        .expect("Room pending pool must contain unpushed message waiting for @Assistant");
    assert!(
        pool_entry
            .waiting_agent_names
            .iter()
            .any(|n| n == "Assistant"),
        "Room pending pool must list @Assistant as waiting"
    );

    let mut assistant_peeked_while_sec_busy = false;
    for _ in 0..22 {
        let saw_muted = {
            let guard = seen_tools.lock().unwrap();
            guard.iter().any(|(prompt, tools)| {
                prompt.contains("HOLD_BUSY_FOR_PER_AGENT_PEEK")
                    && prompt.contains("[Chatroom Unread Peek")
                    && prompt.contains("(Muted")
                    && !tools.contains(&"chatroom_speak".to_string())
            })
        };
        if saw_muted {
            let d: RoomDetailResponse = http
                .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
                .bearer_auth(chat_auth_token)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if d.agents
                .iter()
                .any(|a| a.name == "SecAuditor" && a.runtime_state == AgentRuntimeState::Thinking)
            {
                assistant_peeked_while_sec_busy = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        assistant_peeked_while_sec_busy,
        "PerAgent mode must wake idle @Assistant while @SecAuditor is still Thinking"
    );

    // Wait for @SecAuditor to settle back to Idle, then restore Global mode for subsequent steps
    for _ in 0..40 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.agents
            .iter()
            .all(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _: Room = http
        .patch(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            peek_idle_mode: Some(PeekIdleMode::Global),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Multi-agent broadcast with `is_realtime: true` and NO `@mention` must degrade to non-realtime (`is_realtime == false`)
    let broadcast_rt: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "未点名任何人的实时广播也应视为非实时消息".to_string(),
            mentions: vec![],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: true,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !broadcast_rt.is_realtime,
        "Multi-agent broadcast without @mention must coerce is_realtime to false"
    );

    common::core_ext_checks::verify_schedule_acl_fs_and_node_eviction(
        cancel,
        tmp,
        store,
        seen_tools,
        chat_auth_token,
        &chat_base,
        &http,
        &room_id,
        &assistant_id,
    )
    .await;
}
