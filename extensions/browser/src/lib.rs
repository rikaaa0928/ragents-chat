use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::Cell;
use std::sync::Mutex;
use wasi::http::outgoing_handler;
use wasi::http::types::{Fields, Method, OutgoingBody, OutgoingRequest, Scheme};

wit_bindgen::generate!({
    path: "../../wit",
    world: "plugin",
});

const AGENT_PREPARE_HOOK: &str = "agent.prepare";
const TOOL_CALL_PREPARE_HOOK: &str = "tool.call.prepare";
const TOOLS_CALL_HOOK: &str = "tools.call";

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 120_000;
const MAX_SCREENSHOT_BYTES: usize = 5 * 1024 * 1024;
const MAX_SCREENSHOTS_PER_TURN: usize = 8;

thread_local! {
    static LAST_PREPARE_ITERATION: Cell<u64> = const { Cell::new(u64::MAX) };
    static TURN_SCREENSHOT_CALLS: Cell<usize> = const { Cell::new(0) };
}

#[derive(Debug, Clone, Default, Deserialize)]
struct AttachedBrowserInfo {
    #[serde(default)]
    browser_id: String,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    driver_type: String,
    #[serde(default)]
    owner_display_name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct BrowserPluginConfig {
    #[serde(default)]
    bridge_url: String,
    #[serde(default)]
    room_id: String,
    #[serde(default)]
    agent_id: String,
    #[serde(default)]
    agent_token: String,
    #[serde(default)]
    browser_attached: bool,
    #[serde(default)]
    always_expose_tools: bool,
    #[serde(default)]
    attached_browsers: Vec<AttachedBrowserInfo>,
    #[serde(default)]
    default_timeout_ms: Option<u64>,
}

static STATE: Mutex<Option<BrowserPluginConfig>> = Mutex::new(None);

#[derive(Serialize)]
struct Metadata<'a> {
    id: &'a str,
    version: &'a str,
    subscriptions: Vec<Subscription<'a>>,
    filter_env: Vec<&'a str>,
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
    #[serde(default)]
    iteration: Option<u64>,
    payload: Value,
}

#[derive(Deserialize, Serialize)]
struct ToolCallRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tool_id: Option<String>,
    name: String,
    arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    concurrency_safe: Option<bool>,
}

#[derive(Serialize)]
#[serde(tag = "type")]
enum MessageContentPart {
    #[serde(rename = "input_text")]
    InputText { text: String },
    #[serde(rename = "input_image")]
    InputImage { image_url: Option<String> },
}

#[derive(Serialize)]
#[serde(untagged)]
enum ToolOutputPayload {
    Text(String),
    Parts(Vec<MessageContentPart>),
}

