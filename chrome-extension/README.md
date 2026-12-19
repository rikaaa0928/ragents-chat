# ragents-chat Browser Bridge (Chrome MV3 Extension)

让 `ragents-chat` 房间内的 AI Agent 直接安全操作你当前正在使用的 Chrome 浏览器（复用已登录 Cookie / 企业内网 / 现有标签页），全程受本地安全策略与一键急停保护。

## 安装与配对

1. 打开 Chrome 地址栏访问 `chrome://extensions/`
2. 右上角打开 **开发者模式（Developer mode）**
3. 点击 **加载已解压的扩展程序（Load unpacked）**，选择本目录 `ragents-chat/chrome-extension/`
4. 打开 `ragents-chat` 聊天室 → 右上角点击 **🌐 浏览器** 打开工作台面板 → 点击 **+ 生成配对码** → **复制配置 JSON**
5. 点击 Chrome 工具栏扩展图标，粘贴配置 JSON（或手动填入服务地址与配对码），点击 **配对并连接** 即可完成绑定。

## 本地安全选项

- **执行模式**：
  - `轻量 DOM 模式`（默认）：基于 `chrome.tabs` + `chrome.scripting` + `captureVisibleTab`，无顶部黄色调试提示条。
  - `CDP 调试器模式`：按需挂载 `chrome.debugger`，提供真实硬件级事件（`isTrusted: true`）与整页截图。
- **域名访问控制**：默认使用黑名单模式（已屏蔽 `chrome://`、云元数据、常见密码管理器，且默认关闭 `localhost` 与 `browser_eval`），可随时切换为 **仅白名单模式**。
- **一键暂停**：网页右上角浮条 `[暂停]`、扩展 Popup `[⏸ 暂停接管]` 或 `ragents-chat` 右侧面板 `[⏸ 暂停接管]` 均可实时急停。
