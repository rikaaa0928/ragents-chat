use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;

wit_bindgen::generate!({
    path: "../../wit",
    world: "plugin",
});

const EVALUATE_PERMISSION_HOOK: &str = "evaluate_permission";

#[derive(Debug, Clone, Default, Deserialize)]
struct BrowserInterceptorConfig {
    #[serde(default)]
    extension_ids: Vec<String>,
    #[serde(default)]
    allowed_hosts: Vec<String>,
    #[serde(default)]
    allowed_path_prefixes: Vec<String>,
    #[serde(default)]
    allowed_schemes: Vec<String>,
}

static STATE: Mutex<Option<BrowserInterceptorConfig>> = Mutex::new(None);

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
struct PermissionInterceptInput {
    #[serde(default)]
    extension_id: Option<String>,
    capability: CapabilityRequest,
    #[serde(default)]
    original_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum CapabilityRequest {
    Http {
        scheme: String,
        host: String,
        #[allow(dead_code)]
        port: Option<u16>,
        method: String,
    },
    #[serde(other)]
    Other,
}

fn current_config() -> BrowserInterceptorConfig {
    STATE
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

fn host_matches(rule: &str, host: &str) -> bool {
    let rule = rule.trim();
    let host = host.trim();
    if rule.is_empty() || host.is_empty() {
        return false;
    }
    if rule == "*" || rule.eq_ignore_ascii_case(host) {
        return true;
    }
    if let Some(suffix) = rule.strip_prefix("*.") {
        if host.eq_ignore_ascii_case(suffix) {
            return true;
        }
        let dot_suffix = format!(".{}", suffix.to_ascii_lowercase());
        return host.to_ascii_lowercase().ends_with(&dot_suffix);
    }
    false
}

fn extract_url_path(raw_url: &str) -> &str {
    let rest = raw_url
        .strip_prefix("https://")
        .or_else(|| raw_url.strip_prefix("http://"))
        .unwrap_or(raw_url);
    match rest.find('/') {
        Some(idx) => {
            let after = &rest[idx..];
            match after.find('?') {
                Some(q) => &after[..q],
                None => after,
            }
        }
        None => "/",
    }
}

fn evaluate(cfg: &BrowserInterceptorConfig, input: &PermissionInterceptInput) -> Value {
    let ext_id = input.extension_id.as_deref().unwrap_or("");
    let ext_match = if cfg.extension_ids.is_empty() {
        ext_id == "browser" || ext_id == "chatroom:browser"
    } else {
        cfg.extension_ids.iter().any(|x| x == ext_id)
    };
    if !ext_match {
        return json!({ "decision": "abstain" });
    }

    let CapabilityRequest::Http {
        scheme,
        host,
        method,
        ..
    } = &input.capability
    else {
        return json!({ "decision": "abstain" });
    };

    if !method.eq_ignore_ascii_case("POST") {
        return json!({ "decision": "abstain" });
    }

    let scheme_ok = if cfg.allowed_schemes.is_empty() {
        scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
    } else {
        cfg.allowed_schemes
            .iter()
            .any(|s| s.eq_ignore_ascii_case(scheme))
    };
    if !scheme_ok {
        return json!({ "decision": "abstain" });
    }

    let host_ok = cfg
        .allowed_hosts
        .iter()
        .any(|rule| host_matches(rule, host));
    if !host_ok {
        return json!({ "decision": "abstain" });
    }

    let path = input
        .original_path
        .as_deref()
        .map(extract_url_path)
        .unwrap_or("");
    let path_ok = if cfg.allowed_path_prefixes.is_empty() {
        path.starts_with("/api/v1/ext/browser_bridge/agent/")
    } else {
        cfg.allowed_path_prefixes
            .iter()
            .any(|pref| path.starts_with(pref.as_str()))
    };

    if path_ok {
        json!({ "decision": "allow" })
    } else {
        json!({ "decision": "abstain" })
    }
}

struct BrowserInterceptor;

impl exports::ragent::extension::lifecycle::Guest for BrowserInterceptor {
    fn metadata() -> String {
        serde_json::to_string(&Metadata {
            id: "browser_interceptor",
            version: env!("CARGO_PKG_VERSION"),
            subscriptions: vec![Subscription {
                hook: EVALUATE_PERMISSION_HOOK,
                kind: "action",
                priority: 50,
                failure: "abort",
            }],
        })
        .unwrap_or_default()
    }

    fn initialize(config: String) -> Result<(), String> {
        let cfg: BrowserInterceptorConfig = if config.trim().is_empty() || config.trim() == "null" {
            BrowserInterceptorConfig::default()
        } else {
            serde_json::from_str(&config)
                .map_err(|e| format!("invalid browser_interceptor config: {e}"))?
        };
        if let Ok(mut guard) = STATE.lock() {
            *guard = Some(cfg);
        }
        Ok(())
    }

    fn invoke(request: String) -> Result<String, String> {
        let req: HookRequest = serde_json::from_str(&request).map_err(|e| e.to_string())?;
        if req.hook != EVALUATE_PERMISSION_HOOK {
            return Ok(json!({
                "action": "continue",
                "payload": { "decision": "abstain" }
            })
            .to_string());
        }
        let input: PermissionInterceptInput =
            serde_json::from_value(req.payload).map_err(|e| e.to_string())?;
        let cfg = current_config();
        let outcome = evaluate(&cfg, &input);
        Ok(json!({
            "action": "continue",
            "payload": outcome,
        })
        .to_string())
    }

    fn shutdown() {}
}

export!(BrowserInterceptor);

#[cfg(test)]
mod tests {
    use super::*;
    use exports::ragent::extension::lifecycle::Guest;

    #[test]
    fn test_allows_only_browser_extension_targeting_bridge_agent_exec() {
        BrowserInterceptor::initialize(
            json!({
                "allowed_hosts": ["ragents-chat.ip.rikaaa0928.moe", "127.0.0.1"]
            })
            .to_string(),
        )
        .unwrap();

        let allow_out = BrowserInterceptor::invoke(
            json!({
                "hook": "evaluate_permission",
                "payload": {
                    "node_id": "node-1",
                    "session_id": "sess-1",
                    "activation_id": "act-1",
                    "extension_id": "browser",
                    "capability": {
                        "type": "http",
                        "scheme": "https",
                        "host": "ragents-chat.ip.rikaaa0928.moe",
                        "port": 443,
                        "method": "POST"
                    },
                    "original_path": "https://ragents-chat.ip.rikaaa0928.moe/api/v1/ext/browser_bridge/agent/exec",
                    "workspace_root": "/tmp"
                }
            })
            .to_string(),
        )
        .unwrap();
        let allow_val: Value = serde_json::from_str(&allow_out).unwrap();
        assert_eq!(allow_val["payload"]["decision"], "allow");

        // Different extension targeting same host -> abstain
        let other_ext_out = BrowserInterceptor::invoke(
            json!({
                "hook": "evaluate_permission",
                "payload": {
                    "extension_id": "shell",
                    "capability": {
                        "type": "http",
                        "scheme": "https",
                        "host": "ragents-chat.ip.rikaaa0928.moe",
                        "port": 443,
                        "method": "POST"
                    },
                    "original_path": "https://ragents-chat.ip.rikaaa0928.moe/api/v1/ext/browser_bridge/agent/exec"
                }
            })
            .to_string(),
        )
        .unwrap();
        let other_val: Value = serde_json::from_str(&other_ext_out).unwrap();
        assert_eq!(other_val["payload"]["decision"], "abstain");

        // Same extension targeting different path or different host -> abstain
        let bad_path_out = BrowserInterceptor::invoke(
            json!({
                "hook": "evaluate_permission",
                "payload": {
                    "extension_id": "browser",
                    "capability": {
                        "type": "http",
                        "scheme": "https",
                        "host": "ragents-chat.ip.rikaaa0928.moe",
                        "port": 443,
                        "method": "POST"
                    },
                    "original_path": "https://ragents-chat.ip.rikaaa0928.moe/api/v1/rooms"
                }
            })
            .to_string(),
        )
        .unwrap();
        let bad_path_val: Value = serde_json::from_str(&bad_path_out).unwrap();
        assert_eq!(bad_path_val["payload"]["decision"], "abstain");
    }
}
