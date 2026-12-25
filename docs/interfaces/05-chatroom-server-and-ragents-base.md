# 05 · `chatroom-server` $\leftrightarrow$ `ragents` 基座交互接口

- **对应源码**：`crates/chatroom-server/src/{coordinator.rs,manager.rs,schedule.rs,http.rs,extensions/workspace_fs.rs}`
- **设计定位**：`chatroom-server` 作为上层业务编排与领域 SSOT Server，通过 `ragents-client::RagentsHttpClient` 消费底层 `ragents-apiserver` 提供的通用无业务调度原语，绝不在底层基座注入任何聊天室逻辑。

---

## 1. 领域实体与核心原语映射

| `ragents-chat` 领域实体 | `ragents-apiserver` 核心原语 | 绑定规则 |
| :--- | :--- | :--- |
| `RoomAgent` | `Session`（`active_session_id`） | 全局标准 Agent 可加入多个房间（`room_memberships`），但同一时刻最多锁定并活跃于 1 个 `active_room_id`。跨房切换或上下文压缩均通过 `SessionSourceKind::ContinuedFrom` 继承全量历史上下文生成新 `Session`（并关闭旧 `Session`），同步记录至 `session_chain` |
| `agent_workspace_permissions` | `SessionMutSpec.permissions` | 按 `(agent_id, node_id, workspace_path)`（`Floating` 按 `(agent_id, "__floating__", room_id)`）持久化保存与按目标房间还原授权策略；移除关联同一工作区键的最后一个房间时清理规则 |
| `Pinned` 房间 (`node:workspace_path`) | `SchedulingMode::Pinned` | 群内处于该活跃房间的 Agent 绑定同一 `node_id`、`workspace_path`，并将 `/tmp/ragents/rooms/<room_id>` 注入 `extra_tmp_dirs` |
| `Floating` 房间 | `SchedulingMode::Floating` | 房间动态黏性绑定在线节点并将 `/tmp/ragents/rooms/<room_id>` 作为首条 `extra_tmp_dirs`（成为所有 Agent 的共享 `cwd`）；支持通过 `mut_spec.bound_node_id`（`CreateSessionRequest` / `PATCH /api/v1/sessions/{id}`）设定或迁移黏性节点 |
| 公共 Prompt (`room_prompts`) & 跨房视图 (`joined_rooms`) | `SessionMutSpec.extensions["chatroom:chatroom"].config` | 变更 `room_prompts` 或成员/锁定状态时，同步 `PATCH /api/v1/sessions/{id}` 更新插件配置，在下一轮 Turn/Activation 的 Prompt 第 4 段只读拼入 `<joined_rooms>` 与 `<room_prompt>` |
| `@Manager` 权限裁剪 & 浏览器插件挂载 | `SessionMutSpec.extensions` (`SessionExtensionOverride`) | 创建 `@Manager` 时遍历 `GET /api/v1/extensions` 将除 `compaction` 与 `chatroom:chatroom` 外的全部扩展显式置 `enabled: false`；房间绑定浏览器时动态注入 `chatroom:browser` 配置与凭据，并由集群拦截器 `chatroom:browser_interceptor` 放行至 `browser_bridge` 内部网关 |

---

## 2. 双队列投递与 `QueueToolPolicy` 动态策略映射

`chatroom-server` 自行管理尚未投递的「聊天室未读暂存池（`RoomPendingPool`）」，并按调度场景调用 `enqueue_session_message` 向 `ragents-apiserver` 投递不同队列及 `QueueToolPolicy`：

