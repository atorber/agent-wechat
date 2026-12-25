# Changelog

## 0.2.0

### Minor Changes

- [`cdcf2db`](https://github.com/thisnick/agent-wechat/commit/cdcf2dbcd5435eff03bd765ed3a009bb9ce0bcf4) Thanks [@atorber](https://github.com/atorber)! - New standalone MCP stdio server (`agent-wechat-mcp`) exposing the agent-wechat daemon to any MCP client (Claude Code, Codex, Cursor, DeepSeek Harness). The package couples only to the daemon HTTP API v1 and the `wx` CLI configuration conventions — no workspace dependencies at runtime. Ships the read-only `wechat_status` tool (daemon status + account list, token never exposed) and `wechat_push` (one-way notifications, optionally restricted to an exact-match allowlist via `--allow`/`AGENT_WECHAT_MCP_ALLOW` — with no allowlist any target is allowed; at-most-once delivery with daemon idempotency keys, `mcp:<uuid>` by default; readback polling to a terminal state with `action: "status"` lookup by key for still-pending sends). Configuration resolution: CLI flags > `AGENT_WECHAT_*` env > `client.toml`, plain HTTP restricted to loopback, fail-closed on missing token. Guardrail tests pin dependency isolation, import boundaries, the daemon API contract (`interfaces/http/openapi.json`) and stdout hygiene.

## 0.1.0

Milestone M1:

- Stdio MCP server (`agent-wechat-mcp`) speaking MCP via the official SDK.
- `wechat_status` read-only tool: daemon connection status and account list.
- Configuration resolution: CLI flags > `AGENT_WECHAT_*` environment variables > `client.toml` (same conventions as the `wx` CLI).
- Minimal HTTP client for the daemon API v1; guardrail tests for dependency isolation, import boundaries, API contract and stdout hygiene.

`wechat_push` arrives in 0.2.0 (M2).
