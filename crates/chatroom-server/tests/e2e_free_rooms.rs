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
async fn test_free_agent_cross_room_priority_order_e2e() {
    let api_store = SqliteStore::open_in_memory().unwrap();
    install_test_cluster_wasm(&api_store, "chatroom:chatroom", &chatroom_wasm_path());
    let mut api_exts = ApiServerExtensions::new();
    api_exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new("api-tok")));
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

    // Create 4 rooms; share `Rover` across all 4
    let r_home = coordinator
        .create_room_with_default_agent(CreateRoomRequest {
            name: "Home".to_string(),
            description: String::new(),
            default_agent_name: Some("Rover".to_string()),
            default_agent_role: None,
            default_agent_persona: None,
            default_agent_model: None,
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: None,
            room_prompts: None,
        })
        .await
        .unwrap();
    let rover_id = r_home.agents[0].agent_id.clone();

    let r_pending = coordinator
        .create_room_with_default_agent(CreateRoomRequest {
            name: "PendingRoom".to_string(),
            description: String::new(),
            default_agent_name: None,
            default_agent_role: None,
            default_agent_persona: None,
            default_agent_model: None,
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: None,
            room_prompts: None,
        })
        .await
        .unwrap();
    let r_realtime = coordinator
        .create_room_with_default_agent(CreateRoomRequest {
            name: "RealtimeRoom".to_string(),
            description: String::new(),
            default_agent_name: None,
            default_agent_role: None,
            default_agent_persona: None,
            default_agent_model: None,
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: None,
            room_prompts: None,
        })
        .await
        .unwrap();
    let r_manager = coordinator
        .create_room_with_default_agent(CreateRoomRequest {
            name: "ManagerRoom".to_string(),
            description: String::new(),
            default_agent_name: None,
            default_agent_role: None,
            default_agent_persona: None,
            default_agent_model: None,
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: None,
            room_prompts: None,
        })
        .await
        .unwrap();

    for target in [&r_pending, &r_realtime, &r_manager] {
        coordinator
            .attach_existing_agent_to_room(
                &target.room.room_id,
                AttachAgentToRoomRequest {
                    agent_id: rover_id.clone(),
                    initial_context_limit: Some(10),
                },
            )
            .await
            .unwrap();
    }

    // Rover is currently locked in Home. Queue:
    // - PendingRoom: 2 pending mentions
    // - RealtimeRoom: 1 realtime mention
    // - ManagerRoom: 1 @Manager mention
    for i in 1..=2 {
        chat_store
            .append_message(
                &r_pending.room.room_id,
                SenderKind::Human,
                "human",
                "Human",
                format!("@Rover pending #{i}"),
                vec!["Rover".to_string()],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
    }
    chat_store
        .append_message(
            &r_realtime.room.room_id,
            SenderKind::Human,
            "human",
            "Human",
            "@Rover realtime!".to_string(),
            vec!["Rover".to_string()],
            vec![],
            None,
            true,
            None,
            None,
        )
        .unwrap();
    let mgr_rm_agent = chat_store
        .get_room_manager_agent(&r_manager.room.room_id)
        .unwrap()
        .unwrap();
    chat_store
        .append_message(
            &r_manager.room.room_id,
            SenderKind::Manager,
            &mgr_rm_agent.agent_id,
            &mgr_rm_agent.name,
            "@Rover manager summon!".to_string(),
            vec!["Rover".to_string()],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();

    // Release lock -> Tier 1 (realtime) must beat both @Manager non-realtime & PendingRoom!
    let released = coordinator
        .release_agent_lock(&rover_id, false)
        .await
        .unwrap();
    let mut picked_realtime_room = false;
    for _ in 0..40 {
        if let Some(ag) = chat_store.get_agent(&released.agent_id).unwrap() {
            if ag.active_room_id.as_deref() == Some(r_realtime.room.room_id.as_str()) {
                picked_realtime_room = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        picked_realtime_room,
        "Free dispatch must pick realtime ahead of non-realtime @Manager and pending"
    );

    // Simulate active turn completion & release lock -> PendingRoom (2 unread) must beat ManagerRoom (1 unread, no @Manager boost)!
    chat_store
        .update_agent_runtime_state(&rover_id, AgentRuntimeState::Idle, None)
        .unwrap();
    coordinator
        .release_agent_lock(&rover_id, false)
        .await
        .unwrap();
    let mut picked_pending_room = false;
    for _ in 0..40 {
        if let Some(ag) = chat_store.get_agent(&rover_id).unwrap() {
            if ag.active_room_id.as_deref() == Some(r_pending.room.room_id.as_str()) {
                picked_pending_room = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        picked_pending_room,
        "Free dispatch must pick PendingRoom (2 unread) ahead of ManagerRoom (1 unread, no @Manager priority)"
    );

    // Simulate active turn completion & release lock -> remaining ManagerRoom is picked last!
    chat_store
        .update_agent_runtime_state(&rover_id, AgentRuntimeState::Idle, None)
        .unwrap();
    coordinator
        .release_agent_lock(&rover_id, false)
        .await
        .unwrap();
    let mut picked_manager_room = false;
    for _ in 0..40 {
        if let Some(ag) = chat_store.get_agent(&rover_id).unwrap() {
            if ag.active_room_id.as_deref() == Some(r_manager.room.room_id.as_str()) {
                picked_manager_room = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        picked_manager_room,
        "Free dispatch must pick remaining ManagerRoom"
    );

    cancel.cancel();
}

#[tokio::test]
async fn test_free_agent_create_private_room_e2e() {
    let chatroom_wasm = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "../../extensions/chatroom/target/wasm32-wasip2/release/ragent_chatroom_extension.wasm",
    );
    if !chatroom_wasm.exists() {
        return;
    }

    let tmp_dir = tempfile::tempdir().unwrap();
    let api_store = SqliteStore::open_in_memory().unwrap();
    install_test_cluster_wasm(&api_store, "chatroom:chatroom", &chatroom_wasm);
    let mut api_exts = ApiServerExtensions::new();
    api_exts.add_authn(Arc::new(StaticTokenAuthnPlugin::new("api-tok")));
    let api_state = ApiServerState::new(api_store, DEFAULT_LEASE_TTL_MS).with_extensions(api_exts);
    let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cancel = CancellationToken::new();
    let api_addr = serve_tcp(api_listener, api_state, cancel.clone())
        .await
        .unwrap();
    let api_base = format!("http://{api_addr}");

    let seen_turns = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(DecoupledSwitchBackend {
        seen_turns: seen_turns.clone(),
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

    let mut allowed_dirs = default_allowed_workspace_dirs();
    allowed_dirs.push(tmp_dir.path().to_path_buf());

    let daemon_cfg = DaemonConfig {
        node_id: NodeId::new("node-private-room-e2e"),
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
    let chat_auth_token = "chat-private-tok";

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
            .get_node(&NodeId::new("node-private-room-e2e"))
            .await
        {
            if node.status.phase == NodePhase::Ready {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let ws_dir = tmp_dir.path().join("shared_ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().to_string();

    let main_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "MainLab".to_string(),
            description: "Shared lab room".to_string(),
            default_agent_name: Some("SoloAgent".to_string()),
            default_agent_role: None,
            default_agent_persona: Some("You are SoloAgent.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-private-room-e2e".to_string()),
            workspace_path: Some(ws_str.clone()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let main_room_id = main_room.room.room_id.clone();
    let solo_id = main_room.agents[0].agent_id.clone();

    // Seed workspace permission on SoloAgent's main session & chat once in MainLab
    let mut granted = PermissionPolicyLayer::default();
    granted.grant_capability(&CapabilityRequest::FileRead {
        path: ws_dir.join("private-ok.txt"),
    });
    let (pk_node, pk_ws) = chatroom_server::store::permission_key_for_room(&main_room.room);
    chat_store
        .save_agent_workspace_permissions(&solo_id, &pk_node, &pk_ws, &granted)
        .unwrap();

    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{main_room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@SoloAgent ALPHA_HELLO".to_string(),
            mentions: vec!["SoloAgent".to_string()],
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

    let mut main_done = false;
    for _ in 0..160 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{main_room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.messages
            .iter()
            .any(|m| m.content.contains("ACK_FROM_AGENT"))
            && d.agents[0].runtime_state == AgentRuntimeState::Idle
        {
            main_done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert!(
        main_done,
        "SoloAgent should answer initial message in MainLab"
    );

    // 1. While locked, creating a private room MUST reject with 409 Conflict
    let locked_resp = http
        .post(format!("{chat_base}/api/v1/agents/{solo_id}/private-room"))
        .bearer_auth(chat_auth_token)
        .json(&CreatePrivateRoomRequest {
            source_room_id: Some(main_room_id.clone()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(locked_resp.status().as_u16(), 409);

    // 2. Release lock -> Free -> create 1-on-1 private room
    let released: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/agents/{solo_id}/release-lock"))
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
    assert!(!released.is_locked);

    let old_session_id = released.active_session_id.clone();

    let dm_resp = http
        .post(format!("{chat_base}/api/v1/agents/{solo_id}/private-room"))
        .bearer_auth(chat_auth_token)
        .json(&CreatePrivateRoomRequest {
            source_room_id: Some(main_room_id.clone()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(dm_resp.status().as_u16(), 201);
    let dm_detail: RoomDetailResponse = dm_resp.json().await.unwrap();
    let dm_room_id = dm_detail.room.room_id.clone();

    assert_eq!(dm_detail.room.name, "私聊 · @SoloAgent");
    assert_eq!(
        dm_detail.room.node_id.as_deref(),
        Some("node-private-room-e2e")
    );
    assert_eq!(
        dm_detail.room.workspace_path.as_deref(),
        Some(ws_str.as_str())
    );
    assert!(
        dm_detail.manager_agent.is_none(),
        "1v1 private room must not auto-create @Manager"
    );
    assert_eq!(dm_detail.agents.len(), 1);
    assert_eq!(dm_detail.agents[0].agent_id, solo_id);
    assert!(dm_detail.agents[0].is_locked);
    assert_eq!(
        dm_detail.agents[0].active_room_id.as_deref(),
        Some(dm_room_id.as_str())
    );
    assert_ne!(dm_detail.agents[0].active_session_id, old_session_id);
    assert!(dm_detail.agents[0].session_chain.len() >= 2);

    // Subsequent GET /rooms/{dm_room_id} must also preserve manager_agent == None
    let fetched_dm: RoomDetailResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{dm_room_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(fetched_dm.manager_agent.is_none());

    // 3. Send a message WITHOUT @mention in the 1v1 room -> SoloAgent answers directly
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{dm_room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "Hello in 1v1 room without mention".to_string(),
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

    let mut dm_replied = false;
    for _ in 0..160 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{dm_room_id}"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.messages
            .iter()
            .any(|m| m.content.contains("ACK_FROM_AGENT"))
            && d.agents[0].runtime_state == AgentRuntimeState::Idle
        {
            dm_replied = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert!(
        dm_replied,
        "SoloAgent should reply automatically in 1v1 private room"
    );

    // 4. Delete the 1v1 room -> SoloAgent stays alive in MainLab & shared workspace permissions remain
    let del_dm_resp = http
        .delete(format!("{chat_base}/api/v1/rooms/{dm_room_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_dm_resp.status().as_u16(), 200);

    let surviving_ag = chat_store.get_agent(&solo_id).unwrap().unwrap();
    assert!(surviving_ag.active_room_id.is_none());
    let joined = chat_store.list_agent_memberships(&solo_id).unwrap();
    assert_eq!(joined.len(), 1);
    assert_eq!(joined[0].0.room_id, main_room_id);
    assert!(chat_store
        .load_agent_workspace_permissions(&solo_id, &pk_node, &pk_ws)
        .unwrap()
        .is_some());

    cancel.cancel();
}
