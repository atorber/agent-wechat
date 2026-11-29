# Discovering the installed CLI

Do not treat this skill as a command catalog. Command groups, flags, and spellings change across versions. Learn the surface from the binary you are about to run.

## Help-first lookup

```sh
wx --help
wx <group> --help
wx <group> <command> --help
```

Use help to answer:

| Question | Where to look |
| --- | --- |
| What can I do? | Top-level `--help` command groups |
| How do I list/select accounts? | Account-related group help |
| How do I find a contact or chat? | Contact/chat/group help; search vs exact lookup |
| How do I send text or media? | Message-send help; supported payload flags |
| How do I fetch an attachment? | Media-related help; qualities and output path |
| How do I inspect async work? | Jobs / operations / send-receipt / auth-attempt help |
| What does an exit code mean? | Product [CLI reference](https://thisnick.github.io/agent-wechat/reference/cli/#exit-codes) and any help text that mentions outcomes |

Copy flag names and required arguments from that help output. Prefer `--json` when you need stable fields for the next step.

## Product documentation

Help lists syntax. Docs explain workflows and caveats:

- [CLI recipes](https://thisnick.github.io/agent-wechat/use/cli/) — common read/send/media flows
- [CLI reference](https://thisnick.github.io/agent-wechat/reference/cli/) — groups, global flags, exit codes
- [Sends and recovery](https://thisnick.github.io/agent-wechat/how-it-works/sends/) — idempotency and uncertain outcomes
- [Media](https://thisnick.github.io/agent-wechat/use/media/) — attachment limits and progress
- [Troubleshooting](https://thisnick.github.io/agent-wechat/reference/troubleshooting/)

In a repository checkout, the same topics live under `docs/src/content/docs/`. Generated `interfaces/cli/wx.txt` is an inventory of the checkout's CLI, not proof of what a different installed binary accepts.

## Parsing results

With `--json`, expect the command's own result object on stdout. Do not assume a universal `outcome/data` envelope. Lists commonly expose items and a paging cursor; reuse a returned cursor unchanged with the same query. Keep remote message IDs as decimal strings when present.

Parser/transport failures may write a structured error on stderr. Capture both channels. Field names come from the live response and docs, not from skill examples.

## Version drift

If a remembered spelling fails, re-run help for that group. Do not patch the failure by guessing alternate flags. Do not update this skill mid-task to match a new CLI; follow the installed help instead.
