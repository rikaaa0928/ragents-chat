mod node_fs;
mod prepare;
mod tools;
mod wasi_http_transfer;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;
use wasi::http::outgoing_handler;
use wasi::http::types::{Fields, Method, OutgoingBody, OutgoingRequest, Scheme};

wit_bindgen::generate!({
    path: "../../wit",
    world: "plugin",
});

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct JoinedRoomSummary {
    #[serde(default)]
    pub(crate) room_id: String,
    #[serde(default)]
    pub(crate) room_name: String,
    #[serde(default)]
    pub(crate) workspace_path: Option<String>,
    #[serde(default)]
    pub(crate) is_active: bool,
    #[serde(default)]
    pub(crate) unread_count: u64,
    #[serde(default)]
    pub(crate) unread_mentions: u64,
    #[serde(default)]
    pub(crate) last_delivered_seq: u64,
    #[serde(default)]
    pub(crate) room_last_seq: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct ChatroomPluginConfig {
    #[serde(default)]
    pub(crate) is_manager: bool,
    #[serde(default)]
    pub(crate) chatroom_callback_url: String,
    #[serde(default)]
    pub(crate) chatroom_schedule_url: String,
    #[serde(default)]
    pub(crate) chatroom_add_agent_url: String,
    #[serde(default)]
    pub(crate) chatroom_remove_agent_url: String,
    #[serde(default)]
    pub(crate) chatroom_room_prompt_url: String,
    #[serde(default)]
    pub(crate) chatroom_room_info_url: String,
    #[serde(default)]
    pub(crate) chatroom_enter_room_url: String,
    #[serde(default)]
    pub(crate) chatroom_search_messages_url: String,
    #[serde(default)]
    pub(crate) chatroom_room_context_url: String,
    #[serde(default)]
    pub(crate) room_id: String,
    #[serde(default)]
    pub(crate) room_name: String,
    #[serde(default)]
    pub(crate) workspace_path: Option<String>,
    #[serde(default)]
    pub(crate) room_tmp_dir: String,
    #[serde(default)]
    pub(crate) room_prompts: Vec<String>,
    #[serde(default)]
    pub(crate) joined_rooms: Vec<JoinedRoomSummary>,
    #[serde(default)]
    pub(crate) is_free: bool,
    #[serde(default)]
    pub(crate) lock_remaining_secs: u64,
    #[serde(default)]
    pub(crate) agent_id: String,
    #[serde(default)]
    pub(crate) agent_name: String,
    #[serde(default)]
    pub(crate) agent_role: String,
    #[serde(default)]
    pub(crate) agent_token: String,
    #[serde(default)]
    pub(crate) node_temp_root_dir: String,
}

impl ChatroomPluginConfig {
    pub(crate) fn resolve_internal_url(&self, explicit: &str, suffix: &str) -> String {
        if !explicit.trim().is_empty() {
            return explicit.trim().to_string();
        }
        if let Some(prefix) = self
            .chatroom_callback_url
            .trim()
            .strip_suffix("/api/v1/internal/agent-speak")
        {
            return format!("{prefix}{suffix}");
        }
        String::new()
    }

    pub(crate) fn resolve_schedule_url(&self) -> String {
        self.resolve_internal_url(
            &self.chatroom_schedule_url,
            "/api/v1/internal/agent-schedule",
        )
    }

    pub(crate) fn resolve_room_prompt_url(&self) -> String {
        self.resolve_internal_url(
            &self.chatroom_room_prompt_url,
            "/api/v1/internal/room-prompt",
        )
    }

    pub(crate) fn resolve_room_info_url(&self) -> String {
        self.resolve_internal_url(
            &self.chatroom_room_info_url,
            "/api/v1/internal/manager/room-info",
        )
    }

    pub(crate) fn resolve_enter_room_url(&self) -> String {
        self.resolve_internal_url(&self.chatroom_enter_room_url, "/api/v1/internal/enter-room")
    }

    pub(crate) fn resolve_search_messages_url(&self) -> String {
        self.resolve_internal_url(
            &self.chatroom_search_messages_url,
            "/api/v1/internal/search-messages",
        )
    }

    pub(crate) fn resolve_room_context_url(&self) -> String {
        self.resolve_internal_url(
            &self.chatroom_room_context_url,
            "/api/v1/internal/room-context",
        )
    }
}

pub(crate) fn format_joined_rooms_section(cfg: &ChatroomPluginConfig) -> String {
    if cfg.is_manager || cfg.joined_rooms.is_empty() {
        return String::new();
    }
    let lock_status = if cfg.is_free {
        "free".to_string()
    } else if cfg.lock_remaining_secs > 0 {
        format!("locked ({}s remaining)", cfg.lock_remaining_secs)
    } else {
        "locked (active work running)".to_string()
    };
    let mut lines = Vec::new();
    for r in &cfg.joined_rooms {
        let status = if r.is_active { "ACTIVE" } else { "STANDBY" };
        let ws = r
            .workspace_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("(floating)");
        lines.push(format!(
            "- \"{}\" (room_id=\"{}\") | [{}] | unread={}, unread_mentions={}, delivered={}/{}, workspace={}",
            r.room_name,
            r.room_id,
            status,
            r.unread_count,
            r.unread_mentions,
            r.last_delivered_seq,
            r.room_last_seq,
            ws
        ));
    }
    let switch_note = if cfg.joined_rooms.len() > 1 {
        " To switch to another room listed above, call `chatroom_enter_room(room=\"...\")` and finish your turn cleanly (never emit blank messages); your session will switch with full context upon turn completion."
    } else {
        ""
    };
    format!(
        "<joined_rooms active_room_id=\"{}\" active_room_name=\"{}\" lock_status=\"{}\">\n{}\n\
Note: All active tools (`chatroom_speak`, `chatroom_search_messages`, `chatroom_get_context`, `chatroom_room_prompt`, `chatroom_schedule`, shell/files) act strictly on your currently ACTIVE room and its workspace.{}\n</joined_rooms>",
        cfg.room_id,
        cfg.room_name,
        lock_status,
        lines.join("\n"),
        switch_note
    )
}

pub(crate) fn format_room_prompt_section(room_prompts: &[String]) -> String {
    let mut sections = Vec::new();
    if let Some(members) = room_prompts
        .first()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        sections.push(format!("[0 · 成员信息]\n{members}"));
    }
    for (idx, item) in room_prompts.iter().enumerate().skip(1) {
        let trimmed = item.trim();
        if !trimmed.is_empty() {
            sections.push(format!("[{idx} · 房间公告]\n{trimmed}"));
        }
    }
    if sections.is_empty() {
        String::new()
    } else {
        format!("<room_prompt>\n{}\n</room_prompt>", sections.join("\n\n"))
    }
}

