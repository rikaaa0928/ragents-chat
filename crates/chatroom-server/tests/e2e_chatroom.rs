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

struct ChatroomTestModelBackend {
    seen_tools_by_prompt: Arc<Mutex<Vec<(String, Vec<String>)>>>,
    forgot_speak_once: Arc<AtomicUsize>,
}

#[async_trait]
impl ModelBackend for ChatroomTestModelBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        let mut all_user_texts = Vec::new();
        let mut last_item_is_tool_output = false;
        let mut last_tool_output_text = String::new();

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
                    Item::FunctionCallOutput { output, .. } => {
                        last_item_is_tool_output = true;
                        last_tool_output_text = format!("{output:?}");
                    }
                    _ => {}
                }
            }
        }

        let latest_user = all_user_texts.last().cloned().unwrap_or_default();
        let tool_names: Vec<String> = serde_json::to_value(&request.tools)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        self.seen_tools_by_prompt
            .lock()
            .unwrap()
            .push((latest_user.clone(), tool_names.clone()));

        // 1. If this is the @Manager Agent Session (equipped with chatroom_add_agent, chatroom_remove_agent, chatroom_speak)
        if tool_names.iter().any(|t| t == "chatroom_add_agent") {
            if !last_item_is_tool_output {
                if latest_user.contains("REMOVE_SECAUDITOR") {
                    return Ok(make_openresponses_resource(
                        "resp_mgr_rm",
                        "gpt-4.1-mini",
                        vec![Item::FunctionCall {
                            id: Some("fc_mgr_rm".into()),
                            call_id: "call_mgr_rm_1".into(),
                            name: "chatroom_remove_agent".into(),
                            arguments: json!({
                                "name": "SecAuditor"
                            })
                            .to_string(),
                            status: Some(FunctionCallStatus::Completed),
                        }],
                        None,
                    ));
                }
                return Ok(make_openresponses_resource(
                    "resp_mgr_add",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_mgr_add".into()),
                        call_id: "call_mgr_add_1".into(),
                        name: "chatroom_add_agent".into(),
                        arguments: json!({
                            "name": "SecAuditor",
                            "role_title": "安全与权限审计专家",
                            "avatar": "🛡️",
                            "persona_prompt": "You are @SecAuditor, a security specialist."
                        })
                        .to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ));
            } else if last_tool_output_text.contains("Agent added to chatroom") {
                return Ok(make_openresponses_resource(
                    "resp_mgr_speak",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_mgr_speak".into()),
                        call_id: "call_mgr_speak_1".into(),
                        name: "chatroom_speak".into(),
                        arguments: json!({
                            "content": "我已经为您招募了安全审计专家 @SecAuditor 入群！",
                            "mentions": ["Human"]
                        })
                        .to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ));
            } else if last_tool_output_text.contains("Agent removed from chatroom") {
                return Ok(make_openresponses_resource(
                    "resp_mgr_rm_speak",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_mgr_rm_speak".into()),
                        call_id: "call_mgr_rm_speak_1".into(),
                        name: "chatroom_speak".into(),
                        arguments: json!({
                            "content": "已按您的要求将 @SecAuditor 移出本群。",
                            "mentions": ["Human"]
                        })
                        .to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ));
            } else {
                return Ok(make_openresponses_resource(
                    "resp_mgr_done",
                    "gpt-4.1-mini",
                    vec![Item::assistant_message("Observed.")],
                    None,
                ));
            }
        }

        // 2. If the previous step was a tool call output:
        //    - If it was `chatroom_schedule` create output, now call `chatroom_speak` to confirm to @Human!
        //    - Otherwise finish the turn cleanly.
        if last_item_is_tool_output {
            if last_tool_output_text.contains("sched_") {
                return Ok(make_openresponses_resource(
                    "resp_sched_confirm",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_sched_speak".into()),
                        call_id: "call_sched_speak_1".into(),
                        name: "chatroom_speak".into(),
                        arguments: json!({
                            "content": "已为您设置每天 09:00 的定时任务（查看指定消息）！",
                            "mentions": ["Human"]
                        })
                        .to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ));
            }
            return Ok(make_openresponses_resource(
                "resp_done",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "Private inner note: finished speaking to chatroom.",
                )],
                None,
            ));
        }

        // 2b. Test `chatroom_schedule` creation & scheduled task wakeup execution:
        if latest_user.contains("CREATE_DAILY_SCHEDULE") {
            return Ok(make_openresponses_resource(
                "resp_sched_create",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_sched_create".into()),
                    call_id: "call_sched_create_1".into(),
                    name: "chatroom_schedule".into(),
                    arguments: json!({
                        "action": "create",
                        "title": "每日09:00查看第1条消息",
                        "kind": "daily",
                        "daily_time": "09:00",
                        "task_prompt": "请查看聊天室第 #1 条消息并调用 chatroom_speak 向 @Human 汇报巡检结果。"
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        if latest_user.contains("<scheduled_task_trigger") {
            return Ok(make_openresponses_resource(
                "resp_sched_triggered",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_sched_run_speak".into()),
                    call_id: "call_sched_run_speak_1".into(),
                    name: "chatroom_speak".into(),
                    arguments: json!({
                        "content": "⏰ 定时任务已触发执行：已为您查看指定消息，一切正常！",
                        "mentions": ["Human"]
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        // Hold this agent in Thinking state temporarily to verify `per_agent` peek runs while another agent is busy
        if latest_user.contains("HOLD_BUSY_FOR_PER_AGENT_PEEK")
            && !latest_user.contains("[Chatroom Unread Peek")
        {
            tokio::time::sleep(Duration::from_millis(2500)).await;
        }

        // 3. Test Direct-@ Forgotten-Speak Auto-Nudge:
        //    If user message contains `TEST_FORGET_SPEAK` and it's not yet the `[System Reminder`,
        //    finish without calling `chatroom_speak` the first time!
        if latest_user.contains("TEST_FORGET_SPEAK")
            && !latest_user.contains("[System Reminder")
            && self.forgot_speak_once.fetch_add(1, Ordering::SeqCst) == 0
        {
            return Ok(make_openresponses_resource(
                "resp_forgot",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "I thought about the answer privately but forgot to call chatroom_speak.",
                )],
                None,
            ));
        }

        // 4. If muted peek (`(Muted`) or no `chatroom_speak` tool available
        if latest_user.contains("(Muted") || !tool_names.iter().any(|t| t == "chatroom_speak") {
            return Ok(make_openresponses_resource(
                "resp_muted",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Observed silently while muted.")],
                None,
            ));
        }

        // 5. If this is an allowed Peek (`[Chatroom Unread Peek`) and contains `TRIGGER_INTERJECT`,
        //    call `chatroom_speak` to interject!
        if latest_user.contains("[Chatroom Unread Peek") {
            if latest_user.contains("TRIGGER_INTERJECT") {
                return Ok(make_openresponses_resource(
                    "resp_interject",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_interject".into()),
                        call_id: "call_interject_1".into(),
                        name: "chatroom_speak".into(),
                        arguments: json!({
                            "content": "我作为群成员主动插嘴补充一点安全建议！",
                            "mentions": []
                        })
                        .to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ));
            } else {
                return Ok(make_openresponses_resource(
                    "resp_obs",
                    "gpt-4.1-mini",
                    vec![Item::assistant_message("Observed.")],
                    None,
                ));
            }
        }

        // 6. Otherwise (Direct @ Mention or Auto-Nudge reminder): call `chatroom_speak`!
        let reply_text = if latest_user.contains("[System Reminder") {
            "抱歉刚才忘了调用发言工具，现在补上我的群聊回复！".to_string()
        } else {
            format!(
                "收到你的点名提问！这是我通过 chatroom_speak 发送到聊天室的正式回复（长消息流式测试 >4KB: {}）。",
                "A".repeat(8192)
            )
        };

        Ok(make_openresponses_resource(
            "resp_speak",
            "gpt-4.1-mini",
            vec![
                Item::assistant_message("INTERNAL_PRIVATE_THOUGHT_DO_NOT_LEAK"),
                Item::FunctionCall {
                    id: Some("fc_speak".into()),
                    call_id: "call_speak_1".into(),
                    name: "chatroom_speak".into(),
                    arguments: json!({
                        "content": reply_text,
                        "mentions": []
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                },
            ],
            None,
        ))
    }
}

fn chatroom_wasm_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(
            "../../extensions/chatroom/target/wasm32-wasip2/release/ragent_chatroom_extension.wasm",
        )
        .canonicalize()
        .expect("ragent_chatroom_extension.wasm must be built")
}

fn install_test_cluster_wasm(store: &SqliteStore, id: &str, wasm_path: &std::path::Path) {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(wasm_path).expect("read wasm file");
    let mut h = Sha256::new();
    h.update(&bytes);
    let sha256 = format!("{:x}", h.finalize());
    let filter_env = if id.starts_with("chatroom:") {
        vec!["RAGENTS_CHAT_AUTH_TOKEN".to_string()]
    } else {
        vec![]
    };
    store
        .upsert_cluster_extension(ClusterExtensionSpec {
            id: CanonicalExtensionId::parse(id).expect("valid extension id"),
            kind: ExtensionKind::SessionWasm,
            version: SemVer::parse("0.1.0").unwrap(),
            version_track: None,
            wasm_url: format!("file://{}", wasm_path.display()),
            mirrors: vec![],
            sha256,
            wit_version: "^1.0.0".to_string(),
            enabled: true,
            config: json!({}),
            allowed_dirs: vec![],
            filter_env,
        })
        .expect("install test cluster wasm");
}

fn install_test_cluster_interceptor(
    store: &SqliteStore,
    id: &str,
    ext_id: &str,
    wasm_path: &std::path::Path,
    hooks: Vec<DaemonHookKind>,
    priority: i32,
    fail_policy: ExtensionFailPolicy,
    config: serde_json::Value,
) {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(wasm_path).expect("read interceptor wasm file");
    let mut h = Sha256::new();
    h.update(&bytes);
    let sha256 = format!("{:x}", h.finalize());
    store
        .upsert_cluster_interceptor(ClusterInterceptorSpec {
            id: id.to_string(),
            driver: ClusterInterceptorDriver::Wasm {
                extension_id: CanonicalExtensionId::parse(ext_id).expect("valid interceptor id"),
                version: SemVer::parse("0.1.0").unwrap(),
                wasm_url: format!("file://{}", wasm_path.display()),
                mirrors: vec![],
                sha256,
                allowed_dirs: vec![],
            },
            hooks,
            priority,
            timeout_ms: 2000,
            fail_policy,
            enabled: true,
            config,
        })
        .expect("install test cluster interceptor");
}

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

    // 12. Test `@Manager` Agent removal via `chatroom_remove_agent` -> `chatroom_speak` and verify @Manager Inspector
    let mgr_rm_msg: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/recruit"))
        .bearer_auth(chat_auth_token)
        .json(&RecruitAgentRequest {
            requirement: "REMOVE_SECAUDITOR 请把 SecAuditor 移出群聊".to_string(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mgr_rm_msg.sender_kind, SenderKind::Manager);

    // 13. Test Agent Self-Managed Scheduled Task (`chatroom_schedule` create -> inspector list -> run now -> agent speaks)
    let _ = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "CREATE_DAILY_SCHEDULE 每天早上 9 点帮我查看第 1 条消息".to_string(),
            mentions: vec!["Assistant".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap();

    let mut schedule_created = false;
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
            .any(|m| m.content.contains("已为您设置每天 09:00 的定时任务"))
        {
            schedule_created = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        schedule_created,
        "Agent must create schedule via chatroom_schedule tool and confirm via chatroom_speak"
    );

    let schedules: Vec<AgentSchedule> = http
        .get(format!(
            "{chat_base}/api/v1/agents/{assistant_id}/schedules"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0].title, "每日09:00查看第1条消息");
    assert_eq!(schedules[0].delivery_mode, ScheduleDeliveryMode::Pending);
    assert!(schedules[0].enabled);

    // Wait until Assistant is Idle, then trigger the schedule via `/run`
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

    let triggered_sched: AgentSchedule = http
        .post(format!(
            "{chat_base}/api/v1/agents/{assistant_id}/schedules/{}/run",
            schedules[0].schedule_id
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(triggered_sched.run_count, 1);

    let patched_sched: AgentSchedule = http
        .patch(format!(
            "{chat_base}/api/v1/agents/{assistant_id}/schedules/{}",
            schedules[0].schedule_id
        ))
        .bearer_auth(chat_auth_token)
        .json(&PatchAgentScheduleRequest {
            delivery_mode: Some(ScheduleDeliveryMode::Realtime),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patched_sched.delivery_mode, ScheduleDeliveryMode::Realtime);

    let mut schedule_fired_msg = false;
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
            .any(|m| m.content.contains("定时任务已触发执行"))
        {
            schedule_fired_msg = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        schedule_fired_msg,
        "Triggered scheduled task must wake up agent with <scheduled_task_trigger> and post report via chatroom_speak"
    );
    assert!(mgr_rm_msg.content.contains("移出本群"));

    let detail_after_remove: RoomDetailResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail_after_remove.agents.len(), 1);
    assert!(detail_after_remove.manager_agent.is_some());

    let mgr_agent_id = detail_after_remove.manager_agent.unwrap().agent_id;
    let mgr_inspector: InspectorResponse = http
        .get(format!(
            "{chat_base}/api/v1/agents/{mgr_agent_id}/inspector"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mgr_ctx_json = serde_json::to_string(&mgr_inspector.context).unwrap();
    assert!(mgr_ctx_json.contains("chatroom_add_agent"));
    assert!(mgr_ctx_json.contains("chatroom_remove_agent"));
    assert!(mgr_ctx_json.contains("chatroom_room_info"));
    {
        let prompts = seen_tools.lock().unwrap();
        assert!(
            !prompts
                .iter()
                .any(|(prompt, _)| prompt.contains("[Room Roster Updated")),
            "obsolete [Room Roster Updated] notification header must never be injected"
        );
    }

    // 13. Test `allowed_workspace_dirs` restriction when creating an Agent in the room:
    //     `/var/forbidden_ws` must be rejected (400), while a subdirectory under `/tmp` must succeed (201).
    let bad_ws_resp = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/agents"))
        .bearer_auth(chat_auth_token)
        .json(&CreateAgentRequest {
            name: "BadWsAgent".to_string(),
            role_title: "测试非法目录".to_string(),
            avatar: "🚫".to_string(),
            persona_prompt: "Test".to_string(),
            model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: Some("/var/forbidden_ws_dir".to_string()),
            room_lock_secs: None,
            initial_context_limit: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(bad_ws_resp.status().as_u16(), 400);

    let ok_ws_resp = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/agents"))
        .bearer_auth(chat_auth_token)
        .json(&CreateAgentRequest {
            name: "TmpWsAgent".to_string(),
            role_title: "测试合法/tmp目录".to_string(),
            avatar: "✅".to_string(),
            persona_prompt: "Test".to_string(),
            model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: None,
            workspace_path: Some("/tmp/allowed_tmp_ws_e2e_test".to_string()),
            room_lock_secs: None,
            initial_context_limit: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(ok_ws_resp.status().as_u16(), 201);

    // Disable peek briefly and post an unmentioned broadcast message in the 2-agent group room,
    // verify it lands in Room Pending Pool (`can_withdraw: true`) and can be withdrawn cleanly.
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
    let pool_msg: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "DRAFT_IN_PENDING_POOL_TO_WITHDRAW".to_string(),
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
    let pool_before: RoomPendingPoolResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}/pending-pool"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(pool_before
        .waiting_messages
        .iter()
        .any(|m| m.msg_seq == pool_msg.msg_seq && m.can_withdraw));
    let pool_withdraw_resp: serde_json::Value = http
        .post(format!(
            "{chat_base}/api/v1/rooms/{room_id}/pending-pool/{}/withdraw",
            pool_msg.msg_seq
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        pool_withdraw_resp["withdrawn_message"]["msg_seq"].as_u64(),
        Some(pool_msg.msg_seq)
    );
    let pool_after: RoomPendingPoolResponse = http
        .get(format!("{chat_base}/api/v1/rooms/{room_id}/pending-pool"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(pool_after
        .waiting_messages
        .iter()
        .all(|m| m.msg_seq != pool_msg.msg_seq));

    // 14. Test `token_acl` extension: Admin issues a restricted user token (`alice`),
    //     verify sub-user identity (`@Alice`), node/workspace ACL, and non-admin restrictions.
    let create_user_resp: serde_json::Value = http
        .post(format!("{chat_base}/api/v1/ext/token_acl/users"))
        .bearer_auth(chat_auth_token)
        .json(&serde_json::json!({
            "username": "alice",
            "display_name": "Alice",
            "allowed_nodes": ["node-chat-test"],
            "node_workspace_prefixes": {
                "node-chat-test": ["/tmp"]
            },
            "max_approval_scope": "session"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_token = create_user_resp["token"]
        .as_str()
        .expect("issued alice token")
        .to_string();
    assert!(alice_token.starts_with("rct_"));
    assert_eq!(create_user_resp["display_name"], "Alice");

    // Non-admin (`alice`) cannot create users or modify global @Manager settings
    let alice_create_user_resp = http
        .post(format!("{chat_base}/api/v1/ext/token_acl/users"))
        .bearer_auth(&alice_token)
        .json(&serde_json::json!({
            "username": "bob",
            "display_name": "Bob"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(alice_create_user_resp.status().as_u16(), 403);

    // Sub-user (`alice`) cannot create a room on an unauthorized node (`other-node`)
    let alice_forbidden_node_room = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(&alice_token)
        .json(&CreateRoomRequest {
            name: "Forbidden Node Room".to_string(),
            description: String::new(),
            default_agent_name: None,
            default_agent_role: None,
            default_agent_persona: None,
            default_agent_model: None,
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("other-node".to_string()),
            workspace_path: Some("/tmp".to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(alice_forbidden_node_room.status().as_u16(), 403);

    // Sub-user (`alice`) creates a pinned room under allowed node + `/tmp/allowed_tmp_ws_e2e_test`
    let alice_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(&alice_token)
        .json(&CreateRoomRequest {
            name: "Alice Pinned Workspace".to_string(),
            description: String::new(),
            default_agent_name: None,
            default_agent_role: None,
            default_agent_persona: None,
            default_agent_model: None,
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-chat-test".to_string()),
            workspace_path: Some("/tmp/allowed_tmp_ws_e2e_test".to_string()),
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_room_id = alice_room.room.room_id.clone();

    // 15. Test `workspace_fs` extension: upload image to bound temporary directory (`zone=tmp`),
    //     list `zone=tmp`, and download/preview via `/raw`.
    let fake_png_bytes: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
    let upload_resp: serde_json::Value = http
        .put(format!(
            "{chat_base}/api/v1/ext/workspace_fs/rooms/{alice_room_id}/upload-raw?filename=screenshot.png&sub_dir=uploads&dedupe=0"
        ))
        .bearer_auth(&alice_token)
        .header("content-type", "image/png")
        .body(fake_png_bytes.to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(upload_resp["ok"], true);
    assert_eq!(upload_resp["is_image"], true);
    assert_eq!(
        upload_resp["agent_path"],
        format!("/tmp/ragents/rooms/{alice_room_id}/uploads/screenshot.png")
    );

    // Verify listing `zone=tmp` shows `uploads/screenshot.png`
    let list_tmp_resp: serde_json::Value = http
        .get(format!(
            "{chat_base}/api/v1/ext/workspace_fs/rooms/{alice_room_id}/list?zone=tmp&path=uploads"
        ))
        .bearer_auth(&alice_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let entries = list_tmp_resp["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "screenshot.png");

    // Verify downloading/previewing via `/raw` returns exact PNG bytes and `image/png` Content-Type
    let raw_resp = http
        .get(format!(
            "{chat_base}/api/v1/ext/workspace_fs/rooms/{alice_room_id}/raw?zone=tmp&path=uploads/screenshot.png"
        ))
        .bearer_auth(&alice_token)
        .send()
        .await
        .unwrap();
    assert_eq!(raw_resp.status().as_u16(), 200);
    assert_eq!(
        raw_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    let downloaded_bytes = raw_resp.bytes().await.unwrap();
    assert_eq!(downloaded_bytes.as_ref(), fake_png_bytes);

    // 10. Verify disconnected node eviction guards on `chatroom-server`:
    //     - Ready node (`node-chat-test`) cannot be evicted
    let online_evict = http
        .delete(format!("{chat_base}/api/v1/nodes/node-chat-test"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap();
    assert_eq!(online_evict.status().as_u16(), 409);

    // Register a second node and expire its lease -> NotReady
    store
        .register_node(
            NodeId::new("node-dead-test"),
            "dead.local".to_string(),
            "linux".to_string(),
            "x86_64".to_string(),
            BTreeMap::new(),
            vec!["gpt-4.1-mini".to_string()],
            Some("gpt-4.1-mini".to_string()),
            vec![],
            4,
            100,
        )
        .unwrap();
    store
        .patrol_expired_leases(chrono::Utc::now() + chrono::Duration::seconds(10))
        .unwrap();

    // Create a floating room pinned/bound to `node-dead-test`
    let bound_room: RoomDetailResponse = http
        .post(format!("{chat_base}/api/v1/rooms"))
        .bearer_auth(chat_auth_token)
        .json(&CreateRoomRequest {
            name: "DeadNodeRoom".to_string(),
            description: "Bound to dead node".to_string(),
            default_agent_name: Some("Helper".to_string()),
            default_agent_role: None,
            default_agent_persona: None,
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-dead-test".to_string()),
            workspace_path: None,
            room_prompts: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let dead_room_id = bound_room.room.room_id.clone();

    // Cannot evict while room is bound to `node-dead-test` (returns 409 naming the room)
    let blocked_evict = http
        .delete(format!("{chat_base}/api/v1/nodes/node-dead-test"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_evict.status().as_u16(), 409);
    let blocked_body: serde_json::Value = blocked_evict.json().await.unwrap();
    assert!(blocked_body["error"]
        .as_str()
        .unwrap_or("")
        .contains("DeadNodeRoom"));

    // Migrate the floating room to `node-chat-test`
    let migrated_resp = http
        .patch(format!("{chat_base}/api/v1/rooms/{dead_room_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            node_id: Some("node-chat-test".to_string()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(migrated_resp.status().as_u16(), 200);

    // Now evicting `node-dead-test` succeeds!
    let ok_evict = http
        .delete(format!("{chat_base}/api/v1/nodes/node-dead-test"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_evict.status().as_u16(), 200);
    assert!(store
        .get_node(&NodeId::new("node-dead-test"))
        .unwrap()
        .is_none());

    cancel.cancel();
}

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
            .spec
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

struct PeekIsolationModelBackend {
    seen_turns: Arc<Mutex<Vec<(String, Vec<String>)>>>,
    peek_entered: Arc<tokio::sync::Notify>,
    peek_release: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ModelBackend for PeekIsolationModelBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        let mut all_user_texts = Vec::new();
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
                    Item::FunctionCallOutput { .. } => {
                        last_item_is_tool_output = true;
                    }
                    _ => {}
                }
            }
        }

        let latest_user = all_user_texts.last().cloned().unwrap_or_default();
        let tool_names: Vec<String> = serde_json::to_value(&request.tools)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        self.seen_turns
            .lock()
            .unwrap()
            .push((latest_user.clone(), tool_names.clone()));

        if latest_user.contains("[Chatroom Direct Mention (@Peer)]") {
            return Ok(make_openresponses_resource(
                "resp_peer_obs",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Peer observed.")],
                None,
            ));
        }

        if latest_user.contains("[Chatroom Unread Peek") && latest_user.contains("(Muted") {
            self.peek_entered.notify_waiters();
            self.peek_release.notified().await;
            return Ok(make_openresponses_resource(
                "resp_peek_muted",
                "gpt-4.1-mini",
                vec![Item::assistant_message(
                    "Observed quietly during muted peek.",
                )],
                None,
            ));
        }

        if last_item_is_tool_output {
            return Ok(make_openresponses_resource(
                "resp_done",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Speak completed.")],
                None,
            ));
        }

        let reply = if latest_user.contains("Background Process Exited") {
            "后台进程已完成并汇报！".to_string()
        } else {
            "收到禁言期间排队的实时消息，现已正常发言回复！".to_string()
        };

        Ok(make_openresponses_resource(
            "resp_speak_ok",
            "gpt-4.1-mini",
            vec![Item::FunctionCall {
                id: Some("fc_speak_ok".into()),
                call_id: format!("call_speak_{}", uuid::Uuid::now_v7()),
                name: "chatroom_speak".into(),
                arguments: json!({
                    "content": reply,
                    "mentions": []
                })
                .to_string(),
                status: Some(FunctionCallStatus::Completed),
            }],
            None,
        ))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_muted_peek_isolation_and_post_peek_continuation_speak() {
    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");

    let ragents_token = "ragents-peek-iso-token";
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

    let seen_turns = Arc::new(Mutex::new(Vec::new()));
    let peek_entered = Arc::new(tokio::sync::Notify::new());
    let peek_release = Arc::new(tokio::sync::Notify::new());
    let model_backend = Arc::new(PeekIsolationModelBackend {
        seen_turns: seen_turns.clone(),
        peek_entered: peek_entered.clone(),
        peek_release: peek_release.clone(),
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
        node_id: NodeId::new("node-peek-iso"),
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

    let chat_auth_token = "chat-peek-iso-secret";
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
            name: "PeekIsolationRoom".to_string(),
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
    let lead_id = created_room.agents[0].agent_id.clone();

    // Add a second agent (`Peer`) so the room operates as a group chatroom where unmentioned
    // messages trigger PeekMuted on idle members (`Lead`).
    let _: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/agents"))
        .bearer_auth(chat_auth_token)
        .json(&CreateAgentRequest {
            name: "Peer".to_string(),
            role_title: "协作者".to_string(),
            avatar: "🧪".to_string(),
            persona_prompt: "You are @Peer.".to_string(),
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

    // Configure PerAgent muted peek (peek_enabled = true, interject_enabled = false, 1s idle, 1 msg)
    let patched: Room = http
        .patch(format!("{chat_base}/api/v1/rooms/{room_id}"))
        .bearer_auth(chat_auth_token)
        .json(&PatchRoomRequest {
            peek_enabled: Some(true),
            interject_enabled: Some(false),
            peek_idle_secs: Some(1),
            peek_msg_interval: Some(1),
            peek_idle_mode: Some(PeekIdleMode::PerAgent),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(patched.peek_enabled);
    assert!(!patched.interject_enabled);

    // Post a message mentioning only `@Peer` so `Peer` consumes it directly while `Lead`
    // stays unmentioned and enters PeekMuted 1s later.
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "@Peer 收到请记录，Lead 稍后通过窥屏旁听".to_string(),
            mentions: vec!["Peer".to_string()],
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

    // Wait until muted peek actually reaches the model backend
    tokio::time::timeout(Duration::from_secs(20), peek_entered.notified())
        .await
        .expect("muted peek must trigger and reach model backend");

    // During PeekMuted:
    // 1) `chatroom_speak` tool is absent from the muted peek activation
    {
        let turns = seen_turns.lock().unwrap();
        let peek_turn = turns
            .iter()
            .find(|(prompt, _)| {
                prompt.contains("[Chatroom Unread Peek") && prompt.contains("(Muted")
            })
            .expect("muted peek turn recorded");
        assert!(
            !peek_turn.1.iter().any(|t| t == "chatroom_speak"),
            "PeekMuted turn must strip chatroom_speak tool, got {:?}",
            peek_turn.1
        );
    }

    // 2) Send a REALTIME @Lead message while PeekMuted is still running!
    // Under Dual-Queue ragent-base, coordinator pushes directly into `QueueKind::Realtime`
    // with `QueueToolPolicy::with_enabled(["chatroom_speak"])`, and `ragent-base` inspects
    // it cleanly in the Inspector `realtime_messages` queue while PeekMuted is running!
    let lead_internal = chat_store.get_agent(&lead_id).unwrap().unwrap();
    let _: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "请汇报实时消息".to_string(),
            mentions: vec!["Lead".to_string()],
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

    // Verify the realtime message is persisted in ragent-base's Realtime queue BEFORE PeekMuted finishes
    let queues = ragents_client
        .list_session_queues(&lead_internal.active_session_id)
        .await
        .unwrap();
    assert_eq!(queues.realtime.len(), 1);
    assert_eq!(
        queues.realtime[0].tool_policy.enabled_tools,
        vec!["chatroom_speak".to_string()]
    );
    let insp_queues: AgentMessageQueueSnapshot = http
        .get(format!("{chat_base}/api/v1/agents/{lead_id}/queues"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(insp_queues.realtime_messages.len(), 1);

    // Also push a non-realtime `@Lead` message into ragent-base Pending queue and withdraw it cleanly
    let withdrawable_msg: RoomMessage = http
        .post(format!("{chat_base}/api/v1/rooms/{room_id}/messages"))
        .bearer_auth(chat_auth_token)
        .json(&PostMessageRequest {
            sender_name: "Alice".to_string(),
            content: "DRAFT_IN_PENDING_QUEUE_TO_WITHDRAW".to_string(),
            mentions: vec!["Lead".to_string()],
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
    let insp_with_pd: AgentMessageQueueSnapshot = http
        .get(format!("{chat_base}/api/v1/agents/{lead_id}/queues"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(insp_with_pd.pending_messages.len(), 1);
    let pd_q_id = insp_with_pd.pending_messages[0].id;
    let withdrawn_q: WithdrawQueuedMessageResponse = http
        .post(format!(
            "{chat_base}/api/v1/agents/{lead_id}/queue/{pd_q_id}/withdraw"
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(withdrawn_q.removed_queue_id, pd_q_id);
    assert_eq!(
        withdrawn_q.withdrawn_message.as_ref().map(|m| m.msg_seq),
        Some(withdrawable_msg.msg_seq)
    );
    assert!(withdrawn_q.message_queues.pending_messages.is_empty());

    // Release the blocked PeekMuted turn -> ragent-base drains Realtime mid-Activation and
    // dynamically re-enables `chatroom_speak` for Turn 2!
    peek_release.notify_waiters();

    let mut rt_reply_seen = false;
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
            .any(|m| m.content.contains("收到禁言期间排队的实时消息"))
            && detail
                .agents
                .iter()
                .all(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            rt_reply_seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        rt_reply_seen,
        "Realtime @mention drained after PeekMuted must re-enable chatroom_speak mid-activation and succeed"
    );

    // 3) Simulate direct apiserver background process exit wakeup via QueueKind::Realtime
    // Because tool_policy does NOT leak across Activation boundaries, the new Activation
    // starts with Session's full base tools (`chatroom_speak` enabled)!
    let mut bg_meta = BTreeMap::new();
    bg_meta.insert("source".to_string(), "background_process_exit".to_string());
    ragents_client
        .enqueue_session_message(
            &lead_internal.active_session_id,
            QueueKind::Realtime,
            EnqueueSessionMessageRequest {
                content: vec![MessageContent::InputText {
                    text: "[System Notification: Background Process Exited]\nExit code: 0"
                        .to_string(),
                }],
                tool_policy: QueueToolPolicy::default(),
                metadata: bg_meta,
                model_override: None,
            },
        )
        .await
        .unwrap();

    let mut bg_reply_seen = false;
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
            .any(|m| m.content.contains("后台进程已完成并汇报！"))
        {
            bg_reply_seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        bg_reply_seen,
        "Direct apiserver background wakeup must inherit full Session base tools (chatroom_speak enabled)"
    );

    cancel.cancel();
}

struct BgInspectorModelBackend {
    step: AtomicUsize,
}

#[async_trait]
impl ModelBackend for BgInspectorModelBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        let mut last_tool_name = String::new();
        if let Some(Input::Items(ref items)) = request.input {
            if let Some(Item::FunctionCallOutput { call_id, .. }) = items.last() {
                for it in items {
                    if let Item::FunctionCall {
                        call_id: fc_id,
                        name,
                        ..
                    } = it
                    {
                        if fc_id == call_id {
                            last_tool_name = name.clone();
                        }
                    }
                }
            }
        }

        let n = self.step.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            return Ok(make_openresponses_resource(
                "resp_bg_insp_1",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_bg_insp".into()),
                    call_id: "call_bg_insp".into(),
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
        if last_tool_name == "shell" {
            return Ok(make_openresponses_resource(
                "resp_bg_insp_2",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_speak_insp".into()),
                    call_id: "call_speak_insp".into(),
                    name: "chatroom_speak".into(),
                    arguments: json!({
                        "content": "已在后台启动长任务",
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        Ok(make_openresponses_resource(
            "resp_bg_insp_3",
            "gpt-4.1-mini",
            vec![Item::assistant_message("已发送群聊汇报。")],
            None,
        ))
    }
}

#[tokio::test]
async fn test_agent_inspector_background_processes_list_and_manual_stop() {
    let shell_wasm_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../ragents/extensions/shell/target/wasm32-wasip2/release/ragent_shell_extension.wasm");
    if !shell_wasm_path.exists() {
        return;
    }

    let cancel = CancellationToken::new();
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws_root = tmp.path().join("ws");
    std::fs::create_dir_all(&ws_root).unwrap();

    let ragents_token = "ragents-bg-insp-token";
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

    let daemon_cfg = DaemonConfig {
        node_id: NodeId::new("node-bg-insp"),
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
        AgentDaemon::new(daemon_cfg).with_model_backend(Arc::new(BgInspectorModelBackend {
            step: AtomicUsize::new(0),
        }));
    daemon.start(cancel.clone()).await.unwrap();

    let chat_auth_token = "chat-bg-insp-secret";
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
            name: "BgInspectorRoom".to_string(),
            description: String::new(),
            default_agent_name: Some("Worker".to_string()),
            default_agent_role: Some("执行者".to_string()),
            default_agent_persona: Some("You are @Worker.".to_string()),
            default_agent_model: Some("gpt-4.1-mini".to_string()),
            reasoning_effort: None,
            reasoning_summary: None,
            web_search: None,
            prompt_hint: None,
            node_id: Some("node-bg-insp".to_string()),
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
            content: "@Worker 启动后台任务".to_string(),
            mentions: vec!["Worker".to_string()],
            visible_to: vec![],
            reply_to_seq: None,
            is_realtime: false,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status().as_u16(), 201);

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
            .any(|m| m.content.contains("已在后台启动长任务"))
            && detail
                .agents
                .iter()
                .all(|a| a.runtime_state == AgentRuntimeState::Idle)
        {
            finished = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert!(finished, "agent should start bg process and return idle");

    tokio::time::sleep(Duration::from_millis(80)).await;

    // 1. Agent Inspector must include live `background_processes`
    let inspector: InspectorResponse = http
        .get(format!("{chat_base}/api/v1/agents/{agent_id}/inspector"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(inspector.background_processes.node_online);
    assert_eq!(inspector.background_processes.processes.len(), 1);
    let proc0 = &inspector.background_processes.processes[0];
    assert_eq!(proc0.command, "sleep 30");
    assert_eq!(proc0.phase, ManagedProcessPhase::Running);
    assert_eq!(proc0.lifecycle, ProcessLifecycle::Session);
    assert!(proc0.duration_ms >= 50);

    // 2. Direct processes endpoint returns the same running process
    let procs_resp: ListSessionProcessesResponse = http
        .get(format!("{chat_base}/api/v1/agents/{agent_id}/processes"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(procs_resp.processes.len(), 1);
    assert_eq!(procs_resp.processes[0].process_id, proc0.process_id);

    // 3. Manually stop via chatroom-server HTTP endpoint
    let stop_resp: StopAgentProcessResponse = http
        .post(format!(
            "{chat_base}/api/v1/agents/{agent_id}/processes/{}/stop",
            proc0.process_id
        ))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(stop_resp.stop_result.ok);
    assert_eq!(
        stop_resp.stop_result.process.as_ref().map(|p| p.phase),
        Some(ManagedProcessPhase::Killed)
    );
    assert!(
        stop_resp.background_processes.processes.is_empty(),
        "completed/killed processes must be omitted from running-only list: {:?}",
        stop_resp.background_processes.processes
    );

    let inspector_after: InspectorResponse = http
        .get(format!("{chat_base}/api/v1/agents/{agent_id}/inspector"))
        .bearer_auth(chat_auth_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(inspector_after.background_processes.processes.is_empty());

    // 4. Flow log records manual stop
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
        detail_after
            .flow_logs
            .iter()
            .any(|l| l.status.contains("手动停止后台进程")),
        "flow_logs should record manual stop: {:?}",
        detail_after.flow_logs
    );

    cancel.cancel();
}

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
        prepared.system_prompt.contains("delivery_mode"),
        "chatroom protocol prompt should document delivery_mode"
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
                                "mentions": ["Worker"]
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
                                "mentions": ["Worker"],
                                "delivery_mode": "realtime"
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

struct DecoupledSwitchBackend {
    seen_turns: Arc<Mutex<Vec<(String, Vec<String>, String)>>>,
}

#[async_trait]
impl ModelBackend for DecoupledSwitchBackend {
    async fn create_response(
        &self,
        _endpoint: &ModelEndpointConfig,
        request: CreateResponseBody,
    ) -> Result<ResponseResource, CoreError> {
        let mut all_user_texts = Vec::new();
        let mut last_item_is_tool_output = false;
        let mut last_tool_output_text = String::new();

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
                    Item::FunctionCallOutput { output, .. } => {
                        last_item_is_tool_output = true;
                        last_tool_output_text = format!("{output:?}");
                    }
                    _ => {}
                }
            }
        }

        let latest_user = all_user_texts.last().cloned().unwrap_or_default();
        let instructions = request.instructions.clone().unwrap_or_default();
        let tool_names: Vec<String> = serde_json::to_value(&request.tools)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .map(|arr| {
                arr.into_iter()
                    .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        self.seen_turns.lock().unwrap().push((
            latest_user.clone(),
            tool_names.clone(),
            instructions.clone(),
        ));

        if last_item_is_tool_output {
            if last_tool_output_text.contains("room_last_seq")
                && latest_user.contains("RUN_SEARCH_AND_CONTEXT")
            {
                return Ok(make_openresponses_resource(
                    "resp_after_ctx_speak",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_speak_ctx".into()),
                        call_id: "call_speak_ctx_1".into(),
                        name: "chatroom_speak".into(),
                        arguments: json!({
                            "content": "SEARCH_AND_CONTEXT_VERIFIED",
                            "mentions": ["Human"]
                        })
                        .to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ));
            }
            if (last_tool_output_text.contains("\"total\"")
                || last_tool_output_text.contains("total\\\":")
                || (last_tool_output_text.contains("total")
                    && last_tool_output_text.contains("BETA_NEEDLE")
                    && !last_tool_output_text.contains("room_last_seq")))
                && latest_user.contains("RUN_SEARCH_AND_CONTEXT")
            {
                return Ok(make_openresponses_resource(
                    "resp_call_ctx",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_get_ctx".into()),
                        call_id: "call_get_ctx_1".into(),
                        name: "chatroom_get_context".into(),
                        arguments: json!({
                            "limit": 3
                        })
                        .to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ));
            }
            if last_tool_output_text.contains("scheduled_switch") {
                return Ok(make_openresponses_resource(
                    "resp_after_enter",
                    "gpt-4.1-mini",
                    vec![Item::FunctionCall {
                        id: Some("fc_speak_leaving".into()),
                        call_id: "call_speak_leaving_1".into(),
                        name: "chatroom_speak".into(),
                        arguments: json!({
                            "content": "GOING_BACK_TO_ALPHA",
                            "mentions": ["Human"]
                        })
                        .to_string(),
                        status: Some(FunctionCallStatus::Completed),
                    }],
                    None,
                ));
            }
            return Ok(make_openresponses_resource(
                "resp_done",
                "gpt-4.1-mini",
                vec![Item::assistant_message("Done.")],
                None,
            ));
        }

        if latest_user.contains("RUN_SEARCH_AND_CONTEXT") {
            return Ok(make_openresponses_resource(
                "resp_search",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_search".into()),
                    call_id: "call_search_1".into(),
                    name: "chatroom_search_messages".into(),
                    arguments: json!({
                        "query": "BETA_NEEDLE"
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        if latest_user.contains("SWITCH_BACK_TO_ALPHA") {
            return Ok(make_openresponses_resource(
                "resp_enter_alpha",
                "gpt-4.1-mini",
                vec![Item::FunctionCall {
                    id: Some("fc_enter_alpha".into()),
                    call_id: "call_enter_alpha_1".into(),
                    name: "chatroom_enter_room".into(),
                    arguments: json!({
                        "room": "Alpha",
                        "reason": "returning to Alpha"
                    })
                    .to_string(),
                    status: Some(FunctionCallStatus::Completed),
                }],
                None,
            ));
        }

        Ok(make_openresponses_resource(
            "resp_speak_echo",
            "gpt-4.1-mini",
            vec![Item::FunctionCall {
                id: Some("fc_echo".into()),
                call_id: "call_echo_1".into(),
                name: "chatroom_speak".into(),
                arguments: json!({
                    "content": "ACK_FROM_AGENT",
                    "mentions": ["Human"]
                })
                .to_string(),
                status: Some(FunctionCallStatus::Completed),
            }],
            None,
        ))
    }
}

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
            initial_context_limit: None,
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

    // 4. Attach Alpha_Assistant to Beta (`initial_context_limit: Some(3)`)
    let attached: RoomAgentPublic = http
        .post(format!("{chat_base}/api/v1/rooms/{beta_id}/agents/attach"))
        .bearer_auth(chat_auth_token)
        .json(&AttachAgentToRoomRequest {
            agent_id: alpha_agt_id.clone(),
            initial_context_limit: Some(3),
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
    assert_eq!(old_sess.spec.desired_phase, DesiredSessionPhase::Closed);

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
        .spec
        .permissions
        .file_read
        .as_ref()
        .and_then(|rs| rs.allow.as_ref())
        .is_some_and(|rules| rules.iter().any(|p| p == "/tmp/beta-saved-perm")));

    // Verify <joined_rooms> appeared in model instructions during Beta execution
    {
        let turns = seen_turns.lock().unwrap();
        assert!(
            turns.iter().any(
                |(prompt, _, instr)| prompt.contains("RUN_SEARCH_AND_CONTEXT")
                    && instr.contains("<joined_rooms")
                    && instr.contains("Beta")
            ),
            "Switched session must include <joined_rooms> in layer 4 extension prompt"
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
                        version_req: Some("0.1.0".to_string()),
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
