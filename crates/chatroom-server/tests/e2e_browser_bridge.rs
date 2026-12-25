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

#[tokio::test]
async fn test_browser_bridge_pairing_ws_dispatch_security_and_audit() {
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let cancel = CancellationToken::new();
    let chat_store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let room = chat_store
        .create_room("Browser Room", "browser test room")
        .unwrap();
    let agt_id = "agt_browser_test_1";
    let agt_token = "tok_agent_secret_browser_test";
    let sess_id = ragents_protocol::SessionId::new("sess_browser_test_1");
    let now = chrono::Utc::now();
    chat_store
        .insert_agent_in_room(
            chatroom_server::types::RoomAgent {
                agent_id: agt_id.to_string(),
                room_id: room.room_id.clone(),
                agent_kind: chatroom_server::types::AgentKind::Standard,
                scope_room_id: None,
                active_room_id: Some(room.room_id.clone()),
                room_lock_secs: Some(60),
                room_locked_until: None,
                pending_handoff_room_id: None,
                name: "BrowserBot".to_string(),
                role_title: "Browser Operator".to_string(),
                avatar: "🤖".to_string(),
                persona_prompt: String::new(),
                model: "gpt-4.1-mini".to_string(),
                reasoning_effort: None,
                reasoning_summary: None,
                web_search: false,
                prompt_hint: false,
                scheduling: ragents_protocol::SchedulingMode::Floating {
                    node_selector: std::collections::BTreeMap::new(),
                },
                root_session_id: sess_id.clone(),
                active_session_id: sess_id,
                session_chain: vec![],
                last_delivered_seq: 0,
                runtime_state: AgentRuntimeState::Idle,
                active_activation_id: None,
                agent_secret_token: agt_token.to_string(),
                created_by: "admin".to_string(),
                created_at: now,
            },
            &room.room_id,
            50,
            None,
            false,
        )
        .unwrap();

    let chat_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_addr = chat_listener.local_addr().unwrap();
    let chat_base = format!("http://{chat_addr}");
    let ws_base = format!("ws://{chat_addr}");
    let ragents_client = RagentsClient::new("http://127.0.0.1:9".to_string());
    let coordinator = RoomCoordinator::new(chat_store, ragents_client, chat_base.clone());
    let chat_state = ChatServerState::new(coordinator, Some("tok-browser-test".to_string()));
    serve_chat_tcp(chat_listener, chat_state, cancel.clone())
        .await
        .unwrap();

    let http = reqwest::Client::new();

    // 1. Extension manifest exposes browser_bridge.panel
    let manifest: serde_json::Value = http
        .get(format!("{chat_base}/api/v1/extensions/manifest"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let contribs = manifest["contributions"].as_array().unwrap();
    assert!(contribs.iter().any(|c| {
        c["plugin_id"] == "browser_bridge"
            && c["slot"] == "room.right_column"
            && c["icon"] == "Globe"
    }));

    // 2. Unauthenticated pairing code creation -> 401
    let unauth_resp = http
        .post(format!(
            "{chat_base}/api/v1/ext/browser_bridge/pairing-codes"
        ))
        .json(&serde_json::json!({ "room_id": room.room_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_resp.status().as_u16(), 401);

    // 3. Generate pairing code & pair device (auto-binds to room)
    let pair_code_res: serde_json::Value = http
        .post(format!(
            "{chat_base}/api/v1/ext/browser_bridge/pairing-codes"
        ))
        .bearer_auth("tok-browser-test")
        .json(&serde_json::json!({ "room_id": room.room_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let code = pair_code_res["code"].as_str().unwrap().to_string();

    let pair_res: serde_json::Value = http
        .post(format!("{chat_base}/api/v1/ext/browser_bridge/client/pair"))
        .json(&serde_json::json!({
            "code": code,
            "device_name": "Test Chrome Mac",
            "driver_type": "chrome_extension"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pair_res["ok"], true);
    let browser_id = pair_res["browser_id"].as_str().unwrap().to_string();
    let device_token = pair_res["device_token"].as_str().unwrap().to_string();
    assert!(device_token.starts_with("rbt_"));

    // 4. Connect Chrome client over WebSocket -> welcome, ping/pong, hello
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(format!(
        "{ws_base}/api/v1/ext/browser_bridge/client/ws?token={device_token}"
    ))
    .await
    .unwrap();

    let welcome_msg = ws_stream.next().await.unwrap().unwrap();
    let welcome_json: serde_json::Value =
        serde_json::from_str(welcome_msg.to_text().unwrap()).unwrap();
    assert_eq!(welcome_json["type"], "welcome");
    assert_eq!(welcome_json["browser_id"], browser_id);

    ws_stream
        .send(WsMsg::Text(
            serde_json::json!({
                "type": "hello",
                "device_name": "Test Chrome Mac",
                "engine_mode": "dom",
                "paused": false,
                "active_tab": { "tab_id": 42, "title": "Example", "url": "https://example.com" },
                "tabs": [{ "tab_id": 42, "title": "Example", "url": "https://example.com", "active": true }]
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

    ws_stream
        .send(WsMsg::Text(
            serde_json::json!({ "type": "ping", "ts": 12345 })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let pong_msg = ws_stream.next().await.unwrap().unwrap();
    let pong_json: serde_json::Value = serde_json::from_str(pong_msg.to_text().unwrap()).unwrap();
    assert_eq!(pong_json["type"], "pong");
    assert_eq!(pong_json["ts"], 12345);

    // 5. Agent auth check & status call
    let bad_agent_resp = http
        .post(format!("{chat_base}/api/v1/ext/browser_bridge/agent/exec"))
        .bearer_auth("wrong-agent-token")
        .json(&serde_json::json!({
            "room_id": room.room_id,
            "agent_id": agt_id,
            "action": "status",
            "params": {}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_agent_resp.status().as_u16(), 401);

    let status_res: serde_json::Value = http
        .post(format!("{chat_base}/api/v1/ext/browser_bridge/agent/exec"))
        .bearer_auth(agt_token)
        .json(&serde_json::json!({
            "room_id": room.room_id,
            "agent_id": agt_id,
            "action": "status",
            "params": {}
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status_res["ok"], true);
    assert_eq!(status_res["browsers"][0]["online"], true);
    assert_eq!(status_res["browsers"][0]["tabs_count"], 1);

    // 6. Agent dispatches navigate -> WS receives exec_command -> replies command_result -> audit log stored
    let http_exec = http.clone();
    let exec_url = format!("{chat_base}/api/v1/ext/browser_bridge/agent/exec");
    let room_id_clone = room.room_id.clone();
    let exec_task = tokio::spawn(async move {
        http_exec
            .post(exec_url)
            .bearer_auth(agt_token)
            .json(&serde_json::json!({
                "room_id": room_id_clone,
                "agent_id": agt_id,
                "action": "navigate",
                "params": { "action": "goto", "url": "https://example.org/docs" }
            }))
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()
    });

    let cmd_frame = ws_stream.next().await.unwrap().unwrap();
    let cmd_json: serde_json::Value = serde_json::from_str(cmd_frame.to_text().unwrap()).unwrap();
    assert_eq!(cmd_json["type"], "exec_command");
    assert_eq!(cmd_json["action"], "navigate");
    let cmd_id = cmd_json["cmd_id"].as_str().unwrap().to_string();

    ws_stream
        .send(WsMsg::Text(
            serde_json::json!({
                "type": "command_result",
                "cmd_id": cmd_id,
                "ok": true,
                "target_url": "https://example.org/docs",
                "result": { "tab_id": 42, "url": "https://example.org/docs", "title": "Docs" }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

    let exec_res = exec_task.await.unwrap();
    assert_eq!(exec_res["ok"], true);
    assert_eq!(exec_res["result"]["title"], "Docs");

    // Verify audit log persisted
    let room_state: serde_json::Value = http
        .get(format!(
            "{chat_base}/api/v1/ext/browser_bridge/rooms/{}/state",
            room.room_id
        ))
        .bearer_auth("tok-browser-test")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(room_state["audit_logs"][0]["action"], "navigate");
    assert_eq!(
        room_state["audit_logs"][0]["target_url"],
        "https://example.org/docs"
    );

    // 7. Pause kill switch from Chrome extension stops agent commands immediately
    ws_stream
        .send(WsMsg::Text(
            serde_json::json!({ "type": "state_update", "paused": true })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let paused_res: serde_json::Value = http
        .post(format!("{chat_base}/api/v1/ext/browser_bridge/agent/exec"))
        .bearer_auth(agt_token)
        .json(&serde_json::json!({
            "room_id": room.room_id,
            "agent_id": agt_id,
            "action": "snapshot",
            "params": {}
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(paused_res["ok"], false);
    assert!(paused_res["error"]
        .as_str()
        .unwrap()
        .contains("BrowserPausedByUser"));

    // 8. Restricting allowed_agent_ids blocks unauthorized agent
    let _ = http
        .put(format!(
            "{chat_base}/api/v1/ext/browser_bridge/rooms/{}/binding",
            room.room_id
        ))
        .bearer_auth("tok-browser-test")
        .json(&serde_json::json!({
            "browser_id": browser_id,
            "mode": "active",
            "allowed_agent_ids": ["agt_somebody_else"]
        }))
        .send()
        .await
        .unwrap();

    let blocked_agent_resp = http
        .post(format!("{chat_base}/api/v1/ext/browser_bridge/agent/exec"))
        .bearer_auth(agt_token)
        .json(&serde_json::json!({
            "room_id": room.room_id,
            "agent_id": agt_id,
            "action": "snapshot",
            "params": {}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_agent_resp.status().as_u16(), 409);

    // 9. Deleting device removes room binding
    let del_resp = http
        .delete(format!(
            "{chat_base}/api/v1/ext/browser_bridge/devices/{browser_id}"
        ))
        .bearer_auth("tok-browser-test")
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status().as_u16(), 200);

    let after_del_state: serde_json::Value = http
        .get(format!(
            "{chat_base}/api/v1/ext/browser_bridge/rooms/{}/state",
            room.room_id
        ))
        .bearer_auth("tok-browser-test")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_del_state["bindings"].as_array().unwrap().len(), 0);
    assert_eq!(after_del_state["my_devices"].as_array().unwrap().len(), 0);

    cancel.cancel();
}

struct BrowserWasmTestModelBackend {
    seen_tools: Arc<Mutex<Vec<Vec<String>>>>,
    seen_image_urls: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl ModelBackend for BrowserWasmTestModelBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        let mut last_tool_name = String::new();
        let mut last_tool_output_str = String::new();
        let mut last_user_text = String::new();

        if let Some(Input::Items(ref items)) = request.input {
            let mut call_names: std::collections::HashMap<String, String> =
                std::collections::HashMap::new();
            for item in items {
                match item {
                    Item::Message { role, content, .. } if *role == MessageRole::User => {
                        let mut txt = String::new();
                        for p in content {
                            if let MessageContent::InputText { text } = p {
                                txt.push_str(text);
                            }
                        }
                        last_user_text = txt;
                        last_tool_name.clear();
                    }
                    Item::FunctionCall { call_id, name, .. } => {
                        call_names.insert(call_id.clone(), name.clone());
                    }
                    Item::FunctionCallOutput {
                        call_id, output, ..
                    } => {
                        last_tool_name = call_names.get(call_id).cloned().unwrap_or_default();
                        last_tool_output_str = serde_json::to_string(output).unwrap_or_default();
                        if let openresponses_rust::FunctionOutput::Content(parts) = output {
                            for part in parts {
                                if let MessageContent::InputImage {
                                    image_url: Some(url),
                                    ..
                                } = part
                                {
                                    self.seen_image_urls.lock().unwrap().push(url.clone());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        let tool_names: Vec<String> = serde_json::to_value(&request.tools)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        self.seen_tools.lock().unwrap().push(tool_names.clone());

        if tool_names.iter().any(|t| t == "chatroom_add_agent") {
            return Ok(make_openresponses_resource(
                "resp_mgr_noop",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Noop manager")],
                None,
            ));
        }

        if last_user_text.contains("CHECK_NO_BROWSER") {
            if last_tool_name.is_empty() {
                return Ok(make_openresponses_resource(
                    "resp_no_brw",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_no_brw_speak".into()),
                        call_id: "call_no_brw_speak".into(),
                        name: "chatroom_speak".into(),
                        arguments: json!({
                            "content": format!("HAS_BROWSER_TOOLS={}", tool_names.iter().any(|t| t == "browser_navigate"))
                        })
                        .to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ));
            }
            return Ok(make_openresponses_resource(
                "resp_no_brw_done",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Checked no-browser state.")],
                None,
            ));
        }

        if last_tool_name.is_empty() {
            return Ok(make_openresponses_resource(
                "resp_brw_nav",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_brw_nav".into()),
                    call_id: "call_brw_nav".into(),
                    name: "browser_navigate".into(),
                    arguments: json!({
                        "action": "goto",
                        "url": "https://example.com/app"
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        if last_tool_name == "browser_navigate" {
            return Ok(make_openresponses_resource(
                "resp_brw_shot",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_brw_shot".into()),
                    call_id: "call_brw_shot".into(),
                    name: "browser_screenshot".into(),
                    arguments: json!({
                        "detail": "preview"
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        if last_tool_name == "browser_screenshot" {
            return Ok(make_openresponses_resource(
                "resp_brw_speak",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_brw_speak".into()),
                    call_id: "call_brw_speak".into(),
                    name: "chatroom_speak".into(),
                    arguments: json!({
                        "content": format!("BROWSER_FLOW_OK output={last_tool_output_str}")
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        Ok(make_openresponses_resource(
            "resp_brw_done",
            "gpt-4.1-mini",
            vec![Item::assistant_message("Done")],
            None,
        ))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_browser_wasm_interceptor_and_multimodal_screenshot_full_e2e() {
    use base64::Engine as _;
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");

    // Stage all 3 compiled WASMs (`chatroom`, `browser`, `browser_interceptor`)
    let ext_dir = tmp.path().join("extensions");
    std::fs::create_dir_all(&ext_dir).unwrap();
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    std::fs::copy(
        chatroom_wasm_path(),
        ext_dir.join("ragent_chatroom_extension.wasm"),
    )
    .unwrap();
    let browser_wasm = manifest_dir
        .join("../../extensions/browser/target/wasm32-wasip2/release/ragent_browser_extension.wasm")
        .canonicalize()
        .expect("ragent_browser_extension.wasm must be built");
    std::fs::copy(&browser_wasm, ext_dir.join("ragent_browser_extension.wasm")).unwrap();
    let interceptor_wasm = manifest_dir
        .join("../../extensions/browser_interceptor/target/wasm32-wasip2/release/ragent_browser_interceptor.wasm")
        .canonicalize()
        .expect("ragent_browser_interceptor.wasm must be built");

    // 1. Start `ragents-apiserver`
    let ragents_token = "ragents-browser-e2e-token";
    let mut exts = ApiServerExtensions::new();
    exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new(ragents_token)));
    let store = SqliteStore::open_in_memory().unwrap();
    install_test_cluster_wasm(&store, "chatroom:chatroom", &chatroom_wasm_path());
    install_test_cluster_wasm(&store, "chatroom:browser", &browser_wasm);
    install_test_cluster_interceptor(
        &store,
        "browser_interceptor",
        "chatroom:browser_interceptor",
        &interceptor_wasm,
        vec![DaemonHookKind::EvaluatePermission],
        50,
        ExtensionFailPolicy::FailClosed,
        json!({
            "allowed_hosts": ["127.0.0.1"],
            "allowed_path_prefixes": ["/api/v1/ext/browser_bridge/agent/"]
        }),
    );
    let apiserver_state = ApiServerState::new(store, DEFAULT_LEASE_TTL_MS).with_extensions(exts);
    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = serve_tcp(api_listener, apiserver_state, cancel.clone())
        .await
        .unwrap();
    let ragents_url = format!("http://{api_addr}");

    // 2. Start `ragents-daemon` with cluster-synced `browser_interceptor`
    let seen_tools = Arc::new(Mutex::new(Vec::new()));
    let seen_image_urls = Arc::new(Mutex::new(Vec::new()));
    let model_backend = Arc::new(BrowserWasmTestModelBackend {
        seen_tools: seen_tools.clone(),
        seen_image_urls: seen_image_urls.clone(),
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
        node_id: NodeId::new("node-browser-e2e"),
        server_url: ragents_url.clone(),
        auth_token: Some(ragents_token.to_string()),
        executor_mode: ExecutorMode::InProcess,
        max_concurrent_runners: 4,
        max_turns: None,
        max_tool_calls_per_turn: ragents_daemon::DEFAULT_MAX_TOOL_CALLS_PER_TURN,
        default_system_prompt: "You are a helpful agent.".to_string(),
        default_model: Some("gpt-4.1-mini".to_string()),
        temp_root_dir: tmp.path().join("daemon_tmp"),
        extensions_dir: ext_dir,
        max_cached_extension_versions: 3,
        allowed_workspace_dirs: vec![],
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

    // 3. Start `chatroom-server`
    let chat_token = "chat-browser-e2e-secret";
    let chat_store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let chat_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_local_addr = chat_listener.local_addr().unwrap();
    let chat_base = format!("http://{chat_local_addr}");
    let ws_base = format!("ws://{chat_local_addr}");
    let ragents_client =
        RagentsClient::new(ragents_url).with_auth_token(Some(ragents_token.to_string()));
    let coordinator = RoomCoordinator::new(chat_store, ragents_client, chat_base.clone());
    let chat_state = ChatServerState::new(coordinator, Some(chat_token.to_string()));
    serve_chat_tcp(chat_listener, chat_state, cancel.clone())
        .await
        .unwrap();

    let http = reqwest::Client::new();

    // 4. Create room & verify `browser_*` tools are NOT exposed before attaching a browser
    let created_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_token)
        .json(&CreateRoomRequest {
            name: "浏览器联调室".to_string(),
            description: "Full WASM + Interceptor + WS test".to_string(),
            default_agent_name: Some("Pilot".to_string()),
            default_agent_role: Some("Web 操作助手".to_string()),
            default_agent_persona: Some("You are @Pilot.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: Some(false),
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

    let _ = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "CHECK_NO_BROWSER".to_string(),
            mentions: vec!["Pilot".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap();

    let mut no_brw_ok = false;
    let mut last_debug = String::new();
    for _ in 0..100 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        last_debug = format!(
            "msgs={:?}, agents={:?}, seen_tools={:?}",
            d.messages.iter().map(|m| &m.content).collect::<Vec<_>>(),
            d.agents
                .iter()
                .map(|a| (&a.name, &a.runtime_state))
                .collect::<Vec<_>>(),
            seen_tools.lock().unwrap().clone(),
        );
        if d.messages
            .iter()
            .any(|m| m.content == "HAS_BROWSER_TOOLS=false")
            && d.agents
                .iter()
                .all(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            no_brw_ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert!(
        no_brw_ok,
        "browser_* tools must remain hidden when room has no browser bound; {last_debug}"
    );

    // 5. Pair & connect mock Chrome extension over WebSocket (auto-mounts to room)
    let code_json: serde_json::Value = http
        .post(format!(
            "{chat_base}/api/v1/ext/browser_bridge/pairing-codes"
        ))
        .bearer_auth(chat_token)
        .json(&json!({ "room_id": room_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pair_json: serde_json::Value = http
        .post(format!("{chat_base}/api/v1/ext/browser_bridge/client/pair"))
        .json(&json!({
            "code": code_json["code"],
            "device_name": "E2E Chrome",
            "driver_type": "chrome_extension"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let device_token = pair_json["device_token"].as_str().unwrap();

    let (mut ws_stream, _) = tokio_tungstenite::connect_async(format!(
        "{ws_base}/api/v1/ext/browser_bridge/client/ws?token={device_token}"
    ))
    .await
    .unwrap();
    let _welcome = ws_stream.next().await.unwrap().unwrap();
    ws_stream
        .send(WsMsg::Text(
            json!({
                "type": "hello",
                "device_name": "E2E Chrome",
                "engine_mode": "dom",
                "paused": false,
                "active_tab": { "tab_id": 1, "title": "Init", "url": "https://example.com" },
                "tabs": [{ "tab_id": 1, "title": "Init", "url": "https://example.com", "active": true }]
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

    // Spawn mock Chrome WS command responder
    let ws_cancel = cancel.clone();
    tokio::spawn(async move {
        let fake_webp_b64 =
            base64::engine::general_purpose::STANDARD.encode(b"RIFF\x00\x00\x00\x00WEBPfake");
        loop {
            tokio::select! {
                _ = ws_cancel.cancelled() => break,
                frame = ws_stream.next() => {
                    let Some(Ok(WsMsg::Text(txt))) = frame else { break; };
                    let Ok(msg) = serde_json::from_str::<serde_json::Value>(&txt) else { continue; };
                    if msg["type"] == "exec_command" {
                        let cmd_id = msg["cmd_id"].as_str().unwrap();
                        let action = msg["action"].as_str().unwrap();
                        let result = match action {
                            "navigate" => json!({
                                "tab_id": 1,
                                "url": "https://example.com/app",
                                "title": "App Page",
                                "status": "complete"
                            }),
                            "screenshot" => json!({
                                "mime_type": "image/webp",
                                "data_base64": fake_webp_b64,
                                "width": 1280,
                                "height": 720,
                                "detail": "preview",
                                "url": "https://example.com/app",
                                "title": "App Page"
                            }),
                            _ => json!({})
                        };
                        let _ = ws_stream
                            .send(WsMsg::Text(
                                json!({
                                    "type": "command_result",
                                    "cmd_id": cmd_id,
                                    "ok": true,
                                    "target_url": "https://example.com/app",
                                    "result": result
                                })
                                .to_string()
                                .into(),
                            ))
                            .await;
                    }
                }
            }
        }
    });

    // 6. Trigger BROWSER_FLOW -> WASM browser extension + WASM browser_interceptor auto-allow + multimodal screenshot
    let _ = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "BROWSER_FLOW 打开页面并截图汇报".to_string(),
            mentions: vec!["Pilot".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap();

    let mut flow_ok = false;
    for _ in 0..150 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.messages
            .iter()
            .any(|m| m.content.starts_with("BROWSER_FLOW_OK "))
        {
            flow_ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert!(
        flow_ok,
        "Agent must navigate & screenshot via browser WASM + browser_interceptor auto-allow without manual approval"
    );

    let imgs = seen_image_urls.lock().unwrap();
    assert!(
        imgs.iter().any(|u| u.starts_with("data:image/webp;base64,")),
        "Model request must receive multimodal WebP InputImage from browser_screenshot; seen_image_urls={imgs:?}"
    );

    let room_state: serde_json::Value = http
        .get(format!(
            "{chat_base}/api/v1/ext/browser_bridge/rooms/{room_id}/state"
        ))
        .bearer_auth(chat_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let actions: Vec<&str> = room_state["audit_logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l["action"].as_str())
        .collect();
    assert!(actions.contains(&"navigate"));
    assert!(actions.contains(&"screenshot"));

    cancel.cancel();
}
