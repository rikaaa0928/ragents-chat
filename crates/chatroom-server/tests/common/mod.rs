#![allow(dead_code, unused_imports)]
pub mod core_ext_checks;
pub mod supervision_mock;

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

pub struct ChatroomTestModelBackend {
    pub seen_tools_by_prompt: Arc<Mutex<Vec<(String, Vec<String>)>>>,
    pub forgot_speak_once: Arc<AtomicUsize>,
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
        //    If user message contains `TEST_FORGET_SPEAK` and it's not yet an Auto-Nudge reminder,
        //    finish without calling `chatroom_speak` the first time!
        if latest_user.contains("TEST_FORGET_SPEAK")
            && !chatroom_server::coordinator::is_auto_nudge_text(&latest_user)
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
        let reply_text = if chatroom_server::coordinator::is_auto_nudge_text(&latest_user) {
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

pub fn chatroom_wasm_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(
            "../../extensions/chatroom/target/wasm32-wasip2/release/ragent_chatroom_extension.wasm",
        )
        .canonicalize()
        .expect("ragent_chatroom_extension.wasm must be built")
}

pub fn install_test_cluster_wasm(store: &SqliteStore, id: &str, wasm_path: &std::path::Path) {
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
    let default_enabled = !id.starts_with("chatroom:");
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
            enabled: default_enabled,
            config: json!({}),
            allowed_dirs: vec![],
            filter_env,
        })
        .expect("install test cluster wasm");
}

pub fn install_test_cluster_interceptor(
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

pub struct DecoupledSwitchBackend {
    pub seen_turns: Arc<Mutex<Vec<(String, Vec<String>, String)>>>,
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
