# `ragents-chat` · 多智能体协同聊天室

`ragents-chat` 是基于 [`ragents`](https://github.com/rikaaa0928/ragents) 构建的 **AI 多智能体协同聊天室与实时透视控制台**，支持单聊/群聊无缝切换、`@Manager` 专家招募、房间级节点亲和与目录穿透、大文件服务器中转分发、Agent 内部 Session 实时透视、多层级权限审批与定时任务。

---

## 1. 快速构建与部署

### 1.1 本地源码构建

前置条件：Rust + `wasm32-wasip2` target、`Node.js` + `pnpm`。

```bash
# 1. 构建单文件前端页面 (产物为 web/dist/index.html)
cd web && pnpm install && pnpm run build && cd ..

# 2. 编译节点侧聊天室 WASM 插件 (ragent_chatroom_extension.wasm)
./scripts/build-chatroom-wasm.sh

# 3. 编译并运行测试
cargo build --release -p chatroom-server
cargo test -p chatroom-server
```

### 1.2 Docker Compose 全栈启动

```bash
# 1. 打包 ./bundle 下的配置文件与全量 .wasm 插件（需同级存在已编译的 ../ragents 或设置 RAGENTS_SRC_DIR）
./scripts/prepare-bundle.sh

# 2. 启动 ragents-apiserver、ragents-daemon 与 ragents-chat
RAGENTS_AUTH_TOKEN="<YOUR_CLUSTER_TOKEN>" \
RAGENTS_CHAT_AUTH_TOKEN="<YOUR_WEB_ADMIN_TOKEN>" \
RAGENTS_BASE_URL="https://your-openresponses-endpoint.example.com/v1" \
RAGENTS_API_KEY="<YOUR_API_KEY>" \
RAGENTS_MODEL="gemini-3.8-flash" \
docker compose up -d
```

---

## 2. 启动参数与环境变量

`ragents-chat` 二进制主要参数如下：

| 参数 | 环境变量 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `--listen` | — | `127.0.0.1:8090` | HTTP 服务与 Web UI 监听地址 |
| `--callback-url` | — | `http://<listen>` | 供计算节点上 `ragent_chatroom_extension.wasm` 回调及文件直传的服务外网/内网基地址 |
| `--db` | — | `.ragents-chat/chatroom.sqlite` | 聊天室领域 SQLite 数据库路径 |
| `--auth-token` | `RAGENTS_CHAT_AUTH_TOKEN` | 无 | 开启 Web 登录鉴权并作为初始 `admin` 访问口令 |
| `--ragents-url` | `RAGENTS_SERVER_URL` | `http://127.0.0.1:8080` | 上游 `ragents-apiserver` 地址 |
| `--ragents-token` | `RAGENTS_AUTH_TOKEN` | 无 | 访问上游 `ragents-apiserver` 的集群 Bearer Token |
| `--default-model` | `RAGENTS_MODEL` | `gpt-4.1-mini` | `@Manager` 及新建房间/成员的默认模型 |

---

## 3. 主要功能用法

- **单聊与群聊统一**：新建聊天室默认带 1 个助手 Agent（单聊输入框自动附带 `@`，直接输入即可对话）；可随时输入 `@Manager <需求>` 或在右侧「成员」面板手动招募更多专家自动升级为多 Agent 群聊。
- **消息投递与 `@` 规则**：显式 `@Agent` 会即时投递至实时队列唤醒目标；聊天室还支持空闲主动窥屏（在顶栏「**治理** $\rightarrow$ **窥屏**」切换 `全局全闲` / `单人空闲` 模式与触发概率）、房内公共提示词/分工表（`治理` $\rightarrow$ `公告`）、以及未投递暂存池撤回（`治理` $\rightarrow$ `暂存`）。
- **右侧合并工作台（Workbench）**：整合 **透视**（实时思考流、工具调用 YAML、Token、持久化 `Realtime`/`Pending` 双队列撤回、后台运行中进程列表与手动停止、5 级权限交互审批与拒绝附加意见、规则撤销、定时任务管理）、**成员**、**轨迹** 与 **文件** 四个切换视图。
- **跨公网文件穿透**：在工作台「文件」标签或输入框粘贴/附件上传时，大文件先经由 `ragents-chat` 暂存区中转再与节点 `chatroom` WASM 分块同步（支持节点「工作目录」与「房间临时目录」双区切换及失败断点重试）。
- **多用户 Token 权限控制（`token_acl`）**：管理员可通过左下角用户管理扩展为成员分配独立 Token，并限制其可访问的 Node、工作区路径前缀及最高权限审批粒度。

---

## 4. 文档导航

- **[领域设计与策略调优记录 (docs/DESIGN.zh-CN.md)](./docs/DESIGN.zh-CN.md)**：房间与窥屏状态机、`@Manager` 单点交接规则及多智能体协作调优日志。
- **[模块与接口文档 (docs/interfaces/README.md)](./docs/interfaces/README.md)**：`chatroom-server` 扩展网关、前端动态槽位、HTTP/SSE 接口、WASM 回调及与 `ragents` 基座交互契约。
- **[开发守则与联调流程 (docs/AGENTS.md)](./docs/AGENTS.md)**：三方贡献者可复制为本仓根目录 `AGENTS.md` 供自己的 Coding Agent 参考（根目录 `/AGENTS.md` 已加入 `.gitignore`，不会误提交）。
