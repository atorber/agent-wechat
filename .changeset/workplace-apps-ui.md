---
"@agent-wechat/client-ui": minor
---

Add Workplace apps. The left rail gains a **Workplace** entry below Moments with a home that lists the available apps, an account-wide Todo list and a daily-report view for one day's chats. A new fourth-column side panel opens from a chat's apps menu or a message action and hosts the AI assistant, a per-chat Todo list and a per-chat report. Assistant replies can be inserted into the chat draft or turned into todos, and tool use asks for approval in the panel. App state lives in the standalone `apps-service` backend, not in `localStorage`.
