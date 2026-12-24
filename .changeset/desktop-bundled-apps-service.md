---
"@agent-wechat/desktop": minor
---

Run the bundled `apps-service` sidecar for Workplace apps. The app spawns it on a loopback address with a random per-run token, talks to it through the `apps_service_request` IPC command instead of the WebView, and stops it on exit. `apps_service_config` reports the current endpoint and whether a token is set, and `apps_service_set_remote` points the desktop app at a service running elsewhere. Each machine keeps its own app data in `<app data>/apps/apps.db`.
