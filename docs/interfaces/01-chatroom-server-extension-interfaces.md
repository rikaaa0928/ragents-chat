# 01 · `chatroom-server` 后端扩展网关接口

- **对应源码**：`crates/chatroom-server/src/extensions/{mod.rs,token_acl.rs,workspace_fs.rs}`、`crates/chatroom-server/src/http.rs`
- **设计定位**：`chatroom-server` 通过 **`ChatExtensionHost`** 向内置及可插拔业务模块提供统一的「**HTTP 路由网关 + 身份访问控制上下文 + UI 清单发现**」宿主框架。该接口保持领域服务器自身的中立调度职责，避免核心路由表与具体扩展实现硬编码耦合。

---

## 1. 清单发现与统一分发网关

### 1.1 扩展清单端点：`GET /api/v1/extensions/manifest`
无需携带认证即可访问，用于向 `web` 前端宣告认证策略与可挂载 UI 插件：
```rust
pub struct ExtensionManifestResponse {
    pub auth_required: bool,             // 是否开启全局 Token 认证
    pub auth_mode: String,               // "token" | "none"
    pub auth_plugin_id: Option<String>,  // 当前为 Some("token_acl")
    pub contributions: Vec<UiContribution>,
}

pub struct UiContribution {
    pub plugin_id: String,
    pub id: String,
    /// "auth.login" | "sidebar.footer" | "room.right_column" | "composer.toolbar"
    pub slot: String,
    pub title: String,
    pub icon: String,
    pub require_admin: bool,
    pub entry_url: String, // 例如 "/api/v1/ext/workspace_fs/ui.js"
}
```

### 1.2 扩展 HTTP 网关：`ANY /api/v1/ext/{plugin_id}/{*subpath}`
- 路由层显式关闭请求体大小限制（`DefaultBodyLimit::disable()`），以支持大文件二进制直传流。
- 网关层负责以下前置统一处理后，调用 `ChatExtensionHost::dispatch_http(plugin_id, method, subpath, &query, &headers, principal, body)`：
  1. 提取 Bearer / Cookie Token 并经 `authenticate_token` 解析 `Option<ChatPrincipal>`；
  2. 匿名公开资源（如 `ui.js`）及持一次性 `x-upload-token` / `x-distribute-token` 的节点回调允许按扩展自身规则校验放行；其余管理/房间操作路由要求 `principal.is_some()` 并检验 `principal.can_access_room(...)`。

---

## 2. 身份与权限访问控制上下文：`ChatPrincipal`

由认证扩展签发并贯穿整个 `chatroom-server` 核心路由及所有业务扩展：
```rust
pub struct ChatPrincipal {
    pub user_id: String,
    pub username: String,
    pub display_name: String,
    pub is_admin: bool,
    pub allowed_nodes: Option<Vec<String>>, // None=无限制；"__floating__" 代表允许浮动房间
    pub node_workspace_prefixes: BTreeMap<String, Vec<String>>, // 节点 -> 允许路径前缀列表
    pub max_approval_scope: String, // "once" | "session" | "workspace" | "node"
}
```
核心方法约束：
- `can_access_node(node_id)`：校验当前用户是否可调度/浏览指定计算节点或浮动模式。
- `can_access_workspace(node_id, workspace_path)`：按节点前缀限制用户可浏览与绑定 Pinned 房间的目录范围。
- `can_access_room(room, agents)`：综合房间绑定节点/工作区及成员的 `SchedulingMode::Pinned` 路径校验整间访问权。
- `can_approve_decision(decision)`：基于 `max_approval_scope` 限制普通成员的最高审批持久范围（如仅到 `session`，禁止提权批出 `workspace` 或 `node` 级白名单）。

---

## 3. 内置扩展通过网关暴露的子路径契约

### 3.1 `token_acl`（`/api/v1/ext/token_acl/*`）
| 方法与子路径 | 鉴权要求 | 功能说明 |
| :--- | :--- | :--- |
| `GET /ui.js` | 公开 | 返回 ES Module 前端认证与用户管理界面 (`token_acl_ui.js`) |
| `GET /me` | 已登录用户 | 返回当前 `ChatPrincipal` 描述 |
| `GET /users` | Admin | 返回 `{ users: Vec<AclUserRecord>, cluster_nodes: Vec<Node> }` |
| `POST /users` | Admin | 创建用户 Token 及节点/目录/审批上限 ACL |
| `PATCH /users/{user_id}` | Admin | 修改用户配置（`admin` 不可降级） |
| `DELETE /users/{user_id}` | Admin | 删除用户（`admin` 不可删除） |

### 3.2 `workspace_fs`（`/api/v1/ext/workspace_fs/*`）
| 方法与子路径 | 鉴权要求 | 功能说明 |
| :--- | :--- | :--- |
| `GET /ui.js` | 公开 | 返回 ES Module 文件穿透与附件上传插件 (`workspace_fs_ui.js`) |
| `GET /rooms/{room_id}/list?zone=workspace\|tmp&path=...` | 房间访问权 | 唤醒节点 `chatroom` WASM 列出目录，并合并返回 `staged_files` 与 `distributing_files` 状态 |
| `GET /rooms/{room_id}/read?zone=...&path=...` | 房间访问权 | 在线文本预览（上限 `512 KiB`）与 MIME/UTF-8 识别 |
| `POST /rooms/{room_id}/stage?zone=...&path=...` | 房间访问权 | 触发大文件从节点分块预载到 `chatroom-server` 本地暂存区（2 小时 TTL） |
| `GET /rooms/{room_id}/stage-status?stage_id=...` | 房间访问权 | 查询服务器暂存预载进度（`uploading` / `ready` / `failed`） |
| `GET /rooms/{room_id}/raw?zone=...&path=...&download=0\|1` | 房间访问权 | 从 `chatroom-server` 暂存区高速流式响应文件（未预载时先触发同步等待至 Ready） |
| `PUT /rooms/{room_id}/upload-raw?filename=...&sub_dir=...&dedupe=0\|1` | 房间访问权 | 接收浏览器原始二进制流写入暂存区，随即异步唤醒节点拉取至房间 `tmp` 目录 |
| `GET /rooms/{room_id}/distribute-status` | 房间访问权 | 轮询浏览器上传文件向计算节点的后台分发进度 |
| `POST /rooms/{room_id}/distribute-retry?dist_id=...` | 房间访问权 | 断网重传时无需浏览器重传，直接从服务器暂存区重触发节点拉取 |
| `PUT/POST /internal-stage/{stage_id}` | `x-upload-token` | 节点 `.wasm` 插件分块 (`4 MB`) 直传暂存区内部端点 |
| `GET/POST /internal-distribute/{dist_id}` | `x-distribute-token` | 节点 `.wasm` 插件从暂存区流式拉取文件内部端点 |
