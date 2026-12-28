# `ragents-chat` 领域状态机与多智能体协作策略设计

本文档记录 `ragents-chat` 特有的**聊天室领域模型、调度状态机及多智能体协作策略演进与未来微调方向**；完整的模块接口、HTTP/SSE API 与扩展协议参见 [docs/interfaces/README.md](./interfaces/README.md)。

---

## 1. 核心领域模型与调度状态机

### 1.1 统一 `Room` 与计算亲和性
系统只有 `Room` 一种容器（单聊为 `agent_count == 1` 的特例）：
- **`Pinned` 房间（`node:workspace_path`）**：房间及所有成员绑定指定节点与工作区目录，并挂载房间共享临时目录 `/tmp/ragents/rooms/<room_id>`（`extra_tmp_dirs`）与 Agent 私有 `$TMPDIR`。
- **`Floating` 房间**：黏性绑定一台健康在线节点，并以 `/tmp/ragents/rooms/<room_id>` 作为统一工作区与文件穿透根目录；当原绑定节点离线且有新消息或任务触发时自动容灾漂移至健康节点，或支持在顶栏手动切换绑定节点。

### 1.2 未投递暂存池 vs `ragent-base` 双队列
- **`RoomPendingPool`（房间级未投递暂存池）**：维护所有尚未推送给各 Agent（`last_delivered_seq < room.last_msg_seq`）的公开消息，人类可在工作区「治理 $\rightarrow$ 暂存池」面板随时撤回**用户自己发出且尚未被任何 Agent / Manager 投递或查询消费**的消息（非用户消息及已被消费的消息不可撤回）。
- **按需推入 `ragent-base` 双队列**：
  - **显式 `@mention`（或单聊人类直发消息）** $\rightarrow$ 推入 `Realtime` 队列并带 `enabled_tools: ["chatroom_speak"]`（即使目标正在禁言窥屏也能在 Turn 间隙立即唤醒并恢复发言权）。
  - **空闲窥屏（`Idle Peek`）** $\rightarrow$ 按概率投递至 `Pending` 队列，根据是否允许插嘴显式附带 `enabled_tools: ["chatroom_speak"]` 或 `disabled_tools: ["chatroom_speak"]`（物理禁言）。
  - **定时任务（`chatroom_schedule`）** $\rightarrow$ 默认按 `pending` 模式等待当前主任务完成后独立开启 `Activation`（也支持在创建/管理时指定 `realtime`）。
  - **异常断点重试（`Retry`）** $\rightarrow$ 仅重发未读队列或调用 `resume_session` 闭合悬挂 `FunctionCallOutput`，**绝不注入伪造用户文本**。

### 1.3 空闲窥屏（`Idle Peek`）与连续发言熔断（`Loop Guard`）
- **双模式触发（`PeekIdleMode`）**：
  - `global`（默认）：房间内所有参与 Agent 全部空闲后统一防抖调度新一轮窥屏；
  - `per_agent`：只要某个 Agent 自身空闲且存在可计数未读消息（自动剔除 `@Manager` 对话、`System` 通知及自己发送的消息）即可独立调度。
- **概率插嘴与收敛**：对候选成员结合 `peek_enabled`、`interject_enabled` 与 `peek_probability` / `mute_probability` 决定是否授予 `chatroom_speak` 权限；高优先级候选逐个唤醒，一旦有人插嘴立即终止本轮剩余队列并围绕新上下文重新调度。
- **防无限接力（`Loop Guard`）**：人类发言清零 `consecutive_agent_msgs`，Agent 发言递增计数；当 `max_agent_relay_depth > 0` 且达到上限时暂停自动接力，支持人类手动点击「继续讨论」复位恢复。

### 1.4 公共 Prompt（`room_prompts`）、`@Manager` 招募与压缩追踪
- **`room_prompts: Vec<String>`**：`[0]` 专用于成员名录与分工（仅 `@Manager` 与 UI 可改），`[1..N]` 为房间公告（`@Manager`、核心主导 `agents[0]` 与 UI 可改），支持 `expected_version` 乐观锁（冲突 `409`），统一由 `chatroom.wasm` 拼入 `<room_prompt>` 系统提示词。
- **`@Manager` 独立权威与单点交接**：工作 Agent 通过 `@Manager` 询问房间/成员详情（`@Manager` 调用只读工具 `chatroom_room_info` 查询实时全貌）；招募完毕后 `@Manager` 仅 `@` 呼叫它的主导 Agent（或默认首位成员 `agents[0]`），避免全员同时开机抢话。
- **三会话压缩无缝追随**：消费 `ragents-apiserver` 的 `SessionCompacted` 事件自动更新 `RoomAgent.active_session_id` 与 `session_chain_json`，透视 SSE 在 `follow_latest` 模式下自动切换至新 Session。