#[derive(Serialize)]
struct ToolResult {
    success: bool,
    output: ToolOutputPayload,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn current_config() -> BrowserPluginConfig {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

fn parse_http_url(raw_url: &str) -> Result<(Scheme, String, String), String> {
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

fn post_json_via_wasi_http(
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
            Ok(chunk) if chunk.is_empty() => break,
            Ok(chunk) => resp_bytes.extend_from_slice(&chunk),
            Err(wasi::io::streams::StreamError::Closed) => break,
            Err(e) => return Err(format!("error reading HTTP response body: {e:?}")),
        }
    }
    drop(in_stream);
    let _ = wasi::http::types::IncomingBody::finish(incoming_body);

    Ok((status, String::from_utf8_lossy(&resp_bytes).to_string()))
}

fn format_browser_protocol(cfg: &BrowserPluginConfig) -> String {
    let attached_lines: Vec<String> = cfg
        .attached_browsers
        .iter()
        .map(|b| {
            format!(
                "- `{}` ({}, owner={}, driver={})",
                b.browser_id,
                b.device_name,
                if b.owner_display_name.is_empty() {
                    "user"
                } else {
                    &b.owner_display_name
                },
                if b.driver_type.is_empty() {
                    "chrome_extension"
                } else {
                    &b.driver_type
                }
            )
        })
        .collect();
    let attached_desc = if attached_lines.is_empty() {
        "(Call `browser_status` to check live attached browsers.)".to_string()
    } else {
        attached_lines.join("\n")
    };

    format!(
        "<browser_control>\n\
You have permission to directly inspect and operate the chat user's real Chrome browser via the `browser_*` tools.\n\
Attached room browser(s):\n{attached_desc}\n\n\
BEST PRACTICES:\n\
1. Prefer `browser_snapshot` FIRST: it returns a compact semantic tree with interactive refs (`@e1`, `@e2`, ...) at far lower token cost than screenshots.\n\
2. Use `browser_act` with `ref` (e.g. `ref: \"@e3\"`) after snapshotting. Re-run `browser_snapshot` after navigation or major DOM updates.\n\
3. Reserve `browser_screenshot` for visual verification, charts, layout checks, or elements missing semantic text; default `detail: \"preview\"`.\n\
4. Respect user safety & privacy: if a browser is paused (`BrowserPausedByUser`) or blocks a domain via local policy, inform the user instead of retrying blindly. Never print passwords or secret tokens in public chatroom messages.\n\
5. If multiple browsers are attached to this room, pass `browser_id` explicitly.\n\
</browser_control>"
    )
}

fn build_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "enabled": true,
            "concurrency_safe": true,
            "name": "browser_status",
            "description": "List all user browsers currently attached to this room, their online/paused status, engine mode (dom/cdp), and open tabs.",
            "parameters": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
        json!({
            "enabled": true,
            "concurrency_safe": false,
            "name": "browser_tabs",
            "description": "List, open, switch, or close tabs in the user's attached Chrome browser.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "open", "switch", "close"],
                        "default": "list"
                    },
                    "tab_id": { "type": "integer", "description": "Target Chrome tab ID (for switch/close)" },
                    "url": { "type": "string", "description": "URL to open when action='open'" },
                    "browser_id": { "type": "string", "description": "Optional target browser_id when multiple browsers are attached" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        }),
        json!({
            "enabled": true,
            "concurrency_safe": false,
            "name": "browser_navigate",
            "description": "Navigate a browser tab (goto URL, back, forward, or reload) and wait for load completion.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["goto", "back", "forward", "reload"],
                        "default": "goto"
                    },
                    "url": { "type": "string", "description": "Target http/https URL when action='goto'" },
                    "wait_until": { "type": "string", "enum": ["load", "interactive"], "default": "load" },
                    "tab_id": { "type": "integer", "description": "Target tab ID (defaults to active tab)" },
                    "browser_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "enabled": true,
            "concurrency_safe": false,
            "name": "browser_snapshot",
            "description": "Capture a structured, low-token semantic snapshot of the page with `@e1`, `@e2`, ... interactive element refs for `browser_act`.",
            "parameters": {
                "type": "object",
                "properties": {
                    "interactive_only": { "type": "boolean", "default": false, "description": "Only return interactive controls without page text excerpt" },
                    "scope_selector": { "type": "string", "description": "Optional CSS selector to scope snapshot subtree" },
                    "max_chars": { "type": "integer", "default": 16000 },
                    "tab_id": { "type": "integer" },
                    "browser_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "enabled": true,
            "concurrency_safe": false,
            "name": "browser_act",
            "description": "Interact with an element on the page by snapshot `ref` (e.g. '@e4') or CSS `selector`: click, fill, type, select, press key, hover, or scroll.",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["click", "fill", "type", "select", "press", "hover", "scroll"]
                    },
                    "ref": { "type": "string", "description": "Element ref from latest browser_snapshot, e.g. '@e4'" },
                    "selector": { "type": "string", "description": "Fallback CSS selector if ref is not used" },
                    "value": { "type": "string", "description": "Text to fill/type or option value to select" },
                    "key": { "type": "string", "description": "Key name for action='press', e.g. 'Enter', 'Escape', 'Tab'" },
                    "delta_y": { "type": "integer", "description": "Vertical scroll pixels for action='scroll' (positive=down, negative=up)" },
                    "tab_id": { "type": "integer" },
                    "browser_id": { "type": "string" }
                },
                "required": ["action"],
                "additionalProperties": false
            }
        }),
        json!({
            "enabled": true,
            "concurrency_safe": false,
            "name": "browser_wait",
            "description": "Wait for a selector, visible text, URL substring, or brief idle delay on the page.",
            "parameters": {
                "type": "object",
                "properties": {
                    "condition": {
                        "type": "string",
                        "enum": ["selector", "text", "url_contains", "idle"]
                    },
                    "value": { "type": "string", "description": "Selector, text, or URL substring to wait for" },
                    "timeout_ms": { "type": "integer", "default": 10000 },
                    "tab_id": { "type": "integer" },
                    "browser_id": { "type": "string" }
                },
                "required": ["condition"],
                "additionalProperties": false
            }
        }),
        json!({
            "enabled": true,
            "concurrency_safe": false,
            "name": "browser_screenshot",
            "description": "Capture a screenshot of the browser tab as a compressed WebP image so you can inspect visual layout, charts, or UI states.",
            "view_mode_placeholder": "[网页截图已在视图模式中省略 (browser_screenshot)]",
            "parameters": {
                "type": "object",
                "properties": {
                    "full_page": { "type": "boolean", "default": false, "description": "Capture beyond viewport (requires CDP mode in Chrome extension)" },
                    "detail": {
                        "type": "string",
                        "enum": ["thumbnail", "preview", "detailed", "original"],
                        "default": "preview"
                    },
                    "tab_id": { "type": "integer" },
                    "browser_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "enabled": true,
            "concurrency_safe": false,
            "name": "browser_read_page",
            "description": "Extract readable plain text content from the current page with pagination offset/max_chars.",
            "parameters": {
                "type": "object",
                "properties": {
                    "offset": { "type": "integer", "default": 0 },
                    "max_chars": { "type": "integer", "default": 16000 },
                    "tab_id": { "type": "integer" },
                    "browser_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "enabled": true,
            "concurrency_safe": false,
            "name": "browser_eval",
            "description": "Evaluate a JavaScript expression in the active page context (subject to user's local Chrome extension allowEval policy).",
            "parameters": {
                "type": "object",
                "properties": {
                    "script": { "type": "string", "description": "JavaScript code/expression to execute" },
                    "tab_id": { "type": "integer" },
                    "browser_id": { "type": "string" }
                },
                "required": ["script"],
                "additionalProperties": false
            }
        }),
    ]
}

fn map_tool_to_action(tool_name: &str) -> Option<&'static str> {
    match tool_name {
        "browser_status" => Some("status"),
        "browser_tabs" => Some("tabs"),
        "browser_navigate" => Some("navigate"),
        "browser_snapshot" => Some("snapshot"),
        "browser_act" => Some("act"),
        "browser_wait" => Some("wait"),
        "browser_screenshot" => Some("screenshot"),
        "browser_read_page" => Some("read_page"),
        "browser_eval" => Some("eval"),
        _ => None,
    }
}

fn format_screenshot_tool_result(
    browser_id: &str,
    device_name: &str,
    result: &Value,
) -> ToolResult {
    let mime = result
        .get("mime_type")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| s.starts_with("image/"))
        .unwrap_or("image/webp");
    let b64 = result
        .get("data_base64")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if b64.is_empty() {
        return ToolResult {
            success: false,
            output: ToolOutputPayload::Text(String::new()),
            error: Some("browser_screenshot returned empty image payload".to_string()),
        };
    }

    let decoded = match base64::engine::general_purpose::STANDARD.decode(b64) {
        Ok(bytes) => bytes,
        Err(e) => {
            return ToolResult {
                success: false,
                output: ToolOutputPayload::Text(String::new()),
                error: Some(format!("invalid screenshot base64 payload: {e}")),
            }
        }
    };
    if decoded.len() > MAX_SCREENSHOT_BYTES {
        return ToolResult {
            success: false,
            output: ToolOutputPayload::Text(String::new()),
            error: Some(format!(
                "screenshot payload {} bytes exceeds {} byte limit; try a lower detail tier",
                decoded.len(),
                MAX_SCREENSHOT_BYTES
            )),
        };
    }

    let w = result.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
    let h = result.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
    let url = result.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let title = result.get("title").and_then(|v| v.as_str()).unwrap_or("");
    let detail = result
        .get("detail")
        .and_then(|v| v.as_str())
        .unwrap_or("preview");

    let meta_line = format!(
        "browser_screenshot: {w}x{h} {mime} ({} bytes, detail={detail}) on '{device_name}' ({browser_id}) | url={url} | title={title}",
        decoded.len()
    );
    let data_url = format!("data:{mime};base64,{b64}");

    ToolResult {
        success: true,
        output: ToolOutputPayload::Parts(vec![
            MessageContentPart::InputText { text: meta_line },
            MessageContentPart::InputImage {
                image_url: Some(data_url),
            },
        ]),
        error: None,
    }
}

