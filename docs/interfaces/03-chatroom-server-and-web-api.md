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
| `GET /api/v1/settings/manager` | 获取 `ManagerSettings`、`cluster_nodes` 与默认配置（含各节点 `supported_models`、`allowed_workspace_dirs`、默认 `default_agent_room_lock_secs` / `default_non_peek_context_limit` / `default_room_page_size`） |
| `PUT /api/v1/settings/manager` | 更新 `UpdateManagerSettingsRequest`（`@Manager` 模型/提示词、集群默认模型/节点/工作区、Reasoning、WebSearch、防抖时间、Relay 上限、全局默认房间锁定时长/非窥屏上文条数上限/分页大小等） |
| `GET /api/v1/models` | 代理查询集群合并模型目录 |
| `POST /api/v1/models/refresh` | 刷新模型目录缓存 |
| `DELETE /api/v1/nodes/{node_id}` | 仅管理员：删除离线且无绑定房间/会话的 `not_ready` 节点 |

---

## 2. 房间、公共 Prompt 与消息调度接口

| 方法与路径 | 请求 / 查询参数 | 响应 / 说明 |
| :--- | :--- | :--- |
| `GET /api/v1/rooms` | 无 | 列出当前用户有权访问的房间及聚合摘要（最后消息、待审批数、未读角标等） |
| `POST /api/v1/rooms` | `CreateRoomRequest`（含 `Pinned { node_id, workspace_path }` 或 `Floating`、可选 `room_prompts`） | 创建房间并按需自动初始化 `{room_name}-Manager`（UI 显示为 `Manager`）及默认助手 `<RoomName>_Assistant` |
| `GET /api/v1/rooms/{room_id}` | 可选 `?limit=50` | 返回房间详情与最近一页消息 `{ room, manager_agent?, agents, messages, has_earlier_messages, earliest_loaded_seq, total_messages, flow_logs, pending_pool }` |
| `GET /api/v1/rooms/{room_id}/messages` | `?before_seq=...&limit=50` | 按消息序号向前分页加载历史消息（`RoomMessagesPageResponse { messages, has_earlier, has_later, earliest_seq, latest_seq, total_messages }`） |
| `PATCH /api/v1/rooms/{room_id}` | `PatchRoomRequest`（改名、`peek_idle_mode: global\|per_agent`、`non_peek_context_limit`、漂移 `node_id` 等） | 更新房间治理策略并广播 `RoomUpdated` |
| `DELETE /api/v1/rooms/{room_id}` | 无 | 删除房间及其关联 Agent 与 `ragents` 会话 |
| `POST /api/v1/rooms/{room_id}/prompts` | `MutateRoomPromptsRequest`（`set_all` / `set_member_roster` / `append` / `update_at` / `remove_at` + 可选乐观锁 `expected_version`） | 修改 `room_prompts`（上限 `20` 条、单条 `8000` 字符、总计 `32000` 字符）；版本冲突返回 `409 Conflict` |
| `POST /api/v1/rooms/{room_id}/messages` | `PostMessageRequest { sender_name, content, mentions?, attachments? }` | 人类发言入库并触发点名投递（单 Agent 房无显式 `@` 时自动补全点名；带非 Human `@mention` 走 `Realtime` 队列）或空闲窥屏调度 |
| `GET /api/v1/rooms/{room_id}/pending-pool` | 无 | 返回 `RoomPendingPoolResponse`（展示尚未出池送往 `ragent-base` 的房间级未读消息池，含成员 `active_room_id` / `active_room_name` / `is_locked_elsewhere`） |
| `POST /api/v1/rooms/{room_id}/pending-pool/{msg_seq}/withdraw` | 无 | 撤回尚在未投递暂存池中的指定消息（仅允许用户本人/人类发出的消息，且未被任何 Agent / Manager 投递或历史查询消费；否则返回 `400` / `409`） |
| `POST /api/v1/rooms/{room_id}/resume-relay` | 无 | 复位 `consecutive_agent_msgs` 中继熔断计数并立即触发新一轮空闲窥屏 |

---

## 3. 全局智能体、跨房间成员与 `@Manager` 招募接口

