# Diagnose the configured client

Start with read-only inspection discovered from help (version, config/status, account list/status). Do not publish token values, QR secrets, cookies, private message bodies, or profile keys.

| Symptom | Investigate |
| --- | --- |
| Missing or unrelated `wx` | Run `wx --help`; use the user's configured native binary or the optional helper |
| Unknown command or flag | Re-read the group's `--help`; product docs may describe a newer spelling than memory |
| Endpoint unavailable | Inspect the selected server/endpoint; the daemon may be remote |
| Access denied | Check account/token scope without issuing a broader key |
| Login required | Use the requested account's login workflow from auth help; present phone/QR challenges to the user |
| Profile owned or locked | Identify the specific profile owner; preserve files and locks |
| Wait ended or needs review | Inspect the existing job/receipt/attempt; keep its key |

`scripts/wx-helper.sh --doctor` checks native CLI availability/version and asks the configured hub for status. It does not test WeChat login, open raw gateway connections, install software, stop processes, change proxy settings, or start a daemon.

When managing the local daemon is part of the request, discover lifecycle commands from `wx daemon --help` (or the equivalent group help). A local service check is not a status check for a remote hub.

Profile takeover is a separate action. An official application can remain running after its window closes; verify exclusive ownership before attaching an official profile or asserting that the source stopped. Do not delete a lock or force-kill all matching processes to bypass admission.

For network failures, inspect the configured transport and environment. Preserve the user's proxy/network configuration unless the requested change and its effect are understood.

See also the product [troubleshooting](https://thisnick.github.io/agent-wechat/reference/troubleshooting/) page.