#[derive(Debug, Default)]
pub(crate) struct PluginRuntimeState {
    pub(crate) config: ChatroomPluginConfig,
}

static STATE: Mutex<Option<PluginRuntimeState>> = Mutex::new(None);

#[derive(Serialize)]
struct Metadata<'a> {
    id: &'a str,
    version: &'a str,
    subscriptions: Vec<Subscription<'a>>,
}

#[derive(Serialize)]
struct Subscription<'a> {
    hook: &'a str,
    kind: &'a str,
    priority: i32,
    failure: &'a str,
}

#[derive(Deserialize)]
struct HookRequest {
    hook: String,
    payload: Value,
}

#[derive(Deserialize)]
pub(crate) struct ToolCallRequest {
    pub(crate) name: String,
    pub(crate) arguments: Value,
}

#[derive(Deserialize)]
pub(crate) struct SpeakArgs {
    pub(crate) content: String,
    #[serde(default)]
    pub(crate) mentions: Vec<String>,
    #[serde(default)]
    pub(crate) visible_to: Vec<String>,
    #[serde(default)]
    pub(crate) reply_to_seq: Option<u64>,
    #[serde(default)]
    pub(crate) delivery_mode: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct AddAgentArgs {
    pub(crate) name: String,
    pub(crate) role_title: String,
    #[serde(default)]
    pub(crate) avatar: String,
    pub(crate) persona_prompt: String,
    #[serde(default)]
    pub(crate) model: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct RemoveAgentArgs {
    pub(crate) name: String,
}

#[derive(Serialize)]
pub(crate) struct ToolResult {
    pub(crate) success: bool,
    pub(crate) output: String,
    pub(crate) error: Option<String>,
}

pub(crate) fn parse_http_url(raw_url: &str) -> Result<(Scheme, String, String), String> {
    let (scheme, rest) = if let Some(r) = raw_url.strip_prefix("http://") {
        (Scheme::Http, r)
    } else if let Some(r) = raw_url.strip_prefix("https://") {
        (Scheme::Https, r)
    } else {
        return Err(format!("unsupported URL scheme in '{raw_url}'"));
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (rest[..idx].to_string(), rest[idx..].to_string()),
        None => (rest.to_string(), "/".to_string()),
    };

    if authority.is_empty() {
        return Err(format!("empty authority in URL '{raw_url}'"));
    }

    Ok((scheme, authority, path_and_query))
}

pub(crate) fn post_json_via_wasi_http(
    url: &str,
    bearer_token: &str,
    body_bytes: &[u8],
) -> Result<(u16, String), String> {
    let (scheme, authority, path_with_query) = parse_http_url(url)?;

    let headers = Fields::new();
    headers
        .append("content-type", b"application/json")
        .map_err(|e| format!("failed to set content-type header: {e:?}"))?;
    if !bearer_token.is_empty() {
        let auth_val = format!("Bearer {bearer_token}");
        headers
            .append("authorization", auth_val.as_bytes())
            .map_err(|e| format!("failed to set authorization header: {e:?}"))?;
    }

    let req = OutgoingRequest::new(headers);
    req.set_method(&Method::Post)
        .map_err(|_| "failed to set POST method".to_string())?;
    req.set_scheme(Some(&scheme))
        .map_err(|_| "failed to set URL scheme".to_string())?;
    req.set_authority(Some(&authority))
        .map_err(|_| "failed to set URL authority".to_string())?;
    req.set_path_with_query(Some(&path_with_query))
        .map_err(|_| "failed to set URL path".to_string())?;

    let outgoing_body = req
        .body()
        .map_err(|_| "failed to acquire request body".to_string())?;

    // IMPORTANT: Call `outgoing_handler::handle(req, None)` BEFORE writing chunks to `outgoing_body`.
    // In `wasmtime-wasi-http`, the body stream buffer is bounded (4KB), and nothing drains it
    // until `outgoing_handler::handle` spawns the background HTTP client task!
    let future_resp = outgoing_handler::handle(req, None)
        .map_err(|e| format!("wasi http outgoing_handler::handle error: {e:?}"))?;

    {
        let out_stream = outgoing_body
            .write()
            .map_err(|_| "failed to acquire request body stream".to_string())?;
        for chunk in body_bytes.chunks(4096) {
            out_stream
                .blocking_write_and_flush(chunk)
                .map_err(|e| format!("failed writing request body: {e:?}"))?;
        }
    }
    OutgoingBody::finish(outgoing_body, None)
        .map_err(|e| format!("failed finishing outgoing body: {e:?}"))?;

    let incoming_resp = loop {
        if let Some(res) = future_resp.get() {
            let inner = res.map_err(|_| "future_resp already consumed".to_string())?;
            break inner.map_err(|e| format!("HTTP request failed: {e:?}"))?;
        }
        let pollable = future_resp.subscribe();
        pollable.block();
    };

    let status = incoming_resp.status();
    let incoming_body = incoming_resp
        .consume()
        .map_err(|_| "failed to consume incoming body".to_string())?;
    let in_stream = incoming_body
        .stream()
        .map_err(|_| "failed to open incoming stream".to_string())?;

    let mut resp_bytes = Vec::new();
    loop {
        match in_stream.blocking_read(65536) {
            Ok(chunk) => {
                if chunk.is_empty() {
                    break;
                }
                resp_bytes.extend_from_slice(&chunk);
            }
            Err(wasi::io::streams::StreamError::Closed) => break,
            Err(e) => {
                drop(in_stream);
                let _ = wasi::http::types::IncomingBody::finish(incoming_body);
                return Err(format!("error reading HTTP response body: {e:?}"));
            }
        }
    }
    drop(in_stream);
    let _ = wasi::http::types::IncomingBody::finish(incoming_body);

    Ok((status, String::from_utf8_lossy(&resp_bytes).to_string()))
}

pub(crate) fn is_transient_http_transport_error(err: &str) -> bool {
    [
        "ConnectionTerminated",
        "ConnectionReset",
        "ConnectionRefused",
        "ConnectionReadTimeout",
        "ConnectionWriteTimeout",
        "DnsTimeout",
        "TlsProtocolError",
        "UnexpectedEof",
    ]
    .iter()
    .any(|needle| err.contains(needle))
}

pub(crate) fn post_json_via_wasi_http_with_retry(
    url: &str,
    bearer_token: &str,
    body_bytes: &[u8],
    max_attempts: usize,
) -> Result<(u16, String), String> {
    let attempts = max_attempts.max(1);
    let mut last_err = String::new();
    for attempt in 1..=attempts {
        match post_json_via_wasi_http(url, bearer_token, body_bytes) {
            Ok(resp) => return Ok(resp),
            Err(err) => {
                let retryable = attempt < attempts && is_transient_http_transport_error(&err);
                last_err = err;
                if retryable {
                    std::thread::sleep(std::time::Duration::from_millis((attempt as u64) * 250));
                    continue;
                }
                return Err(last_err);
            }
        }
    }
    Err(last_err)
}

struct ChatroomExtension;

impl exports::ragent::extension::lifecycle::Guest for ChatroomExtension {
    fn metadata() -> String {
        serde_json::to_string(&Metadata {
            id: "chatroom",
            version: env!("CARGO_PKG_VERSION"),
            subscriptions: vec![
                Subscription {
                    hook: "agent.prepare",
                    kind: "transform",
                    priority: 80,
                    failure: "abort",
                },
                Subscription {
                    hook: "tool.call.prepare",
                    kind: "transform",
                    priority: 90,
                    failure: "ignore",
                },
                Subscription {
                    hook: "tools.call",
                    kind: "action",
                    priority: 90,
                    failure: "abort",
                },
                Subscription {
                    hook: "node.call",
                    kind: "action",
                    priority: 100,
                    failure: "abort",
                },
            ],
        })
        .unwrap_or_default()
    }

    fn initialize(config_json: String) -> Result<(), String> {
        let cfg = if config_json.trim().is_empty() || config_json.trim() == "null" {
            ChatroomPluginConfig::default()
        } else {
            serde_json::from_str::<ChatroomPluginConfig>(&config_json)
                .map_err(|e| format!("invalid chatroom plugin config: {e}"))?
        };
        let mut guard = STATE.lock().map_err(|e| e.to_string())?;
        *guard = Some(PluginRuntimeState { config: cfg });
        Ok(())
    }

    fn invoke(request_json: String) -> Result<String, String> {
        let req: HookRequest = serde_json::from_str(&request_json).map_err(|e| e.to_string())?;
        match req.hook.as_str() {
            "agent.prepare" => prepare::handle_agent_prepare(&STATE),
            "tool.call.prepare" => tools::handle_tool_call_prepare(req.payload),
            "tools.call" => tools::handle_tools_call(&STATE, req.payload),
            "node.call" => {
                let cfg = STATE
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| s.config.clone()))
                    .unwrap_or_default();
                let out = node_fs::handle_node_fs_call(&cfg, req.payload);
                Ok(json!({ "action": "continue", "payload": out }).to_string())
            }
            other => Err(format!("unsupported hook: {other}")),
        }
    }

    fn shutdown() {}
}

#[cfg(test)]
mod tests;

export!(ChatroomExtension);
