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

const WORKSPACE_FS_UI_JS: &str = include_str!("workspace_fs_ui.js");
const STAGE_TTL_SECS: i64 = 2 * 3600;
const DIRECT_READ_THRESHOLD_BYTES: usize = 2 * 1024 * 1024;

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

fn infer_mime_type_from_name(name: &str) -> String {
    let ext = name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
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
    coordinator: RoomCoordinator,
    stage_dir: PathBuf,
    staged_by_id: Arc<Mutex<HashMap<String, Arc<StagedFileEntry>>>>,
    staged_by_key: Arc<Mutex<HashMap<String, Arc<StagedFileEntry>>>>,
    distributing_by_id: Arc<Mutex<HashMap<String, Arc<DistributingFileEntry>>>>,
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

    fn purge_expired(&self) {
        Self::purge_expired_maps(
            &self.staged_by_id,
            &self.staged_by_key,
            &self.distributing_by_id,
        );
    }

    fn make_cache_key(node_id: &NodeId, zone_str: &str, rel_path: &str) -> (String, String) {
        let clean = rel_path.trim().trim_start_matches('/');
        let key = format!("{}|{}|{}", node_id.as_str(), zone_str, clean);
        (key, zone_str.to_string())
    }

    async fn call_node_fs_extension(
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

    fn find_valid_staged(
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

    async fn start_or_get_stage(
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

        if !stat_out.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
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
                Ok(r) if r.ok && r.output.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) => {}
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

    async fn stream_local_file_response(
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

    fn list_room_distributing(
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

    async fn trigger_node_download(&self, entry: &Arc<DistributingFileEntry>) -> Result<(), String> {
        let download_url = format!(
            "{}/api/v1/ext/workspace_fs/internal-distribute/{}",
            self.coordinator.callback_base_url.trim_end_matches('/'),
            entry.dist_id
        );
        entry.distributed_bytes.store(0, Ordering::Relaxed);
        *entry.phase.lock().unwrap() = DistributePhase::Distributing;
        *entry.error.lock().unwrap() = None;

        let client = self.coordinator.ragents_client.clone();
        let entry_bg = entry.clone();
        tokio::spawn(async move {
            let primary_root = entry_bg.room_tmp_dir.clone();
            let res = client
                .node_extension_call(
                    &entry_bg.node_id,
                    &NodeExtensionCallRequest {
                        extension: "chatroom:chatroom".to_string(),
                        config: json!({
                            "primary_root": primary_root,
                            "preopen_dirs": [primary_root],
                            "create_preopen_dirs": true,
                        }),
                        payload: json!({
                            "op": "download_from_http",
                            "zone": "tmp",
                            "workspace_path": entry_bg.workspace_path,
                            "tmp_dir": entry_bg.room_tmp_dir,
                            "rel_path": entry_bg.rel_path,
                            "download_url": download_url,
                            "download_token": entry_bg.distribute_token,
                            "expected_size": entry_bg.total_bytes,
                        }),
                    },
                )
                .await;
            match res {
                Ok(r) if r.ok && r.output.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) => {
                    entry_bg
                        .distributed_bytes
                        .store(entry_bg.total_bytes, Ordering::Relaxed);
                    entry_bg
                        .completed_at_unix
                        .store(Utc::now().timestamp() as u64, Ordering::Relaxed);
                    *entry_bg.phase.lock().unwrap() = DistributePhase::Completed;
                    *entry_bg.error.lock().unwrap() = None;
                    entry_bg.notify.notify_waiters();
                }
                Ok(r) => {
                    let err = r
                        .error
                        .or_else(|| {
                            r.output
                                .get("error")
                                .and_then(|v| v.as_str())
                                .map(String::from)
                        })
                        .unwrap_or_else(|| "节点拉取分发文件失败".to_string());
                    *entry_bg.phase.lock().unwrap() = DistributePhase::Failed;
                    *entry_bg.error.lock().unwrap() = Some(err);
                    entry_bg.notify.notify_waiters();
                }
                Err(e) => {
                    *entry_bg.phase.lock().unwrap() = DistributePhase::Failed;
                    *entry_bg.error.lock().unwrap() = Some(e.to_string());
                    entry_bg.notify.notify_waiters();
                }
            }
        });

        Ok(())
    }

    async fn finalize_server_staged_upload(
        &self,
        room_id: &str,
        node_id: &NodeId,
        workspace_path: Option<String>,
        room_tmp_dir: String,
        raw_filename: &str,
        raw_sub_dir: Option<&str>,
        dedupe: bool,
        stage_id: String,
        bin_path: PathBuf,
        part_path: PathBuf,
        total_bytes: u64,
    ) -> Result<Response, (StatusCode, String)> {
        let clean_name: String = raw_filename
            .trim()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("upload.bin")
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let clean_name = if clean_name.is_empty() || clean_name == "." || clean_name == ".." {
            "upload.bin".to_string()
        } else {
            clean_name
        };

        let final_name = if dedupe {
            let short_id = &Uuid::now_v7().simple().to_string()[24..];
            if let Some((stem, ext)) = clean_name.rsplit_once('.') {
                format!("{stem}_{short_id}.{ext}")
            } else {
                format!("{clean_name}_{short_id}")
            }
        } else {
            clean_name
        };

        let sub_dir = raw_sub_dir
            .map(|s| s.trim().trim_matches('/'))
            .filter(|s| !s.is_empty())
            .unwrap_or("uploads");
        let target_rel_path = format!("{sub_dir}/{final_name}");
        let agent_path = format!("{}/{target_rel_path}", room_tmp_dir.trim_end_matches('/'));
        let mime = infer_mime_type_from_name(&final_name);
        let is_image = mime.starts_with("image/");
        let expires_at = (Utc::now().timestamp() + STAGE_TTL_SECS) as u64;

        // 1. Register in staged_by_id & staged_by_key as Ready immediately so /raw serves from local disk
        let (cache_key, zone_str) = Self::make_cache_key(node_id, "tmp", &target_rel_path);
        let staged_entry = Arc::new(StagedFileEntry {
            stage_id: stage_id.clone(),
            cache_key: cache_key.clone(),
            node_id: node_id.as_str().to_string(),
            zone_str,
            rel_path: target_rel_path.clone(),
            mime_type: Mutex::new(mime.clone()),
            total_bytes: AtomicU64::new(total_bytes),
            uploaded_bytes: AtomicU64::new(total_bytes),
            phase: Mutex::new(StagePhase::Ready),
            error: Mutex::new(None),
            upload_token: String::new(),
            part_path,
            bin_path: bin_path.clone(),
            expires_at_unix: AtomicU64::new(expires_at),
            notify: Notify::new(),
        });
        {
            self.staged_by_id
                .lock()
                .unwrap()
                .insert(stage_id, staged_entry.clone());
            self.staged_by_key
                .lock()
                .unwrap()
                .insert(cache_key, staged_entry);
        }

        // 2. Register in distributing_by_id and trigger background distribution to the node
        let dist_id = format!("dst_{}", Uuid::now_v7().simple());
        let distribute_token = format!(
            "dsttok_{}{}",
            Uuid::now_v7().simple(),
            Uuid::new_v4().simple()
        );
        let dist_entry = Arc::new(DistributingFileEntry {
            dist_id: dist_id.clone(),
            room_id: room_id.to_string(),
            node_id: node_id.clone(),
            workspace_path,
            room_tmp_dir,
            rel_path: target_rel_path.clone(),
            filename: final_name.clone(),
            agent_path: agent_path.clone(),
            mime_type: mime.clone(),
            total_bytes,
            distributed_bytes: AtomicU64::new(0),
            phase: Mutex::new(DistributePhase::Distributing),
            error: Mutex::new(None),
            distribute_token,
            staged_path: bin_path,
            completed_at_unix: AtomicU64::new(0),
            expires_at_unix: AtomicU64::new(expires_at),
            notify: Notify::new(),
        });
        {
            self.distributing_by_id
                .lock()
                .unwrap()
                .insert(dist_id.clone(), dist_entry.clone());
        }

        if let Err(err) = self.trigger_node_download(&dist_entry).await {
            *dist_entry.phase.lock().unwrap() = DistributePhase::Failed;
            *dist_entry.error.lock().unwrap() = Some(err);
        } else if total_bytes <= DIRECT_READ_THRESHOLD_BYTES as u64 {
            // For small files (<= 2MB, e.g. composer image pastes), wait up to 2.5s so they land on node before send
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(2500),
                dist_entry.notify.notified(),
            )
            .await;
        }

        let dto = dist_entry.to_dto();
        let raw_url = format!(
            "/api/v1/ext/workspace_fs/rooms/{room_id}/raw?zone=tmp&path={}",
            target_rel_path
        );

        Ok(Json(json!({
            "ok": true,
            "dist_id": dist_id,
            "distribute_phase": dto.phase,
            "distributed_bytes": dto.distributed_bytes,
            "filename": final_name,
            "rel_path": target_rel_path,
            "agent_path": agent_path,
            "raw_url": raw_url,
            "size": total_bytes,
            "mime_type": mime,
            "is_image": is_image,
        }))
        .into_response())
    }

    pub fn ui_contributions(&self) -> Vec<UiContribution> {
        vec![
            UiContribution {
                plugin_id: "workspace_fs".to_string(),
                id: "workspace_fs.panel".to_string(),
                slot: "room.right_column".to_string(),
                title: "文件".to_string(),
                icon: "FolderOpen".to_string(),
                require_admin: false,
                entry_url: "/api/v1/ext/workspace_fs/ui.js".to_string(),
            },
            UiContribution {
                plugin_id: "workspace_fs".to_string(),
                id: "workspace_fs.composer_image".to_string(),
                slot: "composer.toolbar".to_string(),
                title: "图片/文件".to_string(),
                icon: "ImagePlus".to_string(),
                require_admin: false,
                entry_url: "/api/v1/ext/workspace_fs/ui.js".to_string(),
            },
        ]
    }

    async fn resolve_room_node_and_workspace(
        &self,
        room_id: &str,
        principal: &ChatPrincipal,
    ) -> Result<(NodeId, Option<String>), (StatusCode, String)> {
        let room = self
            .coordinator
            .store
            .get_room(room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("房间 {room_id} 不存在")))?;

        let agents = self
            .coordinator
            .store
            .list_room_agents(room_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        if !principal.can_access_room(&room, &agents) {
            return Err((
                StatusCode::FORBIDDEN,
                "当前用户无权访问该聊天室绑定的节点或工作区目录".to_string(),
            ));
        }

        let active_here: Vec<&crate::types::RoomAgent> = agents
            .iter()
            .filter(|a| a.active_room_id.as_deref() == Some(room_id))
            .collect();

        let pinned_pair = active_here.iter().find_map(|a| match &a.scheduling {
            SchedulingMode::Pinned {
                node_id,
                workspace_path,
            } => Some((
                node_id.clone(),
                workspace_path.to_str().map(|s| s.to_string()),
            )),
            _ => None,
        });

        let eff_ws = room
            .workspace_path
            .clone()
            .or_else(|| pinned_pair.as_ref().and_then(|(_, w)| w.clone()));

        if let Some(nid_str) = room
            .node_id
            .clone()
            .or_else(|| pinned_pair.map(|(n, _)| n.to_string()))
        {
            return Ok((NodeId::new(nid_str), eff_ws));
        }

        // Floating room: check if an agent active in this room already has a bound node,
        // otherwise pick the first Ready node in the cluster and solidify the binding.
        if let Some(first_ag) = active_here.first() {
            if let Ok(Some(sess)) = self
                .coordinator
                .ragents_client
                .get_session(&first_ag.active_session_id)
                .await
            {
                if let Some(bound_nid) = sess.status.bound_node_id {
                    let _ = self
                        .coordinator
                        .sync_floating_room_node(room_id, bound_nid.as_str(), None)
                        .await;
                    return Ok((bound_nid, eff_ws));
                }
            }
        }

        let nodes = self
            .coordinator
            .ragents_client
            .list_nodes()
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
        let chosen = nodes
            .into_iter()
            .find(|n| {
                n.status.phase == NodePhase::Ready
                    && principal.can_access_node(Some(n.metadata.id.as_str()))
            })
            .ok_or_else(|| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "当前无在线且有权限访问的节点".to_string(),
                )
            })?;

        let chosen_nid = NodeId::new(chosen.metadata.id);
        let _ = self
            .coordinator
            .sync_floating_room_node(room_id, chosen_nid.as_str(), None)
            .await;

        Ok((chosen_nid, eff_ws))
    }

    pub async fn handle_http(
        &self,
        method: Method,
        subpath: &str,
        query: &HashMap<String, String>,
        headers: &HeaderMap,
        principal: Option<&ChatPrincipal>,
        body: axum::body::Body,
    ) -> Result<Response, (StatusCode, String)> {
        let path = subpath.trim_start_matches('/');
        if method == Method::GET && path == "ui.js" {
            return Ok((
                [(
                    header::CONTENT_TYPE,
                    "application/javascript; charset=utf-8",
                )],
                WORKSPACE_FS_UI_JS,
            )
                .into_response());
        }

        // Internal Node -> Server raw binary stage upload endpoint: PUT/POST /internal-stage/{stage_id}
        if let Some(stage_id) = path.strip_prefix("internal-stage/") {
            let entry = self
                .staged_by_id
                .lock()
                .unwrap()
                .get(stage_id)
                .cloned()
                .ok_or_else(|| (StatusCode::NOT_FOUND, "stage_id not found".to_string()))?;

            let provided_tok = headers
                .get("x-upload-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if provided_tok != entry.upload_token {
                return Err((StatusCode::FORBIDDEN, "invalid upload token".to_string()));
            }

            if method == Method::POST {
                if query.get("failed").map(|s| s == "1").unwrap_or(false) {
                    *entry.phase.lock().unwrap() = StagePhase::Failed;
                    *entry.error.lock().unwrap() =
                        Some("节点分块上传文件到服务器缓存失败".to_string());
                    entry.notify.notify_waiters();
                    let _ = tokio::fs::remove_file(&entry.part_path).await;
                    return Ok(Json(json!({ "ok": false, "stage_id": stage_id })).into_response());
                }
                if query.get("complete").map(|s| s == "1").unwrap_or(false) {
                    if let Err(e) = tokio::fs::rename(&entry.part_path, &entry.bin_path).await {
                        *entry.phase.lock().unwrap() = StagePhase::Failed;
                        *entry.error.lock().unwrap() = Some(e.to_string());
                        entry.notify.notify_waiters();
                        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                    }
                    let new_exp = (Utc::now().timestamp() + STAGE_TTL_SECS) as u64;
                    entry.expires_at_unix.store(new_exp, Ordering::Relaxed);
                    *entry.phase.lock().unwrap() = StagePhase::Ready;
                    entry.notify.notify_waiters();
                    return Ok(Json(json!({ "ok": true, "stage_id": stage_id })).into_response());
                }
            }

            if method == Method::PUT {
                let offset_opt = query.get("offset").and_then(|s| s.parse::<u64>().ok());
                let mut file = match tokio::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .open(&entry.part_path)
                    .await
                {
                    Ok(f) => f,
                    Err(e) => {
                        *entry.phase.lock().unwrap() = StagePhase::Failed;
                        *entry.error.lock().unwrap() = Some(e.to_string());
                        entry.notify.notify_waiters();
                        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                    }
                };

                if let Some(off) = offset_opt {
                    if let Err(e) = file.seek(std::io::SeekFrom::Start(off)).await {
                        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                    }
                }

                let mut stream = body.into_data_stream();
                while let Some(chunk_res) = stream.next().await {
                    match chunk_res {
                        Ok(chunk) => {
                            if let Err(e) = file.write_all(&chunk).await {
                                return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                            }
                            entry
                                .uploaded_bytes
                                .fetch_add(chunk.len() as u64, Ordering::Relaxed);
                        }
                        Err(e) => {
                            return Err((StatusCode::BAD_REQUEST, e.to_string()));
                        }
                    }
                }

                let _ = file.flush().await;
                drop(file);

                // Single-shot PUT (without ?offset=...) finalizes immediately
                if offset_opt.is_none() {
                    if let Err(e) = tokio::fs::rename(&entry.part_path, &entry.bin_path).await {
                        *entry.phase.lock().unwrap() = StagePhase::Failed;
                        *entry.error.lock().unwrap() = Some(e.to_string());
                        entry.notify.notify_waiters();
                        return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                    }
                    let new_exp = (Utc::now().timestamp() + STAGE_TTL_SECS) as u64;
                    entry.expires_at_unix.store(new_exp, Ordering::Relaxed);
                    *entry.phase.lock().unwrap() = StagePhase::Ready;
                    entry.notify.notify_waiters();
                }

                return Ok(Json(json!({ "ok": true, "stage_id": stage_id })).into_response());
            }
        }

        // Internal Server -> Node raw binary distribution endpoint: GET/POST /internal-distribute/{dist_id}
        if let Some(dist_id) = path.strip_prefix("internal-distribute/") {
            let entry = self
                .distributing_by_id
                .lock()
                .unwrap()
                .get(dist_id)
                .cloned()
                .ok_or_else(|| (StatusCode::NOT_FOUND, "dist_id not found".to_string()))?;

            let provided_tok = headers
                .get("x-distribute-token")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if provided_tok != entry.distribute_token {
                return Err((StatusCode::FORBIDDEN, "invalid distribute token".to_string()));
            }

            if method == Method::POST {
                if query.get("failed").map(|s| s == "1").unwrap_or(false) {
                    let bytes = axum::body::to_bytes(body, 64 * 1024)
                        .await
                        .unwrap_or_default();
                    let err_msg = String::from_utf8_lossy(&bytes).trim().to_string();
                    let err_msg = if err_msg.is_empty() {
                        "节点拉取缓存文件失败".to_string()
                    } else {
                        err_msg
                    };
                    *entry.phase.lock().unwrap() = DistributePhase::Failed;
                    *entry.error.lock().unwrap() = Some(err_msg);
                    entry.notify.notify_waiters();
                    return Ok(Json(json!({ "ok": false, "dist_id": dist_id })).into_response());
                }
                if query.get("complete").map(|s| s == "1").unwrap_or(false) {
                    entry
                        .distributed_bytes
                        .store(entry.total_bytes, Ordering::Relaxed);
                    entry
                        .completed_at_unix
                        .store(Utc::now().timestamp() as u64, Ordering::Relaxed);
                    *entry.phase.lock().unwrap() = DistributePhase::Completed;
                    *entry.error.lock().unwrap() = None;
                    entry.notify.notify_waiters();
                    return Ok(Json(json!({ "ok": true, "dist_id": dist_id })).into_response());
                }
            }

            if method == Method::GET {
                let file = tokio::fs::File::open(&entry.staged_path)
                    .await
                    .map_err(|e| (StatusCode::NOT_FOUND, format!("staged file missing: {e}")))?;
                entry.distributed_bytes.store(0, Ordering::Relaxed);
                *entry.phase.lock().unwrap() = DistributePhase::Distributing;
                let entry_for_stream = entry.clone();

                let stream = futures::stream::unfold(
                    (file, entry_for_stream),
                    |(mut f, ent)| async move {
                        let mut buf = vec![0u8; 128 * 1024];
                        match f.read(&mut buf).await {
                            Ok(0) => None,
                            Ok(n) => {
                                buf.truncate(n);
                                ent.distributed_bytes.fetch_add(n as u64, Ordering::Relaxed);
                                Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), (f, ent)))
                            }
                            Err(e) => Some((Err(e), (f, ent))),
                        }
                    },
                );

                return Ok((
                    [
                        (header::CONTENT_TYPE, entry.mime_type.clone()),
                        (header::CONTENT_LENGTH, entry.total_bytes.to_string()),
                    ],
                    axum::body::Body::from_stream(stream),
                )
                    .into_response());
            }
        }

        let Some(p) = principal else {
            return Err((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()));
        };

        let Some(rest) = path.strip_prefix("rooms/") else {
            return Err((
                StatusCode::NOT_FOUND,
                format!("unknown workspace_fs path: /{path}"),
            ));
        };
        let Some((room_id, action)) = rest.split_once('/') else {
            return Err((
                StatusCode::NOT_FOUND,
                format!("invalid workspace_fs room path: /{path}"),
            ));
        };

        let (node_id, workspace_path) = self.resolve_room_node_and_workspace(room_id, p).await?;
        let room_tmp_dir = RoomCoordinator::room_tmp_dir(room_id);
        let zone_str = if workspace_path.is_none() {
            "tmp"
        } else {
            match query.get("zone").map(|s| s.as_str()) {
                Some("tmp") => "tmp",
                _ => "workspace",
            }
        };
        let tmp_dir_for_zone = if zone_str == "tmp" {
            Some(room_tmp_dir.clone())
        } else {
            None
        };
        let rel_path = query.get("path").cloned().unwrap_or_default();

        match (method, action) {
            (Method::GET, "list") => {
                self.purge_expired();
                let mut val = self
                    .call_node_fs_extension(
                        &node_id,
                        zone_str,
                        workspace_path,
                        tmp_dir_for_zone,
                        json!({
                            "op": "list_dir",
                            "rel_path": rel_path,
                        }),
                    )
                    .await
                    .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;

                let now_unix = Utc::now().timestamp();
                let mut staged_files = HashMap::new();
                {
                    let kmap = self.staged_by_key.lock().unwrap();
                    for entry in kmap.values() {
                        if entry.node_id == node_id.as_str() && entry.zone_str == zone_str {
                            let dto = entry.to_dto(now_unix);
                            if dto.phase == StagePhase::Uploading
                                || (dto.phase == StagePhase::Ready && entry.bin_path.is_file())
                            {
                                staged_files.insert(entry.rel_path.clone(), dto);
                            }
                        }
                    }
                }

                let distributing_files = self.list_room_distributing(room_id, false);
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "staged_files".to_string(),
                        serde_json::to_value(staged_files).unwrap_or_else(|_| json!({})),
                    );
                    obj.insert(
                        "distributing_files".to_string(),
                        serde_json::to_value(distributing_files).unwrap_or_else(|_| json!([])),
                    );
                }
                Ok(Json(val).into_response())
            }
            (Method::GET, "distribute-status") => {
                let distributing_files = self.list_room_distributing(room_id, true);
                Ok(Json(json!({
                    "ok": true,
                    "distributing_files": distributing_files,
                }))
                .into_response())
            }
            (Method::POST, "distribute-retry") => {
                let dist_id = query
                    .get("dist_id")
                    .cloned()
                    .unwrap_or_default();
                let entry = self
                    .distributing_by_id
                    .lock()
                    .unwrap()
                    .get(&dist_id)
                    .cloned()
                    .ok_or_else(|| (StatusCode::NOT_FOUND, "分发任务不存在或已过期".to_string()))?;
                self.trigger_node_download(&entry)
                    .await
                    .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
                Ok(Json(entry.to_dto()).into_response())
            }
            (Method::POST, "stage") => {
                let entry = self
                    .start_or_get_stage(
                        &node_id,
                        zone_str,
                        workspace_path,
                        tmp_dir_for_zone,
                        &rel_path,
                    )
                    .await?;
                let dto = entry.to_dto(Utc::now().timestamp());
                Ok(Json(dto).into_response())
            }
            (Method::GET, "stage-status") => {
                self.purge_expired();
                let now_unix = Utc::now().timestamp();
                if let Some(stage_id) = query.get("stage_id") {
                    if let Some(entry) = self.staged_by_id.lock().unwrap().get(stage_id).cloned() {
                        return Ok(Json(entry.to_dto(now_unix)).into_response());
                    }
                }
                if let Some(entry) = self.find_valid_staged(&node_id, zone_str, &rel_path) {
                    return Ok(Json(entry.to_dto(now_unix)).into_response());
                }
                Err((
                    StatusCode::NOT_FOUND,
                    "预载任务不存在或已过期".to_string(),
                ))
            }
            (Method::GET, "read") => {
                let fs_resp = self
                    .call_node_fs_extension(
                        &node_id,
                        zone_str,
                        workspace_path,
                        tmp_dir_for_zone,
                        json!({
                            "op": "read_file",
                            "rel_path": rel_path,
                            "max_bytes": 512 * 1024,
                        }),
                    )
                    .await
                    .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
                Ok(Json(fs_resp).into_response())
            }
            (Method::GET, "raw") => {
                let filename = rel_path
                    .rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("file")
                    .replace('"', "");
                let is_download = query.get("download").map(|s| s == "1").unwrap_or(false);
                let disposition = if is_download {
                    format!("attachment; filename=\"{filename}\"")
                } else {
                    format!("inline; filename=\"{filename}\"")
                };

                // All file downloads/previews stage directly to ragents-chat Server disk over HTTP
                let entry = self
                    .start_or_get_stage(
                        &node_id,
                        zone_str,
                        workspace_path,
                        tmp_dir_for_zone,
                        &rel_path,
                    )
                    .await?;
                let deadline =
                    tokio::time::Instant::now() + std::time::Duration::from_secs(600);
                loop {
                    let phase = entry.phase.lock().unwrap().clone();
                    match phase {
                        StagePhase::Ready => {
                            let staged_mime = entry.mime_type.lock().unwrap().clone();
                            return Self::stream_local_file_response(
                                entry.bin_path.clone(),
                                staged_mime,
                                disposition,
                            )
                            .await;
                        }
                        StagePhase::Failed => {
                            let err = entry
                                .error
                                .lock()
                                .unwrap()
                                .clone()
                                .unwrap_or_else(|| "文件预载到服务器失败".to_string());
                            return Err((StatusCode::BAD_GATEWAY, err));
                        }
                        StagePhase::Uploading => {
                            if tokio::time::Instant::now() >= deadline {
                                return Err((
                                    StatusCode::GATEWAY_TIMEOUT,
                                    "大文件预载上传超时，请先在文件面板点击「☁️ 预载下载」".to_string(),
                                ));
                            }
                            let _ = tokio::time::timeout(
                                std::time::Duration::from_millis(300),
                                entry.notify.notified(),
                            )
                            .await;
                        }
                    }
                }
            }
            (Method::PUT, "upload-raw") => {
                let filename = query
                    .get("filename")
                    .cloned()
                    .unwrap_or_else(|| "upload.bin".to_string());
                let sub_dir = query.get("sub_dir").map(|s| s.as_str());
                let dedupe = query.get("dedupe").map(|s| s == "1").unwrap_or(false);

                let stage_id = format!("stg_{}", Uuid::now_v7().simple());
                let part_path = self.stage_dir.join(format!("{stage_id}.part"));
                let bin_path = self.stage_dir.join(format!("{stage_id}.bin"));

                let mut file = tokio::fs::File::create(&part_path)
                    .await
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                let mut stream = body.into_data_stream();
                let mut total_bytes = 0u64;
                while let Some(chunk_res) = stream.next().await {
                    match chunk_res {
                        Ok(chunk) => {
                            if let Err(e) = file.write_all(&chunk).await {
                                let _ = tokio::fs::remove_file(&part_path).await;
                                return Err((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                            }
                            total_bytes += chunk.len() as u64;
                        }
                        Err(e) => {
                            let _ = tokio::fs::remove_file(&part_path).await;
                            return Err((StatusCode::BAD_REQUEST, e.to_string()));
                        }
                    }
                }
                let _ = file.flush().await;
                drop(file);

                tokio::fs::rename(&part_path, &bin_path)
                    .await
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

                self.finalize_server_staged_upload(
                    room_id,
                    &node_id,
                    workspace_path,
                    room_tmp_dir,
                    &filename,
                    sub_dir,
                    dedupe,
                    stage_id,
                    bin_path,
                    part_path,
                    total_bytes,
                )
                .await
            }
            _ => Err((
                StatusCode::NOT_FOUND,
                format!("unknown workspace_fs room action: /{action}"),
            )),
        }
    }
}
