# Agent WeChat

[English](README.md) | 简体中文

**基于 [thisnick/agent-wechat](https://github.com/thisnick/agent-wechat) 的 Fork，围绕其桌面端进行二次开发，把个人微信打造成个人工作台。**

个人微信解决了聊天，但缺少企业微信、飞书、钉钉里常用的应用层：待办、日报、AI 助手，以及把这些串联起来的工作台。本项目保留上游原生的微信桌面端与本地 Hub 作为底座，聚焦其上的二次开发——可扩展的微信应用平台、开箱即用的工作台应用和消息推送。目标是让个人微信拥有媲美企业微信、飞书、钉钉的使用体验，同时坚持本地优先，并让应用数据与微信 Profile 保持分离。

[新增能力](#新增能力) · [构建与运行](#构建与运行) · [开发微信应用](#开发微信应用) · [与上游的关系](#与上游的关系)

## 新增能力

| 能力 | 说明 |
| --- | --- |
| **工作台** | 左侧导航栏中的账号级工作空间，提供快捷应用、精选应用与独立应用视图。当前已启用待办和日报，其他应用入口显示为即将推出。 |
| **AI 助手** | 聊天右侧边栏中的助手，由 DeepSeek Harness（`dsh`）驱动。可总结会话、提取待办、起草回复（仅插入输入框，不会自动发送）、附带最近消息作为上下文、引用单条消息、切换模型、管理会话并审批工具调用。 |
| **日报** | 可在聊天侧边栏为当前会话生成日报，也可在工作台生成覆盖当天全部聊天的账号级总日报，包含摘要、要点与建议待办。历史日期保持只读可查，建议待办可一键加入待办。 |
| **待办** | 每个聊天的侧边栏待办面板、消息菜单中的 **添加到待办**，以及工作台中汇总全部聊天的待办列表与筛选。 |
| **消息推送** | 桌面端 **设置 → 消息推送** 会把每条新的实时入站消息以 JSON（`type: "message.committed"` 加消息正文）POST 到配置的 HTTP Webhook，支持失败重试并展示投递状态。它可以作为自建机器人与自动化流程的入口，接入企业微信、飞书、钉钉风格的推送工作流。 |
| **应用平台** | 独立的 Rust `apps-service`（axum + SQLite）承载应用模块，支持按应用迁移与作用域隔离。桌面端将其作为内置 sidecar 启动，并通过 IPC 代理 API 请求；浏览器或远程部署可通过 HTTP 访问同一服务，实现多端同步。前端只需在注册表中登记一次，应用即可出现在聊天头部侧边栏、消息菜单和工作台中。 |

应用注册表中已预留链接、文件、笔记等"即将推出"入口。后续方向是持续扩展工作台应用套件，把日常微信聊天沉淀为待办、总结与助手工作流，同时不替换用户已经习惯的微信客户端。

## 构建与运行

### 从源码构建桌面端

环境要求：Node.js 24+、pnpm 9.15.4、Rust 1.93.1（含 rustfmt 与 clippy），以及对应平台的 [Tauri 依赖](https://v2.tauri.app/start/prerequisites/)。上游提供的预构建安装包不包含本 Fork 的应用，因此请从本仓库构建桌面端。

```bash
# 示例：macOS Apple silicon
TARGET=aarch64-apple-darwin
pnpm install --frozen-lockfile
pnpm --filter @agent-wechat/shared build
cargo build --release --locked --manifest-path packages/native-client-rust/Cargo.toml --target "$TARGET" -p wx-native
cargo build --release --locked --target "$TARGET" --manifest-path packages/apps-service/Cargo.toml
pnpm --filter @agent-wechat/desktop prepare:sidecars --target "$TARGET"
pnpm --filter @agent-wechat/desktop app:build --target "$TARGET" --bundles app
```

| 平台 | `TARGET` | `--bundles` |
| --- | --- | --- |
| macOS，Apple silicon | `aarch64-apple-darwin` | `app` 或 `dmg` |
| Windows，x64 | `x86_64-pc-windows-msvc` | `nsis` |
| Windows，ARM64 | `aarch64-pc-windows-msvc` | `nsis` |
| Linux，x64 | `x86_64-unknown-linux-gnu` | `deb` |
| Linux，ARM64 | `aarch64-unknown-linux-gnu` | `deb` |

`prepare:sidecars` 会复制 `wx` 与新构建的 `apps-service`，并下载经过 SHA-256 校验的固定版本 FFmpeg 与 FFprobe。

启动应用后选择 **使用此设备**，添加微信账号并在手机上确认登录。应用可从聊天头部的应用菜单、右侧边栏、消息菜单和 **工作台** 打开。AI 助手需要安装 `@deepseek-ai/dsh` 并配置模型服务商；`apps-service` 会依次通过已保存设置、`APPS_DSH_BIN`、`PATH` 与常见安装位置查找 `dsh`。

桌面端生命周期、密钥环、通知与更新见 [packages/desktop/README.md](packages/desktop/README.md)；服务参数、路由、AI 助手配置与测试见 [packages/apps-service/README.md](packages/apps-service/README.md)。

### 无需微信账号预览界面

```bash
# 终端 1：应用后端
cargo run --manifest-path packages/apps-service/Cargo.toml -- --port 6180 --data-dir ./data --cors-origin http://127.0.0.1:5173

# 终端 2：使用合成聊天的客户端界面
pnpm install --frozen-lockfile
pnpm client:dev --seed
```

打开 `http://127.0.0.1:5173`。应用会连接真实的 `apps-service`，只有微信数据是合成的。

## 开发微信应用

```mermaid
flowchart LR
  subgraph DESKTOP["桌面端"]
    UI["client-ui<br/>工作台 · 侧边栏 · 消息菜单"]
    IPC["apps_service_request IPC 代理"]
    UI --> IPC
    UI --> HUB["本地微信 Hub"]
  end
  IPC --> SVC["apps-service sidecar<br/>todo · assistant · report"]
  UI -.->|"浏览器 / 远程 HTTP"| SVC
  SVC --> DB[("apps.db")]
```

一个应用由三部分组成：

| 部分 | 位置 | 需要做什么 |
| --- | --- | --- |
| **后端模块** | `packages/apps-service/src/apps/<id>/` | 实现 `AppModule`（`id`、`manifest`、`migrations`、`router`），表名使用 `<id>_` 前缀，按 `(serverId, accountId, threadId)` 隔离数据，并在 `src/apps/mod.rs` 中注册模块。 |
| **界面注册** | `packages/client-ui/src/apps/` | 添加 `AppDefinition` 并在 `registry.ts` 中注册。应用会出现在聊天头部的应用菜单与侧边栏中，可声明消息菜单动作，也可通过 `workplace-workspace.tsx` 的 `WORKPLACE_ENABLED_APPS` 提供工作台视图。 |
| **数据与传输** | `apps.db` / `apps-service` | 应用数据保存在 `apps.db`，不写入 `localStorage` 或官方微信 Profile。桌面端通过 `apps_service_request` 访问服务；浏览器和远程部署通过 HTTP 访问。 |

开发文档：

- [应用架构](docs/src/content/docs/zh-cn/apps/architecture.mdx)（[English](docs/src/content/docs/apps/architecture.mdx)）
- [应用开发](docs/src/content/docs/zh-cn/apps/develop.mdx)（[English](docs/src/content/docs/apps/develop.mdx)）
- [apps-service README](packages/apps-service/README.md)

## 与上游的关系

本项目 Fork 自 [thisnick/agent-wechat](https://github.com/thisnick/agent-wechat)。原生微信实现、本地 Hub、`wx` CLI 与 HTTP API、OpenClaw 集成以及桌面端基础壳来自上游，它们保留在仓库中并会定期合并上游更新。本 Fork 的改动主要集中在：

- `packages/apps-service/` —— 独立的 apps 后端，作为桌面端 sidecar 打包
- `packages/client-ui/src/apps/` 与 `packages/client-ui/src/workplace/` —— 应用注册表、侧边栏面板与工作台
- `packages/desktop/src-tauri/src/apps_service.rs`、`webhooks.rs` 与消息推送设置 —— sidecar 生命周期、IPC 代理与消息 Webhook
- `docs/src/content/docs/apps/` —— 应用架构与开发指南

基础客户端能力、CLI/API 用法以及与微信本身相关的说明，请参考[上游仓库](https://github.com/thisnick/agent-wechat)及其文档。与微信应用及桌面端增强相关的问题和改动请提交到本仓库。

## 许可证

Agent WeChat 采用 [MIT 许可证](LICENSE)发布。你可以使用、修改、分享和销售它，也可以用于商业产品，但须保留版权声明和许可声明。本软件不提供任何担保，作者不对因使用本软件产生的问题承担责任。

许可证只涵盖本项目的代码，不涵盖微信本身：

- Agent WeChat 是独立项目，并非由腾讯开发，也未获腾讯认可；本 Fork 除 Fork 关系外，与上游维护者没有隶属关系。
- 微信自身的条款仍适用于你的账号，微信可能会限制使用非官方客户端的账号。

第三方组件声明见 [THIRD_PARTY_NOTICES.txt](packages/cli/THIRD_PARTY_NOTICES.txt) 与 [OFL.txt](docs/demo/video/fonts/OFL.txt)。
