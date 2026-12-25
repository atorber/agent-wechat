# Agent skills

The [agent-wechat skill](agent-wechat/SKILL.md) teaches agents to operate a configured native `wx` CLI: discover commands from `--help` and product docs, resolve recipients, send requested content once, retrieve media, and inspect existing operations.

The skill deliberately avoids pinning a CLI command inventory. When `wx` gains or renames commands, re-read the installed help; the skill's durable rules (idempotency, inspect-before-resubmit, host filesystem boundaries) stay the same.

Copy `packages/skills/agent-wechat` from the upstream [agent-wechat repository](https://github.com/thisnick/agent-wechat/tree/main/packages/skills/agent-wechat) to the skill directory supported by your agent. Keep the whole directory so its relative references and optional Bash helpers work.

The skill does not install or configure a daemon. The installed CLI's `--help`, account capabilities, and the public docs describe the available operations.

Run the package's offline checks:

```sh
bash packages/skills/agent-wechat/scripts/test-skill.sh
```

The checks use fake CLI processes and temporary files. They do not require a live account, global skill installation, or a running daemon.
