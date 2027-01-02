use super::*;
use std::collections::BTreeMap;

fn make_test_agent(
    id: &str,
    name: &str,
    kind: AgentKind,
    active_room_id: Option<&str>,
) -> RoomAgent {
    RoomAgent {
        agent_id: id.to_string(),
        room_id: active_room_id.unwrap_or_default().to_string(),
        agent_kind: kind,
        scope_room_id: if kind == AgentKind::RoomManager {
            active_room_id.map(ToString::to_string)
        } else {
            None
        },
        active_room_id: active_room_id.map(ToString::to_string),
        room_lock_secs: None,
        room_locked_until: None,
        pending_handoff_room_id: None,
        name: name.to_string(),
        role_title: "Lead".to_string(),
        avatar: "🤖".to_string(),
        persona_prompt: String::new(),
        model: "gpt-4.1-mini".to_string(),
        reasoning_effort: None,
        reasoning_summary: None,
        web_search: false,
        prompt_hint: false,
        scheduling: SchedulingMode::Floating {
            node_selector: BTreeMap::new(),
        },
        root_session_id: SessionId::new(format!("sess_{id}")),
        active_session_id: SessionId::new(format!("sess_{id}")),
        session_chain: vec![],
        last_delivered_seq: 0,
        runtime_state: AgentRuntimeState::Idle,
        active_activation_id: None,
        agent_secret_token: "tok".to_string(),
        created_by: "human".to_string(),
        created_at: Utc::now(),
    }
}

#[test]
fn test_manager_and_default_agent_model_persist_across_restarts() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("chatroom.sqlite");

    // 1. First startup seeds fallback model.
    let store1 = ChatroomStore::open(&db_path, "gemini-3.8-flash", vec![]).unwrap();
    store1
        .sync_startup_defaults("gemini-3.8-flash", vec![])
        .unwrap();
    let s1 = store1.get_manager_settings().unwrap();
    assert_eq!(s1.manager_model, "gemini-3.8-flash");
    assert_eq!(s1.default_agent_model, "gemini-3.8-flash");
    assert_eq!(s1.default_agent_room_lock_secs, 3600);
    assert_eq!(s1.default_non_peek_context_limit, 10);
    assert_eq!(s1.default_room_page_size, 50);

    // 2. User updates models in the Web UI.
    store1
        .update_manager_settings(UpdateManagerSettingsRequest {
            manager_model: Some("gemini-4-hydrogen".to_string()),
            manager_system_prompt: None,
            default_agent_model: Some("gemini-4-argon".to_string()),
            default_reasoning_effort: None,
            default_reasoning_summary: None,
            default_web_search: None,
            default_prompt_hint: None,
            default_extensions: None,
            default_node_id: None,
            default_workspace_root: None,
            idle_peek_debounce_ms: None,
            max_agent_relay_depth: None,
            default_agent_room_lock_secs: Some(1800),
            default_non_peek_context_limit: Some(15),
            default_room_page_size: Some(80),
        })
        .unwrap();
    drop(store1);

    // 3. Reopening with env/CLI fallback must NOT overwrite user-selected models.
    let store2 = ChatroomStore::open(&db_path, "gemini-3.8-flash", vec![]).unwrap();
    let s2 = store2
        .sync_startup_defaults("gemini-3.8-flash", vec![])
        .unwrap();
    assert_eq!(s2.manager_model, "gemini-4-hydrogen");
    assert_eq!(s2.default_agent_model, "gemini-4-argon");
    assert_eq!(s2.default_agent_room_lock_secs, 1800);
    assert_eq!(s2.default_non_peek_context_limit, 15);
    assert_eq!(s2.default_room_page_size, 80);
}

