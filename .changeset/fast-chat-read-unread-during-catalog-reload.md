---
"@agent-wechat/client-ui": patch
"@agent-wechat/desktop": patch
---

Keep marking chats read or unread fast on accounts with large contact lists while the contact catalog is reloading: refresh only the affected chat after marking unread, avoid dropping single-thread readback updates on mid-flight contact events, decouple thread-list refreshes from multi-page contact catalog reloads, let callers awaiting a refresh settle after their own pass, and coalesce repeated contact reloads without aborting or starving active passes.