---

## 2. 多智能体协作策略演进与调优记录

本节沉淀在真实多智能体协作场景中验证有效的交互规则，以及暂缓保留的未来调优方案。

### 2.1 已落地的核心协作准则

1. **解耦「点名派活 (`mentions`)」与「正文提及 (`content`)」**
   - 人类发言仍解析正文中的 `@Name`；
   - Agent 调用 `chatroom_speak` 时，**严格只以工具参数 `mentions` 数组作为后台唤醒依据**（并过滤自我 `@`），正文中致谢或引用 `@队友` 仅作文本展示，彻底消除多重 `@` 与误唤醒。前后两端自动剥离正文开头重复的 `@Name` 前缀。
2. **严格 `@` 纪律、静默签收（`Observed.`）与只发增量**
   - `<chatroom_protocol>` 明确约定：`mentions` 等同于派活指令，无任务不 `@`；严禁发送“收到/已签收/待命”等无增量客套话，无需补充时直接不调用 `chatroom_speak` 输出 `Observed.` 结束回合；历史记录全员可见，禁止反复复读全文总结。
3. **按 Activation 与实时互动精确监督发言（`AgentSpeakSupervision` + 双语按需 Auto-Nudge）**
   - 所有由人类、Agent 或 `@Manager` 直接点名触发的 `Activation`（及非互动 `Idle Peek`/`Schedule`/`BackgroundProcessExited` 运行中途通过 `RealtimeMessagesDrained` 吸收了用户/Agent 实时消息的 `Activation`），均按 `ActivationId` 独立绑定监督态并在会话压缩时无缝延续；纯旁观/定时/后台唤醒回合不纳入监督。
   - 若本轮正常完成且未调用 `chatroom_speak`（也不包含 `chatroom_enter_room` 切换），系统从简短中英双语话术池随机抽取（避开连续同句）发送最多 1 次轻量按需 Auto-Nudge：明确提示按需调用，确实无需公开发言时可直接静默结束，绝不二次催促。
4. **默认主导 Agent 与单点交接（`Default Room Lead`）**
   - 房间第一位成员（`agents[0]`）作为默认协调主导；`@Manager` 招募完团队后只交接给主导 Agent 统一拆解派活，消除群聊冷启动并发冲突。
5. **私密暗语通道（`visible_to`）**
   - `chatroom_speak` 与 `room_messages` 支持 `visible_to: Vec<String>`：非空时仅对发送者、指定白名单 Agent 及人类上帝视角可见（其余 Agent 的未读拼装在物理上跳过该消息），支撑非对称信息博弈与秘密协作场景。
6. **无可用 Skill 时自动隐藏 `load_skill` 工具**
   - `skills` 扩展仅在工作区或全局目录扫描到至少一个 Skill 时才注册 `load_skill`，减少模型幻觉调用。

---

### 2.2 暂缓实施的未来调优备选策略

以下策略经评估当前暂不默认启用，后续如在超密集高频群聊中观察到并发冗余可按切入点开关启用：

1. **备选策略 A：思考中防重入 / 未读 `@` 合并投递（Thinking-State Direct-Mention Debounce）**
   - **现状**：当目标 Agent 处于运行中时，新的 `@` 立即通过 `Realtime` 队列在下一 Turn 注入。面对多个独立提问时能给出逐一响应；仅在短时连续连发多条碎消息时可能让同一 Agent 连续调用两次 `chatroom_speak`。
   - **未来切入点**：在 `RoomCoordinator` 的直接点名投递分支判断 `runtime_state`：若处于忙碌态且开启合并模式，先挂起标记而不推入 `Realtime`，待当前 `Activation` 结束时把期间 `last_delivered_seq..=last_msg_seq` 合并为一条 `Pending` 任务投递。
2. **备选策略 B：单条消息多目标 `@` 顺序接力队列（Sequential Multi-Mention Relay Queue）**
   - **现状**：同一消息 `mentions` 包含多个 Agent 时并发唤醒（在分工明确场景下可使端到端延迟减半）。
   - **未来切入点**：为房间增加可选字段 `sequential_mention_relay: bool`（默认 `false`）：开启时只先唤醒 `mentions[0]`，其余目标暂存房间级接力队列，待前一位完成 `ActivationCompleted` 后自动携带其刚发出的群消息唤醒下一位，避免职责重叠角色同时闭门输出重复内容。
