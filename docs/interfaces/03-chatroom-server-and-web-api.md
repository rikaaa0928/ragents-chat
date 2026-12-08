# 03 · `chatroom-server` $\leftrightarrow$ `web` 业务 HTTP REST 与 SSE 实时推送接口

- **对应源码**：`crates/chatroom-server/src/http.rs`、`crates/chatroom-server/src/types.rs`、`web/src/App.tsx`
- **设计定位**：`chatroom-server` 对浏览器单页前端（内嵌打包 `web/dist/index.html`）提供完整领域控制 API，覆盖登录会话、全局/`@Manager` 配置、房间与 `room_prompts`、成员招募、未投递暂存池、Agent 双队列、底层 Session 透视、权限审批/撤销、后台进程及定时任务运维。

---

## 1. 认证与全局集群基础接口

| 方法与路径 | 说明 |
| :--- | :--- |
| `GET /` | 返回嵌入式单文件前端 `index.html` |
| `GET /api/v1/auth/status` | 返回 `{ authenticated, auth_required, principal? }` |
| `POST /api/v1/auth/login` | 提交 `{ token }` 验证并下发 `HttpOnly` Cookie (`ragents_chat_token`) |
| `POST /api/v1/auth/logout` | 清除认证 Cookie |
| `GET /api/v1/settings/manager` | 获取 `ManagerSettings`、`cluster_nodes` 与默认配置（含各节点 `supported_models`、`allowed_workspace_dirs`） |
| `PUT /api/v1/settings/manager` | 更新 `UpdateManagerSettingsRequest`（`@Manager` 模型/提示词、集群默认模型/节点/工作区、Reasoning、WebSearch、防抖时间、Relay 上限等） |
| `GET /api/v1/models` | 代理查询集群合并模型目录 |
| `POST /api/v1/models/refresh` | 刷新模型目录缓存 |
| `DELETE /api/v1/nodes/{node_id}` | 仅管理员：删除离线且无绑定房间/会话的 `not_ready` 节点 |

---

## 2. 房间、公共 Prompt 与消息调度接口

| 方法与路径 | 请求 / 查询参数 | 响应 / 说明 |
| :--- | :--- | :--- |
| `GET /api/v1/rooms` | 无 | 列出当前用户有权访问的房间及聚合摘要（最后消息、待审批数、未读角标等） |
| `POST /api/v1/rooms` | `CreateRoomRequest`（含 `Pinned { node_id, workspace_path }` 或 `Floating`、可选 `room_prompts`） | 创建房间并按需自动初始化 `@Manager` |
| `GET /api/v1/rooms/{room_id}` | 无 | 返回 `{ room, agents, messages, active_peek_round?, pending_permissions }` |
| `PATCH /api/v1/rooms/{room_id}` | `PatchRoomRequest`（改名、`peek_idle_mode: global\|per_agent`、`peek_probability`、漂移 `node_id` 等） | 更新房间治理策略并广播 `RoomUpdated` |
| `DELETE /api/v1/rooms/{room_id}` | 无 | 删除房间及其关联 Agent 与 `ragents` 会话 |
| `POST /api/v1/rooms/{room_id}/prompts` | `MutateRoomPromptsRequest`（`set_all` / `set_member_roster` / `append` / `update_at` / `remove_at` + 可选乐观锁 `expected_version`） | 修改 `room_prompts`（上限 `20` 条、单条 `8000` 字符、总计 `32000` 字符）；版本冲突返回 `409 Conflict` |
| `POST /api/v1/rooms/{room_id}/messages` | `PostMessageRequest { sender_name, content, mentions?, attachments? }` | 人类发言入库并触发点名投递（单 Agent 房无显式 `@` 时自动补全点名；带非 Human `@mention` 走 `Realtime` 队列）或空闲窥屏调度 |
| `GET /api/v1/rooms/{room_id}/pending-pool` | 无 | 返回 `RoomPendingPoolResponse`（展示尚未出池送往 `ragent-base` 的房间级未读消息池） |
| `POST /api/v1/rooms/{room_id}/pending-pool/{msg_seq}/withdraw` | 无 | 撤回尚在未投递暂存池中的指定消息 |
| `POST /api/v1/rooms/{room_id}/resume-relay` | 无 | 复位 `consecutive_agent_msgs` 中继熔断计数并立即触发新一轮空闲窥屏 |

---

## 3. 群成员与 `@Manager` 招募接口

