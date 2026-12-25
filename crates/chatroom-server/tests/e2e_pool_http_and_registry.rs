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

struct PendingPoolWithdrawBackend;

#[async_trait]
impl ModelBackend for PendingPoolWithdrawBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        let mut last_item_is_tool_output = false;
        let mut latest_user = String::new();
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
                        latest_user = txt;
                        last_item_is_tool_output = false;
                    }
                    Item::FunctionCallOutput { .. } => {
                        last_item_is_tool_output = true;
                    }
                    _ => {}
                }
            }
        }
        if last_item_is_tool_output {
            return Ok(make_openresponses_resource(
                "resp_pool_done",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Observed.")],
                None,
            ));
        }
        if latest_user.contains("go speak") {
            return Ok(make_openresponses_resource(
                "resp_pool_speak",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_pool_speak".into()),
                    call_id: "call_pool_speak_1".into(),
                    name: "chatroom_speak".into(),
                    arguments: json!({
                        "content": "ALPHA_BROADCAST_UNCONSUMED",
                        "mentions": []
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }
        Ok(make_openresponses_resource(
            "resp_pool_obs",
            "gpt-4.1-mini",
            vec![Item::assistant_message("Observed.")],
            None,
        ))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_room_pending_pool_withdraw_human_and_unconsumed_only_e2e() {
    let chatroom_wasm = chatroom_wasm_path();
    if !chatroom_wasm.exists() {
        return;
    }

    let tmp_dir = tempfile::tempdir().unwrap();
    let api_store = SqliteStore::open_in_memory().unwrap();
    install_test_cluster_wasm(&api_store, "chatroom:chatroom", &chatroom_wasm);
    let mut api_exts = ApiServerExtensions::new();
    api_exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new("api-tok")));
    let api_state = ApiServerState::new(api_store, DEFAULT_LEASE_TTL_MS).with_extensions(api_exts);
    let cancel = CancellationToken::new();
    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = serve_tcp(api_listener, api_state, cancel.clone())
        .await
        .unwrap();
    let api_base = format!("http://{api_addr}");

    let backend = Arc::new(PendingPoolWithdrawBackend);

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
    allowed_dirs.push(tmp_dir.path().to_path_buf());

    let daemon_cfg = DaemonConfig {
        node_id: NodeId::new("node-pool-withdraw-e2e"),
        server_url: api_base.clone(),
        auth_token: Some("api-tok".to_string()),
        executor_mode: ExecutorMode::InProcess,
        max_concurrent_runners: 8,
        max_turns: None,
        max_tool_calls_per_turn: ragents_daemon::DEFAULT_MAX_TOOL_CALLS_PER_TURN,
        default_system_prompt: "You are a helpful agent.".to_string(),
        default_model: Some("gpt-4.1-mini".to_string()),
        temp_root_dir: tmp_dir.path().join("daemon-tmp"),
        extensions_dir: tmp_dir.path().join("daemon-extensions"),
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

    let daemon = AgentDaemon::new(daemon_cfg).with_model_backend(backend);
    daemon.start(cancel.clone()).await.unwrap();

    let chat_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_addr = chat_listener.local_addr().unwrap();
    let chat_base = format!("http://{chat_addr}");
    let chat_auth_token = "chat-pool-tok";

    let ragents_client = RagentsClient::new(&api_base).with_auth_token(Some("api-tok".to_string()));
    let default_extensions = vec![SessionExtensionOverride {
        id: CanonicalExtensionId::parse("chatroom:chatroom").unwrap(),
        enabled: Some(true),
        config_patch: None,
    }];

    let chat_store = ChatroomStore::open_in_memory("gpt-4.1-mini", default_extensions).unwrap();
    let coordinator = RoomCoordinator::new(
        chat_store.clone(),
        ragents_client.clone(),
        chat_base.clone(),
    );
    let chat_state = ChatServerState::new(coordinator.clone(), Some(chat_auth_token.to_string()));
    serve_chat_tcp(chat_listener, chat_state, cancel.clone())
        .await
        .unwrap();

    let http = reqwest::Client::new();
    for _ in 0..40 {
        if let Ok(Some(node)) = ragents_client
            .get_node(&NodeId::new("node-pool-withdraw-e2e"))
            .await
        {
            if node.status.phase == NodePhase::Ready {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let ws_dir = tmp_dir.path().join("pool_ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().to_string();

    let created_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "PoolLab".to_string(),
            description: "Pool withdraw test".to_string(),
            default_agent_name: Some("Alpha".to_string()),
            default_agent_role: None,
            default_agent_persona: Some("You are Alpha.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-pool-withdraw-e2e".to_string()),
            workspace_path: Some(ws_str.clone()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let room_id = created_room.room.room_id.clone();

    // Add second agent Beta so broadcasts remain in pending pool
    let _: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/agents"))
        .bearer_auth(chat_auth_token)
        .json(&CreateAgentRequest {
            name: "Beta".to_string(),
            role_title: "Reviewer".to_string(),
            avatar: "🦊".to_string(),
            persona_prompt: "You are Beta.".to_string(),
            model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-pool-withdraw-e2e".to_string()),
            workspace_path: Some(ws_str.clone()),
            room_lock_secs: Some(3600),
            initial_context_limit: Some(10),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Ensure peek is disabled so unmentioned messages stay in pending pool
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

    // 1. Trigger Alpha Turn 1 -> Alpha posts broadcast ALPHA_BROADCAST_UNCONSUMED
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Alpha go speak".to_string(),
            mentions: vec!["Alpha".to_string()],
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

    let mut agent_msg_seq = None;
    for _ in 0..120 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if let Some(m) = d
            .messages
            .iter()
            .find(|m| m.content.contains("ALPHA_BROADCAST_UNCONSUMED"))
        {
            if d.agents
                .iter()
                .all(|a| a.runtime_state == AgentRuntimeState::Idle)
            {
                agent_msg_seq = Some(m.msg_seq);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let agent_msg_seq = agent_msg_seq.expect("Alpha broadcast message missing");

    // Agent message has delivered_agent_names = [] yet MUST have can_withdraw = false, and API rejects withdraw!
    let pool1: RoomPendingPoolResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}/pending-pool"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ag_pool_entry = pool1
        .waiting_messages
        .iter()
        .find(|m| m.msg_seq == agent_msg_seq)
        .unwrap();
    assert!(!ag_pool_entry.can_withdraw);
    assert!(ag_pool_entry.delivered_agent_names.is_empty());

    let reject_agent_resp = http
        .post(format!(
            "{chat_base}/api/v1/rooms/{room_id}/pending-pool/{agent_msg_seq}/withdraw"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap();
    assert_eq!(reject_agent_resp.status().as_u16(), 400);

    // 2. Post unmentioned Human broadcast H_CTX -> unconsumed -> can_withdraw = true initially
    let h_ctx_msg: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "HUMAN_BROADCAST_BEFORE_CTX".to_string(),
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
    let pool2: RoomPendingPoolResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}/pending-pool"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(pool2
        .waiting_messages
        .iter()
        .any(|m| m.msg_seq == h_ctx_msg.msg_seq && m.can_withdraw));

    // Have Alpha consume H_CTX via internal chatroom_get_context
    let alpha_secret = chat_store
        .get_agent(&created_room.agents[0].agent_id)
        .unwrap()
        .unwrap()
        .agent_secret_token;
    let ctx_call_resp = http
        .post(format!("{chat_base}/api/v1/internal/room-context"))
        .bearer_auth(&alpha_secret)
        .json(&json!({
            "agent_id": created_room.agents[0].agent_id,
            "limit": 10
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ctx_call_resp.status().as_u16(), 200);

    let pool3: RoomPendingPoolResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}/pending-pool"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let h_entry_after_ctx = pool3
        .waiting_messages
        .iter()
        .find(|m| m.msg_seq == h_ctx_msg.msg_seq)
        .unwrap();
    assert!(!h_entry_after_ctx.can_withdraw);
    assert!(h_entry_after_ctx
        .delivered_agent_names
        .iter()
        .any(|n| n.contains("Alpha")));

    let reject_consumed_resp = http
        .post(format!(
            "{chat_base}/api/v1/rooms/{room_id}/pending-pool/{}/withdraw",
            h_ctx_msg.msg_seq
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap();
    assert_eq!(reject_consumed_resp.status().as_u16(), 409);

    // 3. Post a genuinely unconsumed Human broadcast -> can_withdraw = true -> withdraw succeeds!
    let h_ok_msg: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "HUMAN_UNCONSUMED_OK".to_string(),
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
    let ok_withdraw = http
        .post(format!(
            "{chat_base}/api/v1/rooms/{room_id}/pending-pool/{}/withdraw",
            h_ok_msg.msg_seq
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_withdraw.status().as_u16(), 200);

    cancel.cancel();
}

#[tokio::test]
async fn test_http_compression_etag_and_sse_uncompressed() {
    let cancel = CancellationToken::new();
    let chat_store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let chat_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_addr = chat_listener.local_addr().unwrap();
    let chat_base = format!("http://{chat_addr}");
    let ragents_client = RagentsClient::new("http://127.0.0.1:9".to_string());
    let coordinator = RoomCoordinator::new(chat_store, ragents_client, chat_base.clone());
    let chat_state = ChatServerState::new(coordinator, Some("tok-compress-test".to_string()));
    serve_chat_tcp(chat_listener, chat_state, cancel.clone())
        .await
        .unwrap();

    let http = reqwest::Client::new();

    // 1. Index HTML returns ETag + gzip compression when Accept-Encoding: gzip is sent
    let resp = http
        .get(format!("{chat_base}/"))
        .header("Accept-Encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    assert_eq!(
        resp.headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok()),
        Some("gzip")
    );
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .expect("etag header on /")
        .to_string();
    let compressed_bytes = resp.bytes().await.unwrap();
    assert!(
        compressed_bytes.len() < 400_000,
        "expected gzipped index.html < 400KB, got {}B",
        compressed_bytes.len()
    );

    // 2. Conditional GET with matching If-None-Match returns 304 Not Modified
    let not_modified = http
        .get(format!("{chat_base}/"))
        .header("If-None-Match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(not_modified.status().as_u16(), 304);

    // 3. SSE endpoint must NOT be compressed even when Accept-Encoding: gzip is sent
    let sse_resp = http
        .get(format!("{chat_base}/api/v1/events/stream"))
        .bearer_auth("tok-compress-test")
        .header("Accept-Encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status().as_u16(), 200);
    assert!(
        sse_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream")),
        "expected text/event-stream content-type"
    );
    assert!(
        sse_resp.headers().get("content-encoding").is_none(),
        "SSE stream must never have Content-Encoding compression"
    );

    cancel.cancel();
}

#[tokio::test]
async fn test_publish_ext_registry_ragent_ext_toml_and_manager_tool_isolation_e2e() {
    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let chatroom_repo_root = manifest_dir.join("../..").canonicalize().unwrap();

    // 1. Run `scripts/publish-ext-registry.py` on `ragents-chat/extensions` (`chatroom` repo)
    let chatroom_reg_dir = tmp.path().join("reg-chatroom");
    let py_status = std::process::Command::new("python3")
        .arg(chatroom_repo_root.join("scripts/publish-ext-registry.py"))
        .arg("--extensions-root")
        .arg(chatroom_repo_root.join("extensions"))
        .arg("--out-dir")
        .arg(&chatroom_reg_dir)
        .arg("--relative-urls")
        .status()
        .expect("run ragents-chat publish-ext-registry.py");
    assert!(
        py_status.success(),
        "ragents-chat publish-ext-registry.py must succeed"
    );
    assert!(chatroom_reg_dir.join("index.json").is_file());
    assert!(chatroom_reg_dir.join("packages/chatroom.json").is_file());
    assert!(chatroom_reg_dir.join("packages/browser.json").is_file());
    assert!(chatroom_reg_dir
        .join("packages/browser_interceptor.json")
        .is_file());

    // Verify packages/browser.json has relative `blobs/...` URL and NO legacy lock keys
    let browser_pkg_raw =
        std::fs::read_to_string(chatroom_reg_dir.join("packages/browser.json")).unwrap();
    let browser_pkg: serde_json::Value = serde_json::from_str(&browser_pkg_raw).unwrap();
    let browser_ver = &browser_pkg["versions"]["0.1.0"];
    assert_eq!(browser_ver["wasm_url"], "blobs/browser-0.1.0.wasm");
    assert!(browser_ver["security"].get("allow_agent_toggle").is_none());
    assert!(browser_ver["security"].get("allow_agent_config").is_none());
    assert!(browser_ver["security"].get("locked_config_keys").is_none());

    // 2. Also publish `ragents/extensions` (`default` repo) if sibling workspace exists
    let store = SqliteStore::open_in_memory().unwrap();
    let catalog = ClusterExtensionCatalog::new();
    store
        .upsert_extension_repo(ExtensionRepoEntry {
            name: "chatroom".to_string(),
            index_url: format!("file://{}/index.json", chatroom_reg_dir.display()),
            enabled: true,
            allow: vec![],
            deny: vec![],
        })
        .unwrap();

    let sibling_ragents = chatroom_repo_root.join("../ragents");
    let sibling_shell_wasm = sibling_ragents
        .join("extensions/shell/target/wasm32-wasip2/release/ragent_shell_extension.wasm");
    let has_sibling_default_reg = sibling_shell_wasm.is_file()
        && sibling_ragents
            .join("scripts/publish-ext-registry.py")
            .is_file();
    if has_sibling_default_reg {
        let default_reg_dir = tmp.path().join("reg-default");
        let st = std::process::Command::new("python3")
            .arg(sibling_ragents.join("scripts/publish-ext-registry.py"))
            .arg("--extensions-root")
            .arg(sibling_ragents.join("extensions"))
            .arg("--out-dir")
            .arg(&default_reg_dir)
            .arg("--relative-urls")
            .status()
            .expect("run ragents publish-ext-registry.py");
        assert!(st.success(), "ragents publish-ext-registry.py must succeed");
        store
            .upsert_extension_repo(ExtensionRepoEntry {
                name: "default".to_string(),
                index_url: format!("file://{}/index.json", default_reg_dir.display()),
                enabled: true,
                allow: vec![],
                deny: vec![],
            })
            .unwrap();
        for ext_name in ["shell", "compaction", "permissions", "file_editor"] {
            catalog
                .install_extension(
                    &store,
                    InstallClusterExtensionRequest {
                        id: CanonicalExtensionId::parse(ext_name).unwrap(),
                        version_req: Some("0.x".to_string()),
                        wasm_url: None,
                        mirrors: vec![],
                        sha256: None,
                        version: None,
                        wit_version: None,
                        enabled: None,
                        config: None,
                        allowed_dirs: None,
                        filter_env: None,
                    },
                )
                .await
                .unwrap();
        }
    }

    // Install chatroom extensions + browser_interceptor via ClusterExtensionCatalog
    for ext_name in ["chatroom:chatroom", "chatroom:browser"] {
        catalog
            .install_extension(
                &store,
                InstallClusterExtensionRequest {
                    id: CanonicalExtensionId::parse(ext_name).unwrap(),
                    version_req: Some("0.1.0".to_string()),
                    wasm_url: None,
                    mirrors: vec![],
                    sha256: None,
                    version: None,
                    wit_version: None,
                    enabled: None,
                    config: None,
                    allowed_dirs: None,
                    filter_env: if ext_name == "chatroom:chatroom" {
                        Some(vec!["RAGENTS_CHAT_AUTH_TOKEN".to_string()])
                    } else {
                        None
                    },
                },
            )
            .await
            .unwrap();
    }
    catalog
        .upsert_interceptor(
            &store,
            UpsertClusterInterceptorRequest {
                id: "browser_interceptor".to_string(),
                extension_id: Some(
                    CanonicalExtensionId::parse("chatroom:browser_interceptor").unwrap(),
                ),
                version_req: Some("0.1.0".to_string()),
                hooks: vec![DaemonHookKind::EvaluatePermission],
                priority: Some(50),
                fail_policy: Some(ExtensionFailPolicy::FailClosed),
                enabled: Some(true),
                config: Some(json!({
                    "allowed_hosts": ["127.0.0.1"],
                    "allowed_path_prefixes": ["/api/v1/ext/browser_bridge/agent/"]
                })),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    // 3. Start apiserver + daemon + chatroom-server
    let ragents_token = "reg-e2e-token";
    let mut exts = ApiServerExtensions::new();
    exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new(ragents_token)));
    let apiserver_state = ApiServerState::new(store, DEFAULT_LEASE_TTL_MS).with_extensions(exts);
    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_addr = serve_tcp(api_listener, apiserver_state, cancel.clone())
        .await
        .unwrap();
    let ragents_url = format!("http://{api_addr}");

    struct RegistryE2eBackend {
        tools_by_role: Arc<Mutex<Vec<(String, Vec<String>)>>>,
    }
    #[async_trait]
    impl ModelBackend for RegistryE2eBackend {
        async fn create_response(
            &self,
            _endpoint: &ModelEndpointConfig,
            request: CreateResponseBody,
        ) -> Result<ResponseResource, CoreError> {
            let instructions = request.instructions.clone().unwrap_or_default();
            let role = if instructions.contains("You are @Manager") {
                "manager"
            } else {
                "worker"
            };
            let tool_names: Vec<String> = request
                .tools
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .filter_map(|t| match t {
                    openresponses_rust::Tool::Function { name, .. } => Some(name.clone()),
                    _ => None,
                })
                .collect();
            self.tools_by_role
                .lock()
                .unwrap()
                .push((role.to_string(), tool_names));

            let has_tool_output = matches!(
                request.input,
                Some(Input::Items(ref items)) if matches!(items.last(), Some(Item::FunctionCallOutput { .. }))
            );
            let out = if has_tool_output {
                vec![Item::assistant_message("Done.")]
            } else {
                let text = if role == "manager" {
                    "MANAGER_REGISTRY_OK"
                } else {
                    "WORKER_REGISTRY_OK"
                };
                vec![Item::FunctionCall {
                    id: None,
                    call_id: format!("call_{role}_speak"),
                    name: "chatroom_speak".to_string(),
                    arguments: json!({
                        "content": text,
                        "mentions": ["Human"]
                    })
                    .to_string(),
                    status: None,
                }]
            };
            Ok(make_openresponses_resource(
                &format!("resp_reg_{role}"),
                "gpt-4.1-mini",
                out,
                None,
            ))
        }
    }

    let tools_by_role = Arc::new(Mutex::new(Vec::new()));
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
        node_id: NodeId::new("node-reg-e2e"),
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
        allowed_workspace_dirs: vec![],
        labels: BTreeMap::new(),
        taints: vec![],
        auto_discover_models: false,
        use_cluster_models: true,
        models,
        default_permissions: PermissionPolicyLayer::default(),
        parallel: Default::default(),
    };
    let daemon = AgentDaemon::new(daemon_cfg).with_model_backend(Arc::new(RegistryE2eBackend {
        tools_by_role: tools_by_role.clone(),
    }));
    daemon.start(cancel.clone()).await.unwrap();

    let chat_token = "chat-reg-e2e-secret";
    let chat_store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let chat_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_base = format!("http://{}", chat_listener.local_addr().unwrap());
    let ragents_client =
        RagentsClient::new(ragents_url).with_auth_token(Some(ragents_token.to_string()));
    let coordinator = RoomCoordinator::new(chat_store, ragents_client, chat_base.clone());
    let chat_state = ChatServerState::new(coordinator, Some(chat_token.to_string()));
    serve_chat_tcp(chat_listener, chat_state, cancel.clone())
        .await
        .unwrap();

    let http = reqwest::Client::new();
    let created_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_token)
        .json(&CreateRoomRequest {
            name: "静态仓库联调室".to_string(),
            description: "Registry E2E".to_string(),
            default_agent_name: Some("Worker".to_string()),
            default_agent_role: Some("研发助手".to_string()),
            default_agent_persona: Some("You are @Worker.".to_string()),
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

    // 4. Mention @Manager AND @Worker -> verify Manager has ONLY chatroom_* tools (no shell/editor/permissions/browser)
    for (mention, expected_msg) in [
        ("Manager", "MANAGER_REGISTRY_OK"),
        ("Worker", "WORKER_REGISTRY_OK"),
    ] {
        let _ = http
            .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
            .bearer_auth(chat_token)
            .json(&PostMessageRequest {
                sender_name: "Human".to_string(),
                content: format!("Ping {mention}"),
                mentions: vec![mention.to_string()],
                visible_to: vec![],
                reply_to_seq: None,
                is_realtime: false,
            })
            .send()
            .await
            .unwrap();

        let mut ok = false;
        for _ in 0..120 {
            let d: RoomDetailResponse = http
                .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
                .bearer_auth(chat_token)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if d.messages.iter().any(|m| m.content == expected_msg) {
                ok = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        assert!(ok, "expected {expected_msg} from {mention}");
    }

    let recorded = tools_by_role.lock().unwrap();
    let mgr_tools = recorded
        .iter()
        .find(|(role, _)| role == "manager")
        .map(|(_, t)| t.clone())
        .expect("manager must be invoked");
    assert!(mgr_tools.iter().any(|t| t == "chatroom_speak"));
    assert!(!mgr_tools.iter().any(|t| t == "shell"));
    assert!(!mgr_tools.iter().any(|t| t == "read"));
    assert!(!mgr_tools.iter().any(|t| t == "request_permission"));
    assert!(!mgr_tools.iter().any(|t| t.starts_with("browser_")));

    let worker_tools = recorded
        .iter()
        .find(|(role, _)| role == "worker")
        .map(|(_, t)| t.clone())
        .expect("worker must be invoked");
    assert!(worker_tools.iter().any(|t| t == "chatroom_speak"));
    if has_sibling_default_reg {
        assert!(worker_tools.iter().any(|t| t == "shell"));
        assert!(worker_tools.iter().any(|t| t == "read"));
    }

    cancel.cancel();
}
