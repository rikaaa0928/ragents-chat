use crate::wasi_http_transfer::{
    detect_mime_type, is_likely_utf8_text, wasi_download_to_file, wasi_post_empty,
    wasi_put_file_range,
};
use crate::ChatroomPluginConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const MAX_TEXT_PREVIEW_BYTES: usize = 512 * 1024;
pub(crate) const HTTP_UPLOAD_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct NodeFsCallPayload {
    op: String,
    #[serde(default)]
    zone: String,
    #[serde(default)]
    workspace_path: Option<String>,
    #[serde(default)]
    tmp_dir: Option<String>,
    #[serde(default)]
    rel_path: String,
    #[serde(default)]
    max_bytes: Option<usize>,
    #[serde(default)]
    upload_url: Option<String>,
    #[serde(default)]
    upload_token: Option<String>,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default)]
    download_token: Option<String>,
    #[serde(default)]
    expected_size: Option<u64>,
}

#[derive(Debug, Serialize)]
struct FsEntryDto {
    name: String,
    rel_path: String,
    is_dir: bool,
    size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    modified_at: Option<String>,
}

fn sanitize_rel_path(raw: &str) -> Result<std::path::PathBuf, String> {
    use std::path::{Component, Path, PathBuf};
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Ok(PathBuf::new());
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => clean.push(part),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("invalid relative path: path traversal ('..') is forbidden".to_string());
            }
        }
    }
    Ok(clean)
}

fn resolve_zone_root_info(
    cfg: &ChatroomPluginConfig,
    req: &NodeFsCallPayload,
) -> Result<(String, String), String> {
    if req.zone == "workspace" {
        let ws = req
            .workspace_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "Current room has no bound workspace_path (Floating mode only has temporary directory zone=tmp)"
                    .to_string()
            })?;
        Ok((ws.to_string(), String::new()))
    } else if let Some(tmp_str) = req
        .tmp_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let prefix = tmp_str.trim_end_matches('/').to_string();
        Ok((tmp_str.to_string(), prefix))
    } else if let Some(ws_str) = req
        .workspace_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let dir = format!("{}/.ragents-tmp", ws_str.trim_end_matches('/'));
        Ok((dir, ".ragents-tmp".to_string()))
    } else {
        let base = if cfg.node_temp_root_dir.trim().is_empty() {
            "/tmp/ragents"
        } else {
            cfg.node_temp_root_dir.trim().trim_end_matches('/')
        };
        let dir = format!("{base}/chatroom-tmp");
        Ok((dir.clone(), dir))
    }
}

