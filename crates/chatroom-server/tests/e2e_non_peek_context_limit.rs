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
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use common::*;

struct CapturePromptBackend {
    prompts: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl ModelBackend for CapturePromptBackend {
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
        if !last_item_is_tool_output {
            self.prompts.lock().unwrap().push(latest_user.clone());
            let reply = if latest_user.contains("MGR_PING") {
                "ACK_MGR_LIMITED"
            } else if latest_user.contains("MGR_SYNC") {
                "ACK_MGR_SYNC"
            } else if latest_user.contains("SECOND_UNREAD_TASK") {
                "ACK_REENTRY_SEGMENTED"
            } else if latest_user.contains("LOCK_AGAIN_BETA") {
                "ACK_BETA_2"
            } else if latest_user.contains("LOCK_IN_BETA") {
                "ACK_BETA_1"
            } else if latest_user.contains("CHECK_IN_ROOM") {
                "ACK_IN_ROOM"
            } else {
                "ACK_DEFAULT"
            };
            return Ok(make_openresponses_resource(
                "resp_cap_speak",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_cap_speak".into()),
                    call_id: "call_cap_speak_1".into(),
                    name: "chatroom_speak".into(),
                    arguments: json!({ "content": reply, "mentions": [] }).to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }
        Ok(make_openresponses_resource(
            "resp_cap_done",
            "gpt-4.1-mini",
            vec![Item::assistant_message("Done.")],
            None,
        ))
    }
}

async fn wait_for_msg_and_idle(
    http: &reqwest::Client,
    chat_base: &str,
    tok: &str,
    room_id: &str,
    needle: &str,
) {
    for _ in 0..150 {
        let d: RoomDetailResponse = http
            .get(format!("{chat_base}/api/v1/rooms/{room_id}?limit=100"))
            .bearer_auth(tok)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let has_msg = d.messages.iter().any(|m| m.content.contains(needle));
        let mgr_idle = d
            .manager_agent
            .as_ref()
            .map(|m| m.runtime_state == AgentRuntimeState::Idle)
            .unwrap_or(true);
        let all_idle = d
            .agents
            .iter()
            .all(|a| a.runtime_state == AgentRuntimeState::Idle)
            && mgr_idle;
        if has_msg && all_idle {
            return;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    panic!("timed out waiting for '{needle}' and idle in room {room_id}");
}

async fn post_msg(
    http: &reqwest::Client,
    chat_base: &str,
    tok: &str,
    room_id: &str,
    content: &str,
    mentions: &[&str],
    visible_to: &[&str],
) -> RoomMessage {
    http.post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(tok)
        .json(&PostMessageRequest {
            sender_name: "Human".to_string(),
            content: content.to_string(),
            mentions: mentions.iter().map(|s| (*s).to_string()).collect(),
            visible_to: visible_to.iter().map(|s| (*s).to_string()).collect(),
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_non_peek_context_limit_and_segmented_mentions_e2e() {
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

    let prompts = Arc::new(Mutex::new(Vec::new()));
    let backend = Arc::new(CapturePromptBackend {
        prompts: prompts.clone(),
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
    let daemon = AgentDaemon::new(DaemonConfig {
        node_id: NodeId::new("node-nonpeek-e2e"),
        server_url: api_base.clone(),
        auth_token: Some("api-tok".to_string()),
        executor_mode: ExecutorMode::InProcess,
        max_concurrent_runners: 8,
        max_turns: None,
        max_tool_calls_per_turn: ragents_daemon::DEFAULT_MAX_TOOL_CALLS_PER_TURN,
        default_system_prompt: "You are helpful.".to_string(),
        default_model: Some("gpt-4.1-mini".to_string()),
        temp_root_dir: tmp_dir.path().join("daemon-tmp"),
        extensions_dir: tmp_dir.path().join("daemon-ext"),
        max_cached_extension_versions: 3,
        allowed_workspace_dirs: allowed_dirs,
        labels: BTreeMap::new(),
        taints: vec![],
        auto_discover_models: false,
        use_cluster_models: true,
        models,
        default_permissions: PermissionPolicyLayer::default(),
        parallel: Default::default(),
    })
    .with_model_backend(backend);
    daemon.start(cancel.clone()).await.unwrap();

    let chat_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chat_base = format!("http://{}", chat_listener.local_addr().unwrap());
    let tok = "chat-nonpeek-tok";
    let ragents_client = RagentsClient::new(&api_base).with_auth_token(Some("api-tok".into()));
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
    serve_chat_tcp(
        chat_listener,
        ChatServerState::new(coordinator, Some(tok.into())),
        cancel.clone(),
    )
    .await
    .unwrap();

    let http = reqwest::Client::new();
    for _ in 0..40 {
        if matches!(
            ragents_client.get_node(&NodeId::new("node-nonpeek-e2e")).await,
            Ok(Some(n)) if n.status.phase == NodePhase::Ready
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let ws_a = tmp_dir.path().join("ws_a");
    let ws_b = tmp_dir.path().join("ws_b");
    std::fs::create_dir_all(&ws_a).unwrap();
    std::fs::create_dir_all(&ws_b).unwrap();

    let alpha: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(tok)
        .json(&CreateRoomRequest {
            name: "Alpha".to_string(),
            description: String::new(),
            default_agent_name: Some("Alpha_Lead".to_string()),
            default_agent_role: Some("主控".to_string()),
            default_agent_persona: Some("You are Alpha_Lead.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: Some(false),
            node_id: Some("node-nonpeek-e2e".to_string()),
            workspace_path: Some(ws_a.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alpha_id = alpha.room.room_id.clone();

    let worker: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/rooms/{alpha_id}/agents"))
        .bearer_auth(tok)
        .json(&CreateAgentRequest {
            name: "Alpha_Worker".to_string(),
            role_title: "执行".to_string(),
            avatar: "🛠️".to_string(),
            persona_prompt: "You are Alpha_Worker.".to_string(),
            model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: Some(false),
            node_id: None,
            workspace_path: None,
            room_lock_secs: Some(3600),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let worker_id = worker.agent_id.clone();

    let patched_alpha: Room = http
        .patch(format!("{chat_base}/api/v1/rooms/{alpha_id}"))
        .bearer_auth(tok)
        .json(&PatchRoomRequest {
            peek_enabled: Some(false),
            non_peek_context_limit: Some(2),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patched_alpha.non_peek_context_limit, 2);

    // 1. In-room non-peek @mention: 2 earlier visible (#1..#2) omitted, whisper #3 excluded, #4..#5 context, #6 trigger.
    post_msg(&http, &chat_base, tok, &alpha_id, "INROOM_MSG_1", &[], &[]).await;
    post_msg(&http, &chat_base, tok, &alpha_id, "INROOM_MSG_2", &[], &[]).await;
    post_msg(
        &http,
        &chat_base,
        tok,
        &alpha_id,
        "SECRET_TO_LEAD",
        &[],
        &["Alpha_Lead"],
    )
    .await;
    post_msg(&http, &chat_base, tok, &alpha_id, "INROOM_MSG_4", &[], &[]).await;
    post_msg(&http, &chat_base, tok, &alpha_id, "INROOM_MSG_5", &[], &[]).await;
    post_msg(
        &http,
        &chat_base,
        tok,
        &alpha_id,
        "@Alpha_Worker CHECK_IN_ROOM",
        &["Alpha_Worker"],
        &[],
    )
    .await;
    wait_for_msg_and_idle(&http, &chat_base, tok, &alpha_id, "ACK_IN_ROOM").await;

    let inroom_prompt = prompts
        .lock()
        .unwrap()
        .iter()
        .find(|p| p.contains("CHECK_IN_ROOM"))
        .cloned()
        .expect("missing CHECK_IN_ROOM prompt");
    assert!(inroom_prompt.contains(
        "[Notice: 2 earlier message(s) (#1..#2) omitted because room non_peek_context_limit=2."
    ));
    assert!(!inroom_prompt.contains("INROOM_MSG_1"));
    assert!(!inroom_prompt.contains("INROOM_MSG_2"));
    assert!(!inroom_prompt.contains("SECRET_TO_LEAD"));
    assert!(inroom_prompt.contains("INROOM_MSG_4"));
    assert!(inroom_prompt.contains("INROOM_MSG_5"));

    // 2. Create Beta, attach Alpha_Worker, move it to Beta, verify pending-pool exposes away room even when Free.
    let beta: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(tok)
        .json(&CreateRoomRequest {
            name: "Beta".to_string(),
            description: String::new(),
            default_agent_name: Some("Beta_Lead".to_string()),
            default_agent_role: Some("助手".to_string()),
            default_agent_persona: Some("You are Beta_Lead.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: Some(false),
            node_id: Some("node-nonpeek-e2e".to_string()),
            workspace_path: Some(ws_b.to_string_lossy().to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let beta_id = beta.room.room_id.clone();

    let _: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/rooms/{beta_id}/agents/attach"))
        .bearer_auth(tok)
        .json(&AttachAgentToRoomRequest {
            agent_id: worker_id.clone(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let _: RoomAgentPublic = http
        .post(format!(
            "{chat_base}/api/v1/agents/{worker_id}/release-lock"
        ))
        .bearer_auth(tok)
        .json(&ReleaseAgentLockRequest {
            cancel_active: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    post_msg(
        &http,
        &chat_base,
        tok,
        &beta_id,
        "@Alpha_Worker LOCK_IN_BETA",
        &["Alpha_Worker"],
        &[],
    )
    .await;
    wait_for_msg_and_idle(&http, &chat_base, tok, &beta_id, "ACK_BETA_1").await;

    let _: RoomAgentPublic = http
        .post(format!(
            "{chat_base}/api/v1/agents/{worker_id}/release-lock"
        ))
        .bearer_auth(tok)
        .json(&ReleaseAgentLockRequest {
            cancel_active: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pool_free_away: RoomPendingPoolResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{alpha_id}/pending-pool"))
        .bearer_auth(tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let st_free = pool_free_away
        .per_agent
        .iter()
        .find(|p| p.agent_id == worker_id)
        .unwrap();
    assert!(!st_free.is_locked_elsewhere);
    assert_eq!(st_free.active_room_id.as_deref(), Some(beta_id.as_str()));
    assert_eq!(st_free.active_room_name.as_deref(), Some("Beta"));

    // Lock Alpha_Worker in Beta again, post two @Alpha_Worker mentions separated by omitted gaps in Alpha, then release!
    post_msg(
        &http,
        &chat_base,
        tok,
        &beta_id,
        "@Alpha_Worker LOCK_AGAIN_BETA",
        &["Alpha_Worker"],
        &[],
    )
    .await;
    wait_for_msg_and_idle(&http, &chat_base, tok, &beta_id, "ACK_BETA_2").await;

    post_msg(&http, &chat_base, tok, &alpha_id, "GAP_A1", &[], &[]).await;
    post_msg(&http, &chat_base, tok, &alpha_id, "GAP_A2", &[], &[]).await;
    post_msg(
        &http,
        &chat_base,
        tok,
        &alpha_id,
        "@Alpha_Worker FIRST_UNREAD_TASK",
        &["Alpha_Worker"],
        &[],
    )
    .await;
    post_msg(&http, &chat_base, tok, &alpha_id, "GAP_B1", &[], &[]).await;
    post_msg(&http, &chat_base, tok, &alpha_id, "GAP_B2", &[], &[]).await;
    post_msg(&http, &chat_base, tok, &alpha_id, "GAP_B3", &[], &[]).await;
    post_msg(
        &http,
        &chat_base,
        tok,
        &alpha_id,
        "@Alpha_Worker SECOND_UNREAD_TASK",
        &["Alpha_Worker"],
        &[],
    )
    .await;

    let _: RoomAgentPublic = http
        .post(format!(
            "{chat_base}/api/v1/agents/{worker_id}/release-lock"
        ))
        .bearer_auth(tok)
        .json(&ReleaseAgentLockRequest {
            cancel_active: false,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    wait_for_msg_and_idle(&http, &chat_base, tok, &alpha_id, "ACK_REENTRY_SEGMENTED").await;

    let segmented_prompt = prompts
        .lock()
        .unwrap()
        .iter()
        .find(|p| p.contains("SECOND_UNREAD_TASK"))
        .cloned()
        .expect("missing SECOND_UNREAD_TASK prompt");
    let pos_om1 = segmented_prompt
        .find("[Notice: 2 earlier message(s) (#8..#9) omitted")
        .expect("omitted 1");
    let pos_m1 = segmented_prompt
        .find("Chatroom Earlier Unread Mention (@Alpha_Worker)")
        .expect("earlier mention");
    let pos_om2 = segmented_prompt
        .find("[Notice: 1 earlier message(s) (#11) omitted")
        .expect("omitted 2");
    let pos_ctx = segmented_prompt
        .find("Chatroom Unread Context | Room: Alpha")
        .expect("unread context");
    let pos_m2 = segmented_prompt
        .find("Chatroom Direct Mention (@Alpha_Worker)")
        .expect("direct mention");
    assert!(pos_om1 < pos_m1 && pos_m1 < pos_om2 && pos_om2 < pos_ctx && pos_ctx < pos_m2);
    assert!(segmented_prompt.contains("FIRST_UNREAD_TASK"));
    assert!(segmented_prompt.contains("GAP_B2"));
    assert!(segmented_prompt.contains("GAP_B3"));
    assert!(!segmented_prompt.contains("GAP_A1"));
    assert!(!segmented_prompt.contains("GAP_B1"));

    // 3. @Manager in non-peek room also respects non_peek_context_limit = 2.
    post_msg(
        &http,
        &chat_base,
        tok,
        &alpha_id,
        "@Manager MGR_SYNC",
        &["Manager"],
        &[],
    )
    .await;
    wait_for_msg_and_idle(&http, &chat_base, tok, &alpha_id, "ACK_MGR_SYNC").await;
    post_msg(&http, &chat_base, tok, &alpha_id, "MGR_GAP_1", &[], &[]).await;
    post_msg(&http, &chat_base, tok, &alpha_id, "MGR_GAP_2", &[], &[]).await;
    post_msg(&http, &chat_base, tok, &alpha_id, "MGR_GAP_3", &[], &[]).await;
    post_msg(
        &http,
        &chat_base,
        tok,
        &alpha_id,
        "@Manager MGR_PING",
        &["Manager"],
        &[],
    )
    .await;
    wait_for_msg_and_idle(&http, &chat_base, tok, &alpha_id, "ACK_MGR_LIMITED").await;

    let mgr_prompt = prompts
        .lock()
        .unwrap()
        .iter()
        .find(|p| p.contains("MGR_PING"))
        .cloned()
        .expect("missing MGR_PING prompt");
    assert!(mgr_prompt.contains("[Notice: 1 earlier message(s)"));
    assert!(!mgr_prompt.contains("MGR_GAP_1"));
    assert!(mgr_prompt.contains("MGR_GAP_2"));
    assert!(mgr_prompt.contains("MGR_GAP_3"));

    cancel.cancel();
}