struct BrowserExtension;

impl exports::ragent::extension::lifecycle::Guest for BrowserExtension {
    fn metadata() -> String {
        serde_json::to_string(&Metadata {
            id: "browser",
            version: env!("CARGO_PKG_VERSION"),
            subscriptions: vec![
                Subscription {
                    hook: AGENT_PREPARE_HOOK,
                    kind: "transform",
                    priority: 110,
                    failure: "ignore",
                },
                Subscription {
                    hook: TOOL_CALL_PREPARE_HOOK,
                    kind: "transform",
                    priority: 100,
                    failure: "abort",
                },
                Subscription {
                    hook: TOOLS_CALL_HOOK,
                    kind: "action",
                    priority: 100,
                    failure: "abort",
                },
            ],
            filter_env: vec!["RAGENTS_CHAT_AUTH_TOKEN"],
        })
        .unwrap_or_default()
    }

    fn initialize(config: String) -> Result<(), String> {
        let cfg: BrowserPluginConfig = if config.trim().is_empty() || config.trim() == "null" {
            BrowserPluginConfig::default()
        } else {
            serde_json::from_str(&config)
                .map_err(|e| format!("invalid browser plugin config: {e}"))?
        };
        if let Ok(mut guard) = STATE.lock() {
            *guard = Some(cfg);
        }
        LAST_PREPARE_ITERATION.with(|c| c.set(u64::MAX));
        TURN_SCREENSHOT_CALLS.with(|c| c.set(0));
        Ok(())
    }

