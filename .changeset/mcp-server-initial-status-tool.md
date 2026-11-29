---
'@agent-wechat/mcp-server': minor
---

New standalone MCP stdio server (`agent-wechat-mcp`) exposing the agent-wechat daemon to any MCP client (Claude Code, Codex, Cursor, DeepSeek Harness). The package couples only to the daemon HTTP API v1 and the `wx` CLI configuration conventions — no workspace dependencies at runtime. Ships the read-only `wechat_status` tool (daemon status + account list, token never exposed) and `wechat_push` (one-way notifications to an exact-match allowlist configured via `--allow`/`AGENT_WECHAT_MCP_ALLOW`; at-most-once delivery with daemon idempotency keys, `mcp:<uuid>` by default; readback polling to a terminal state with `action: "status"` lookup by key for still-pending sends). Configuration resolution: CLI flags > `AGENT_WECHAT_*` env > `client.toml`, plain HTTP restricted to loopback, fail-closed on missing token. Guardrail tests pin dependency isolation, import boundaries, the daemon API contract (`interfaces/http/openapi.json`) and stdout hygiene.