| 方法与路径 | 请求体 | 说明 |
| :--- | :--- | :--- |
| `GET /api/v1/agents` | 无 | 列出全局全部标准智能体（含 `joined_rooms`、`active_room_id`、`is_locked`、`is_free`、`room_locked_until`、`running_background_process_count` 等跨房间与运行状态；仅当无活跃回合且无运行中后台进程、且空闲超过配置时长后才转为 `Free`） |
| `GET /api/v1/agents/{agent_id}` | 无 | 获取单个全局智能体最新状态与成员关系徽标 |
| `PATCH /api/v1/agents/{agent_id}` | `PatchAgentRequest` | 全局更新智能体设定（模型、提示词、推理强度、`room_lock_secs` 等）并同步活跃 `Session` |
| `POST /api/v1/agents/{agent_id}/release-lock` | `ReleaseAgentLockRequest { cancel_active? }` | 手动解除智能体当前房间的时间锁定使其进入 `Free` 状态（若仍有活跃回合或后台进程运行中且未取消，则清零空闲计时并等待所有任务结束后转 `Free`），并触发跨房间优先级自动调度（ Tier 1 `realtime` > Tier 2 `pending`，同级按未读数多优先、时间更早优先 ） |
| `POST /api/v1/agents/{agent_id}/private-room` | `CreatePrivateRoomRequest { name?, source_room_id?, node_id?, workspace_path? }` | 仅在目标标准智能体处于 `Free`、无活跃回合且无运行中后台进程时创建一个仅含用户与该智能体的 1 对 1 私聊房间（不自动创建 `@Manager`），默认继承 `source_room_id` 或当前工作区与权限，并立即以 `ContinuedFrom` 全量继承上下文切入并锁定 |
| `POST /api/v1/rooms/{room_id}/agents` | `CreateAgentRequest`（`name`, `role_title`, `model`, `persona_prompt`, `reasoning_*`, `web_search`, `prompt_hint`, `node_id`, `workspace_path`, `room_lock_secs`） | 在房间内新建全局唯一命名的智能体（禁止 `Manager`/`*-Manager`）并绑定独立 `Session` |
| `POST /api/v1/rooms/{room_id}/agents/attach` | `AttachAgentToRoomRequest { agent_id }` | 邀请已有的全局标准智能体加入本房间（`room_memberships` 多对多关联，按目标房间统一 `non_peek_context_limit` 获取入房上文） |
| `POST /api/v1/rooms/{room_id}/recruit` | `{ requirement }` | 委派本房间专属 `@Manager` 根据需求在本房间内异步招募并配置新专家智能体（严禁跨房窥探或拉取其他房间智能体） |
| `PATCH /api/v1/rooms/{room_id}/agents/{agent_id}` | `PatchAgentRequest` | 在当前房间上下文中更新智能体配置并同步底层 `Session` |
| `DELETE /api/v1/rooms/{room_id}/agents/{agent_id}` | 无 | 将智能体移出本房间（清理不再共享的工作区权限规则）；若其 `room_memberships` 归零则彻底销毁智能体及会话 |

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
| `GET /api/v1/agents/{agent_id}/processes?session_id=...` | 实时查询当前/指定会话运行中的后台进程列表（已结束进程自动移除） |
| `POST /api/v1/agents/{agent_id}/processes/{process_id}/stop?session_id=...` | 强制停止指定后台进程并刷新进程列表与流程轨迹 |
| `GET /api/v1/agents/{agent_id}/schedules` | 列出 Agent 的定时任务 |
| `PATCH /api/v1/agents/{agent_id}/schedules/{schedule_id}` | 启停/修改定时任务（含 `delivery_mode: pending\|realtime`） |
| `DELETE /api/v1/agents/{agent_id}/schedules/{schedule_id}` | 删除定时任务 |
| `POST /api/v1/agents/{agent_id}/schedules/{schedule_id}/run` | 立即手动触发一次定时任务 |

---

## 5. 双通道 SSE 实时事件流

### 5.1 全局及房间事件流：`GET /api/v1/events/stream` 与 `GET /api/v1/rooms/{room_id}/stream`
推送 `ChatroomEvent` JSON 帧（`#[serde(tag = "type", rename_all = "snake_case")]`）：
- **消息与暂存池**：`message_posted`、`message_withdrawn`、`flow_status`
- **成员、跨房与房间状态**：`agent_updated`、`agent_removed`、`global_agent_updated`、`global_agent_removed`、`room_updated`
- **调度与实时状态**：`peek_round_status`、`agent_activity`（思考/工具/运行态提示）、`agent_queue_updated`（双队列数量变更即时同步）、`agent_schedules_updated`
- **权限告警**：`permission_alert`

### 5.2 Agent 透视流：`GET /api/v1/agents/{agent_id}/inspector/stream?session_id=...`
透传底层 `SessionEventEnvelope` JSON 帧：
- 当未显式锁定 `session_id` 时开启 **`follow_latest` 自动跟随**：若收到 `SessionCompacted { continued_session_id, .. }` 或房间切换导致的全局 `active_session_id` 变更（`GlobalAgentUpdated`），流订阅器在服务端无缝将监听目标切换至新续接的 Session，前端无需重连即可持续观看切换/压缩后的上下文与工具事件。
- 高频流式增量 `ModelTextDelta` / `ModelReasoningDelta` 直接透传至前端 `LiveStreamBufferStore`，与持久化的 `TurnCompleted` / `ToolCallFinished` 等共同驱动右侧 `Inspector` 面板实时更新。
