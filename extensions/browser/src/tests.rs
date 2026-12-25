use super::*;
use exports::ragent::extension::lifecycle::Guest;

static TEST_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn test_agent_prepare_skips_when_unattached() {
    let _guard = TEST_LOCK.lock().unwrap();
    BrowserExtension::initialize(
        json!({
            "bridge_url": "https://example.com/api/v1/ext/browser_bridge/agent/exec",
            "room_id": "room_1",
            "agent_id": "agt_1",
            "agent_token": "tok_1",
            "browser_attached": false
        })
        .to_string(),
    )
    .unwrap();
    let out = BrowserExtension::invoke(
        json!({
            "hook": "agent.prepare",
            "payload": {}
        })
        .to_string(),
    )
    .unwrap();
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["action"], "unchanged");
}

#[test]
fn test_agent_prepare_exposes_tools_when_attached() {
    let _guard = TEST_LOCK.lock().unwrap();
    BrowserExtension::initialize(
        json!({
            "bridge_url": "https://example.com/api/v1/ext/browser_bridge/agent/exec",
            "room_id": "room_1",
            "agent_id": "agt_1",
            "agent_token": "tok_1",
            "browser_attached": true,
            "attached_browsers": [{
                "browser_id": "brw_123",
                "device_name": "MacBook Chrome",
                "owner_display_name": "Admin"
            }]
        })
        .to_string(),
    )
    .unwrap();
    let out = BrowserExtension::invoke(
        json!({
            "hook": "agent.prepare",
            "payload": {}
        })
        .to_string(),
    )
    .unwrap();
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["action"], "continue");
    let tools = v["payload"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 9);
    assert!(v["payload"]["append_system_prompt"]
        .as_str()
        .unwrap()
        .contains("MacBook Chrome"));
}

#[test]
fn test_screenshot_multimodal_formatting() {
    let b64 = base64::engine::general_purpose::STANDARD.encode(b"RIFF\x00\x00\x00\x00WEBP");
    let res = format_screenshot_tool_result(
        "brw_1",
        "Chrome",
        &json!({
            "mime_type": "image/webp",
            "data_base64": b64,
            "width": 1280,
            "height": 720,
            "detail": "preview",
            "url": "https://example.com",
            "title": "Example"
        }),
    );
    assert!(res.success);
    match res.output {
        ToolOutputPayload::Parts(parts) => {
            assert_eq!(parts.len(), 2);
        }
        _ => panic!("expected multimodal parts"),
    }
}
