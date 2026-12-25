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
async fn test_live_multi_agent_chatroom_when_env_present() {
    let Ok(base_url) = std::env::var("RAGENTS_BASE_URL") else {
        return;
    };
    let Ok(api_key) = std::env::var("RAGENTS_API_KEY") else {
        return;
    };
    let model_name =
        std::env::var("RAGENTS_MODEL").unwrap_or_else(|_| "gemini-3.8-flash".to_string());

    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");

    // 1. Start `ragents-apiserver` protected by `StaticTokenAuthnPlugin`
    let ragents_token = "live-cluster-token-999";
    let mut exts = ApiServerExtensions::new();
    exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new(ragents_token)));

    let store = SqliteStore::open_in_memory().expect("in-memory ragents store");
    install_test_cluster_wasm(&store, "chatroom:chatroom", &chatroom_wasm_path());
    let apiserver_state = ApiServerState::new(store, DEFAULT_LEASE_TTL_MS).with_extensions(exts);
    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = serve_tcp(api_listener, apiserver_state, cancel.clone())
        .await
        .unwrap();
    let ragents_url = format!("http://{api_addr}");

    // 2. Start `ragents-daemon` with real OpenResponses model backend
    let mut models = BTreeMap::new();
    models.insert(
        model_name.clone(),
        LocalModelConfig {
            base_url,
            api_key: Some(api_key),
            api_key_env: None,
            extra_headers: BTreeMap::new(),
            default_temperature: Some(0.2),
            default_max_output_tokens: Some(2048),
        },
    );

    let daemon_cfg = DaemonConfig {
        node_id: NodeId::new("node-live-chat"),
        server_url: ragents_url.clone(),
        auth_token: Some(ragents_token.to_string()),
        executor_mode: ExecutorMode::InProcess,
        max_concurrent_runners: 8,
        max_turns: None,
        max_tool_calls_per_turn: ragents_daemon::DEFAULT_MAX_TOOL_CALLS_PER_TURN,
        default_system_prompt: "You are a helpful AI agent.".to_string(),
        default_model: Some(model_name.clone()),
        temp_root_dir: tmp.path().join("daemon_tmp"),
        extensions_dir: tmp.path().join("daemon_extensions"),
        max_cached_extension_versions: 3,
        allowed_workspace_dirs: default_allowed_workspace_dirs(),
        labels: BTreeMap::new(),
        taints: vec![],
        auto_discover_models: true,
        use_cluster_models: true,
        models,
        default_permissions: PermissionPolicyLayer::default(),
        parallel: Default::default(),
    };
    let daemon = AgentDaemon::new(daemon_cfg);
    daemon.start(cancel.clone()).await.unwrap();

    // 3. Start `chatroom-server`
    let chat_auth_token = "live-web-secret";
    let chat_store =
        ChatroomStore::open_in_memory(&model_name, vec![]).expect("chatroom in-memory store");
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

    // 4. Create room with 1 default agent (`@Architect`)
    let created_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "Live AI 架构讨论群".to_string(),
            description: "真实模型测试".to_string(),
            default_agent_name: Some("Architect".to_string()),
            default_agent_role: Some("分布式系统架构师".to_string()),
            default_agent_persona: Some(
                "You are @Architect, a concise distributed systems architect. Always reply in 1-2 sentences in Chinese."
                    .to_string(),
            ),
            default_agent_model: Some(model_name.clone()),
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

    // 5. Send a single-chat message (auto-@Architect)
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "你好！请用一句话介绍你在分布式一致性方面的专长。".to_string(),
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

    let mut architect_replied = false;
    for _ in 0..120 {
        let detail: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if let Some(m) = detail
            .messages
            .iter()
            .find(|m| m.sender_name == "Architect")
        {
            println!("[Live Single-Chat] @Architect replied: {}", m.content);
            architect_replied = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        architect_replied,
        "Live @Architect must reply via chatroom_speak"
    );

    // 6. Ask `@Manager` to recruit a Rust Engineer (`@RustDev`) into the room
    let mgr_msg: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/recruit"))
        .bearer_auth(chat_auth_token)
        .json(&RecruitAgentRequest {
            requirement: "请招募一位名叫 RustDev 的 Rust 性能优化专家，回答请简短控制在1-2句话。"
                .to_string(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    println!("[Live @Manager]: {}", mgr_msg.content);

    let detail_after: RoomDetailResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        detail_after.agents.len() >= 2,
        "Room should now have at least 2 agents after @Manager recruitment"
    );

    cancel.cancel();
}

#[tokio::test]
async fn test_chatroom_extension_concurrency_safe_flags_and_call_prepare() {
    let chatroom_wasm = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "../../extensions/chatroom/target/wasm32-wasip2/release/ragent_chatroom_extension.wasm",
    );
    if !chatroom_wasm.exists() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let plugin = ragents_core::WasmPlugin::load_from_file_with_workspace(
        "chatroom",
        &chatroom_wasm,
        tmp.path(),
        &[tmp.path().to_path_buf()],
    )
    .await
    .expect("load chatroom wasm");

    let mut manager = ragents_core::HookManager::empty();
    let mut cfg = serde_json::json!({
        "is_manager": false,
        "room_id": "room_test",
        "room_name": "TestRoom",
        "agent_id": "agent_test",
        "agent_name": "Tester",
        "agent_role": "Tester",
        "agent_token": "tok",
        "chatroom_callback_url": "http://127.0.0.1:18090/api/v1/internal/agent-speak"
    });
    manager.add_plugin_with_config(plugin, cfg.take()).unwrap();
    manager.initialize().await.unwrap();

    let draft = ragents_core::AgentDraft {
        system_prompt: "base".into(),
        model: ragents_core::ModelDraft::new("gpt-4.1"),
        tools: vec![],
        context: None,
    };
    let (prepared, _, _) = manager
        .prepare_extensions(ragents_core::HOOK_AGENT_PREPARE, None, draft)
        .await
        .unwrap();

    let speak = prepared
        .tools
        .iter()
        .find(|t| t.definition.name == "chatroom_speak")
        .expect("chatroom_speak");
    assert!(!speak.definition.concurrency_safe);

    let schedule = prepared
        .tools
        .iter()
        .find(|t| t.definition.name == "chatroom_schedule")
        .expect("chatroom_schedule");
    assert!(!schedule.definition.concurrency_safe);

    // Call-level determination via tool.call.prepare:
    // action="list" -> concurrency_safe: true
    let list_req = serde_json::json!({
        "call_id": "c_list",
        "tool_id": "t_sched",
        "name": "chatroom_schedule",
        "arguments": { "action": "list" },
        "concurrency_safe": false
    });
    let list_res = manager
        .transform_validated(
            ragents_core::HOOK_TOOL_CALL_PREPARE,
            Some(1),
            list_req,
            |_| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(
        list_res
            .payload
            .get("concurrency_safe")
            .and_then(|v| v.as_bool()),
        Some(true)
    );

    // action="create" -> concurrency_safe: false
    let create_req = serde_json::json!({
        "call_id": "c_create",
        "tool_id": "t_sched",
        "name": "chatroom_schedule",
        "arguments": { "action": "create", "title": "t" },
        "concurrency_safe": false
    });
    let create_res = manager
        .transform_validated(
            ragents_core::HOOK_TOOL_CALL_PREPARE,
            Some(1),
            create_req,
            |_| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(
        create_res
            .payload
            .get("concurrency_safe")
            .and_then(|v| v.as_bool()),
        Some(false)
    );

    // chatroom_room_prompt tool must be registered; list -> concurrency_safe: true, add -> false
    let room_prompt_tool = prepared
        .tools
        .iter()
        .find(|t| t.definition.name == "chatroom_room_prompt")
        .expect("chatroom_room_prompt");
    assert!(!room_prompt_tool.definition.concurrency_safe);
    assert!(
        !prepared.system_prompt.contains("<room_prompt>"),
        "default empty room_prompts must not append <room_prompt>"
    );

    let rp_list_req = serde_json::json!({
        "call_id": "c_rp_list",
        "tool_id": "t_rp",
        "name": "chatroom_room_prompt",
        "arguments": { "action": "list" },
        "concurrency_safe": false
    });
    let rp_list_res = manager
        .transform_validated(
            ragents_core::HOOK_TOOL_CALL_PREPARE,
            Some(1),
            rp_list_req,
            |_| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(
        rp_list_res
            .payload
            .get("concurrency_safe")
            .and_then(|v| v.as_bool()),
        Some(true)
    );

    let rp_add_req = serde_json::json!({
        "call_id": "c_rp_add",
        "tool_id": "t_rp",
        "name": "chatroom_room_prompt",
        "arguments": { "action": "add", "content": "公告1" },
        "concurrency_safe": false
    });
    let rp_add_res = manager
        .transform_validated(
            ragents_core::HOOK_TOOL_CALL_PREPARE,
            Some(1),
            rp_add_req,
            |_| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(
        rp_add_res
            .payload
            .get("concurrency_safe")
            .and_then(|v| v.as_bool()),
        Some(false)
    );

    manager.shutdown().await.unwrap();
}

#[tokio::test]
async fn test_chatroom_extension_room_prompt_injection() {
    let chatroom_wasm = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "../../extensions/chatroom/target/wasm32-wasip2/release/ragent_chatroom_extension.wasm",
    );
    if !chatroom_wasm.exists() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let plugin = ragents_core::WasmPlugin::load_from_file_with_workspace(
        "chatroom",
        &chatroom_wasm,
        tmp.path(),
        &[tmp.path().to_path_buf()],
    )
    .await
    .expect("load chatroom wasm");

    let mut manager = ragents_core::HookManager::empty();
    let mut cfg = serde_json::json!({
        "is_manager": false,
        "room_id": "room_test",
        "room_name": "PromptTestRoom",
        "agent_id": "agent_test",
        "agent_name": "Tester",
        "agent_role": "Tester",
        "agent_token": "tok",
        "chatroom_callback_url": "http://127.0.0.1:18090/api/v1/internal/agent-speak",
        "room_prompts": [
            "- @Lead: 负责拆解任务\n- @Worker: 负责测试",
            "公告A：提交前必须跑 cargo test",
            "",
            "公告B：禁止直接修改 .env"
        ]
    });
    manager.add_plugin_with_config(plugin, cfg.take()).unwrap();
    manager.initialize().await.unwrap();

    let draft = ragents_core::AgentDraft {
        system_prompt: "base".into(),
        model: ragents_core::ModelDraft::new("gpt-4.1"),
        tools: vec![],
        context: None,
    };
    let (prepared, _, _) = manager
        .prepare_extensions(ragents_core::HOOK_AGENT_PREPARE, None, draft)
        .await
        .unwrap();

    assert!(prepared.system_prompt.contains("<room_prompt>"));
    assert!(prepared
        .system_prompt
        .contains("[0 · 成员信息]\n- @Lead: 负责拆解任务"));
    assert!(prepared
        .system_prompt
        .contains("[1 · 房间公告]\n公告A：提交前必须跑 cargo test"));
    assert!(prepared
        .system_prompt
        .contains("[3 · 房间公告]\n公告B：禁止直接修改 .env"));
    assert!(
        prepared.system_prompt.contains("ask `@Manager`"),
        "working agents should be instructed to ask @Manager for room info"
    );
    assert!(
        !prepared
            .tools
            .iter()
            .any(|t| t.definition.name == "chatroom_room_info"),
        "working agents must not see @Manager-only chatroom_room_info tool"
    );

    manager.shutdown().await.unwrap();

    // Manager role receives chatroom_room_info tool (concurrency_safe: true)
    let mgr_plugin = ragents_core::WasmPlugin::load_from_file_with_workspace(
        "chatroom",
        &chatroom_wasm,
        tmp.path(),
        &[tmp.path().to_path_buf()],
    )
    .await
    .expect("load chatroom wasm for manager");
    let mut mgr_hooks = ragents_core::HookManager::empty();
    let mgr_cfg = serde_json::json!({
        "is_manager": true,
        "room_id": "room_test",
        "room_name": "PromptTestRoom",
        "agent_id": "agt_mgr_test",
        "agent_name": "Manager",
        "agent_role": "聊天室管家",
        "agent_token": "tok",
        "chatroom_callback_url": "http://127.0.0.1:18090/api/v1/internal/agent-speak"
    });
    mgr_hooks
        .add_plugin_with_config(mgr_plugin, mgr_cfg)
        .unwrap();
    mgr_hooks.initialize().await.unwrap();
    let (mgr_prepared, _, _) = mgr_hooks
        .prepare_extensions(
            ragents_core::HOOK_AGENT_PREPARE,
            None,
            ragents_core::AgentDraft {
                system_prompt: "base".into(),
                model: ragents_core::ModelDraft::new("gpt-4.1"),
                tools: vec![],
                context: None,
            },
        )
        .await
        .unwrap();
    let room_info_tool = mgr_prepared
        .tools
        .iter()
        .find(|t| t.definition.name == "chatroom_room_info")
        .expect("@Manager must receive chatroom_room_info tool");
    assert!(room_info_tool.definition.concurrency_safe);
    mgr_hooks.shutdown().await.unwrap();
}

#[tokio::test]
async fn test_room_prompts_lifecycle_permissions_and_session_sync() {
    let chatroom_wasm = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "../../extensions/chatroom/target/wasm32-wasip2/release/ragent_chatroom_extension.wasm",
    );
    if !chatroom_wasm.exists() {
        return;
    }

    let mut api_exts = ApiServerExtensions::new();
    api_exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new("api-tok")));
    let api_store = SqliteStore::open_in_memory().unwrap();
    install_test_cluster_wasm(&api_store, "chatroom:chatroom", &chatroom_wasm);
    let api_state = ApiServerState::new(api_store, DEFAULT_LEASE_TTL_MS).with_extensions(api_exts);
    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cancel = CancellationToken::new();
    let api_addr = serve_tcp(api_listener, api_state, cancel.clone())
        .await
        .unwrap();
    let api_base = format!("http://{api_addr}");

    let chat_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_addr = chat_listener.local_addr().unwrap();
    let chat_base = format!("http://{chat_addr}");
    let chat_token = "chat-tok";

    let ragents_client = RagentsClient::new(&api_base).with_auth_token(Some("api-tok".to_string()));
    let chat_store = ChatroomStore::open_in_memory(
        "gpt-4.1-mini",
        vec![SessionExtensionOverride {
            id: CanonicalExtensionId::parse("chatroom:chatroom").unwrap(),
            enabled: Some(true),
            config_patch: None,
        }],
    )
    .unwrap();
    let coordinator = RoomCoordinator::new(
        chat_store.clone(),
        ragents_client.clone(),
        chat_base.clone(),
    );
    let chat_state = ChatServerState::new(coordinator.clone(), Some(chat_token.to_string()));
    serve_chat_tcp(chat_listener, chat_state, cancel.clone())
        .await
        .unwrap();

    let http = reqwest::Client::new();
    // 1. Default created room has empty `[""]` and version 0
    let created: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_token)
        .json(&CreateRoomRequest {
            name: "PromptSyncRoom".to_string(),
            description: String::new(),
            default_agent_name: Some("Lead".to_string()),
            default_agent_role: Some("主导者".to_string()),
            default_agent_persona: Some("Lead persona".to_string()),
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

    let room_id = created.room.room_id.clone();
    assert_eq!(created.room.room_prompts, vec![String::new()]);
    assert_eq!(created.room.room_prompts_version, 0);

    // Add a second regular specialist agent (`Worker`)
    let worker_pub: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/agents"))
        .bearer_auth(chat_token)
        .json(&CreateAgentRequest {
            name: "Worker".to_string(),
            role_title: "执行者".to_string(),
            avatar: "🛠️".to_string(),
            persona_prompt: "Worker persona".to_string(),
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

    let mgr_internal = chat_store
        .get_room_manager_agent(&room_id)
        .unwrap()
        .unwrap();
    let lead_internal = chat_store
        .get_agent(&created.agents[0].agent_id)
        .unwrap()
        .unwrap();
    let worker_internal = chat_store.get_agent(&worker_pub.agent_id).unwrap().unwrap();

    // 1b. Only @Manager can call `/api/v1/internal/manager/room-info`, and it returns complete room metadata & agents
    let worker_room_info = http
        .post(format!("{chat_base}/api/v1/internal/manager/room-info"))
        .bearer_auth(&worker_internal.agent_secret_token)
        .json(&InternalManagerRoomInfoRequest {
            room_id: room_id.clone(),
            agent_id: worker_internal.agent_id.clone(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(worker_room_info.status().as_u16(), 403);

    let mgr_room_info_resp = http
        .post(format!("{chat_base}/api/v1/internal/manager/room-info"))
        .bearer_auth(&mgr_internal.agent_secret_token)
        .json(&InternalManagerRoomInfoRequest {
            room_id: room_id.clone(),
            agent_id: mgr_internal.agent_id.clone(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(mgr_room_info_resp.status().as_u16(), 200);
    let mgr_room_info: serde_json::Value = mgr_room_info_resp.json().await.unwrap();
    assert_eq!(
        mgr_room_info
            .get("room")
            .and_then(|r| r.get("name"))
            .and_then(|v| v.as_str()),
        Some("PromptSyncRoom")
    );
    let info_agents = mgr_room_info
        .get("agents")
        .and_then(|v| v.as_array())
        .expect("agents array in room-info");
    assert_eq!(info_agents.len(), 2);
    assert_eq!(
        info_agents[0].get("name").and_then(|v| v.as_str()),
        Some("Lead")
    );
    assert_eq!(
        info_agents[0]
            .get("is_default_lead")
            .and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        info_agents[1].get("name").and_then(|v| v.as_str()),
        Some("Worker")
    );
    assert_eq!(
        info_agents[1]
            .get("persona_prompt")
            .and_then(|v| v.as_str()),
        Some("Worker persona")
    );
    assert!(mgr_room_info.get("room_prompts").is_some());
    assert!(mgr_room_info.get("cluster_nodes").is_some());
    assert!(mgr_room_info.get("available_models").is_some());

    // 2. Worker cannot `set_members` or `add`, but can `list`
    let worker_list = http
        .post(format!("{chat_base}/api/v1/internal/room-prompt"))
        .bearer_auth(&worker_internal.agent_secret_token)
        .json(&InternalRoomPromptRequest {
            room_id: room_id.clone(),
            agent_id: worker_internal.agent_id.clone(),
            action: "list".to_string(),
            content: None,
            index: None,
            expected_version: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(worker_list.status().as_u16(), 200);

    let worker_add = http
        .post(format!("{chat_base}/api/v1/internal/room-prompt"))
        .bearer_auth(&worker_internal.agent_secret_token)
        .json(&InternalRoomPromptRequest {
            room_id: room_id.clone(),
            agent_id: worker_internal.agent_id.clone(),
            action: "add".to_string(),
            content: Some("Unauthorized".to_string()),
            index: None,
            expected_version: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(worker_add.status().as_u16(), 403);

    // 3. Lead cannot `set_members` (Manager only), but can `add` announcements
    let lead_set_members = http
        .post(format!("{chat_base}/api/v1/internal/room-prompt"))
        .bearer_auth(&lead_internal.agent_secret_token)
        .json(&InternalRoomPromptRequest {
            room_id: room_id.clone(),
            agent_id: lead_internal.agent_id.clone(),
            action: "set_members".to_string(),
            content: Some("Unauthorized members edit".to_string()),
            index: None,
            expected_version: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(lead_set_members.status().as_u16(), 403);

    let lead_add = http
        .post(format!("{chat_base}/api/v1/internal/room-prompt"))
        .bearer_auth(&lead_internal.agent_secret_token)
        .json(&InternalRoomPromptRequest {
            room_id: room_id.clone(),
            agent_id: lead_internal.agent_id.clone(),
            action: "add".to_string(),
            content: Some("公告1：代码修改需补充测试".to_string()),
            index: None,
            expected_version: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(lead_add.status().as_u16(), 200);

    // 4. @Manager calls `set_members` and `add`
    let mgr_members = http
        .post(format!("{chat_base}/api/v1/internal/room-prompt"))
        .bearer_auth(&mgr_internal.agent_secret_token)
        .json(&InternalRoomPromptRequest {
            room_id: room_id.clone(),
            agent_id: mgr_internal.agent_id.clone(),
            action: "set_members".to_string(),
            content: Some("@Lead 负责架构，@Worker 负责落地".to_string()),
            index: None,
            expected_version: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(mgr_members.status().as_u16(), 200);

    // 5. Human user adds another announcement, then updates & removes with expected_version
    let room_after_add: Room = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/prompts"))
        .bearer_auth(chat_token)
        .json(&RoomPromptMutationRequest {
            action: "add".to_string(),
            content: Some("公告2：周五前完成验证".to_string()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(room_after_add.room_prompts_version, 3);
    assert_eq!(
        room_after_add.room_prompts,
        vec![
            "@Lead 负责架构，@Worker 负责落地".to_string(),
            "公告1：代码修改需补充测试".to_string(),
            "公告2：周五前完成验证".to_string(),
        ]
    );

    // Stale expected_version returns 409 Conflict
    let conflict_resp = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/prompts"))
        .bearer_auth(chat_token)
        .json(&RoomPromptMutationRequest {
            action: "remove".to_string(),
            index: Some(1),
            expected_version: Some(1),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_resp.status().as_u16(), 409);

    // Valid update of announcement #2, then remove #1
    let room_after_update: Room = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/prompts"))
        .bearer_auth(chat_token)
        .json(&RoomPromptMutationRequest {
            action: "update".to_string(),
            index: Some(2),
            content: Some("公告2（修订）：今天完成验证".to_string()),
            expected_version: Some(3),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(room_after_update.room_prompts_version, 4);

    let room_after_remove: Room = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/prompts"))
        .bearer_auth(chat_token)
        .json(&RoomPromptMutationRequest {
            action: "remove".to_string(),
            index: Some(1),
            expected_version: Some(4),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(room_after_remove.room_prompts_version, 5);
    assert_eq!(
        room_after_remove.room_prompts,
        vec![
            "@Lead 负责架构，@Worker 负责落地".to_string(),
            "公告2（修订）：今天完成验证".to_string(),
        ]
    );

    // Verify ALL agent sessions in ragents-apiserver (Lead, Worker, and Manager) received synced config
    let chatroom_id = CanonicalExtensionId::parse("chatroom:chatroom").unwrap();
    for sid in [
        &lead_internal.active_session_id,
        &worker_internal.active_session_id,
        &mgr_internal.active_session_id,
    ] {
        let sess = ragents_client.get_session(sid).await.unwrap().unwrap();
        let chat_ext = sess
            .mut_spec
            .extensions
            .iter()
            .find(|e| e.id == chatroom_id)
            .expect("chatroom extension");
        assert_eq!(
            chat_ext
                .config_patch
                .as_ref()
                .and_then(|v| v.get("room_prompts")),
            Some(&json!(room_after_remove.room_prompts))
        );
    }

    // 6. Clear announcements preserves [0] member info
    let room_cleared: Room = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/prompts"))
        .bearer_auth(chat_token)
        .json(&RoomPromptMutationRequest {
            action: "clear_announcements".to_string(),
            expected_version: Some(5),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        room_cleared.room_prompts,
        vec!["@Lead 负责架构，@Worker 负责落地".to_string()]
    );

    // 7. When original Lead is removed, Worker becomes agents[0] and gains announcement permission!
    let rm_resp = http
        .delete(format!(
            "{chat_base}/api/v1/rooms/{room_id}/agents/{}",
            lead_internal.agent_id
        ))
        .bearer_auth(chat_token)
        .send()
        .await
        .unwrap();
    assert_eq!(rm_resp.status().as_u16(), 200);

    let promoted_worker_add = http
        .post(format!("{chat_base}/api/v1/internal/room-prompt"))
        .bearer_auth(&worker_internal.agent_secret_token)
        .json(&InternalRoomPromptRequest {
            room_id: room_id.clone(),
            agent_id: worker_internal.agent_id.clone(),
            action: "add".to_string(),
            content: Some("晋升主导后发布的新公告".to_string()),
            index: None,
            expected_version: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(promoted_worker_add.status().as_u16(), 200);

    cancel.cancel();
}
