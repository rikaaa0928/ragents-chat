# `ragents-chat` 模块与扩展接口总览

本目录按模块与交互边界拆分描述 **`ragents-chat` 多智能体聊天室应用层** 各个模块的**扩展接口**与**模块间交互接口**（每个部分单独一个文件）。

> **边界约定**：本目录只总结「**各模块自身的扩展接口**」及「**模块与模块之间的交互接口**」，不总结扩展插件彼此之间的接口。
>
> 底层调度与安全执行基座（`ragents-apiserver` / `ragents-client` / `ragents-daemon` / `ragents-core`）接口文档见 `../../../ragents/docs/interfaces/README.md`。

---

## 1. 模块拓扑

```text
  ┌──────────────────────────┐        HTTP REST + SSE (/api/v1/*)         ┌──────────────────────────┐
  │       web (React UI)     │ ◄────────────────────────────────────────► │     chatroom-server      │
  │  扩展: ExtensionSlotHost  │        /api/v1/ext/{plugin_id}/*           │  (领域 SSOT + 编排网关)    │
  │  (ES Module 动态槽位宿主) │                                            │  扩展: ChatExtensionHost  │
  └──────────────────────────┘                                            └──────┬──────────┬────────┘
                                                                                 │          ▲
                     RagentsHttpClient REST + /api/v1/watch SSE                  │          │
                     (Session / 双队列 / NodeExtensionCall / Process)            │          │ wasi:http 直连回调
                                                                                 ▼          │ (/api/v1/internal/* &
                                                                 ┌───────────────────┐      │  internal-stage/distribute)
                                                                 │ ragents-apiserver │      │
                                                                 │   (底层控制面)     │      │
                                                                 └─────────┬─────────┘      │
                                                                           │                │
                                                                           ▼                │
                                                            ┌───────────────────────────────────┐
                                                            │   ragent_chatroom_extension.wasm  │
                                                            │  (节点沙箱内 tools.call & node.call)│
                                                            └───────────────────────────────────┘
```

---

## 2. 文档目录索引

### 第一部分：模块扩展接口
| 文件 | 所属模块 | 核心内容 |
| :--- | :--- | :--- |
| [01-chatroom-server-extension-interfaces.md](./01-chatroom-server-extension-interfaces.md) | `chatroom-server` | `ChatExtensionHost` 后端扩展网关、`ExtensionManifestResponse` / `UiContribution` 清单协议、`ChatPrincipal` 权限上下文、`/api/v1/ext/{plugin_id}/*` 路由规范 |
| [02-web-extension-slot-interface.md](./02-web-extension-slot-interface.md) | `web` | `ExtensionSlotHost` 前端动态 ES Module 插件槽位接口、`mount(container, hostCtx)` 契约、`auth.login` / `sidebar.footer` / `room.right_column` / `composer.toolbar` 四类槽位及 `embedded` 工作台集成模式 |

### 第二部分：模块间交互接口
| 文件 | 交互双方 | 核心内容 |
| :--- | :--- | :--- |
| [03-chatroom-server-and-web-api.md](./03-chatroom-server-and-web-api.md) | `chatroom-server` $\leftrightarrow$ `web` | 聊天室管理、`room_prompts`、成员招募、消息与未投递暂存池、双队列透视与撤回、权限审批与撤销、定时任务、后台进程、`ChatroomEvent` 与 Inspector SSE 事件流 |
| [04-chatroom-server-and-wasm-callbacks.md](./04-chatroom-server-and-wasm-callbacks.md) | `chatroom-server` $\leftrightarrow$ `ragent_chatroom_extension.wasm` | 激活期工具回调 `/api/v1/internal/*`、空闲期 `node.call` 文件穿透指令与服务器暂存区直传端点（`internal-stage` / `internal-distribute`）、`ChatroomPluginConfig` 下发契约 |
| [05-chatroom-server-and-ragents-base.md](./05-chatroom-server-and-ragents-base.md) | `chatroom-server` $\leftrightarrow$ `ragents` 基座 | `Session` 与 `RoomAgent` 映射、`Realtime` / `Pending` 双队列投递与 `QueueToolPolicy` 工具动态开关、`/api/v1/watch` SSE 消费与故障漂移调度 |
