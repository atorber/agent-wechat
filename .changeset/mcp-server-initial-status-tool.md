---
'@agent-wechat/mcp-server': minor
---

New standalone MCP stdio server (`agent-wechat-mcp`) exposing the agent-wechat daemon to any MCP client (Claude Code, Codex, Cursor, DeepSeek Harness). The package couples only to the daemon HTTP API v1 and the `wx` CLI configuration conventions — no workspace dependencies at runtime. Ships the read-only `wechat_status` tool (daemon status + account list, token never exposed), configuration resolution (CLI flags > `AGENT_WECHAT_*` env > `client.toml`, plain HTTP restricted to loopback, fail-closed on missing token), and guardrail tests pinning dependency isolation, import boundaries, the daemon API contract (`interfaces/http/openapi.json`) and stdout hygiene. `wechat_push` follows in 0.2.0.
