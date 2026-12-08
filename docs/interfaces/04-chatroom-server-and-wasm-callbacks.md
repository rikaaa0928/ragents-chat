# 04 · `chatroom-server` $\leftrightarrow$ `ragent_chatroom_extension.wasm` 双向直连交互接口

- **对应源码**：
  - 插件实现：`extensions/chatroom/src/lib.rs`
  - 服务端回调处理器：`crates/chatroom-server/src/{http.rs,coordinator.rs,manager.rs,extensions/workspace_fs.rs}`
- **设计定位**：节点侧全部上层业务能力（聊天室交互工具 + 跨公网文件穿透与大文件分块传输）封装在单个 `ragent_chatroom_extension.wasm` 中。无论处于**激活执行期（`hook = "tools.call"`）**还是**带外按需唤醒期（`hook = "node.call"`）**，WASM 插件均直接在沙箱内通过 `wasi:http` **直连 `chatroom-server` 的 `--callback-url`**，**完全绕过 `ragents-apiserver`**。

---

## 1. 启动配置注入：`ChatroomPluginConfig`

`chatroom-server` 创建或更新 Agent 的 `SessionSpec.extensions` 时，向名为 `chatroom` 的扩展注入以下 JSON 配置（由插件在 `lifecycle.initialize` 时加载）：
- **身份与回调路由**：`is_manager`、`room_id`、`room_name`、`agent_id`、`agent_name`、`agent_role`、`agent_token`（用于 Bearer 鉴权校验伪造）
- **服务直连 URL**：`chatroom_callback_url`（`/api/v1/internal/agent-speak`）及按需覆盖的 `chatroom_schedule_url`、`chatroom_add_agent_url`、`chatroom_remove_agent_url`、`chatroom_room_prompt_url`、`chatroom_room_info_url`
- **目录与公共 Prompt**：`workspace_path`、`room_tmp_dir`、`room_prompts: Vec<String>`（以及 `ragents-daemon` 附加的 `node_temp_root_dir`）

---

## 2. 激活期交互：`tools.call` $\rightarrow$ `chatroom-server` `/api/v1/internal/*`

插件在 `agent.prepare` 阶段向模型注册聊天室工具并在 `<chatroom_protocol>` / `<room_prompt>` 中注入协议约束；当模型触发工具调用时，插件携带 `Authorization: Bearer <agent_token>`（及 `agent_id`、`room_id`）请求以下内部端点：

| 工具名 | 目标内部端点 | 主要入参载荷 | 权限与行为约束 |
| :--- | :--- | :--- | :--- |
| `chatroom_speak` | `POST /api/v1/internal/agent-speak` | `{ room_id, agent_id, agent_token, content, mentions?, delivery_mode?: "pending"\|"realtime", attachments? }` | 向聊天室投递公开发言；仅当显式 `@mention` 非 Human 目标时，`delivery_mode: "realtime"` 方生效，默认 `"pending"` |
| `chatroom_schedule` | `POST /api/v1/internal/agent-schedule` | `{ room_id, agent_id, agent_token, action: "create"\|"list"\|"pause"\|"resume"\|"delete", ... }` | Agent 自主创建/管理定时任务（支持 `daily`/`interval`/`once`/`cron` 及 `delivery_mode`）；**注**：等待自启后台进程应使用 `shell` 后台模式而非周期调度 |
| `chatroom_room_prompt` | `POST /api/v1/internal/room-prompt` | `{ room_id, agent_id, agent_token, action: "get"\|"set_members"\|"append"\|"update"\|"remove", ... }` | 角色鉴权：`[0]` 成员名录仅 `@Manager` 可改，`[1..N]` 房间公告仅 `@Manager` 与首位核心成员 `agents[0]` 可改，其余返回 `403` |
| `chatroom_room_info` | `POST /api/v1/internal/manager/room-info` | `{ room_id, agent_id, agent_token }` | **仅限 `@Manager` 调用**（非 Manager 返回 `403`），实时查询房间成员详细状态、节点、工作区与提示词信息 |
| `chatroom_add_agent` | `POST /api/v1/internal/manager/add-agent` | `{ room_id, agent_id, agent_token, name, role_title, model?, system_prompt, ... }` | **仅限 `@Manager` 调用**：招募并初始化新专家 Agent |
| `chatroom_remove_agent` | `POST /api/v1/internal/manager/remove-agent` | `{ room_id, agent_id, agent_token, target_name\|target_agent_id }` | **仅限 `@Manager` 调用**：移除指定成员 |

