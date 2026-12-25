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

struct DenyMessageModelBackend {
    step: AtomicUsize,
    target_path: String,
    captured_tool_outputs: Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait]
impl ModelBackend for DenyMessageModelBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        if let Some(openresponses_rust::Input::Items(items)) = &request.input {
            let mut out = self.captured_tool_outputs.lock().unwrap();
            for item in items {
                if let Item::FunctionCallOutput { output, .. } = item {
                    if let Ok(serde_json::Value::String(text)) = serde_json::to_value(output) {
                        out.push(text);
                    }
                }
            }
        }

        let n = self.step.fetch_add(1, Ordering::SeqCst);
        match n {
            0 => Ok(make_openresponses_resource(
                "resp_deny_msg_1",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_read_ext".into()),
                    call_id: "call_read_ext".into(),
                    name: "read".into(),
                    arguments: json!({
                        "path": self.target_path,
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            )),
            1 => Ok(make_openresponses_resource(
                "resp_deny_msg_2",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_speak_deny".into()),
                    call_id: "call_speak_deny".into(),
                    name: "chatroom_speak".into(),
                    arguments: json!({
                        "content": "已收到拒绝说明，不再读取该私有路径。",
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            )),
            _ => Ok(make_openresponses_resource(
                "resp_deny_msg_3",
                "gpt-4.1-mini",
                vec![Item::assistant_message("已完成汇报。")],
                None,
            )),
        }
    }
}

#[tokio::test]
async fn test_approve_permission_deny_with_optional_message_e2e() {
    let file_editor_wasm_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../ragents/extensions/file_editor/target/wasm32-wasip2/release/ragent_file_editor_extension.wasm");
    if !file_editor_wasm_path.exists() {
        return;
    }

    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws_root = tmp.path().join("ws");
    let external_dir = tmp.path().join("private_other");
    std::fs::create_dir_all(&ws_root).unwrap();
    std::fs::create_dir_all(&external_dir).unwrap();
    let secret_file = external_dir.join("secret.txt");
    std::fs::write(&secret_file, "classified").unwrap();

    let ragents_token = "ragents-deny-msg-token";
    let mut exts = ApiServerExtensions::new();
    exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new(ragents_token)));

    let api_store = SqliteStore::open_in_memory().unwrap();
    install_test_cluster_wasm(&api_store, "chatroom:chatroom", &chatroom_wasm_path());
    install_test_cluster_wasm(&api_store, "file_editor", &file_editor_wasm_path);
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

    let captured_tool_outputs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let daemon_cfg = DaemonConfig {
        node_id: NodeId::new("node-deny-msg"),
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
        AgentDaemon::new(daemon_cfg).with_model_backend(Arc::new(DenyMessageModelBackend {
            step: AtomicUsize::new(0),
            target_path: secret_file.to_string_lossy().to_string(),
            captured_tool_outputs: captured_tool_outputs.clone(),
        }));
    daemon.start(cancel.clone()).await.unwrap();

    let chat_auth_token = "chat-deny-msg-secret";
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

    let created_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "DenyMsgRoom".to_string(),
            description: String::new(),
            default_agent_name: Some("Reader".to_string()),
            default_agent_role: Some("调研员".to_string()),
            default_agent_persona: Some("You are @Reader.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-deny-msg".to_string()),
            workspace_path: Some(ws_root.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let room_id = created_room.room.room_id.clone();
    let agent_id = created_room.agents[0].agent_id.clone();

    let send_resp = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Reader 请读一下外部文件".to_string(),
            mentions: vec!["Reader".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status().as_u16(), 201);

    // Wait until pending permission appears in agent inspector
    let mut pending_perm: Option<(String, String)> = None;
    for _ in 0..80 {
        let insp: InspectorResponse = http
            .get(format!("{chat_base}/api/v1/agents/{agent_id}/inspector"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if let Some(req) = insp.pending_permissions.first() {
            pending_perm = Some((req.activation_id.to_string(), req.id.to_string()));
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let (act_id, req_id) = pending_perm.expect("pending permission should appear in inspector");

    // Deny with optional suggestion message
    let approve_resp = http
        .post(format!("{chat_base}/api/v1/agents/{agent_id}/approve"))
        .bearer_auth(chat_auth_token)
        .json(&json!({
            "activation_id": act_id,
            "request_id": req_id,
            "decision": "deny",
            "override_path": null,
            "message": "  请改为读取房间共享目录，不要读私人文件  "
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(approve_resp.status().as_u16(), 200);

    // Wait for agent to complete activation and speak in chatroom
    let mut finished = false;
    for _ in 0..80 {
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
            .any(|m| m.content.contains("已收到拒绝说明"))
            && detail
                .agents
                .iter()
                .all(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            finished = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    assert!(finished, "agent should finish after permission denial");

    let outputs = captured_tool_outputs.lock().unwrap().clone();
    assert!(
        outputs
            .iter()
            .any(|o| o.contains("请改为读取房间共享目录，不要读私人文件")),
        "tool output forwarded to LLM must contain optional deny message, got: {outputs:?}"
    );

    cancel.cancel();
}

#[tokio::test]
async fn test_chatroom_extension_speak_delivery_mode_validation_and_schema() {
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
    let cfg = serde_json::json!({
        "is_manager": false,
        "room_id": "room_test",
        "room_name": "TestRoom",
        "workspace_path": tmp.path().to_string_lossy(),
        "room_tmp_dir": tmp.path().to_string_lossy(),
        "agent_id": "agt_test",
        "agent_name": "Lead",
        "agent_role": "协调者",
        "agent_token": "tok_test",
        "chatroom_callback_url": "http://127.0.0.1:9/api/v1/internal/agent-speak"
    });
    manager.add_plugin_with_config(plugin, cfg).unwrap();
    manager.initialize().await.unwrap();

    let draft = ragents_core::AgentDraft {
        system_prompt: "base".into(),
        model: ragents_core::ModelDraft::new("gpt-4.1"),
        tools: vec![],
        context: None,
    };
    let (prepared, _ext_prompts, _flow) = manager
        .prepare_extensions(ragents_core::HOOK_AGENT_PREPARE, None, draft)
        .await
        .unwrap();

    let speak_tool = prepared
        .tools
        .iter()
        .find(|t| t.definition.name == "chatroom_speak")
        .expect("chatroom_speak tool registered");
    let delivery_schema = speak_tool
        .definition
        .parameters
        .get("properties")
        .and_then(|p| p.get("delivery_mode"))
        .expect("chatroom_speak must expose delivery_mode schema");
    assert_eq!(delivery_schema["type"], "string");
    assert_eq!(delivery_schema["enum"], json!(["pending", "realtime"]));
    assert!(
        prepared
            .system_prompt
            .contains("defaults to `\"realtime\"`"),
        "chatroom protocol prompt should document realtime default for delivery_mode"
    );
    let post_default: PostMessageRequest =
        serde_json::from_value(json!({ "content": "hi" })).expect("PostMessageRequest default");
    assert!(
        post_default.is_realtime,
        "PostMessageRequest must default is_realtime=true"
    );

    let invalid_res = manager
        .action(
            ragents_core::HOOK_TOOLS_CALL,
            "chatroom",
            Some(1),
            json!({
                "call_id": "c_bad_mode",
                "tool_id": "t_speak",
                "name": "chatroom_speak",
                "arguments": {
                    "content": "hello",
                    "mentions": ["Worker"],
                    "delivery_mode": "urgent"
                }
            }),
        )
        .await
        .unwrap();
    assert_eq!(invalid_res["success"], false);
    assert_eq!(invalid_res["error"], "invalid_delivery_mode");

    manager.shutdown().await.unwrap();
}

struct AgentDeliveryModeBackend {
    worker_started_notify: Arc<tokio::sync::Notify>,
    worker_release_notify: Arc<tokio::sync::Notify>,
    lead_done_notify: Arc<tokio::sync::Notify>,
    worker_step: AtomicUsize,
    lead_step: AtomicUsize,
    worker_seen_contexts: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
}

#[async_trait]
impl ModelBackend for AgentDeliveryModeBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        let mut texts = Vec::new();
        if let Some(openresponses_rust::Input::Items(items)) = &request.input {
            for item in items {
                if let Item::Message { content, .. } = item {
                    if let Ok(parts) = serde_json::to_value(content) {
                        if let Some(arr) = parts.as_array() {
                            for p in arr {
                                if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                                    texts.push(t.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        let instructions = request.instructions.as_deref().unwrap_or("");
        let is_lead = instructions.contains("You are @Lead.")
            || instructions.contains("as @Lead ")
            || texts.iter().any(|t| t.contains("You are @Lead."));

        if is_lead {
            let n = self.lead_step.fetch_add(1, Ordering::SeqCst);
            return match n {
                0 => Ok(make_openresponses_resource(
                    "resp_lead_dm_1",
                    "gpt-4.1-mini",
                    vec![
                        Item::FunctionCall {
                            id: Some("fc_lead_pending".into()),
                            call_id: "call_lead_pending".into(),
                            name: "chatroom_speak".into(),
                            arguments: json!({
                                "content": "常规排队通知：请完成后按这个标准收尾",
                                "mentions": ["Worker"],
                                "delivery_mode": "pending"
                            })
                            .to_string(),
                            status: Some(FunctionCallStatus::Completed),
                        },
                        Item::FunctionCall {
                            id: Some("fc_lead_rt".into()),
                            call_id: "call_lead_rt".into(),
                            name: "chatroom_speak".into(),
                            arguments: json!({
                                "content": "紧急实时插话：先别提交，马上改用方案 B",
                                "mentions": ["Worker"]
                            })
                            .to_string(),
                            status: Some(FunctionCallStatus::Completed),
                        },
                        Item::FunctionCall {
                            id: Some("fc_lead_human_rt".into()),
                            call_id: "call_lead_human_rt".into(),
                            name: "chatroom_speak".into(),
                            arguments: json!({
                                "content": "同步给人类：即使传了 realtime，未点名 Agent 也保持非实时",
                                "mentions": ["Human"],
                                "delivery_mode": "realtime"
                            })
                            .to_string(),
                            status: Some(FunctionCallStatus::Completed),
                        },
                    ],
                    None,
                )),
                _ => {
                    self.lead_done_notify.notify_one();
                    Ok(make_openresponses_resource(
                        "resp_lead_dm_done",
                        "gpt-4.1-mini",
                        vec![Item::assistant_message("Lead finished sending messages.")],
                        None,
                    ))
                }
            };
        }

        self.worker_seen_contexts.lock().unwrap().push(texts);
        let n = self.worker_step.fetch_add(1, Ordering::SeqCst);
        match n {
            0 => {
                // First turn: pause while executing a dummy tool call so Worker stays busy in an active turn
                self.worker_started_notify.notify_one();
                self.worker_release_notify.notified().await;
                Ok(make_openresponses_resource(
                    "resp_worker_dm_1",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_worker_1".into()),
                        call_id: "call_worker_1".into(),
                        name: "chatroom_room_prompt".into(),
                        arguments: json!({ "action": "list" }).to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ))
            }
            1 => Ok(make_openresponses_resource(
                "resp_worker_dm_2",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "Worker Turn 2 absorbed realtime message.",
                )],
                None,
            )),
            _ => Ok(make_openresponses_resource(
                "resp_worker_dm_3",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "Worker processed pending message in new activation.",
                )],
                None,
            )),
        }
    }
}

#[tokio::test]
async fn test_agent_to_agent_speak_delivery_mode_pending_and_realtime_e2e() {
    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws_root = tmp.path().join("ws");
    std::fs::create_dir_all(&ws_root).unwrap();

    let ragents_token = "ragents-dm-token";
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

    let worker_started_notify = Arc::new(tokio::sync::Notify::new());
    let worker_release_notify = Arc::new(tokio::sync::Notify::new());
    let lead_done_notify = Arc::new(tokio::sync::Notify::new());
    let worker_seen_contexts = Arc::new(std::sync::Mutex::new(Vec::new()));

    let daemon_cfg = DaemonConfig {
        node_id: NodeId::new("node-dm-e2e"),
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
        AgentDaemon::new(daemon_cfg).with_model_backend(Arc::new(AgentDeliveryModeBackend {
            worker_started_notify: worker_started_notify.clone(),
            worker_release_notify: worker_release_notify.clone(),
            lead_done_notify: lead_done_notify.clone(),
            worker_step: AtomicUsize::new(0),
            lead_step: AtomicUsize::new(0),
            worker_seen_contexts: worker_seen_contexts.clone(),
        }));
    daemon.start(cancel.clone()).await.unwrap();

    let chat_auth_token = "chat-dm-secret";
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

    let created_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "DeliveryModeRoom".to_string(),
            description: String::new(),
            default_agent_name: Some("Lead".to_string()),
            default_agent_role: Some("协调者".to_string()),
            default_agent_persona: Some("You are @Lead.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-dm-e2e".to_string()),
            workspace_path: Some(ws_root.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let room_id = created_room.room.room_id.clone();

    let worker_resp = http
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
        .unwrap();
    assert_eq!(worker_resp.status().as_u16(), 201);
    let worker_agent: RoomAgentPublic = worker_resp.json().await.unwrap();

    // 1. Start Worker turn and wait until Worker is blocked inside Turn 1
    let send_worker = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Worker 开始执行任务".to_string(),
            mentions: vec!["Worker".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(send_worker.status().as_u16(), 201);
    tokio::time::timeout(Duration::from_secs(20), worker_started_notify.notified())
        .await
        .expect("worker should enter active turn");

    // 2. While Worker is busy, wake Lead to send default pending + realtime + human-realtime messages
    let send_lead = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Lead 发送不同投递模式消息".to_string(),
            mentions: vec!["Lead".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(send_lead.status().as_u16(), 201);
    tokio::time::timeout(Duration::from_secs(20), lead_done_notify.notified())
        .await
        .expect("lead should finish posting messages");

    // 3. Verify stored `is_realtime` flags & dual-queue split on Worker while Worker is still busy
    let mut queued_ok = false;
    for _ in 0..50 {
        let q: AgentMessageQueueSnapshot = http
            .get(format!(
                "{chat_base}/api/v1/agents/{}/queues",
                worker_agent.agent_id
            ))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if q.realtime_messages.len() == 1 && q.pending_messages.len() == 1 {
            assert!(q.realtime_messages[0].preview.contains("紧急实时插话"));
            assert!(q.pending_messages[0].preview.contains("常规排队通知"));
            queued_ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(
        queued_ok,
        "Worker must hold 1 realtime + 1 pending item from Lead"
    );

    let mid_detail: RoomDetailResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let msg_pending = mid_detail
        .messages
        .iter()
        .find(|m| m.content.contains("常规排队通知"))
        .expect("pending agent msg stored");
    assert!(!msg_pending.is_realtime);
    let msg_realtime = mid_detail
        .messages
        .iter()
        .find(|m| m.content.contains("紧急实时插话"))
        .expect("realtime agent msg stored");
    assert!(msg_realtime.is_realtime);
    let msg_human_rt = mid_detail
        .messages
        .iter()
        .find(|m| m.content.contains("即使传了 realtime"))
        .expect("human-only realtime msg stored");
    assert!(
        !msg_human_rt.is_realtime,
        "delivery_mode='realtime' without an Agent mention must store is_realtime=false"
    );

    // 4. Release Worker and verify Turn 2 sees the realtime message while the pending message runs in a subsequent activation
    worker_release_notify.notify_one();
    let mut all_done = false;
    for _ in 0..80 {
        let q: AgentMessageQueueSnapshot = http
            .get(format!(
                "{chat_base}/api/v1/agents/{}/queues",
                worker_agent.agent_id
            ))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let detail: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if q.realtime_messages.is_empty()
            && q.pending_messages.is_empty()
            && detail
                .agents
                .iter()
                .all(|a| a.runtime_state == AgentRuntimeState::Idle)
            && worker_seen_contexts.lock().unwrap().len() >= 3
        {
            all_done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        all_done,
        "Worker should drain realtime mid-activation and then execute pending activation"
    );

    let seen = worker_seen_contexts.lock().unwrap().clone();
    assert!(
        seen[1].iter().any(|t| t.contains("紧急实时插话")),
        "Turn 2 inside active activation must see realtime message: {:?}",
        seen[1]
    );
    assert!(
        !seen[1].iter().any(|t| t.contains("常规排队通知")),
        "Turn 2 must NOT drain pending message mid-activation: {:?}",
        seen[1]
    );
    assert!(
        seen[2].iter().any(|t| t.contains("常规排队通知")),
        "Subsequent activation must receive pending message: {:?}",
        seen[2]
    );

    cancel.cancel();
}
