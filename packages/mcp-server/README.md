# @agent-wechat/mcp-server

Standalone [MCP](https://modelcontextprotocol.io) stdio server for
[agent-wechat](../../README.md). Any MCP client — Claude Code, Codex, Cursor,
DeepSeek Harness — can talk to a running agent-wechat daemon through it. The
server is a generic tool: it depends on nothing from this repository at
runtime and couples only to the **daemon HTTP API v1**
(`interfaces/http/openapi.json`) and to the same configuration conventions as
the `wx` CLI.

## Tools

| Tool | Scope | Description |
|---|---|---|
| `wechat_status` | `read` | Daemon connection status and account list; never returns the API token. |
| `wechat_push` _(0.2.0)_ | `send` | One-way notification to WeChat targets (optional allowlist); idempotent via the daemon's `Idempotency-Key`. |

## Configuration

Precedence: command line > environment > `client.toml`.

| Item | CLI | Environment | File |
|---|---|---|---|
| Daemon URL | `--url` | `AGENT_WECHAT_URL` | `client.toml` (`servers.<name>.url`) |
| Server entry | `--server <name>` | `AGENT_WECHAT_SERVER` | `activeServer` |
| Token | `--token-file` | `AGENT_WECHAT_TOKEN`, then `AGENT_WECHAT_TOKEN_FILE` | `servers.<name>.tokenFile` |
| Account | `--account` | `AGENT_WECHAT_ACCOUNT` | `servers.<name>.defaultAccountId` |
| Push allowlist _(0.2.0, optional)_ | `--allow <id>` (repeatable) | `AGENT_WECHAT_MCP_ALLOW` (comma-separated) | — |

`client.toml` is read from `$XDG_CONFIG_HOME/agent-wechat/client.toml`
(default `~/.config/agent-wechat/client.toml`); `AGENT_WECHAT_CONFIG` selects
an explicit path. Plain HTTP is restricted to loopback hosts, exactly like the
`wx` client. Startup fails closed when no token can be resolved.

Use a **dedicated least-privilege token** for MCP: `wx` token issuance with
scopes `read` (+ `send` for push) limited to the accounts the server should
touch.

## Push semantics (`wechat_push`)

- **Allowlist (optional)**: when `--allow` (repeatable) or
  `AGENT_WECHAT_MCP_ALLOW` (comma-separated) is configured, `wechat_push`
  delivers only to those targets (exact match). With no allowlist entry,
  sends to **any target** are allowed — set one when the MCP client is not
  fully trusted. Lookups (`status`) and `list` work regardless.
- **At-most-once**: a send is POSTed to the daemon exactly once with an
  idempotency key (default `mcp:<uuid>`, custom via `key`). The server never
  retries with a different key — a duplicate WeChat message is worse than an
  ambiguous outcome.
- **Readback**: after the POST the server polls the send by key until it
  reaches a terminal state (`accepted` / `failed` / `needs_review` /
  `cancelled`) or the readback budget (`--readback-timeout`, default 20 s)
  expires. A still-unsettled send is reported as `pending: true` **with its
  key**; look it up later with `action: "status"`. Never resend on
  `pending` — use the key to decide.

## Run

```bash
npx -y @agent-wechat/mcp-server --url http://127.0.0.1:6174 --token-file ~/.config/agent-wechat/api-token
```

### Claude Code

```json
{
  "mcpServers": {
    "agent-wechat": {
      "command": "npx",
      "args": ["-y", "@agent-wechat/mcp-server"],
      "env": { "AGENT_WECHAT_TOKEN_FILE": "/srv/agent-wechat/api-token" }
    }
  }
}
```

### Codex (`~/.codex/config.toml`)

```toml
[mcp_servers.agent-wechat]
command = "npx"
args = ["-y", "@agent-wechat/mcp-server"]
env = { "AGENT_WECHAT_TOKEN_FILE" = "/srv/agent-wechat/api-token" }
```

### DeepSeek Harness (`dsh-mcp-manager`)

```yaml
- insert:
    - id: agent-wechat
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: agent-wechat
        transport: stdio
        command: npx
        args: ["-y", "@agent-wechat/mcp-server"]
        env:
          AGENT_WECHAT_TOKEN_FILE: /srv/agent-wechat/api-token
```

## Development

```bash
pnpm --filter @agent-wechat/mcp-server build     # dist/cli.js
pnpm --filter @agent-wechat/mcp-server typecheck
pnpm --filter @agent-wechat/mcp-server test      # contract / isolation / e2e-stdio
```

Supported daemon API version: **1** (`test/contract.test.ts` verifies every
route the client uses against `interfaces/http/openapi.json`).
