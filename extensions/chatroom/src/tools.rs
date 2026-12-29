use crate::{
    post_json_via_wasi_http, post_json_via_wasi_http_with_retry, AddAgentArgs, PluginRuntimeState,
    RemoveAgentArgs, SpeakArgs, ToolCallRequest, ToolResult,
};
use serde_json::{json, Value};
use std::sync::Mutex;

pub(crate) fn handle_tool_call_prepare(mut payload: Value) -> Result<String, String> {
    let tool_name = payload
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    if tool_name == "chatroom_schedule" {
        let is_list = payload
            .get("arguments")
            .and_then(|a| a.get("action"))
            .and_then(|v| v.as_str())
            == Some("list");
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("concurrency_safe".to_string(), json!(is_list));
        }
        Ok(json!({ "action": "continue", "payload": payload }).to_string())
    } else if tool_name == "chatroom_room_prompt" {
        let action_str = payload
            .get("arguments")
            .and_then(|a| a.get("action"))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let is_read = action_str == "list" || action_str == "get";
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("concurrency_safe".to_string(), json!(is_read));
        }
        Ok(json!({ "action": "continue", "payload": payload }).to_string())
    } else if tool_name == "chatroom_room_info"
        || tool_name == "chatroom_search_messages"
        || tool_name == "chatroom_get_context"
    {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("concurrency_safe".to_string(), json!(true));
        }
        Ok(json!({ "action": "continue", "payload": payload }).to_string())
    } else {
        Ok(json!({ "action": "unchanged" }).to_string())
    }
}

