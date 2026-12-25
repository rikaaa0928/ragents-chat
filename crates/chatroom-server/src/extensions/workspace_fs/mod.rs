mod distribute;
mod http;

use super::{ChatPrincipal, UiContribution};
use crate::coordinator::RoomCoordinator;
use axum::body::Bytes;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Utc;
use futures::StreamExt;
use ragents_protocol::{NodeExtensionCallRequest, NodeId, NodePhase, SchedulingMode};
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Notify;
use uuid::Uuid;

pub(super) const WORKSPACE_FS_UI_JS: &str = include_str!("../workspace_fs_ui.js");
pub(super) const STAGE_TTL_SECS: i64 = 2 * 3600;
pub(super) const DIRECT_READ_THRESHOLD_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StagePhase {
    Uploading,
    Ready,
    Failed,
}

pub struct StagedFileEntry {
    pub stage_id: String,
    pub cache_key: String,
    pub node_id: String,
    pub zone_str: String,
    pub rel_path: String,
    pub mime_type: Mutex<String>,
    pub total_bytes: AtomicU64,
    pub uploaded_bytes: AtomicU64,
    pub phase: Mutex<StagePhase>,
    pub error: Mutex<Option<String>>,
    pub upload_token: String,
    pub part_path: PathBuf,
    pub bin_path: PathBuf,
    pub expires_at_unix: AtomicU64,
    pub notify: Notify,
}