#[test]
fn test_self_messages_excluded_from_agent_unread_and_cursor_advances_across_non_deliverable_gaps() {
    let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let room = store.create_room("amd-manager", "test").unwrap();

    let (moss, _) = store
        .insert_agent_in_room(
            make_test_agent(
                "agt_moss",
                "MossLead",
                AgentKind::Standard,
                Some(&room.room_id),
            ),
            &room.room_id,
            Some(3600),
            true,
        )
        .unwrap();
    let (_gufo, _) = store
        .insert_agent_in_room(
            make_test_agent(
                "agt_gufo",
                "GufoCore",
                AgentKind::Standard,
                Some(&room.room_id),
            ),
            &room.room_id,
            Some(3600),
            true,
        )
        .unwrap();

    // Scenario 1:
    let (m1, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Agent,
            "agt_gufo",
            "GufoCore",
            "handoff to MossLead".to_string(),
            vec!["MossLead".to_string()],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    store
        .advance_agent_delivery_cursor(&room.room_id, &moss.agent_id, m1.msg_seq)
        .unwrap();

    let (sys_msg, _) = store
        .append_message(
            &room.room_id,
            SenderKind::System,
            "system",
            "System",
            "⚠️ @MossLead 任务执行已中断".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    store
        .delete_room_message(&room.room_id, sys_msg.msg_seq)
        .unwrap();

    let (moss_reply, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Agent,
            "agt_moss",
            "MossLead",
            "已接棒启动 LoRA 微调".to_string(),
            vec![],
            vec![],
            Some(m1.msg_seq),
            false,
            None,
            None,
        )
        .unwrap();

    let moss_after_reply = store.get_agent("agt_moss").unwrap().unwrap();
    assert_eq!(moss_after_reply.last_delivered_seq, moss_reply.msg_seq);

    let (admin_q, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Human,
            "human",
            "Admin",
            "大概要多久".to_string(),
            vec!["MossLead".to_string()],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    let unread = store
        .list_room_messages_for_agent(
            &room.room_id,
            moss_after_reply.last_delivered_seq,
            &moss.agent_id,
            &moss.name,
        )
        .unwrap();
    assert_eq!(
        unread.iter().map(|m| m.msg_seq).collect::<Vec<_>>(),
        vec![admin_q.msg_seq]
    );
    store
        .advance_agent_delivery_cursor(&room.room_id, &moss.agent_id, admin_q.msg_seq)
        .unwrap();

    // Scenario 2: unread message (#5), MossLead self (#6), System (#7), Admin (#8).
    let (gufo_note, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Agent,
            "agt_gufo",
            "GufoCore",
            "顺便看下日志".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    let (_moss_self, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Agent,
            "agt_moss",
            "MossLead",
            "收到，进度正常".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    let moss_before_admin2 = store.get_agent("agt_moss").unwrap().unwrap();
    assert_eq!(moss_before_admin2.last_delivered_seq, admin_q.msg_seq);

    let (_sys2, _) = store
        .append_message(
            &room.room_id,
            SenderKind::System,
            "system",
            "System",
            "系统提示".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    let (admin_q2, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Human,
            "human",
            "Admin",
            "现在呢？".to_string(),
            vec!["MossLead".to_string()],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();

    let unread2 = store
        .list_room_messages_for_agent(
            &room.room_id,
            moss_before_admin2.last_delivered_seq,
            &moss.agent_id,
            &moss.name,
        )
        .unwrap();
    assert_eq!(
        unread2.iter().map(|m| m.msg_seq).collect::<Vec<_>>(),
        vec![gufo_note.msg_seq, admin_q2.msg_seq]
    );
}

#[test]
fn test_decoupled_agent_naming_permissions_and_cleanup() {
    let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let r1 = store.create_room("alpha", "").unwrap();
    store
        .set_room_binding(&r1.room_id, Some("node-1"), Some("/tmp/ws-shared"))
        .unwrap();
    let r2 = store.create_room("beta", "").unwrap();
    store
        .set_room_binding(&r2.room_id, Some("node-1"), Some("/tmp/ws-shared"))
        .unwrap();
    let r3 = store.create_room("gamma", "").unwrap();

    // Standard agent cannot use reserved manager names.
    assert!(store
        .insert_agent_in_room(
            make_test_agent(
                "agt_bad1",
                "Manager",
                AgentKind::Standard,
                Some(&r1.room_id)
            ),
            &r1.room_id,
            None,
            true,
        )
        .is_err());
    assert!(store
        .insert_agent_in_room(
            make_test_agent(
                "agt_bad2",
                "foo-manager",
                AgentKind::Standard,
                Some(&r1.room_id)
            ),
            &r1.room_id,
            None,
            true,
        )
        .is_err());

    // Room manager gets unique {room_name}-Manager and renames with room rename.
    let (mgr1, _) = store
        .insert_agent_in_room(
            make_test_agent(
                "agt_mgr1",
                "Manager",
                AgentKind::RoomManager,
                Some(&r1.room_id),
            ),
            &r1.room_id,
            None,
            true,
        )
        .unwrap();
    assert_eq!(mgr1.name, "alpha-Manager");

    store
        .patch_room(
            &r1.room_id,
            PatchRoomRequest {
                name: Some("alpha v2".to_string()),
                description: None,
                node_id: None,
                peek_enabled: None,
                peek_idle_mode: None,
                peek_idle_secs: None,
                peek_msg_interval: None,
                non_peek_context_limit: None,
                interject_enabled: None,
                mute_probability: None,
                max_agent_relay_depth: None,
            },
        )
        .unwrap();
    let mgr1_renamed = store.get_agent(&mgr1.agent_id).unwrap().unwrap();
    assert_eq!(mgr1_renamed.name, "alpha_v2-Manager");

    // Global unique name collision rejected across rooms.
    let (worker, _) = store
        .insert_agent_in_room(
            make_test_agent(
                "agt_w1",
                "alpha_Coder",
                AgentKind::Standard,
                Some(&r1.room_id),
            ),
            &r1.room_id,
            Some(3600),
            true,
        )
        .unwrap();
    assert!(store
        .insert_agent_in_room(
            make_test_agent(
                "agt_w2",
                "alpha_coder",
                AgentKind::Standard,
                Some(&r2.room_id)
            ),
            &r2.room_id,
            Some(3600),
            true,
        )
        .is_err());

    // Attach worker to r2 (shares /tmp/ws-shared) and r3 (floating).
    store
        .attach_existing_agent_to_room(&r2.room_id, &worker.agent_id)
        .unwrap();
    store
        .attach_existing_agent_to_room(&r3.room_id, &worker.agent_id)
        .unwrap();

    let shared_key = permission_key_for_room(&store.get_room(&r1.room_id).unwrap().unwrap());
    let float_key = permission_key_for_room(&store.get_room(&r3.room_id).unwrap().unwrap());
    store
        .save_agent_workspace_permissions(
            &worker.agent_id,
            &shared_key.0,
            &shared_key.1,
            &PermissionPolicyLayer::default(),
        )
        .unwrap();
    store
        .save_agent_workspace_permissions(
            &worker.agent_id,
            &float_key.0,
            &float_key.1,
            &PermissionPolicyLayer::default(),
        )
        .unwrap();

    // Removing from r1 leaves r2 sharing `shared_key`, so `shared_key` stays!
    let rem1 = store
        .remove_agent_from_room(&r1.room_id, &worker.agent_id)
        .unwrap();
    assert!(!rem1.deleted_agent);
    assert!(rem1.cleaned_permission_key.is_none());
    assert!(store
        .load_agent_workspace_permissions(&worker.agent_id, &shared_key.0, &shared_key.1)
        .unwrap()
        .is_some());

    // Removing from r3 (only floating room) cleans `float_key`.
    let rem3 = store
        .remove_agent_from_room(&r3.room_id, &worker.agent_id)
        .unwrap();
    assert!(!rem3.deleted_agent);
    assert_eq!(rem3.cleaned_permission_key, Some(float_key.clone()));
    assert!(store
        .load_agent_workspace_permissions(&worker.agent_id, &float_key.0, &float_key.1)
        .unwrap()
        .is_none());

    // Removing from final room r2 destroys the agent completely.
    let rem2 = store
        .remove_agent_from_room(&r2.room_id, &worker.agent_id)
        .unwrap();
    assert!(rem2.deleted_agent);
    assert!(store.get_agent(&worker.agent_id).unwrap().is_none());
}

#[test]
fn test_room_entry_context_truncation_and_earliest_unread_mention() {
    let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let r1 = store.create_room("room1", "").unwrap();
    let r2 = store.create_room("room2", "").unwrap();
    let (agt, _) = store
        .insert_agent_in_room(
            make_test_agent(
                "agt_1",
                "room1_Coder",
                AgentKind::Standard,
                Some(&r1.room_id),
            ),
            &r1.room_id,
            Some(3600),
            true,
        )
        .unwrap();
    store
        .attach_existing_agent_to_room(&r2.room_id, &agt.agent_id)
        .unwrap();

    // Post 25 messages in r2 without mentioning room1_Coder -> plan should keep latest 10 context messages (#15..#24) + #25 and omit #1..#14.
    for i in 1..=25 {
        store
            .append_message(
                &r2.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                format!("msg {i}"),
                vec![],
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
    }
    let plan_no_at = store
        .collect_direct_mention_plan(&r2.room_id, &agt, 10)
        .unwrap()
        .unwrap();
    assert_eq!(plan_no_at.final_message.msg_seq, 25);
    assert_eq!(plan_no_at.delivered_messages.len(), 11);
    assert_eq!(
        plan_no_at.prefix_items,
        vec![
            DeliveryPrefixItem::Omitted {
                count: 14,
                first_seq: 1,
                last_seq: 14,
            },
            DeliveryPrefixItem::ContextMessages(plan_no_at.delivered_messages[..10].to_vec()),
        ]
    );
    assert_eq!(plan_no_at.delivered_messages.first().unwrap().msg_seq, 15);

    // Now mark synced at #25, leave r2, then post #26..#50 where #28 and #45 mention room1_Coder and #50 mentions room1_Coder.
    store
        .mark_membership_synced(&r2.room_id, &agt.agent_id, 25)
        .unwrap();
    for i in 26..=50 {
        let mentions = if i == 28 || i == 45 || i == 50 {
            vec!["room1_Coder".to_string()]
        } else {
            vec![]
        };
        let visible = if i == 30 {
            vec!["OtherOnly".to_string()]
        } else {
            vec![]
        };
        store
            .append_message(
                &r2.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                format!("msg {i}"),
                mentions,
                visible,
                None,
                false,
                None,
                None,
            )
            .unwrap();
    }
    let plan_with_at = store
        .collect_direct_mention_plan(&r2.room_id, &agt, 10)
        .unwrap()
        .unwrap();
    // #30 is invisible whisper, so omitted span #29..#39 has 10 visible messages (#29, #31..#39).
    assert_eq!(plan_with_at.final_message.msg_seq, 50);
    assert_eq!(plan_with_at.delivered_messages.len(), 12); // #28 + #40..#49 (10 ctx) + #50
    assert!(matches!(
        &plan_with_at.prefix_items[0],
        DeliveryPrefixItem::Omitted {
            count: 2,
            first_seq: 26,
            last_seq: 27
        }
    ));
    assert!(matches!(
        &plan_with_at.prefix_items[1],
        DeliveryPrefixItem::EarlierMention(m) if m.msg_seq == 28
    ));
    assert!(matches!(
        &plan_with_at.prefix_items[2],
        DeliveryPrefixItem::Omitted {
            count: 10,
            first_seq: 29,
            last_seq: 39
        }
    ));
    assert!(matches!(
        &plan_with_at.prefix_items[3],
        DeliveryPrefixItem::ContextMessages(ctx) if ctx.len() == 10 && ctx[0].msg_seq == 40 && ctx[9].msg_seq == 49
    ));

    // Context limit = 0: preserves omitted notices + all unread earlier mentions (#28, #45) + final trigger #50.
    let plan_zero = store
        .collect_direct_mention_plan(&r2.room_id, &agt, 0)
        .unwrap()
        .unwrap();
    assert_eq!(plan_zero.delivered_messages.len(), 3);
    assert_eq!(plan_zero.delivered_messages[0].msg_seq, 28);
    assert_eq!(plan_zero.delivered_messages[1].msg_seq, 45);
    assert_eq!(plan_zero.delivered_messages[2].msg_seq, 50);

    // Pre-join mention in existing history must NOT trigger EarlierMention when newly attached.
    let r_hist = store.create_room("r_hist", "").unwrap();
    for i in 1..=20 {
        let mentions = if i == 3 {
            vec!["NewExpert".to_string()]
        } else {
            vec![]
        };
        store
            .append_message(
                &r_hist.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                format!("hist {i}"),
                mentions,
                vec![],
                None,
                false,
                None,
                None,
            )
            .unwrap();
    }
    let (new_exp, _) = store
        .insert_agent_in_room(
            make_test_agent(
                "agt_newexp",
                "NewExpert",
                AgentKind::Standard,
                Some(&r_hist.room_id),
            ),
            &r_hist.room_id,
            Some(3600),
            false,
        )
        .unwrap();
    store
        .append_message(
            &r_hist.room_id,
            SenderKind::Human,
            "human",
            "Admin",
            "welcome @NewExpert".to_string(),
            vec!["NewExpert".to_string()],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    let plan_new = store
        .collect_direct_mention_plan(&r_hist.room_id, &new_exp, 10)
        .unwrap()
        .unwrap();
    assert_eq!(plan_new.final_message.msg_seq, 21);
    assert_eq!(plan_new.delivered_messages.len(), 11); // #11..#20 + #21
    assert_eq!(
        plan_new.prefix_items[0],
        DeliveryPrefixItem::Omitted {
            count: 10,
            first_seq: 1,
            last_seq: 10,
        }
    );
}

#[test]
fn test_paginated_messages_search_and_context_slice() {
    let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let r = store.create_room("hist", "").unwrap();
    let (agt, _) = store
        .insert_agent_in_room(
            make_test_agent("agt_h", "hist_Dev", AgentKind::Standard, Some(&r.room_id)),
            &r.room_id,
            Some(3600),
            true,
        )
        .unwrap();

    for i in 1..=65 {
        let visible = if i == 10 {
            vec!["OtherOnly".to_string()]
        } else {
            vec![]
        };
        store
            .append_message(
                &r.room_id,
                SenderKind::Human,
                "human",
                "Admin",
                if i == 10 || i == 20 {
                    format!("secret keyword item {i}")
                } else {
                    format!("normal item {i}")
                },
                vec![],
                visible,
                None,
                false,
                None,
                None,
            )
            .unwrap();
    }

    // Pagination: 50 latest + 15 older.
    let p1 = store.list_room_messages_page(&r.room_id, None, 50).unwrap();
    assert_eq!(p1.messages.len(), 50);
    assert!(p1.has_earlier);
    assert!(!p1.has_later);
    assert_eq!(p1.earliest_seq, Some(16));
    assert_eq!(p1.latest_seq, Some(65));
    assert_eq!(p1.total_messages, 65);

    let p2 = store
        .list_room_messages_page(&r.room_id, p1.earliest_seq, 50)
        .unwrap();
    assert_eq!(p2.messages.len(), 15);
    assert!(!p2.has_earlier);
    assert!(p2.has_later);
    assert_eq!(p2.earliest_seq, Some(1));
    assert_eq!(p2.latest_seq, Some(15));

    // Search excludes #10 (visible_to OtherOnly) and includes #20.
    let search = store
        .search_room_messages_for_agent(
            &r.room_id,
            &agt,
            Some("keyword"),
            None,
            None,
            None,
            1,
            20,
            None,
        )
        .unwrap();
    assert_eq!(search.total, 1);
    assert_eq!(search.results[0].msg_seq, 20);

    // Context slice excludes #10 as well.
    let ctx = store
        .get_room_context_slice_for_agent(&r.room_id, &agt, Some(9), Some(11), None, 20)
        .unwrap();
    assert_eq!(
        ctx.messages.iter().map(|m| m.msg_seq).collect::<Vec<_>>(),
        vec![9, 11]
    );
}

#[test]
fn test_pending_pool_withdraw_requires_human_sender_and_unconsumed() {
    let store = ChatroomStore::open_in_memory("gpt-4.1-mini", vec![]).unwrap();
    let room = store.create_room("pool-rules", "test").unwrap();

    let (alpha, _) = store
        .insert_agent_in_room(
            make_test_agent(
                "agt_alpha",
                "Alpha",
                AgentKind::Standard,
                Some(&room.room_id),
            ),
            &room.room_id,
            Some(3600),
            true,
        )
        .unwrap();
    let (beta, _) = store
        .insert_agent_in_room(
            make_test_agent("agt_beta", "Beta", AgentKind::Standard, Some(&room.room_id)),
            &room.room_id,
            Some(3600),
            true,
        )
        .unwrap();
    let (mgr, _) = store
        .insert_agent_in_room(
            make_test_agent(
                "agt_mgr",
                "pool-rules-Manager",
                AgentKind::RoomManager,
                Some(&room.room_id),
            ),
            &room.room_id,
            None,
            true,
        )
        .unwrap();

    // 1. Agent message (#1) cannot be withdrawn even when delivered_names is empty.
    let (ag_msg, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Agent,
            &alpha.agent_id,
            &alpha.name,
            "agent broadcast".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    let err = store
        .withdraw_room_pending_message_atomic(&room.room_id, ag_msg.msg_seq)
        .unwrap_err();
    assert!(
        matches!(err, ChatStoreError::InvalidInput(_)),
        "got {err:?}"
    );

    // 2. Manager message (#2) cannot be withdrawn.
    let (mgr_msg, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Manager,
            &mgr.agent_id,
            &mgr.name,
            "manager notice".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    let err = store
        .withdraw_room_pending_message_atomic(&room.room_id, mgr_msg.msg_seq)
        .unwrap_err();
    assert!(
        matches!(err, ChatStoreError::InvalidInput(_)),
        "got {err:?}"
    );

    // 3. Unconsumed Human broadcast (#3) CAN be withdrawn, and newly attached unsynced agent Gamma does NOT block it!
    let (h_unconsumed, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Human,
            "human",
            "Admin",
            "draft to withdraw".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    let (gamma, _) = store
        .insert_agent_in_room(
            make_test_agent(
                "agt_gamma",
                "Gamma",
                AgentKind::Standard,
                Some(&room.room_id),
            ),
            &room.room_id,
            Some(3600),
            false, // newly joined, not yet synced
        )
        .unwrap();
    let snap = store
        .get_room_pending_pool_snapshot(&room.room_id)
        .unwrap()
        .unwrap();
    let h_entry = snap
        .messages
        .iter()
        .find(|m| m.msg_seq == h_unconsumed.msg_seq)
        .unwrap();
    let status = ChatroomStore::evaluate_message_consumption(
        h_entry,
        &snap.agents,
        snap.manager.as_ref(),
        &snap.memberships,
        snap.reads_map
            .get(&h_entry.msg_seq)
            .map(Vec::as_slice)
            .unwrap_or(&[]),
    );
    assert!(status.can_withdraw);
    assert!(status.delivered_agent_names.is_empty());
    let (withdrawn, _) = store
        .withdraw_room_pending_message_atomic(&room.room_id, h_unconsumed.msg_seq)
        .unwrap();
    assert_eq!(withdrawn.msg_seq, h_unconsumed.msg_seq);

    // 4. Human broadcast (#4) read via chatroom_get_context (`record_pending_human_reads`) CANNOT be withdrawn.
    let (h_ctx_read, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Human,
            "human",
            "Admin",
            "human msg read via context".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    assert_eq!(
        store
            .record_pending_human_reads(&room.room_id, std::slice::from_ref(&h_ctx_read), &alpha)
            .unwrap(),
        1
    );
    let err = store
        .withdraw_room_pending_message_atomic(&room.room_id, h_ctx_read.msg_seq)
        .unwrap_err();
    assert!(matches!(err, ChatStoreError::Conflict(_)), "got {err:?}");

    // 5. Human broadcast (#5) consumed by @Manager via later @Manager mention (`mgr.last_delivered_seq` advances) CANNOT be withdrawn.
    let (h_mgr_seen, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Human,
            "human",
            "Admin",
            "human msg later seen by manager".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    let (h_call_mgr, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Human,
            "human",
            "Admin",
            "@Manager check".to_string(),
            vec!["Manager".to_string()],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    store
        .advance_agent_delivery_cursor(&room.room_id, &mgr.agent_id, h_call_mgr.msg_seq)
        .unwrap();
    let err = store
        .withdraw_room_pending_message_atomic(&room.room_id, h_mgr_seen.msg_seq)
        .unwrap_err();
    assert!(matches!(err, ChatStoreError::Conflict(_)), "got {err:?}");

    // 6. Human broadcast (#7) consumed by Alpha and then Alpha is removed from room CANNOT be withdrawn while Beta remains.
    let (h_alpha_removed, _) = store
        .append_message(
            &room.room_id,
            SenderKind::Human,
            "human",
            "Admin",
            "human msg seen before alpha removed".to_string(),
            vec![],
            vec![],
            None,
            false,
            None,
            None,
        )
        .unwrap();
    store
        .advance_agent_delivery_cursor(&room.room_id, &alpha.agent_id, h_alpha_removed.msg_seq)
        .unwrap();
    store
        .remove_agent_from_room(&room.room_id, &alpha.agent_id)
        .unwrap();
    let err = store
        .withdraw_room_pending_message_atomic(&room.room_id, h_alpha_removed.msg_seq)
        .unwrap_err();
    assert!(matches!(err, ChatStoreError::Conflict(_)), "got {err:?}");
    let _ = (&beta, &gamma);
}