| 方法与路径 | 请求体 | 说明 |
| :--- | :--- | :--- |
| `POST /api/v1/rooms/{room_id}/agents` | `CreateAgentRequest`（`name`, `role_title`, `model`, `system_prompt`, `reasoning_*`, `web_search`, `prompt_hint`, `scheduling`, `extensions`, `permissions`） | 人工直接向房间添加 Agent 并绑定独立 `Session` |
| `POST /api/v1/rooms/{room_id}/recruit` | `{ requirement }` | 委派 `@Manager` 根据需求向房间异步招募并配置专家 Agent |
| `PATCH /api/v1/rooms/{room_id}/agents/{agent_id}` | `PatchAgentRequest`（提示词、模型、推理强度、`web_search`、`peek_enabled`、`prompt_hint` 等） | 同步更新 `chat` 持久化元数据并下发 `PATCH /api/v1/sessions/{id}` |
| `DELETE /api/v1/rooms/{room_id}/agents/{agent_id}` | 无 | 从房间移除 Agent 并关闭其底层会话 |

---

## 4. Agent 透视（Inspector）、队列、权限、定时任务与后台进程接口

| 方法与路径 | 说明 |
| :--- | :--- |
| `GET /api/v1/agents/{agent_id}/inspector?session_id=...` | 聚合返回 `InspectorResponse`：`agent`、`selected_session_id`、`session`（含 `effective_config` 四段式提示词与可用工具）、`context`（`mode=view` 视图上下文与卡片时间戳）、`events`、`pending_permissions`、`message_queues`（直查 `ragent-base` `Realtime` + `Pending` 队列）、`permission_summary`（5 级权限来源与可撤销标识）、`schedules`、`background_processes` |
| `GET /api/v1/agents/{agent_id}/queues` | 返回实时 `AgentMessageQueueSnapshot` |
| `POST /api/v1/agents/{agent_id}/queue/{queue_id}/withdraw` | 撤回已投递给 `ragent-base` 但尚未开始执行的队列消息 |
| `POST /api/v1/agents/{agent_id}/approve` | 提交 `{ activation_id, request_id, decision, override_path?, message? }`；经 `principal.can_approve_decision` 校验后，仅在 `Deny` 时透传非空 `message` |
| `POST /api/v1/agents/{agent_id}/permissions/revoke` | 按 `{ scope: session_grant\|workspace_grant\|node_grant, category, list_kind, rule, session_id? }` 撤销持久化权限规则 |
| `POST /api/v1/agents/{agent_id}/cancel` | 取消当前运行中的 `Activation` |
| `POST /api/v1/agents/{agent_id}/retry` | 断点纯续跑：重新发送未读队列或调用 `resume_session` 闭合悬挂工具调用，**绝不伪造提示文本** |
| `GET /api/v1/agents/{agent_id}/processes?session_id=...` | 实时查询当前/指定会话活跃及最近退出的后台进程列表 |
| `POST /api/v1/agents/{agent_id}/processes/{process_id}/stop?session_id=...` | 强制停止指定后台进程并刷新进程列表与流程轨迹 |
| `GET /api/v1/agents/{agent_id}/schedules` | 列出 Agent 的定时任务 |
| `PATCH /api/v1/agents/{agent_id}/schedules/{schedule_id}` | 启停/修改定时任务（含 `delivery_mode: pending\|realtime`） |
| `DELETE /api/v1/agents/{agent_id}/schedules/{schedule_id}` | 删除定时任务 |
| `POST /api/v1/agents/{agent_id}/schedules/{schedule_id}/run` | 立即手动触发一次定时任务 |

---

## 5. 双通道 SSE 实时事件流

### 5.1 房间事件流：`GET /api/v1/rooms/{room_id}/stream`
推送 `ChatroomEvent` JSON 帧（`#[serde(tag = "type", rename_all = "snake_case")]`）：
- **消息与暂存池**：`message_posted`、`message_withdrawn`
- **成员与房间状态**：`agent_updated`、`agent_removed`、`room_updated`
- **调度与实时状态**：`peek_round_status`、`agent_activity`（思考/工具/运行态提示）、`agent_queue_updated`（双队列数量变更即时同步）、`agent_schedules_updated`
- **权限告警**：`permission_alert`

### 5.2 Agent 透视流：`GET /api/v1/agents/{agent_id}/inspector/stream?session_id=...`
透传底层 `SessionEventEnvelope` JSON 帧：
- 当未显式锁定 `session_id` 时开启 **`follow_latest` 自动跟随**：若收到 `SessionCompacted { continued_session_id, .. }` 事件，流订阅器在服务端无缝将监听目标切换至新续接的 Session，前端无需重连即可持续观看压缩后的上下文与工具事件。
- 高频流式增量 `ModelTextDelta` / `ModelReasoningDelta` 直接透传至前端 `LiveStreamBufferStore`，与持久化的 `TurnCompleted` / `ToolCallFinished` 等共同驱动右侧 `Inspector` 面板实时更新。
