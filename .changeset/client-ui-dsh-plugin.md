---
'@agent-wechat/client-ui-dsh': minor
---

Add a DeepSeek Harness plugin that hosts the client UI in a panel: the sidebar entry opens a main panel running the app unchanged (connect form, chat, calls, media), with page-level styling scoped to the panel and a same-origin bridge so the panel can reach a local hub that sends no CORS headers. The panel now connects automatically to the desktop app's hub using its configured endpoint and DSH's `WECHAT_DAEMON_TOKEN` credential, injected server-side so the secret stays out of page JavaScript, and falls back to the manual connect form when either is missing.
