use super::*;
use serde_json::json;

#[test]
fn empty_config_prepare_returns_unchanged() {
    let m = Mutex::new(Some(PluginRuntimeState {
        config: ChatroomPluginConfig::default(),
    }));
    let raw = prepare::handle_agent_prepare(&m).unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["action"], "unchanged");
}

#[test]
fn single_room_agent_hides_and_guards_enter_room_while_multi_room_exposes_it() {
    let single_cfg = ChatroomPluginConfig {
        is_manager: false,
        chatroom_callback_url: "https://example.invalid/api/v1/internal/agent-speak".to_string(),
        room_id: "room_1".to_string(),
        room_name: "Alpha".to_string(),
        agent_id: "agt_1".to_string(),
        agent_name: "Alpha_Assistant".to_string(),
        joined_rooms: vec![JoinedRoomSummary {
            room_id: "room_1".to_string(),
            room_name: "Alpha".to_string(),
            is_active: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let m_single = Mutex::new(Some(PluginRuntimeState { config: single_cfg }));
    let raw_single = prepare::handle_agent_prepare(&m_single).unwrap();
    let v_single: Value = serde_json::from_str(&raw_single).unwrap();
    assert_eq!(v_single["action"], "continue");
    let prompt_single = v_single["payload"]["append_system_prompt"]
        .as_str()
        .unwrap();
    assert!(!prompt_single.contains("chatroom_enter_room"));
    let tools_single = v_single["payload"]["tools"].as_array().unwrap();
    assert!(!tools_single
        .iter()
        .any(|t| t["name"] == "chatroom_enter_room"));

    let guard_raw = tools::handle_tools_call(
        &m_single,
        json!({
            "name": "chatroom_enter_room",
            "arguments": { "room": "Beta" }
        }),
    )
    .unwrap();
    let guard_v: Value = serde_json::from_str(&guard_raw).unwrap();
    assert_eq!(guard_v["payload"]["success"], false);
    assert_eq!(guard_v["payload"]["error"], "single_room_agent");

    let multi_cfg = ChatroomPluginConfig {
        is_manager: false,
        chatroom_callback_url: "https://example.invalid/api/v1/internal/agent-speak".to_string(),
        room_id: "room_1".to_string(),
        room_name: "Alpha".to_string(),
        agent_id: "agt_1".to_string(),
        agent_name: "Alpha_Assistant".to_string(),
        joined_rooms: vec![
            JoinedRoomSummary {
                room_id: "room_1".to_string(),
                room_name: "Alpha".to_string(),
                is_active: true,
                ..Default::default()
            },
            JoinedRoomSummary {
                room_id: "room_2".to_string(),
                room_name: "Beta".to_string(),
                is_active: false,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let m_multi = Mutex::new(Some(PluginRuntimeState { config: multi_cfg }));
    let raw_multi = prepare::handle_agent_prepare(&m_multi).unwrap();
    let v_multi: Value = serde_json::from_str(&raw_multi).unwrap();
    let prompt_multi = v_multi["payload"]["append_system_prompt"].as_str().unwrap();
    assert!(prompt_multi.contains("chatroom_enter_room"));
    let tools_multi = v_multi["payload"]["tools"].as_array().unwrap();
    assert!(tools_multi
        .iter()
        .any(|t| t["name"] == "chatroom_enter_room"));
}

#[test]
fn transient_http_transport_error_classifier() {
    assert!(is_transient_http_transport_error(
        "HTTP request failed: ErrorCode::ConnectionTerminated"
    ));
    assert!(is_transient_http_transport_error(
        "HTTP request failed: ErrorCode::ConnectionReadTimeout"
    ));
    assert!(!is_transient_http_transport_error(
        "HTTP 400: invalid cursor"
    ));
}