*(注：`chatroom_schedule`、`chatroom_room_prompt` 与 `chatroom_room_info` 等读/查操作会在插件侧 `tool.call.prepare` 中自动声明并发安全标记，其余写入工具保守串行。)*

---

## 3. 空闲/带外交互：`node.call` 与大文件直传协议

当房间没有激活 Session 运行或需要浏览/上传/下载文件时，`workspace_fs` 通过 `ragents-apiserver` 的 `NodeExtensionCall` 透传调度 `ragent_chatroom_extension.wasm` 的 `hook = "node.call"`。

### 3.1 `NodeFsCallPayload` 操作集（插件入口）
请求载荷 `{ op, zone: "workspace" | "tmp", workspace_path?, tmp_dir?, rel_path, max_bytes?, upload_url?, upload_token?, download_url?, download_token?, expected_size? }`：
- 严格通过 `sanitize_rel_path` 拒绝任何 `..` / 绝对路径逃逸，基于 `ragents-daemon` 映射的 `.`（对应 `workspace_path` 或 `room_tmp_dir`）执行：

| `op` | 行为与输出 |
| :--- | :--- |
| `list_dir` | 列出当前目录子项（`{ name, rel_path, is_dir, size }`，目录优先字典序） |
| `stat_file` | 读取文件大小与头 64 字节推断 `mime_type` |
| `read_file` | 截断读取最多 `512 KiB`（`MAX_TEXT_PREVIEW_BYTES`），判定 `is_text` 并返回 `text_preview` 与 `truncated` |
| `upload_to_http` | **节点 $\rightarrow$ `chatroom-server` 暂存区**：通过 `wasi:http` 将目标文件直推至 `upload_url` |
| `download_from_http` | **`chatroom-server` 暂存区 $\rightarrow$ 节点 `tmp` 区**：通过 `wasi:http` 流式拉取 `download_url` 写入 `.part` 临时文件并原子重命名（严禁写入 `zone=workspace`） |

### 3.2 大文件分块传输协议（`internal-stage` 与 `internal-distribute`）

1. **下载 / 预载（节点 WASM $\xrightarrow{\text{PUT}}$ `chatroom-server` 暂存区）**：
   - 携带头 `x-upload-token: <upload_token>`，每请求失败自动重试最多 3 次。
   - 文件 `<= 4 MB`：单次 `PUT /api/v1/ext/workspace_fs/internal-stage/{stage_id}` 直接完成并落盘 `Ready`。
   - 文件 `> 4 MB`：按 `4 MB` 块切片依次 `PUT ...?offset={offset}`，全部完毕后发送 `POST ...?complete=1` 触发服务器原子 `rename(.part -> .bin)`；异常中断时发送 `POST ...?failed=1`。

2. **分发 / 上传落地（`chatroom-server` 暂存区 $\xrightarrow{\text{GET}}$ 节点 WASM）**：
   - 携带头 `x-distribute-token: <download_token>`，调用 `GET /api/v1/ext/workspace_fs/internal-distribute/{dist_id}` 流式下载写入目标 `room_tmp_dir`（同时 `chatroom-server` 在读取流侧实时统计 `distributed_bytes` 供前端进度条展示）。
   - 节点完整原子落盘后回发 `POST ...?complete=1`（失败发 `POST ...?failed=1` 附带错误详情）。
