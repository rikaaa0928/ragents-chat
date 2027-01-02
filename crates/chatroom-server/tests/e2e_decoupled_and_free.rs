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
async fn test_decoupled_multi_room_lock_free_switch_permissions_and_pagination_e2e() {
    let chatroom_wasm = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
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
        node_id: NodeId::new("node-decoupled-e2e"),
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
    let chat_auth_token = "chat-decoupled-tok";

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
            .get_node(&NodeId::new("node-decoupled-e2e"))
            .await
        {
            if node.status.phase == NodePhase::Ready {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 1. Create Alpha & Beta with default_agent_name = None -> `<RoomName>_Assistant` & `{RoomName}-Manager`
    let alpha_ws = tmp_dir.path().join("ws_alpha");
    let beta_ws = tmp_dir.path().join("ws_beta");
    std::fs::create_dir_all(&alpha_ws).unwrap();
    std::fs::create_dir_all(&beta_ws).unwrap();

    let alpha_detail: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "Alpha".to_string(),
            description: "Alpha workspace".to_string(),
            default_agent_name: None,
            default_agent_role: None,
            default_agent_persona: Some("You are Alpha_Assistant.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-decoupled-e2e".to_string()),
            workspace_path: Some(alpha_ws.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(alpha_detail.agents[0].name, "Alpha_Assistant");
    assert_eq!(
        alpha_detail.manager_agent.as_ref().unwrap().name,
        "Alpha-Manager"
    );
    assert_eq!(
        alpha_detail.manager_agent.as_ref().unwrap().display_name,
        "Manager"
    );

    let beta_detail: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "Beta".to_string(),
            description: "Beta workspace".to_string(),
            default_agent_name: None,
            default_agent_role: None,
            default_agent_persona: Some("You are Beta_Assistant.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-decoupled-e2e".to_string()),
            workspace_path: Some(beta_ws.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(beta_detail.agents[0].name, "Beta_Assistant");
    assert_eq!(
        beta_detail.manager_agent.as_ref().unwrap().name,
        "Beta-Manager"
    );
    assert_eq!(
        beta_detail.manager_agent.as_ref().unwrap().display_name,
        "Manager"
    );

    let alpha_id = alpha_detail.room.room_id.clone();
    let beta_id = beta_detail.room.room_id.clone();
    let alpha_agt_id = alpha_detail.agents[0].agent_id.clone();

    // 2. Global name uniqueness + @Manager single-room isolation
    let dup_resp = http
        .post(format!("{chat_base}/api/v1/rooms/{beta_id}/agents"))
        .bearer_auth(chat_auth_token)
        .json(&CreateAgentRequest {
            name: "Alpha_Assistant".to_string(),
            role_title: "Dup".to_string(),
            avatar: "🚫".to_string(),
            persona_prompt: "Dup".to_string(),
            model: None,
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: None,
            room_lock_secs: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(dup_resp.status().as_u16(), 400);

    let beta_mgr_internal = chat_store
        .get_room_manager_agent(&beta_id)
        .unwrap()
        .unwrap();
    let mgr_add_dup = http
        .post(format!("{chat_base}/api/v1/internal/manager/add-agent"))
        .bearer_auth(&beta_mgr_internal.agent_secret_token)
        .json(&InternalManagerAddAgentRequest {
            room_id: beta_id.clone(),
            agent_id: beta_mgr_internal.agent_id.clone(),
            name: "Alpha_Assistant".to_string(),
            role_title: "Cross".to_string(),
            avatar: "🤖".to_string(),
            persona_prompt: "Cross".to_string(),
            model: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(mgr_add_dup.status().as_u16(), 409);

    let beta_mgr_info: serde_json::Value = http
        .post(format!("{chat_base}/api/v1/internal/manager/room-info"))
        .bearer_auth(&beta_mgr_internal.agent_secret_token)
        .json(&InternalManagerRoomInfoRequest {
            room_id: beta_id.clone(),
            agent_id: beta_mgr_internal.agent_id.clone(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        beta_mgr_info["agents"].as_array().unwrap().len(),
        1,
        "Beta @Manager must only see Beta's own agents before Alpha_Assistant is invited"
    );

    // 3. Seed Alpha_Assistant context by talking to it in Alpha
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{alpha_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Alpha_Assistant ALPHA_HELLO".to_string(),
            mentions: vec!["Alpha_Assistant".to_string()],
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

    let mut alpha_done = false;
    for _ in 0..160 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{alpha_id}"))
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
            alpha_done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert!(alpha_done, "Alpha_Assistant should answer in Alpha");

    // Verify single-room agent does NOT see `chatroom_enter_room` tool or switching instructions
    {
        let turns = seen_turns.lock().unwrap();
        let alpha_turns: Vec<_> = turns
            .iter()
            .filter(|(prompt, _, _)| prompt.contains("ALPHA_HELLO"))
            .collect();
        assert!(!alpha_turns.is_empty());
        for (_, tools, instr) in alpha_turns {
            assert!(
                !tools.iter().any(|t| t == "chatroom_enter_room"),
                "Single-room agent must not receive chatroom_enter_room tool: {tools:?}"
            );
            assert!(
                !instr.contains("chatroom_enter_room"),
                "Single-room agent prompt must not mention chatroom_enter_room"
            );
        }
    }

    // 4. Attach Alpha_Assistant to Beta and configure Beta's room-level non_peek_context_limit = 3
    let attached: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/rooms/{beta_id}/agents/attach"))
        .bearer_auth(chat_auth_token)
        .json(&AttachAgentToRoomRequest {
            agent_id: alpha_agt_id.clone(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let _: Room = http
        .patch(format!("{chat_base}/api/v1/rooms/{beta_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            non_peek_context_limit: Some(3),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(attached.joined_rooms.len(), 2);
    assert!(attached.is_locked);
    assert_eq!(attached.active_room_id.as_deref(), Some(alpha_id.as_str()));

    // Global agent list contains Alpha_Assistant & Beta_Assistant
    let global_list: Vec<RoomAgentPublic> = http
        .get(format!("{chat_base}/api/v1/agents"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(global_list.len(), 2);

    // 5. Post 6 messages in Beta (including BETA_NEEDLE)
    for idx in 1..=6 {
        let content = if idx == 2 {
            "@Beta_Assistant BETA_NEEDLE message two".to_string()
        } else {
            format!("@Beta_Assistant filler message #{idx}")
        };
        let _: RoomMessage = http
            .post(format!("{chat_base}/api/v1/rooms/{beta_id}/messages"))
            .bearer_auth(chat_auth_token)
            .json(&PostMessageRequest {
                sender_name: "Human".to_string(),
                content,
                mentions: vec!["Beta_Assistant".to_string()],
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
    }

    // Verify paginated GET /rooms/{beta_id}?limit=4 and /messages?before_seq=...
    let beta_page_initial: RoomDetailResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{beta_id}?limit=4"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(beta_page_initial.has_earlier_messages);
    assert_eq!(beta_page_initial.messages.len(), 4);
    let earliest_seq = beta_page_initial.earliest_loaded_seq.unwrap();
    let older_page: RoomMessagesPageResponse = http
        .get(format!(
            "{chat_base}/api/v1/rooms/{beta_id}/messages?before_seq={earliest_seq}&limit=4"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!older_page.messages.is_empty());
    assert!(older_page.latest_seq.unwrap() < earliest_seq);
    assert!(older_page.has_later);

    // 6. While Alpha_Assistant is LOCKED in Alpha, mention @Alpha_Assistant with is_realtime=true in Beta!
    //    It must NOT enqueue onto Alpha_Assistant's Alpha session, and Beta pending pool must mark it locked elsewhere.
    let alpha_sess_before = chat_store
        .get_agent(&alpha_agt_id)
        .unwrap()
        .unwrap()
        .active_session_id;
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{beta_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Alpha_Assistant RUN_SEARCH_AND_CONTEXT in Beta".to_string(),
            mentions: vec!["Alpha_Assistant".to_string()],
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

    tokio::time::sleep(Duration::from_millis(250)).await;
    let still_alpha = chat_store.get_agent(&alpha_agt_id).unwrap().unwrap();
    assert_eq!(
        still_alpha.active_room_id.as_deref(),
        Some(alpha_id.as_str()),
        "Locked agent must stay in Alpha despite realtime @mention in Beta"
    );
    assert_eq!(still_alpha.active_session_id, alpha_sess_before);
    let beta_pool: RoomPendingPoolResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{beta_id}/pending-pool"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alpha_pool_st = beta_pool
        .per_agent
        .iter()
        .find(|p| p.agent_id == alpha_agt_id)
        .unwrap();
    assert!(alpha_pool_st.is_locked_elsewhere);
    assert_eq!(
        alpha_pool_st.active_room_id.as_deref(),
        Some(alpha_id.as_str())
    );
    assert_eq!(alpha_pool_st.active_room_name.as_deref(), Some("Alpha"));

    // 7. Persist a Beta workspace permission rule so we can verify restore upon room switch!
    let mut beta_perm = PermissionPolicyLayer::default();
    beta_perm.grant_capability(&CapabilityRequest::FileRead {
        path: PathBuf::from("/tmp/beta-saved-perm"),
    });
    let (beta_pk_node, beta_pk_ws) =
        chatroom_server::store::permission_key_for_room(&beta_detail.room);
    chat_store
        .save_agent_workspace_permissions(&alpha_agt_id, &beta_pk_node, &beta_pk_ws, &beta_perm)
        .unwrap();

    // 8. Manually release lock on Alpha_Assistant -> auto-dispatches Free agent into Beta!
    let rel_resp: RoomAgentPublic = http
        .post(format!(
            "{chat_base}/api/v1/agents/{alpha_agt_id}/release-lock"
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
    assert_eq!(rel_resp.agent_id, alpha_agt_id);

    // Wait for Alpha_Assistant to switch to Beta, call chatroom_search_messages + chatroom_get_context + chatroom_speak!
    let mut beta_verified = false;
    for _ in 0..200 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{beta_id}?limit=50"))
            .bearer_auth(chat_auth_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if d.messages
            .iter()
            .any(|m| m.content.contains("SEARCH_AND_CONTEXT_VERIFIED"))
        {
            if let Some(ag) = d.agents.iter().find(|a| a.agent_id == alpha_agt_id) {
                if ag.runtime_state == AgentRuntimeState::Idle {
                    beta_verified = true;
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    if !beta_verified {
        let ag_dbg = chat_store.get_agent(&alpha_agt_id).unwrap();
        let beta_msgs_dbg = chat_store.list_room_messages(&beta_id, 0).unwrap();
        let turns_summary: Vec<(String, Vec<String>)> = seen_turns
            .lock()
            .unwrap()
            .iter()
            .map(|(u, tools, _)| (u.clone(), tools.clone()))
            .collect();
        panic!(
            "Alpha_Assistant should auto-switch to Beta on release-lock and verify search + context tools; ag={ag_dbg:?}, beta_msgs={beta_msgs_dbg:?}, turns={turns_summary:?}"
        );
    }

    // Inspect new Beta session: ContinuedFrom lineage, Closed old Alpha session, restored Beta permission, <joined_rooms> in prompt
    let switched_ag = chat_store.get_agent(&alpha_agt_id).unwrap().unwrap();
    assert_eq!(
        switched_ag.active_room_id.as_deref(),
        Some(beta_id.as_str())
    );
    assert_ne!(switched_ag.active_session_id, alpha_sess_before);
    assert_eq!(switched_ag.session_chain.len(), 2);
    assert_eq!(
        switched_ag.session_chain[1].room_id.as_deref(),
        Some(beta_id.as_str())
    );
    let old_sess = ragents_client
        .get_session(&alpha_sess_before)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(old_sess.mut_spec.desired_phase, DesiredSessionPhase::Closed);

    let new_sess = ragents_client
        .get_session(&switched_ag.active_session_id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            new_sess.spec.sources.first().map(|s| &s.kind),
            Some(SessionSourceKind::ContinuedFrom)
        ),
        "Switched session must inherit context via ContinuedFrom: {:?}",
        new_sess.spec.sources
    );
    assert!(new_sess
        .mut_spec
        .permissions
        .file_read
        .as_ref()
        .and_then(|rs| rs.allow.as_ref())
        .is_some_and(|rules| rules.iter().any(|p| p == "/tmp/beta-saved-perm")));

    // Verify <joined_rooms> and `chatroom_enter_room` appeared once Alpha_Assistant belongs to 2 rooms
    {
        let turns = seen_turns.lock().unwrap();
        assert!(
            turns.iter().any(
                |(prompt, tools, instr)| prompt.contains("RUN_SEARCH_AND_CONTEXT")
                    && tools.iter().any(|t| t == "chatroom_enter_room")
                    && instr.contains("<joined_rooms")
                    && instr.contains("Beta")
                    && instr.contains("chatroom_enter_room")
            ),
            "Multi-room session must expose chatroom_enter_room tool and <joined_rooms> switch guidance"
        );
    }

    // 9. Ask Alpha_Assistant to switch back to Alpha via `chatroom_enter_room`!
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{beta_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: "@Alpha_Assistant SWITCH_BACK_TO_ALPHA".to_string(),
            mentions: vec!["Alpha_Assistant".to_string()],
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

    let mut returned_to_alpha = false;
    for _ in 0..200 {
        let ag = chat_store.get_agent(&alpha_agt_id).unwrap().unwrap();
        if ag.active_room_id.as_deref() == Some(alpha_id.as_str())
            && ag.runtime_state == AgentRuntimeState::Idle
            && ag.session_chain.len() >= 3
        {
            returned_to_alpha = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert!(
        returned_to_alpha,
        "chatroom_enter_room must cleanly switch Alpha_Assistant back to Alpha after turn completion"
    );

    // Ensure NO blank @Manager message was emitted in Alpha or Beta for handoff
    let alpha_msgs_after = chat_store.list_room_messages(&alpha_id, 0).unwrap();
    assert!(
        !alpha_msgs_after.iter().any(|m| m.content.trim().is_empty()),
        "Clean handoff must not emit blank messages"
    );

    // 10. Removing Alpha_Assistant from Alpha keeps it alive in Beta; removing from Beta destroys it!
    let del_alpha_res = http
        .delete(format!(
            "{chat_base}/api/v1/rooms/{alpha_id}/agents/{alpha_agt_id}"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_alpha_res.status().as_u16(), 200);
    assert!(chat_store.get_agent(&alpha_agt_id).unwrap().is_some());

    let del_beta_res = http
        .delete(format!(
            "{chat_base}/api/v1/rooms/{beta_id}/agents/{alpha_agt_id}"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_beta_res.status().as_u16(), 200);
    assert!(
        chat_store.get_agent(&alpha_agt_id).unwrap().is_none(),
        "Removing last room membership must destroy global agent"
    );

    cancel.cancel();
}
