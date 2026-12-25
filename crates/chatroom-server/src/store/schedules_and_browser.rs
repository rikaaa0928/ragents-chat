use super::*;

impl ChatroomStore {
    pub fn insert_agent_schedule(
        &self,
        schedule: AgentSchedule,
    ) -> Result<AgentSchedule, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let spec_json = serde_json::to_string(&schedule.spec)?;
        let last_ms = schedule.last_run_at.map(|d| d.timestamp_millis());
        let next_ms = schedule.next_run_at.map(|d| d.timestamp_millis());
        conn.execute(
            "INSERT INTO agent_schedules (
                schedule_id, room_id, agent_id, title, task_prompt, schedule_spec_json,
                delivery_mode, enabled, max_runs, run_count, last_run_at_ms, next_run_at_ms, last_status,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                schedule.schedule_id,
                schedule.room_id,
                schedule.agent_id,
                schedule.title,
                schedule.task_prompt,
                spec_json,
                schedule.delivery_mode.as_str(),
                if schedule.enabled { 1i64 } else { 0i64 },
                schedule.max_runs.map(|v| v as i64),
                schedule.run_count as i64,
                last_ms,
                next_ms,
                schedule.last_status,
                schedule.created_at.to_rfc3339(),
                schedule.updated_at.to_rfc3339(),
            ],
        )?;
        Ok(schedule)
    }

    pub fn get_agent_schedule(
        &self,
        schedule_id: &str,
    ) -> Result<Option<AgentSchedule>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.query_row(
            "SELECT schedule_id, room_id, agent_id, title, task_prompt, schedule_spec_json,
                    delivery_mode, enabled, max_runs, run_count, last_run_at_ms, next_run_at_ms, last_status,
                    created_at, updated_at
             FROM agent_schedules WHERE schedule_id = ?1",
            params![schedule_id],
            map_schedule_row,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_agent_schedules(
        &self,
        agent_id: &str,
    ) -> Result<Vec<AgentSchedule>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT schedule_id, room_id, agent_id, title, task_prompt, schedule_spec_json,
                    delivery_mode, enabled, max_runs, run_count, last_run_at_ms, next_run_at_ms, last_status,
                    created_at, updated_at
             FROM agent_schedules WHERE agent_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![agent_id], map_schedule_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn count_active_agent_schedules(&self, agent_id: &str) -> Result<u32, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM agent_schedules WHERE agent_id = ?1 AND enabled = 1",
            params![agent_id],
            |r| r.get(0),
        )?;
        Ok(count.max(0) as u32)
    }

    pub fn list_due_agent_schedules(
        &self,
        now_ms: i64,
    ) -> Result<Vec<AgentSchedule>, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT schedule_id, room_id, agent_id, title, task_prompt, schedule_spec_json,
                    delivery_mode, enabled, max_runs, run_count, last_run_at_ms, next_run_at_ms, last_status,
                    created_at, updated_at
             FROM agent_schedules
             WHERE enabled = 1 AND next_run_at_ms IS NOT NULL AND next_run_at_ms <= ?1
             ORDER BY next_run_at_ms ASC",
        )?;
        let rows = stmt.query_map(params![now_ms], map_schedule_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn update_agent_schedule(
        &self,
        schedule: &AgentSchedule,
    ) -> Result<AgentSchedule, ChatStoreError> {
        let conn = self.conn.lock().expect("store mutex poisoned");
        let spec_json = serde_json::to_string(&schedule.spec)?;
        let last_ms = schedule.last_run_at.map(|d| d.timestamp_millis());
        let next_ms = schedule.next_run_at.map(|d| d.timestamp_millis());
        let changed = conn.execute(
            "UPDATE agent_schedules
             SET title = ?1, task_prompt = ?2, schedule_spec_json = ?3,
                 delivery_mode = ?4, enabled = ?5, max_runs = ?6, run_count = ?7,
                 last_run_at_ms = ?8, next_run_at_ms = ?9, last_status = ?10, updated_at = ?11
             WHERE schedule_id = ?12",
            params![
                schedule.title,
                schedule.task_prompt,
                spec_json,
                schedule.delivery_mode.as_str(),
                if schedule.enabled { 1i64 } else { 0i64 },
                schedule.max_runs.map(|v| v as i64),
                schedule.run_count as i64,
                last_ms,
                next_ms,
                schedule.last_status,
                schedule.updated_at.to_rfc3339(),
                schedule.schedule_id,
            ],
        )?;
        if changed == 0 {
            return Err(ChatStoreError::NotFound(format!(
                "schedule {}",
                schedule.schedule_id
            )));
        }
        Ok(schedule.clone())
    }

    pub fn delete_agent_schedule(
        &self,
        schedule_id: &str,
        agent_id: &str,
    ) -> Result<Option<AgentSchedule>, ChatStoreError> {
        let existing = self.get_agent_schedule(schedule_id)?;
        let Some(sched) = existing else {
            return Ok(None);
        };
        if sched.agent_id != agent_id {
            return Ok(None);
        }
        let conn = self.conn.lock().expect("store mutex poisoned");
        conn.execute(
            "DELETE FROM agent_schedules WHERE schedule_id = ?1 AND agent_id = ?2",
            params![schedule_id, agent_id],
        )?;
        Ok(Some(sched))
    }

    pub fn insert_browser_device(
        &self,
        device: &BrowserDeviceRecord,
    ) -> Result<(), ChatStoreError> {
        let caps_json = serde_json::to_string(&device.capabilities)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO browser_devices (
                    browser_id, user_id, device_name, driver_type, token_hash,
                    capabilities_json, created_at, last_seen_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    device.browser_id,
                    device.user_id,
                    device.device_name,
                    device.driver_type,
                    device.token_hash,
                    caps_json,
                    device.created_at,
                    device.last_seen_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn get_browser_device(
        &self,
        browser_id: &str,
    ) -> Result<Option<BrowserDeviceRecord>, ChatStoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT browser_id, user_id, device_name, driver_type, token_hash, capabilities_json, created_at, last_seen_at
                 FROM browser_devices WHERE browser_id = ?1",
                params![browser_id],
                row_to_browser_device,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn get_browser_device_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<BrowserDeviceRecord>, ChatStoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT browser_id, user_id, device_name, driver_type, token_hash, capabilities_json, created_at, last_seen_at
                 FROM browser_devices WHERE token_hash = ?1",
                params![token_hash],
                row_to_browser_device,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    pub fn list_user_browser_devices(
        &self,
        user_id: &str,
    ) -> Result<Vec<BrowserDeviceRecord>, ChatStoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT browser_id, user_id, device_name, driver_type, token_hash, capabilities_json, created_at, last_seen_at
                 FROM browser_devices WHERE user_id = ?1 ORDER BY created_at DESC",
            )?;
            let rows = stmt.query_map(params![user_id], row_to_browser_device)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn touch_browser_device(
        &self,
        browser_id: &str,
        device_name: Option<&str>,
        capabilities: Option<&serde_json::Value>,
    ) -> Result<(), ChatStoreError> {
        let now = Utc::now().to_rfc3339();
        let caps_json = capabilities.map(serde_json::to_string).transpose()?;
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE browser_devices
                 SET last_seen_at = ?1,
                     device_name = COALESCE(?2, device_name),
                     capabilities_json = COALESCE(?3, capabilities_json)
                 WHERE browser_id = ?4",
                params![now, device_name, caps_json, browser_id],
            )?;
            Ok(())
        })
    }

    pub fn delete_browser_device(&self, browser_id: &str) -> Result<Vec<String>, ChatStoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT room_id FROM room_browser_bindings WHERE browser_id = ?1",
            )?;
            let rows = stmt.query_map(params![browser_id], |r| r.get::<_, String>(0))?;
            let mut affected_rooms = Vec::new();
            for r in rows {
                affected_rooms.push(r?);
            }
            conn.execute(
                "DELETE FROM browser_devices WHERE browser_id = ?1",
                params![browser_id],
            )?;
            Ok(affected_rooms)
        })
    }

    pub fn upsert_room_browser_binding(
        &self,
        room_id: &str,
        owner_user_id: &str,
        browser_id: &str,
        mode: &str,
        allowed_agent_ids: &[String],
    ) -> Result<RoomBrowserBindingRecord, ChatStoreError> {
        let now = Utc::now().to_rfc3339();
        let allowed_json = serde_json::to_string(allowed_agent_ids)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO room_browser_bindings (
                    room_id, owner_user_id, browser_id, mode, allowed_agent_ids_json, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                ON CONFLICT(room_id, owner_user_id) DO UPDATE SET
                    browser_id = excluded.browser_id,
                    mode = excluded.mode,
                    allowed_agent_ids_json = excluded.allowed_agent_ids_json,
                    updated_at = excluded.updated_at",
                params![room_id, owner_user_id, browser_id, mode, allowed_json, now],
            )?;
            Ok(RoomBrowserBindingRecord {
                room_id: room_id.to_string(),
                owner_user_id: owner_user_id.to_string(),
                browser_id: browser_id.to_string(),
                mode: mode.to_string(),
                allowed_agent_ids: allowed_agent_ids.to_vec(),
                updated_at: now,
            })
        })
    }

    pub fn delete_room_browser_binding(
        &self,
        room_id: &str,
        owner_user_id: &str,
    ) -> Result<bool, ChatStoreError> {
        self.with_conn(|conn| {
            let n = conn.execute(
                "DELETE FROM room_browser_bindings WHERE room_id = ?1 AND owner_user_id = ?2",
                params![room_id, owner_user_id],
            )?;
            Ok(n > 0)
        })
    }

    pub fn list_room_browser_bindings(
        &self,
        room_id: &str,
    ) -> Result<Vec<RoomBrowserBindingWithDevice>, ChatStoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT b.room_id, b.owner_user_id, b.browser_id, b.mode, b.allowed_agent_ids_json, b.updated_at,
                        d.device_name, d.driver_type, d.last_seen_at,
                        COALESCE(u.username, b.owner_user_id), COALESCE(u.display_name, b.owner_user_id)
                 FROM room_browser_bindings b
                 JOIN browser_devices d ON d.browser_id = b.browser_id
                 LEFT JOIN chat_users_acl u ON u.user_id = b.owner_user_id
                 WHERE b.room_id = ?1
                 ORDER BY b.updated_at DESC",
            )?;
            let rows = stmt.query_map(params![room_id], |r| {
                let allowed_str: String = r.get(4)?;
                Ok(RoomBrowserBindingWithDevice {
                    room_id: r.get(0)?,
                    owner_user_id: r.get(1)?,
                    browser_id: r.get(2)?,
                    mode: r.get(3)?,
                    allowed_agent_ids: serde_json::from_str(&allowed_str).unwrap_or_default(),
                    updated_at: r.get(5)?,
                    device_name: r.get(6)?,
                    driver_type: r.get(7)?,
                    last_seen_at: r.get(8)?,
                    owner_username: r.get(9)?,
                    owner_display_name: r.get(10)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn list_rooms_bound_to_browser(
        &self,
        browser_id: &str,
    ) -> Result<Vec<String>, ChatStoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT room_id FROM room_browser_bindings WHERE browser_id = ?1",
            )?;
            let rows = stmt.query_map(params![browser_id], |r| r.get::<_, String>(0))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    pub fn insert_browser_audit_log(
        &self,
        entry: &NewBrowserAuditLog<'_>,
    ) -> Result<i64, ChatStoreError> {
        let now = Utc::now().to_rfc3339();
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO browser_audit_logs (
                    room_id, browser_id, owner_user_id, agent_id, agent_name,
                    action, target_url, summary, ok, duration_ms, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    entry.room_id,
                    entry.browser_id,
                    entry.owner_user_id,
                    entry.agent_id,
                    entry.agent_name,
                    entry.action,
                    entry.target_url,
                    entry.summary,
                    if entry.ok { 1 } else { 0 },
                    entry.duration_ms as i64,
                    now,
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })
    }

    pub fn list_room_browser_audit_logs(
        &self,
        room_id: &str,
        limit: usize,
    ) -> Result<Vec<BrowserAuditLogRecord>, ChatStoreError> {
        let lim = limit.clamp(1, 200) as i64;
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, room_id, browser_id, owner_user_id, agent_id, agent_name,
                        action, target_url, summary, ok, duration_ms, created_at
                 FROM browser_audit_logs
                 WHERE room_id = ?1
                 ORDER BY id DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![room_id, lim], |r| {
                Ok(BrowserAuditLogRecord {
                    id: r.get(0)?,
                    room_id: r.get(1)?,
                    browser_id: r.get(2)?,
                    owner_user_id: r.get(3)?,
                    agent_id: r.get(4)?,
                    agent_name: r.get(5)?,
                    action: r.get(6)?,
                    target_url: r.get(7)?,
                    summary: r.get(8)?,
                    ok: r.get::<_, i64>(9)? != 0,
                    duration_ms: r.get::<_, i64>(10).unwrap_or(0).max(0) as u64,
                    created_at: r.get(11)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserDeviceRecord {
    pub browser_id: String,
    pub user_id: String,
    pub device_name: String,
    pub driver_type: String,
    #[serde(skip_serializing)]
    pub token_hash: String,
    pub capabilities: serde_json::Value,
    pub created_at: String,
    pub last_seen_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomBrowserBindingRecord {
    pub room_id: String,
    pub owner_user_id: String,
    pub browser_id: String,
    pub mode: String,
    pub allowed_agent_ids: Vec<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomBrowserBindingWithDevice {
    pub room_id: String,
    pub owner_user_id: String,
    pub owner_username: String,
    pub owner_display_name: String,
    pub browser_id: String,
    pub device_name: String,
    pub driver_type: String,
    pub mode: String,
    pub allowed_agent_ids: Vec<String>,
    pub last_seen_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct NewBrowserAuditLog<'a> {
    pub room_id: &'a str,
    pub browser_id: &'a str,
    pub owner_user_id: &'a str,
    pub agent_id: &'a str,
    pub agent_name: &'a str,
    pub action: &'a str,
    pub target_url: Option<&'a str>,
    pub summary: &'a str,
    pub ok: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserAuditLogRecord {
    pub id: i64,
    pub room_id: String,
    pub browser_id: String,
    pub owner_user_id: String,
    pub agent_id: String,
    pub agent_name: String,
    pub action: String,
    pub target_url: Option<String>,
    pub summary: String,
    pub ok: bool,
    pub duration_ms: u64,
    pub created_at: String,
}
