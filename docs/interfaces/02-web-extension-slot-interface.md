# 02 · `web` 前端动态扩展槽位接口（`ExtensionSlotHost`）

- **对应源码**：`web/src/components/ExtensionSlotHost.tsx`、`web/src/types.ts`、`crates/chatroom-server/src/extensions/{token_acl_ui.js,workspace_fs_ui.js}`
- **设计定位**：`ragents-chat` 前端采用 **原生浏览器动态 ES Module 导入（`import(/* @vite-ignore */ contribution.entry_url)`）** 加载服务端声明的 UI 插件，避免前端硬编码具体扩展组件逻辑，实现与后端扩展的独立热升级与权限隔离。

---

## 1. 扩展槽位声明（`slot`）与权限过滤

`web` 在启动时拉取 `GET /api/v1/extensions/manifest` 并根据当前登录用户 `principal.is_admin` 过滤 `require_admin` 项，将匹配的 `UiContribution` 挂载到对应的视觉锚点：

| `slot` 枚举值 | 宿主位置与触发方式 | 内置消费者示例 |
| :--- | :--- | :--- |
| `auth.login` | 认证未通过时的全屏登录模态框主体 | `token_acl.login` |
| `sidebar.footer` | 左侧边栏底部扩展入口按钮点击后弹出的模态框 | `token_acl.admin` |
| `room.right_column` | 右侧统一工作台（Workbench）内的插件标签页（如 `ext:workspace_fs.panel`） | `workspace_fs.panel` |
| `composer.toolbar` | 底部聊天输入工具栏按钮与附件/粘贴回调区域 | `workspace_fs.composer_image` |

---

## 2. ES Module 导出签名与 `hostCtx` 宿主上下文

每个扩展前端脚本（`entry_url`）必须导出标准异步 `mount` 函数：
```ts
export async function mount(container: HTMLElement, hostCtx: ExtensionHostContext): Promise<void>;
```

### 2.1 `ExtensionHostContext` 契约字段
`ExtensionSlotHost.tsx` 每次挂载时向插件注入如下只读状态与宿主能力回调：

| 属性 / 方法 | 类型 | 说明 |
| :--- | :--- | :--- |
| `slot` | `string` | 当前挂载的槽位标识（同一 `ui.js` 可据此分支渲染不同 UI，如 `token_acl_ui.js` 同时服务 `auth.login` 与 `sidebar.footer`） |
| `embedded` | `boolean` | **统一工作台嵌入标识**：在右侧合并工作台标签页内挂载时固定为 `true`；扩展面板应隐藏自身重复的 52px 顶栏和独立关闭按钮 |
| `theme` | `'light' \| 'dark'` | 当前界面明暗主题（插件使用 CSS 变量 `--bg-surface` / `--text-primary` / `--border-subtle` 自动适配） |
| `principal` | `ChatPrincipal \| null` | 当前已认证用户身份及权限上下文 |
| `room` | `Room \| null` | 当前选中的房间对象（包含 `node_id`、`workspace_path`、`room_tmp_dir` 等） |
| `agents` | `RoomAgent[]` | 当前房间成员列表 |
| `clusterNodes` | `ClusterNode[]` | 当前集群在线/离线节点快照 |
| `extFetch` | `(subpath: string, init?: RequestInit) => Promise<any>` | **域隔离请求代理**：自动拼接前缀 `/api/v1/ext/{plugin_id}{subpath}`，复用宿主登录态（Bearer Token / Cookie）与错误处理 |
| `insertComposerText` | `(text: string) => void` | 向主聊天输入框光标/末尾追加文本或路径引用（如将上传后的 `agent_path` 插入对话） |
| `onAuthSuccess` | `(token?: string) => Promise<void>` | 登录类插件验证通过后通知宿主完成 Cookie 持久化并重新拉取全局数据 |
| `showError` | `(msg: string) => void` | 触发宿主统一错误提示横幅 |
| `close` | `() => void` | 关闭当前所在弹窗或收起当前扩展工作台标签 |

---

## 3. 生命周期与重挂载规则

- `ExtensionSlotHost` 通过 `useEffect` 监听 `[contribution.entry_url, contribution.plugin_id, slot, embedded, room?.room_id, principal?.user_id]` 变化自动重新执行 `mount(el, hostCtx)`（并携带 `cancelled` 保护避免竞态覆写）。
- 当 `composer.toolbar` 槽位内的插件需要接收输入框剪贴板粘贴或拖拽文件时，可通过全局 DOM 自定义事件或向目标输入框挂载统一事件钩子，再经 `extFetch('/rooms/{room_id}/upload-raw?...')` 完成异步上传并将 `agent_path` 回写至 `insertComposerText`。
- 为保护原始二进制文件上传，调用方通过 `extFetch` 发送 `Blob` / `File` 作为 `body` 时，宿主 `apiFetch` 严禁擅自覆盖 `Content-Type` 为 `application/json`。