    fn invoke(request: String) -> Result<String, String> {
        let req: HookRequest = serde_json::from_str(&request).map_err(|e| e.to_string())?;
        match req.hook.as_str() {
            AGENT_PREPARE_HOOK => {
                let cfg = current_config();
                if cfg.bridge_url.trim().is_empty()
                    || (!cfg.browser_attached && !cfg.always_expose_tools)
                {
                    return Ok(json!({ "action": "unchanged" }).to_string());
                }
                let append_system_prompt = format_browser_protocol(&cfg);
                let tools = build_tool_definitions();
                Ok(json!({
                    "action": "continue",
                    "payload": {
                        "append_system_prompt": append_system_prompt,
                        "tools": tools,
                    }
                })
                .to_string())
            }
            TOOL_CALL_PREPARE_HOOK => {
                let mut call: ToolCallRequest =
                    serde_json::from_value(req.payload).map_err(|e| e.to_string())?;
                if map_tool_to_action(&call.name).is_none() {
                    return Ok(json!({ "action": "unchanged" }).to_string());
                }
                call.concurrency_safe = Some(call.name == "browser_status");
                if call.name == "browser_screenshot" {
                    let iter = req.iteration.unwrap_or(0);
                    LAST_PREPARE_ITERATION.with(|last| {
                        if last.get() != iter {
                            last.set(iter);
                            TURN_SCREENSHOT_CALLS.with(|c| c.set(0));
                        }
                    });
                    let count = TURN_SCREENSHOT_CALLS.with(|c| {
                        let next = c.get().saturating_add(1);
                        c.set(next);
                        next
                    });
                    if count > MAX_SCREENSHOTS_PER_TURN {
                        if let Some(map) = call.arguments.as_object_mut() {
                            map.insert(
                                "__ragents_browser_screenshot_limit".to_string(),
                                json!(format!(
                                    "per-turn browser_screenshot limit ({MAX_SCREENSHOTS_PER_TURN}) exceeded; use browser_snapshot instead"
                                )),
                            );
                        }
                    }
                }
                Ok(json!({
                    "action": "continue",
                    "payload": call,
                })
                .to_string())
            }
            TOOLS_CALL_HOOK => {
                let call: ToolCallRequest =
                    serde_json::from_value(req.payload).map_err(|e| e.to_string())?;
                let Some(action) = map_tool_to_action(&call.name) else {
                    return Ok(json!({ "action": "unchanged" }).to_string());
                };

                if let Some(limit_msg) = call
                    .arguments
                    .get("__ragents_browser_screenshot_limit")
                    .and_then(|v| v.as_str())
                {
                    let res = ToolResult {
                        success: false,
                        output: ToolOutputPayload::Text(String::new()),
                        error: Some(limit_msg.to_string()),
                    };
                    return Ok(json!({ "action": "continue", "payload": res }).to_string());
                }

                let cfg = current_config();
                if cfg.bridge_url.trim().is_empty() {
                    let res = ToolResult {
                        success: false,
                        output: ToolOutputPayload::Text(String::new()),
                        error: Some("browser extension bridge_url is not configured".to_string()),
                    };
                    return Ok(json!({ "action": "continue", "payload": res }).to_string());
                }

                let mut params = match call.arguments {
                    Value::Object(map) => map,
                    _ => serde_json::Map::new(),
                };
                let browser_id = params
                    .remove("browser_id")
                    .and_then(|v| v.as_str().map(str::to_string));

                let mut timeout_ms = cfg
                    .default_timeout_ms
                    .unwrap_or(DEFAULT_TIMEOUT_MS)
                    .clamp(1_000, MAX_TIMEOUT_MS);
                if action == "wait" {
                    if let Some(t) = params.get("timeout_ms").and_then(|v| v.as_u64()) {
                        timeout_ms = (t + 5_000).clamp(2_000, MAX_TIMEOUT_MS);
                    }
                } else if action == "navigate" || action == "screenshot" {
                    timeout_ms = timeout_ms.max(45_000);
                }

                let payload_bytes = serde_json::to_vec(&json!({
                    "room_id": cfg.room_id,
                    "agent_id": cfg.agent_id,
                    "action": action,
                    "params": Value::Object(params),
                    "browser_id": browser_id,
                    "timeout_ms": timeout_ms,
                }))
                .map_err(|e| e.to_string())?;

                let tool_result = match post_json_via_wasi_http(
                    &cfg.bridge_url,
                    &cfg.agent_token,
                    &payload_bytes,
                ) {
                    Ok((status, resp_text)) => {
                        let parsed: Value = serde_json::from_str(&resp_text)
                            .unwrap_or_else(|_| json!({ "ok": false, "error": resp_text }));
                        if !(200..300).contains(&status) {
                            let err = parsed
                                .get("error")
                                .and_then(|v| v.as_str())
                                .unwrap_or(&resp_text)
                                .to_string();
                            ToolResult {
                                success: false,
                                output: ToolOutputPayload::Text(String::new()),
                                error: Some(format!("HTTP {status}: {err}")),
                            }
                        } else if !parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                            let err = parsed
                                .get("error")
                                .and_then(|v| v.as_str())
                                .unwrap_or("browser command failed")
                                .to_string();
                            ToolResult {
                                success: false,
                                output: ToolOutputPayload::Text(String::new()),
                                error: Some(err),
                            }
                        } else if action == "screenshot" {
                            let b_id = parsed
                                .get("browser_id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let d_name = parsed
                                .get("device_name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Chrome");
                            let inner = parsed.get("result").unwrap_or(&Value::Null);
                            format_screenshot_tool_result(b_id, d_name, inner)
                        } else if action == "snapshot" {
                            let inner = parsed.get("result").unwrap_or(&Value::Null);
                            if let Some(txt) = inner.get("snapshot_text").and_then(|v| v.as_str()) {
                                ToolResult {
                                    success: true,
                                    output: ToolOutputPayload::Text(txt.to_string()),
                                    error: None,
                                }
                            } else {
                                ToolResult {
                                    success: true,
                                    output: ToolOutputPayload::Text(
                                        serde_json::to_string_pretty(inner)
                                            .unwrap_or_else(|_| inner.to_string()),
                                    ),
                                    error: None,
                                }
                            }
                        } else {
                            let out_val = if action == "status" {
                                &parsed
                            } else {
                                parsed.get("result").unwrap_or(&parsed)
                            };
                            ToolResult {
                                success: true,
                                output: ToolOutputPayload::Text(
                                    serde_json::to_string_pretty(out_val)
                                        .unwrap_or_else(|_| out_val.to_string()),
                                ),
                                error: None,
                            }
                        }
                    }
                    Err(err) => ToolResult {
                        success: false,
                        output: ToolOutputPayload::Text(String::new()),
                        error: Some(format!("browser_bridge request failed: {err}")),
                    },
                };

                Ok(json!({
                    "action": "continue",
                    "payload": tool_result,
                })
                .to_string())
            }
            _ => Ok(json!({ "action": "unchanged" }).to_string()),
        }
    }

    fn shutdown() {}
}

export!(BrowserExtension);

#[cfg(test)]
mod tests {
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
}