pub(crate) fn handle_node_fs_call(cfg: &ChatroomPluginConfig, raw_payload: Value) -> Value {
    use std::io::Read;
    use std::path::{Path, PathBuf};

    let req: NodeFsCallPayload = match serde_json::from_value(raw_payload) {
        Ok(r) => r,
        Err(e) => {
            return json!({
                "ok": false,
                "error": format!("invalid node_fs payload: {e}"),
            });
        }
    };

    let (root_dir_str, agent_prefix) = match resolve_zone_root_info(cfg, &req) {
        Ok(v) => v,
        Err(err) => {
            return json!({
                "ok": false,
                "error": err,
            });
        }
    };

    let clean_rel = match sanitize_rel_path(&req.rel_path) {
        Ok(p) => p,
        Err(err) => {
            return json!({
                "ok": false,
                "error": err,
                "root_dir": root_dir_str,
            });
        }
    };

    let clean_rel_str = clean_rel.to_string_lossy().replace('\\', "/");
    let agent_path = if agent_prefix.is_empty() {
        if clean_rel_str.is_empty() {
            ".".to_string()
        } else {
            clean_rel_str.clone()
        }
    } else if clean_rel_str.is_empty() {
        agent_prefix.clone()
    } else {
        format!("{agent_prefix}/{clean_rel_str}")
    };

    // Since `ragents-daemon` sets `primary_root` to `root_dir_str`, "." in WASI is `root_dir_str`.
    let target_path = if clean_rel.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        Path::new(".").join(&clean_rel)
    };

    if req.zone != "workspace" {
        let _ = std::fs::create_dir_all(".");
    }

    match req.op.as_str() {
        "list_dir" => {
            if !target_path.exists() {
                if req.zone != "workspace" && clean_rel.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(&target_path);
                } else {
                    return json!({
                        "ok": false,
                        "error": format!("directory does not exist: {}", clean_rel_str),
                        "root_dir": root_dir_str,
                        "resolved_rel_path": clean_rel_str,
                        "agent_path": agent_path,
                    });
                }
            }
            if !target_path.is_dir() {
                return json!({
                    "ok": false,
                    "error": format!("not a directory: {}", clean_rel_str),
                    "root_dir": root_dir_str,
                    "resolved_rel_path": clean_rel_str,
                    "agent_path": agent_path,
                });
            }

            let read_dir = match std::fs::read_dir(&target_path) {
                Ok(rd) => rd,
                Err(e) => {
                    return json!({
                        "ok": false,
                        "error": format!("failed to read directory: {e}"),
                        "root_dir": root_dir_str,
                        "resolved_rel_path": clean_rel_str,
                        "agent_path": agent_path,
                    });
                }
            };

            let mut entries = Vec::new();
            for item in read_dir.flatten() {
                let name = item.file_name().to_string_lossy().to_string();
                if name == "." || name == ".." {
                    continue;
                }
                let Ok(meta) = item.metadata() else {
                    continue;
                };
                let is_dir = meta.is_dir();
                let size = if is_dir { 0 } else { meta.len() };
                let entry_rel = if clean_rel_str.is_empty() {
                    name.clone()
                } else {
                    format!("{clean_rel_str}/{name}")
                };
                entries.push(FsEntryDto {
                    name,
                    rel_path: entry_rel,
                    is_dir,
                    size,
                    modified_at: None,
                });
            }

            entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            });

            json!({
                "ok": true,
                "root_dir": root_dir_str,
                "resolved_rel_path": clean_rel_str,
                "agent_path": agent_path,
                "entries": entries,
            })
        }
        "stat_file" => {
            if !target_path.exists() || !target_path.is_file() {
                return json!({
                    "ok": false,
                    "error": format!("file not found: {}", clean_rel_str),
                    "root_dir": root_dir_str,
                    "resolved_rel_path": clean_rel_str,
                    "agent_path": agent_path,
                });
            }
            let meta = match std::fs::metadata(&target_path) {
                Ok(m) => m,
                Err(e) => {
                    return json!({
                        "ok": false,
                        "error": format!("failed to stat file: {e}"),
                        "root_dir": root_dir_str,
                        "resolved_rel_path": clean_rel_str,
                        "agent_path": agent_path,
                    });
                }
            };
            let total_size = meta.len();
            let mut head = [0u8; 64];
            let head_n = std::fs::File::open(&target_path)
                .and_then(|mut f| f.read(&mut head))
                .unwrap_or(0);
            let mime_type = detect_mime_type(&clean_rel, &head[..head_n]);
            json!({
                "ok": true,
                "root_dir": root_dir_str,
                "resolved_rel_path": clean_rel_str,
                "agent_path": agent_path,
                "size": total_size,
                "mime_type": mime_type,
            })
        }
        "read_file" => {
            if !target_path.exists() || !target_path.is_file() {
                return json!({
                    "ok": false,
                    "error": format!("file not found: {}", clean_rel_str),
                    "root_dir": root_dir_str,
                    "resolved_rel_path": clean_rel_str,
                    "agent_path": agent_path,
                });
            }
            let meta = match std::fs::metadata(&target_path) {
                Ok(m) => m,
                Err(e) => {
                    return json!({
                        "ok": false,
                        "error": format!("failed to stat file: {e}"),
                        "root_dir": root_dir_str,
                        "resolved_rel_path": clean_rel_str,
                        "agent_path": agent_path,
                    });
                }
            };
            let total_size = meta.len();
            let limit = req
                .max_bytes
                .unwrap_or(MAX_TEXT_PREVIEW_BYTES)
                .min(MAX_TEXT_PREVIEW_BYTES);
            let file = match std::fs::File::open(&target_path) {
                Ok(f) => f,
                Err(e) => {
                    return json!({
                        "ok": false,
                        "error": format!("failed to open file: {e}"),
                        "root_dir": root_dir_str,
                        "resolved_rel_path": clean_rel_str,
                        "agent_path": agent_path,
                    });
                }
            };
            let mut buf = Vec::new();
            if let Err(e) = file.take(limit as u64).read_to_end(&mut buf) {
                return json!({
                    "ok": false,
                    "error": format!("failed to read file: {e}"),
                    "root_dir": root_dir_str,
                    "resolved_rel_path": clean_rel_str,
                    "agent_path": agent_path,
                });
            }
            let truncated = (buf.len() as u64) < total_size;
            let mime_type = detect_mime_type(&clean_rel, &buf);
            let is_text = is_likely_utf8_text(&buf);
            let text_preview = if is_text {
                Some(String::from_utf8_lossy(&buf).into_owned())
            } else {
                None
            };
            json!({
                "ok": true,
                "root_dir": root_dir_str,
                "resolved_rel_path": clean_rel_str,
                "agent_path": agent_path,
                "size": total_size,
                "mime_type": mime_type,
                "is_text": is_text,
                "text_preview": text_preview,
                "truncated": truncated,
            })
        }
        "upload_to_http" => {
            let Some(upload_url) = req.upload_url.as_deref().filter(|s| !s.is_empty()) else {
                return json!({ "ok": false, "error": "missing upload_url" });
            };
            if !target_path.exists() || !target_path.is_file() {
                return json!({
                    "ok": false,
                    "error": format!("file not found: {}", clean_rel_str),
                });
            }
            let total_size = match std::fs::metadata(&target_path) {
                Ok(m) => m.len(),
                Err(e) => return json!({ "ok": false, "error": e.to_string() }),
            };
            let tok = req.upload_token.as_deref().unwrap_or("");

            if total_size <= HTTP_UPLOAD_CHUNK_BYTES {
                let mut ok = false;
                let mut last_err = String::new();
                for _ in 0..3 {
                    match wasi_put_file_range(&target_path, 0, total_size, upload_url, tok) {
                        Ok(()) => {
                            ok = true;
                            break;
                        }
                        Err(e) => last_err = e,
                    }
                }
                if !ok {
                    let _ = wasi_post_empty(
                        &format!("{upload_url}?failed=1"),
                        "x-upload-token",
                        tok,
                        b"",
                    );
                    return json!({ "ok": false, "error": last_err });
                }
            } else {
                let mut offset = 0u64;
                while offset < total_size {
                    let len = (total_size - offset).min(HTTP_UPLOAD_CHUNK_BYTES);
                    let chunk_url = format!("{upload_url}?offset={offset}");
                    let mut chunk_ok = false;
                    let mut last_err = String::new();
                    for _ in 0..3 {
                        match wasi_put_file_range(&target_path, offset, len, &chunk_url, tok) {
                            Ok(()) => {
                                chunk_ok = true;
                                break;
                            }
                            Err(e) => last_err = e,
                        }
                    }
                    if !chunk_ok {
                        let _ = wasi_post_empty(
                            &format!("{upload_url}?failed=1"),
                            "x-upload-token",
                            tok,
                            b"",
                        );
                        return json!({ "ok": false, "error": last_err });
                    }
                    offset += len;
                }
                if let Err(e) = wasi_post_empty(
                    &format!("{upload_url}?complete=1"),
                    "x-upload-token",
                    tok,
                    b"",
                ) {
                    return json!({ "ok": false, "error": e });
                }
            }

            json!({
                "ok": true,
                "size": total_size,
                "resolved_rel_path": clean_rel_str,
                "agent_path": agent_path,
            })
        }
        "download_from_http" => {
            if req.zone == "workspace" {
                return json!({
                    "ok": false,
                    "error": "download_from_http is only permitted in zone=tmp",
                });
            }
            let Some(download_url) = req.download_url.as_deref().filter(|s| !s.is_empty()) else {
                return json!({ "ok": false, "error": "missing download_url" });
            };
            let tok = req.download_token.as_deref().unwrap_or("");
            if let Some(parent) = target_path.parent() {
                if !parent.as_os_str().is_empty() {
                    if let Err(e) = std::fs::create_dir_all(parent) {
                        return json!({ "ok": false, "error": format!("failed to create parent dir: {e}") });
                    }
                }
            }

            let part_path = PathBuf::from(format!("{}.part", target_path.to_string_lossy()));
            let mut success = false;
            let mut last_err = String::new();

            for _ in 0..3 {
                match wasi_download_to_file(download_url, tok, &part_path, req.expected_size) {
                    Ok(()) => {
                        if let Err(e) = std::fs::rename(&part_path, &target_path) {
                            last_err = format!("rename failed: {e}");
                            let _ = std::fs::remove_file(&part_path);
                            break;
                        }
                        success = true;
                        break;
                    }
                    Err(e) => {
                        last_err = e;
                        let _ = std::fs::remove_file(&part_path);
                    }
                }
            }

            if success {
                let _ = wasi_post_empty(
                    &format!("{download_url}?complete=1"),
                    "x-distribute-token",
                    tok,
                    b"",
                );
                json!({
                    "ok": true,
                    "resolved_rel_path": clean_rel_str,
                    "agent_path": agent_path,
                    "size": req.expected_size,
                })
            } else {
                let _ = std::fs::remove_file(&part_path);
                let _ = wasi_post_empty(
                    &format!("{download_url}?failed=1"),
                    "x-distribute-token",
                    tok,
                    last_err.as_bytes(),
                );
                json!({
                    "ok": false,
                    "error": last_err,
                })
            }
        }
        other => json!({
            "ok": false,
            "error": format!("unknown node_fs op: {other}"),
        }),
    }
}