#[derive(Debug, Clone, Serialize)]
pub struct StagedFileStatusDto {
    pub ok: bool,
    pub stage_id: String,
    pub rel_path: String,
    pub phase: StagePhase,
    pub uploaded_bytes: u64,
    pub total_bytes: u64,
    pub expires_in_secs: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl StagedFileEntry {
    fn to_dto(&self, now_unix: i64) -> StagedFileStatusDto {
        let phase = self.phase.lock().unwrap().clone();
        let error = self.error.lock().unwrap().clone();
        let expires_at = self.expires_at_unix.load(Ordering::Relaxed) as i64;
        StagedFileStatusDto {
            ok: phase != StagePhase::Failed,
            stage_id: self.stage_id.clone(),
            rel_path: self.rel_path.clone(),
            phase,
            uploaded_bytes: self.uploaded_bytes.load(Ordering::Relaxed),
            total_bytes: self.total_bytes.load(Ordering::Relaxed),
            expires_in_secs: (expires_at - now_unix).max(0),
            error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DistributePhase {
    Distributing,
    Completed,
    Failed,
}

pub struct DistributingFileEntry {
    pub dist_id: String,
    pub room_id: String,
    pub node_id: NodeId,
    pub workspace_path: Option<String>,
    pub room_tmp_dir: String,
    pub rel_path: String,
    pub filename: String,
    pub agent_path: String,
    pub mime_type: String,
    pub total_bytes: u64,
    pub distributed_bytes: AtomicU64,
    pub phase: Mutex<DistributePhase>,
    pub error: Mutex<Option<String>>,
    pub distribute_token: String,
    pub staged_path: PathBuf,
    pub completed_at_unix: AtomicU64,
    pub expires_at_unix: AtomicU64,
    pub notify: Notify,
}

#[derive(Debug, Clone, Serialize)]
pub struct DistributingFileDto {
    pub dist_id: String,
    pub room_id: String,
    pub node_id: String,
    pub rel_path: String,
    pub filename: String,
    pub agent_path: String,
    pub mime_type: String,
    pub phase: DistributePhase,
    pub distributed_bytes: u64,
    pub total_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl DistributingFileEntry {
    fn to_dto(&self) -> DistributingFileDto {
        let phase = self.phase.lock().unwrap().clone();
        let error = self.error.lock().unwrap().clone();
        DistributingFileDto {
            dist_id: self.dist_id.clone(),
            room_id: self.room_id.clone(),
            node_id: self.node_id.as_str().to_string(),
            rel_path: self.rel_path.clone(),
            filename: self.filename.clone(),
            agent_path: self.agent_path.clone(),
            mime_type: self.mime_type.clone(),
            phase,
            distributed_bytes: self.distributed_bytes.load(Ordering::Relaxed),
            total_bytes: self.total_bytes,
            error,
        }
    }
}

pub(super) fn infer_mime_type_from_name(name: &str) -> String {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "txt" | "md" | "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "toml" | "yaml" | "yml"
        | "sh" | "css" | "html" | "log" | "csv" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
    .to_string()
}

pub struct WorkspaceFsExtension {
    pub(super) coordinator: RoomCoordinator,
    stage_dir: PathBuf,
    pub(super) staged_by_id: Arc<Mutex<HashMap<String, Arc<StagedFileEntry>>>>,
    pub(super) staged_by_key: Arc<Mutex<HashMap<String, Arc<StagedFileEntry>>>>,
    pub(super) distributing_by_id: Arc<Mutex<HashMap<String, Arc<DistributingFileEntry>>>>,
}

impl WorkspaceFsExtension {
    pub fn new(coordinator: RoomCoordinator) -> Self {
        let stage_dir = std::env::temp_dir().join("ragents-chat-fs-stage");
        let _ = std::fs::create_dir_all(&stage_dir);
        let staged_by_id: Arc<Mutex<HashMap<String, Arc<StagedFileEntry>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let staged_by_key: Arc<Mutex<HashMap<String, Arc<StagedFileEntry>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let distributing_by_id: Arc<Mutex<HashMap<String, Arc<DistributingFileEntry>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let by_id_bg = staged_by_id.clone();
        let by_key_bg = staged_by_key.clone();
        let dist_bg = distributing_by_id.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
                loop {
                    interval.tick().await;
                    Self::purge_expired_maps(&by_id_bg, &by_key_bg, &dist_bg);
                }
            });
        }

        Self {
            coordinator,
            stage_dir,
            staged_by_id,
            staged_by_key,
            distributing_by_id,
        }
    }

    fn purge_expired_maps(
        by_id: &Mutex<HashMap<String, Arc<StagedFileEntry>>>,
        by_key: &Mutex<HashMap<String, Arc<StagedFileEntry>>>,
        dist_by_id: &Mutex<HashMap<String, Arc<DistributingFileEntry>>>,
    ) {
        let now = Utc::now().timestamp() as u64;
        let mut expired = Vec::new();
        {
            let mut map = by_id.lock().unwrap();
            map.retain(|_, entry| {
                let exp = entry.expires_at_unix.load(Ordering::Relaxed);
                if exp <= now {
                    expired.push(entry.clone());
                    false
                } else {
                    true
                }
            });
        }
        if !expired.is_empty() {
            let mut kmap = by_key.lock().unwrap();
            for entry in expired {
                if let Some(curr) = kmap.get(&entry.cache_key) {
                    if curr.stage_id == entry.stage_id {
                        kmap.remove(&entry.cache_key);
                    }
                }
                let _ = std::fs::remove_file(&entry.part_path);
                let _ = std::fs::remove_file(&entry.bin_path);
            }
        }
        {
            let mut dmap = dist_by_id.lock().unwrap();
            dmap.retain(|_, entry| {
                let exp = entry.expires_at_unix.load(Ordering::Relaxed);
                if exp <= now {
                    return false;
                }
                let comp = entry.completed_at_unix.load(Ordering::Relaxed);
                if comp > 0 && now.saturating_sub(comp) > 15 {
                    return false;
                }
                true
            });
        }
    }

    pub(super) fn purge_expired(&self) {
        Self::purge_expired_maps(
            &self.staged_by_id,
            &self.staged_by_key,
            &self.distributing_by_id,
        );
    }

    pub(super) fn make_cache_key(
        node_id: &NodeId,
        zone_str: &str,
        rel_path: &str,
    ) -> (String, String) {
        let clean = rel_path.trim().trim_start_matches('/');
        let key = format!("{}|{}|{}", node_id.as_str(), zone_str, clean);
        (key, zone_str.to_string())
    }

    pub(super) async fn call_node_fs_extension(
        &self,
        node_id: &NodeId,
        zone_str: &str,
        workspace_path: Option<String>,
        tmp_dir: Option<String>,
        mut payload: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let primary_root = if zone_str == "workspace" {
            workspace_path.clone()
        } else {
            tmp_dir.clone().or_else(|| workspace_path.clone())
        };
        let mut preopen_dirs = Vec::new();
        if let Some(ref p) = primary_root {
            preopen_dirs.push(p.clone());
        }
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("zone".to_string(), json!(zone_str));
            obj.insert("workspace_path".to_string(), json!(workspace_path));
            obj.insert("tmp_dir".to_string(), json!(tmp_dir));
        }
        let resp = self
            .coordinator
            .ragents_client
            .node_extension_call(
                node_id,
                &NodeExtensionCallRequest {
                    extension: "chatroom:chatroom".to_string(),
                    config: json!({
                        "primary_root": primary_root,
                        "preopen_dirs": preopen_dirs,
                        "create_preopen_dirs": zone_str != "workspace",
                    }),
                    payload,
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        if !resp.ok {
            return Err(resp
                .error
                .unwrap_or_else(|| "node extension call failed".to_string()));
        }
        Ok(resp.output)
    }

    pub(super) fn find_valid_staged(
        &self,
        node_id: &NodeId,
        zone_str: &str,
        rel_path: &str,
    ) -> Option<Arc<StagedFileEntry>> {
        self.purge_expired();
        let (key, _) = Self::make_cache_key(node_id, zone_str, rel_path);
        let entry = self.staged_by_key.lock().unwrap().get(&key).cloned()?;
        let phase = entry.phase.lock().unwrap().clone();
        match phase {
            StagePhase::Ready => {
                if entry.bin_path.is_file() {
                    Some(entry)
                } else {
                    None
                }
            }
            StagePhase::Uploading => Some(entry),
            StagePhase::Failed => None,
        }
    }

    pub(super) async fn start_or_get_stage(
        &self,
        node_id: &NodeId,
        zone_str: &str,
        workspace_path: Option<String>,
        tmp_dir_for_zone: Option<String>,
        rel_path: &str,
    ) -> Result<Arc<StagedFileEntry>, (StatusCode, String)> {
        if let Some(existing) = self.find_valid_staged(node_id, zone_str, rel_path) {
            return Ok(existing);
        }

        let clean_rel = rel_path.trim().trim_start_matches('/').to_string();
        let stat_out = self
            .call_node_fs_extension(
                node_id,
                zone_str,
                workspace_path.clone(),
                tmp_dir_for_zone.clone(),
                json!({
                    "op": "stat_file",
                    "rel_path": clean_rel,
                }),
            )
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;

        if !stat_out
            .get("ok")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            let err = stat_out
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("file not found")
                .to_string();
            return Err((StatusCode::NOT_FOUND, err));
        }

        let total_size = stat_out.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
        let mime_type = stat_out
            .get("mime_type")
            .and_then(|v| v.as_str())
            .unwrap_or("application/octet-stream")
            .to_string();

        let (cache_key, zone_label) = Self::make_cache_key(node_id, zone_str, &clean_rel);
        let stage_id = format!("stg_{}", Uuid::now_v7().simple());
        let upload_token = format!(
            "stgtok_{}{}",
            Uuid::now_v7().simple(),
            Uuid::new_v4().simple()
        );
        let part_path = self.stage_dir.join(format!("{stage_id}.part"));
        let bin_path = self.stage_dir.join(format!("{stage_id}.bin"));
        let expires_at = (Utc::now().timestamp() + STAGE_TTL_SECS) as u64;

        let upload_url = format!(
            "{}/api/v1/ext/workspace_fs/internal-stage/{stage_id}",
            self.coordinator.callback_base_url.trim_end_matches('/')
        );

        let entry = Arc::new(StagedFileEntry {
            stage_id: stage_id.clone(),
            cache_key: cache_key.clone(),
            node_id: node_id.as_str().to_string(),
            zone_str: zone_label.clone(),
            rel_path: clean_rel.clone(),
            mime_type: Mutex::new(mime_type),
            total_bytes: AtomicU64::new(total_size),
            uploaded_bytes: AtomicU64::new(0),
            phase: Mutex::new(StagePhase::Uploading),
            error: Mutex::new(None),
            upload_token: upload_token.clone(),
            part_path,
            bin_path,
            expires_at_unix: AtomicU64::new(expires_at),
            notify: Notify::new(),
        });

        {
            self.staged_by_id
                .lock()
                .unwrap()
                .insert(stage_id.clone(), entry.clone());
            self.staged_by_key
                .lock()
                .unwrap()
                .insert(cache_key.clone(), entry.clone());
        }

        let client = self.coordinator.ragents_client.clone();
        let nid = node_id.clone();
        let entry_bg = entry.clone();
        let primary_root = if zone_label == "workspace" {
            workspace_path.clone()
        } else {
            tmp_dir_for_zone.clone().or_else(|| workspace_path.clone())
        };
        let mut preopen_dirs = Vec::new();
        if let Some(ref p) = primary_root {
            preopen_dirs.push(p.clone());
        }
        tokio::spawn(async move {
            let res = client
                .node_extension_call(
                    &nid,
                    &NodeExtensionCallRequest {
                        extension: "chatroom:chatroom".to_string(),
                        config: json!({
                            "primary_root": primary_root,
                            "preopen_dirs": preopen_dirs,
                            "create_preopen_dirs": false,
                        }),
                        payload: json!({
                            "op": "upload_to_http",
                            "zone": zone_label,
                            "workspace_path": workspace_path,
                            "tmp_dir": tmp_dir_for_zone,
                            "rel_path": clean_rel,
                            "upload_url": upload_url,
                            "upload_token": upload_token,
                        }),
                    },
                )
                .await;
            match res {
                Ok(r)
                    if r.ok
                        && r.output
                            .get("ok")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false) => {}
                Ok(r) => {
                    let err = r
                        .error
                        .or_else(|| {
                            r.output
                                .get("error")
                                .and_then(|v| v.as_str())
                                .map(String::from)
                        })
                        .unwrap_or_else(|| "文件从节点上传到服务器失败".to_string());
                    *entry_bg.phase.lock().unwrap() = StagePhase::Failed;
                    *entry_bg.error.lock().unwrap() = Some(err);
                    entry_bg.notify.notify_waiters();
                }
                Err(e) => {
                    *entry_bg.phase.lock().unwrap() = StagePhase::Failed;
                    *entry_bg.error.lock().unwrap() = Some(e.to_string());
                    entry_bg.notify.notify_waiters();
                }
            }
        });

        Ok(entry)
    }

    pub(super) async fn stream_local_file_response(
        file_path: PathBuf,
        mime: String,
        disposition: String,
    ) -> Result<Response, (StatusCode, String)> {
        let meta = tokio::fs::metadata(&file_path)
            .await
            .map_err(|e| (StatusCode::NOT_FOUND, format!("staged file missing: {e}")))?;
        let total_size = meta.len();
        let file = tokio::fs::File::open(&file_path)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        let stream = futures::stream::unfold(file, |mut f| async move {
            let mut buf = vec![0u8; 128 * 1024];
            match f.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => {
                    buf.truncate(n);
                    Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), f))
                }
                Err(e) => Some((Err(e), f)),
            }
        });

        Ok((
            [
                (header::CONTENT_TYPE, mime),
                (header::CONTENT_DISPOSITION, disposition),
                (header::CONTENT_LENGTH, total_size.to_string()),
            ],
            axum::body::Body::from_stream(stream),
        )
            .into_response())
    }

    pub(super) fn list_room_distributing(
        &self,
        room_id: &str,
        include_recent_completed: bool,
    ) -> Vec<DistributingFileDto> {
        self.purge_expired();
        let mut items: Vec<DistributingFileDto> = self
            .distributing_by_id
            .lock()
            .unwrap()
            .values()
            .filter(|e| e.room_id == room_id)
            .map(|e| e.to_dto())
            .filter(|dto| include_recent_completed || dto.phase != DistributePhase::Completed)
            .collect();
        items.sort_by(|a, b| a.dist_id.cmp(&b.dist_id));
        items
    }
}