| 业务场景 | 投递目标队列 (`QueueKind`) | 附带 `QueueToolPolicy` | 说明 |
| :--- | :--- | :--- | :--- |
| 人类 / Agent **显式 `@mention`** 点名 | `realtime` | `enabled_tools: ["chatroom_speak"]` | 若目标正在执行（如正在禁言窥屏），立即在 Turn 间隙插入当前 `Activation` 并当场恢复发言工具可用 |
| 人类未显式 `@` 的 **单 Agent 房间**直发消息 | `realtime` | `enabled_tools: ["chatroom_speak"]` | Coordinator 自动补全唯一成员为点名目标并即时唤醒 |
| 允许插话的 **可发言窥屏（Peek）** | `pending` | `enabled_tools: ["chatroom_speak"]` | 等待前序任务完全结束后开启独立 `Activation` 判断是否插话 |
| **禁言窥屏（Muted Peek）**（如 `consecutive_agent_msgs` 防刷屏或旁观模式） | `pending` | `disabled_tools: ["chatroom_speak"]` | 物理剥夺大模型工具列表中的发言能力，**完全替代业务层“禁言状态位”** |
| **定时任务（`chatroom_schedule`）** / **Auto-Nudge 续推** | `pending`（或定时任务配置的 `realtime`） | `enabled_tools: ["chatroom_speak"]` | 默认 `pending` 避免打断正在运行的任务；触发结果可对外汇报 |
| 异常中断 **直接重试（Retry）** | —（视状况调用 `resume_session`） | 沿用原会话上下文 | 调用 `POST /api/v1/sessions/{id}/resume` 或重投未读池，绝不注入伪造用户文本 |

Coordinator 在读取 `SessionQueuesResponse`（`GET /api/v1/sessions/{id}/queues`）时，仅过滤掉由自己发出的回声和不可计数系统消息后，汇总展示在前端 Agent `Inspector` 的 `Realtime` + `Pending` 队列卡片中；支持通过 `DELETE /api/v1/sessions/{id}/queues/{queue_id}` 原子撤回。

---

## 3. 事件监听、状态回写与运维透传

### 3.1 全局后台 SSE 监听（`spawn_background_watcher`）
`chatroom-server` 后台常驻消费 `ragents_client.watch_events_with_mode(None, last_rv, ContentFetchMode::View)`，依据事件驱动状态机闭环：
1. **`ActivationStarted` / `TurnStarted` / `ToolCallStarted` / `ModelTextDelta` / `ModelReasoningDelta`**：实时转换为 `AgentActivity` 推送至房间 SSE，并将完整 `SessionEventEnvelope` 转发至对应 `Inspector` SSE 通道。
2. **`PermissionRequested` / `PermissionResolved`**：同步触发房间 `PermissionAlert` 通知与角标更新；用户审批通过 `respond_permission_with_options` 下发至 `/api/v1/activations/{id}`，撤销规则通过 `patch_session` / `patch_node` 写回控制面 SSOT。
3. **`SessionQueueUpdated`**：实时查询 `list_session_queues` 并向前端推送 `AgentQueueUpdated { realtime_count, pending_count }`。
4. **`ActivationCompleted` / `ActivationFailed` / `ActivationCancelled` / `ActivationInterrupted`**：
   - 更新 Agent 活跃状态；
   - 若因工作区缺失/节点断线失败且当前房间为 `Floating`，自动评估并触发健康节点漂移；
   - 在本轮所有受控发言完成后，检查是否满足 `peek_idle_mode`（`Global` 全群全闲 vs `PerAgent` 单 Agent 闲置）重新调度下一轮窥屏。
5. **`SessionCompacted`**：自动将 `RoomAgent.active_session_id` 切换至 `continued_session_id` 并记录谱系。

### 3.2 透明设备能力透传
- **无状态文件操作**：`workspace_fs` 扩展通过 `ragents_client.node_extension_call(node_id, { extension: "chatroom:chatroom", config, payload })` 唤醒节点已缓存的插件（节点侧由 `ExtensionCacheManager` 解析本地内容寻址 `.wasm`），**`ragents-apiserver` 不触碰任何目录内容或文件二进制流**。
- **后台进程运维**：`chatroom-server` 通过 `list_session_processes` 与 `stop_session_process` 直连 `ragents-apiserver` 查询/停止指定 Session 关联的节点进程，并将结果连同 `Inspector` 事件同步呈现给用户。
- **集群节点与模型目录**：定期或按请求通过 `list_nodes`、`list_models`、`refresh_models` 与 `delete_node` 同步集群物理算力拓扑与模型目录。
