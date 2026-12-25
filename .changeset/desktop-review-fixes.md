---
"@agent-wechat/desktop": patch
"@agent-wechat/client-ui": patch
---

Harden the desktop app's background delivery and local state. The notification stream keeps its cursor when an alert fails and retries transient errors, webhooks retry without dropping queued deliveries, apps-service reads its token from stdin and exits with the desktop, and the settings page keeps unsaved webhook edits. Switching to this device restores the previous hub when it fails, reconnects announce conference invitations that arrived while the socket was down, and keyring and clipboard calls no longer run under the desktop state lock. A saved local hub's badge now reflects its actual state, switching welcome-screen modes clears the previous message, a missing local TLS certificate is rebuilt from the saved key, a reloaded page drops its unfinished uploads, and fields written by a newer desktop build survive a settings save.
