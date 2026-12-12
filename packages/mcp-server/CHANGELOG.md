# Changelog

## 0.1.0

Milestone M1:

- Stdio MCP server (`agent-wechat-mcp`) speaking MCP via the official SDK.
- `wechat_status` read-only tool: daemon connection status and account list.
- Configuration resolution: CLI flags > `AGENT_WECHAT_*` environment variables > `client.toml` (same conventions as the `wx` CLI).
- Minimal HTTP client for the daemon API v1; guardrail tests for dependency isolation, import boundaries, API contract and stdout hygiene.

`wechat_push` arrives in 0.2.0 (M2).
