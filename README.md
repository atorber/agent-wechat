# Agent WeChat

English | [简体中文](README.zh-CN.md)

**A fork of [thisnick/agent-wechat](https://github.com/thisnick/agent-wechat) that turns the upstream desktop client into a personal workplace for WeChat.**

Personal WeChat covers chat, but it lacks the apps layer people rely on in WeCom, Feishu and DingTalk: todos, daily reports, an AI assistant and a workspace that ties them together. This fork keeps the upstream native WeChat desktop client and local hub as its foundation and focuses on secondary development on top of it — an extensible WeChat apps platform, built-in workplace apps and message push. The goal is to give personal WeChat a work-grade experience comparable to WeCom, Feishu and DingTalk while staying local-first and keeping app data separate from WeChat profiles.

[What this fork adds](#what-this-fork-adds) · [Build and run](#build-and-run) · [Develop an app](#develop-an-app) · [Relationship with upstream](#relationship-with-upstream)

## What this fork adds

| Capability | What it does |
| --- | --- |
| **Workplace** | Account-wide workspace in the left navigation rail with quick apps, featured apps and dedicated app views. Todo and Daily report are enabled today; other app entries are shown as upcoming. |
| **AI Assistant** | Side-panel assistant in a chat, powered by DeepSeek Harness (`dsh`). Summarize a conversation, extract todos, draft a reply (inserted into the composer, never sent automatically), attach recent messages as context, quote a message, switch models, manage sessions and approve tool calls. |
| **Daily report** | Generate a daily summary, key points and suggested todos for one chat from its side panel, or an account-wide report covering all chats of the day from Workplace. Past days stay available as read-only history, and suggested todos can be added to Todo in one click. |
| **Todo** | Per-chat todo panel, an **Add to Todo** action in the message menu, and a Workplace list that gathers todos across all chats with filters. |
| **Message push** | Desktop **Settings → Message push** posts each new live incoming message as JSON (`type: "message.committed"` plus the message body) to an HTTP webhook, with retries and delivery status. It is an entry point for your own bots and automations, including WeCom, Feishu and DingTalk style workflows. |
| **Apps platform** | A standalone Rust `apps-service` (axum + SQLite) hosts app modules with per-app migrations and scope isolation. The desktop app bundles it as a sidecar and proxies API calls over IPC; browser and remote deployments use the same service over HTTP for multi-device sync. The client UI registers an app once and surfaces it in the chat header side panel, message menus and Workplace. |

The app registry already lists Links, Files and Notes as upcoming entries. The direction is to keep growing the workplace app suite so everyday WeChat conversations turn into tasks, summaries and assistant workflows, without replacing the WeChat client people already use.

## Build and run

### Desktop app from source

Prerequisites: Node.js 24+, pnpm 9.15.4, Rust 1.93.1 with rustfmt and clippy, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. Prebuilt installers from upstream do not include the apps in this fork, so build the desktop app from this repository.

```bash
# Example target: macOS on Apple silicon
TARGET=aarch64-apple-darwin
pnpm install --frozen-lockfile
pnpm --filter @agent-wechat/shared build
cargo build --release --locked --manifest-path packages/native-client-rust/Cargo.toml --target "$TARGET" -p wx-native
cargo build --release --locked --target "$TARGET" --manifest-path packages/apps-service/Cargo.toml
pnpm --filter @agent-wechat/desktop prepare:sidecars --target "$TARGET"
pnpm --filter @agent-wechat/desktop app:build --target "$TARGET" --bundles app
```

| Platform | `TARGET` | `--bundles` |
| --- | --- | --- |
| macOS, Apple silicon | `aarch64-apple-darwin` | `app` or `dmg` |
| Windows, x64 | `x86_64-pc-windows-msvc` | `nsis` |
| Windows, ARM64 | `aarch64-pc-windows-msvc` | `nsis` |
| Linux, x64 | `x86_64-unknown-linux-gnu` | `deb` |
| Linux, ARM64 | `aarch64-unknown-linux-gnu` | `deb` |

`prepare:sidecars` copies `wx` and the freshly built `apps-service`, and downloads the pinned FFmpeg and FFprobe helpers with SHA-256 verification.

Open the app, choose **Use this device**, add a WeChat account and approve sign-in on your phone. Apps open from the chat header apps menu, the right side panel, message menus and **Workplace**. The AI Assistant needs `@deepseek-ai/dsh` installed and a model provider configured; `apps-service` finds `dsh` through the saved setting, `APPS_DSH_BIN`, `PATH`, then common install locations.

For desktop lifecycle, keyring, notifications and updates, see [packages/desktop/README.md](packages/desktop/README.md). For service flags, routes, AI Assistant configuration and tests, see [packages/apps-service/README.md](packages/apps-service/README.md).

### Preview the UI without a WeChat account

```bash
# Terminal 1: app backend
cargo run --manifest-path packages/apps-service/Cargo.toml -- --port 6180 --data-dir ./data --cors-origin http://127.0.0.1:5173

# Terminal 2: client UI with synthetic chats
pnpm install --frozen-lockfile
pnpm client:dev --seed
```

Open `http://127.0.0.1:5173`. The apps run against the real `apps-service`; only the WeChat data is synthetic.

## Develop an app

```mermaid
flowchart LR
  subgraph DESKTOP["Desktop app"]
    UI["client-ui<br/>Workplace · side panels · message actions"]
    IPC["apps_service_request IPC proxy"]
    UI --> IPC
    UI --> HUB["Local WeChat hub"]
  end
  IPC --> SVC["apps-service sidecar<br/>todo · assistant · report"]
  UI -.->|"browser / remote HTTP"| SVC
  SVC --> DB[("apps.db")]
```

An app has three parts:

| Part | Where | What to add |
| --- | --- | --- |
| **Backend module** | `packages/apps-service/src/apps/<id>/` | Implement `AppModule` (`id`, `manifest`, `migrations`, `router`), prefix tables with `<id>_`, isolate data by `(serverId, accountId, threadId)`, and register the module in `src/apps/mod.rs`. |
| **UI registration** | `packages/client-ui/src/apps/` | Add an `AppDefinition` and register it in `registry.ts`. It appears in the chat header apps menu and side panel, can add a message menu action, and can expose a Workplace view through `WORKPLACE_ENABLED_APPS` in `workplace-workspace.tsx`. |
| **Data and transport** | `apps.db` / `apps-service` | App state lives in `apps.db`, never in `localStorage` or the official WeChat profile. Desktop reaches the service over `apps_service_request`; browser and remote setups call it over HTTP. |

Guides:

- [App architecture](docs/src/content/docs/apps/architecture.mdx)
- [Develop an app](docs/src/content/docs/apps/develop.mdx)
- [apps-service README](packages/apps-service/README.md)

## Relationship with upstream

This repository is a fork of [thisnick/agent-wechat](https://github.com/thisnick/agent-wechat). Upstream provides the native WeChat implementation, the local hub, the `wx` CLI and HTTP API, the OpenClaw integration and the base desktop app; those remain in the repository and are merged from upstream regularly. This fork's work is concentrated in:

- `packages/apps-service/` — standalone apps backend, bundled as a desktop sidecar
- `packages/client-ui/src/apps/` and `packages/client-ui/src/workplace/` — app registry, panels and Workplace
- `packages/desktop/src-tauri/src/apps_service.rs`, `webhooks.rs` and the Message push settings — sidecar lifecycle, IPC proxy and message webhook
- `docs/src/content/docs/apps/` — app architecture and development guides

For base client capabilities, CLI or API usage, and anything about WeChat itself, use the [upstream repository](https://github.com/thisnick/agent-wechat) and its documentation. Issues and changes about WeChat apps and the desktop app enhancements belong in this repository.

## License

Agent WeChat is released under the [MIT License](LICENSE). You can use, change, share and sell it, including in commercial products, as long as you keep the copyright and license notice. It comes with no warranty, and the authors aren't liable for problems that come from using it.

The license covers this code, not WeChat itself:

- Agent WeChat is an independent project. It isn't made or endorsed by Tencent, and this fork isn't affiliated with the upstream maintainers beyond the fork relationship.
- WeChat's own terms still apply to your account, and WeChat may restrict accounts that use unofficial clients.

Third-party notices are in [THIRD_PARTY_NOTICES.txt](packages/cli/THIRD_PARTY_NOTICES.txt) and [OFL.txt](docs/demo/video/fonts/OFL.txt).