pub(crate) fn handle_tools_call(
    state: &Mutex<Option<PluginRuntimeState>>,
    payload: Value,
) -> Result<String, String> {
    let call: ToolCallRequest = serde_json::from_value(payload).map_err(|e| e.to_string())?;

    let cfg = {
        let guard = state.lock().map_err(|e| e.to_string())?;
        let st = guard.as_ref().ok_or("chatroom extension not initialized")?;
        st.config.clone()
    };

    match call.name.as_str() {
        "chatroom_add_agent" => {
            if !cfg.is_manager {
                let res = ToolResult {
                    success: false,
                    output: "Permission denied: only @Manager can call chatroom_add_agent."
                        .to_string(),
                    error: Some("permission_denied".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let args: AddAgentArgs = match serde_json::from_value(call.arguments) {
                Ok(a) => a,
                Err(e) => {
                    let res = ToolResult {
                        success: false,
                        output: format!("Invalid arguments for chatroom_add_agent: {e}"),
                        error: Some(e.to_string()),
                    };
                    return Ok(json!({ "action": "continue", "payload": res }).to_string());
                }
            };
            let payload = json!({
                "room_id": cfg.room_id,
                "agent_id": cfg.agent_id,
                "name": args.name,
                "role_title": args.role_title,
                "avatar": args.avatar,
                "persona_prompt": args.persona_prompt,
                "model": args.model,
            });
            let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
            let result = match post_json_via_wasi_http(
                &cfg.chatroom_add_agent_url,
                &cfg.agent_token,
                &body_bytes,
            ) {
                Ok((status, resp_body)) if (200..300).contains(&status) => ToolResult {
                    success: true,
                    output: format!("Agent added to chatroom: {resp_body}"),
                    error: None,
                },
                Ok((status, resp_body)) => ToolResult {
                    success: false,
                    output: format!("Failed to add agent (HTTP {status}): {resp_body}"),
                    error: Some(format!("HTTP {status}: {resp_body}")),
                },
                Err(err) => ToolResult {
                    success: false,
                    output: format!("Failed to reach chatroom server: {err}"),
                    error: Some(err),
                },
            };
            Ok(json!({ "action": "continue", "payload": result }).to_string())
        }
        "chatroom_remove_agent" => {
            if !cfg.is_manager {
                let res = ToolResult {
                    success: false,
                    output: "Permission denied: only @Manager can call chatroom_remove_agent."
                        .to_string(),
                    error: Some("permission_denied".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let args: RemoveAgentArgs = match serde_json::from_value(call.arguments) {
                Ok(a) => a,
                Err(e) => {
                    let res = ToolResult {
                        success: false,
                        output: format!("Invalid arguments for chatroom_remove_agent: {e}"),
                        error: Some(e.to_string()),
                    };
                    return Ok(json!({ "action": "continue", "payload": res }).to_string());
                }
            };
            let payload = json!({
                "room_id": cfg.room_id,
                "agent_id": cfg.agent_id,
                "target_name": args.name,
            });
            let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
            let result = match post_json_via_wasi_http(
                &cfg.chatroom_remove_agent_url,
                &cfg.agent_token,
                &body_bytes,
            ) {
                Ok((status, resp_body)) if (200..300).contains(&status) => ToolResult {
                    success: true,
                    output: format!("Agent removed from chatroom: {resp_body}"),
                    error: None,
                },
                Ok((status, resp_body)) => ToolResult {
                    success: false,
                    output: format!("Failed to remove agent (HTTP {status}): {resp_body}"),
                    error: Some(format!("HTTP {status}: {resp_body}")),
                },
                Err(err) => ToolResult {
                    success: false,
                    output: format!("Failed to reach chatroom server: {err}"),
                    error: Some(err),
                },
            };
            Ok(json!({ "action": "continue", "payload": result }).to_string())
        }
        "chatroom_room_info" => {
            if !cfg.is_manager {
                let res = ToolResult {
                    success: false,
                    output: "Permission denied: only @Manager can call chatroom_room_info."
                        .to_string(),
                    error: Some("permission_denied".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let room_info_url = cfg.resolve_room_info_url();
            if room_info_url.is_empty() {
                let res = ToolResult {
                    success: false,
                    output: "chatroom_room_info_url is not configured".to_string(),
                    error: Some("missing_room_info_url".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let payload = json!({
                "room_id": cfg.room_id,
                "agent_id": cfg.agent_id,
            });
            let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
            let result = match post_json_via_wasi_http_with_retry(
                &room_info_url,
                &cfg.agent_token,
                &body_bytes,
                3,
            ) {
                Ok((status, resp_body)) if (200..300).contains(&status) => ToolResult {
                    success: true,
                    output: resp_body,
                    error: None,
                },
                Ok((status, resp_body)) => ToolResult {
                    success: false,
                    output: format!("Failed to inspect room info (HTTP {status}): {resp_body}"),
                    error: Some(format!("HTTP {status}: {resp_body}")),
                },
                Err(err) => ToolResult {
                    success: false,
                    output: format!("Failed to reach chatroom server: {err}"),
                    error: Some(err),
                },
            };
            Ok(json!({ "action": "continue", "payload": result }).to_string())
        }
        "chatroom_speak" => {
            let args: SpeakArgs = match serde_json::from_value(call.arguments) {
                Ok(a) => a,
                Err(e) => {
                    let res = ToolResult {
                        success: false,
                        output: format!("Invalid arguments for chatroom_speak: {e}"),
                        error: Some(e.to_string()),
                    };
                    return Ok(json!({ "action": "continue", "payload": res }).to_string());
                }
            };

            let delivery_mode = match args
                .delivery_mode
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                None => "realtime",
                Some(mode) if mode.eq_ignore_ascii_case("pending") => "pending",
                Some(mode) if mode.eq_ignore_ascii_case("realtime") => "realtime",
                Some(other) => {
                    let res = ToolResult {
                        success: false,
                        output: format!(
                            "Invalid arguments for chatroom_speak: delivery_mode must be 'pending' or 'realtime', got '{other}'"
                        ),
                        error: Some("invalid_delivery_mode".to_string()),
                    };
                    return Ok(json!({ "action": "continue", "payload": res }).to_string());
                }
            };

            let payload = json!({
                "room_id": cfg.room_id,
                "agent_id": cfg.agent_id,
                "content": args.content,
                "mentions": args.mentions,
                "visible_to": args.visible_to,
                "reply_to_seq": args.reply_to_seq,
                "delivery_mode": delivery_mode,
            });
            let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;

            let result = match post_json_via_wasi_http(
                &cfg.chatroom_callback_url,
                &cfg.agent_token,
                &body_bytes,
            ) {
                Ok((status, resp_body)) if (200..300).contains(&status) => ToolResult {
                    success: true,
                    output: format!("Message posted to chatroom: {resp_body}"),
                    error: None,
                },
                Ok((status, resp_body)) => ToolResult {
                    success: false,
                    output: format!("Chatroom rejected message (HTTP {status}): {resp_body}"),
                    error: Some(format!("HTTP {status}: {resp_body}")),
                },
                Err(err) => ToolResult {
                    success: false,
                    output: format!("Failed to reach chatroom server: {err}"),
                    error: Some(err),
                },
            };

            Ok(json!({ "action": "continue", "payload": result }).to_string())
        }
        "chatroom_schedule" => {
            let is_read = call.arguments.get("action").and_then(|v| v.as_str()) == Some("list");
            let mut payload = if call.arguments.is_object() {
                call.arguments
            } else {
                json!({})
            };
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("room_id".to_string(), json!(cfg.room_id));
                obj.insert("agent_id".to_string(), json!(cfg.agent_id));
            }
            let schedule_url = cfg.resolve_schedule_url();
            if schedule_url.is_empty() {
                let res = ToolResult {
                    success: false,
                    output: "chatroom_schedule_url is not configured".to_string(),
                    error: Some("missing_schedule_url".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
            let http_res = if is_read {
                post_json_via_wasi_http_with_retry(&schedule_url, &cfg.agent_token, &body_bytes, 3)
            } else {
                post_json_via_wasi_http(&schedule_url, &cfg.agent_token, &body_bytes)
            };
            let result = match http_res {
                Ok((status, resp_body)) if (200..300).contains(&status) => ToolResult {
                    success: true,
                    output: resp_body,
                    error: None,
                },
                Ok((status, resp_body)) => ToolResult {
                    success: false,
                    output: format!("Schedule operation failed (HTTP {status}): {resp_body}"),
                    error: Some(format!("HTTP {status}: {resp_body}")),
                },
                Err(err) => ToolResult {
                    success: false,
                    output: format!("Failed to reach chatroom server: {err}"),
                    error: Some(err),
                },
            };
            Ok(json!({ "action": "continue", "payload": result }).to_string())
        }
        "chatroom_room_prompt" => {
            let action_str = call
                .arguments
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let is_read = action_str == "list" || action_str == "get";
            let mut payload = if call.arguments.is_object() {
                call.arguments
            } else {
                json!({})
            };
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("room_id".to_string(), json!(cfg.room_id));
                obj.insert("agent_id".to_string(), json!(cfg.agent_id));
            }
            let room_prompt_url = cfg.resolve_room_prompt_url();
            if room_prompt_url.is_empty() {
                let res = ToolResult {
                    success: false,
                    output: "chatroom_room_prompt_url is not configured".to_string(),
                    error: Some("missing_room_prompt_url".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
            let http_res = if is_read {
                post_json_via_wasi_http_with_retry(
                    &room_prompt_url,
                    &cfg.agent_token,
                    &body_bytes,
                    3,
                )
            } else {
                post_json_via_wasi_http(&room_prompt_url, &cfg.agent_token, &body_bytes)
            };
            let result = match http_res {
                Ok((status, resp_body)) if (200..300).contains(&status) => ToolResult {
                    success: true,
                    output: resp_body,
                    error: None,
                },
                Ok((status, resp_body)) => ToolResult {
                    success: false,
                    output: format!("Room prompt operation failed (HTTP {status}): {resp_body}"),
                    error: Some(format!("HTTP {status}: {resp_body}")),
                },
                Err(err) => ToolResult {
                    success: false,
                    output: format!("Failed to reach chatroom server: {err}"),
                    error: Some(err),
                },
            };
            Ok(json!({ "action": "continue", "payload": result }).to_string())
        }
        "chatroom_enter_room" => {
            if cfg.is_manager {
                let res = ToolResult {
                    success: false,
                    output: "Permission denied: @Manager is scoped to its own room and cannot call chatroom_enter_room.".to_string(),
                    error: Some("permission_denied".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            if cfg.joined_rooms.len() <= 1 {
                let res = ToolResult {
                    success: false,
                    output: "chatroom_enter_room is only available when you belong to multiple joined rooms.".to_string(),
                    error: Some("single_room_agent".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let mut payload = if call.arguments.is_object() {
                call.arguments
            } else {
                json!({})
            };
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("agent_id".to_string(), json!(cfg.agent_id));
            }
            let enter_url = cfg.resolve_enter_room_url();
            if enter_url.is_empty() {
                let res = ToolResult {
                    success: false,
                    output: "chatroom_enter_room_url is not configured".to_string(),
                    error: Some("missing_enter_room_url".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
            let result = match post_json_via_wasi_http(&enter_url, &cfg.agent_token, &body_bytes) {
                Ok((status, resp_body)) if (200..300).contains(&status) => ToolResult {
                    success: true,
                    output: resp_body,
                    error: None,
                },
                Ok((status, resp_body)) => ToolResult {
                    success: false,
                    output: format!("Room switch failed (HTTP {status}): {resp_body}"),
                    error: Some(format!("HTTP {status}: {resp_body}")),
                },
                Err(err) => ToolResult {
                    success: false,
                    output: format!("Failed to reach chatroom server: {err}"),
                    error: Some(err),
                },
            };
            Ok(json!({ "action": "continue", "payload": result }).to_string())
        }
        "chatroom_search_messages" => {
            let mut payload = if call.arguments.is_object() {
                call.arguments
            } else {
                json!({})
            };
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("agent_id".to_string(), json!(cfg.agent_id));
            }
            let search_url = cfg.resolve_search_messages_url();
            if search_url.is_empty() {
                let res = ToolResult {
                    success: false,
                    output: "chatroom_search_messages_url is not configured".to_string(),
                    error: Some("missing_search_messages_url".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
            let result = match post_json_via_wasi_http_with_retry(
                &search_url,
                &cfg.agent_token,
                &body_bytes,
                3,
            ) {
                Ok((status, resp_body)) if (200..300).contains(&status) => ToolResult {
                    success: true,
                    output: resp_body,
                    error: None,
                },
                Ok((status, resp_body)) => ToolResult {
                    success: false,
                    output: format!("Search messages failed (HTTP {status}): {resp_body}"),
                    error: Some(format!("HTTP {status}: {resp_body}")),
                },
                Err(err) => ToolResult {
                    success: false,
                    output: format!("Failed to reach chatroom server: {err}"),
                    error: Some(err),
                },
            };
            Ok(json!({ "action": "continue", "payload": result }).to_string())
        }
        "chatroom_get_context" => {
            let mut payload = if call.arguments.is_object() {
                call.arguments
            } else {
                json!({})
            };
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("agent_id".to_string(), json!(cfg.agent_id));
            }
            let ctx_url = cfg.resolve_room_context_url();
            if ctx_url.is_empty() {
                let res = ToolResult {
                    success: false,
                    output: "chatroom_room_context_url is not configured".to_string(),
                    error: Some("missing_room_context_url".to_string()),
                };
                return Ok(json!({ "action": "continue", "payload": res }).to_string());
            }
            let body_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
            let result = match post_json_via_wasi_http_with_retry(
                &ctx_url,
                &cfg.agent_token,
                &body_bytes,
                3,
            ) {
                Ok((status, resp_body)) if (200..300).contains(&status) => ToolResult {
                    success: true,
                    output: resp_body,
                    error: None,
                },
                Ok((status, resp_body)) => ToolResult {
                    success: false,
                    output: format!("Get context failed (HTTP {status}): {resp_body}"),
                    error: Some(format!("HTTP {status}: {resp_body}")),
                },
                Err(err) => ToolResult {
                    success: false,
                    output: format!("Failed to reach chatroom server: {err}"),
                    error: Some(err),
                },
            };
            Ok(json!({ "action": "continue", "payload": result }).to_string())
        }
        other => Err(format!("unknown tool: {other}")),
    }
}
