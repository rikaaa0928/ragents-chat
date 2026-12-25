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

use super::install_test_cluster_wasm;

#[allow(clippy::too_many_arguments)]
pub async fn verify_schedule_acl_fs_and_node_eviction(
    cancel: CancellationToken,
    _tmp: tempfile::TempDir,
    store: SqliteStore,
    seen_tools: Arc<Mutex<Vec<(String, Vec<String>)>>>,
    chat_auth_token: &str,
    chat_base: &str,
    http: &reqwest::Client,
    room_id: &str,
    assistant_id: &str,
) {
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
