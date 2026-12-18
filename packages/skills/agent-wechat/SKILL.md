---
name: agent-wechat
description: Operate a configured agent-wechat daemon through the installed native wx CLI for account status, contact and chat lookup, messaging, media retrieval, and job recovery. Discover commands from wx --help and product docs rather than memorizing a fixed CLI surface.
---

# Use the native WeChat CLI

Use this skill for work through the installed `wx`. Preserve the interface and account the user selected; an existing plugin workflow can keep using its own tools.

This skill does **not** define the CLI. The installed binary's `--help` and the product documentation are authoritative. When they disagree with anything in this package, follow help and the docs.

## Discover before acting

1. Run `wx --help` to list command groups. Drill into `wx <group> --help` and `wx <group> <command> --help` until the flags and arguments for the requested action are clear.
2. Prefer machine-readable output when parsing (`--json` when the installed help offers it). Prefer the product docs for workflows and caveats:
   - CLI recipes: https://thisnick.github.io/agent-wechat/use/cli/
   - CLI reference (groups, flags, exit codes): https://thisnick.github.io/agent-wechat/reference/cli/
   - Sends and recovery: https://thisnick.github.io/agent-wechat/how-it-works/sends/
   - Media: https://thisnick.github.io/agent-wechat/use/media/
3. In a source checkout, `docs/` and generated `interfaces/cli/wx.txt` can help orientation, but the **installed** `wx --help` still wins for the binary you are running.
4. Do not invent flags, subcommands, or response wrappers from memory or from outdated skill text. If syntax is uncertain, re-read help for that exact command.

For locating a usable binary in a checkout, see the optional [helper](scripts/wx-helper.sh). It never installs a CLI.

## Establish context

1. Discover how this installation lists accounts and reports capabilities/status (start from `wx --help` / account-related help). Select the intended account with the mechanism help documents (typically a per-command account flag or a saved selection).
2. Resolve names to stable contact/chat IDs before mutations. Ask only when the request and saved data leave the destination ambiguous.
3. Keep existing server routing and credentials. A remote daemon is normal; a missing local listening port does not show that it is down. Do not create a broader token, replace configuration, or restart services merely to make a read succeed.

## Perform the requested action

Submit one intent once. Keep one idempotency key for that exact intent when the command accepts one. Changing the recipient, content, or options is a different intent.

Inspect the returned object and exit code, not only exit code zero:

- Queued or running work is pending; a client wait ending does not stop daemon work.
- Server acceptance does not prove recipient playback or reading.
- Unknown / needs-review outcomes require inspecting the existing operation; do not resubmit or invent a new key to make it pass.
- Use the ID and status/lookup command that help documents for that kind of work (job, operation, send receipt, login attempt, and so on).

Read [outcomes and recovery](references/outcomes.md) for durable rules. Read [runbooks](examples/runbooks.md) for intent workflows. Read [discovering the CLI](references/discover.md) when orientation is needed. Read [troubleshooting](references/troubleshooting.md) for failures. Load only what the request needs.

## Files and profiles

Upload source files and download output paths belong to the machine running `wx`. The CLI transfers bytes to/from the daemon. An official-profile path belongs to the daemon's machine.

Treat CLI execution, a plugin gateway, and the daemon as potentially different filesystems. Use the chosen host's transfer mechanism; a same-named path is not proof that the file exists there.

Official-profile takeover and offline maintenance require verified exclusive ownership of the specific profile. Stop the identified owner normally when authorized, preserve its files, and verify that it stopped. Do not force-kill processes by name, delete locks, or treat a caller assertion that the source stopped as evidence by itself.

Disconnect, logout, and forgetting credentials have different effects. Use only the operation requested; confirm the exact subcommand via help.
