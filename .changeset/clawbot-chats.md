---
"@agent-wechat/rust-crates": minor
"@agent-wechat/cli": minor
"@agent-wechat/shared": minor
"@agent-wechat/client-ui": minor
"@agent-wechat/desktop": minor
"@agent-wechat/agent-wechat": patch
---

Show WeChat ClawBot chats (`*@weclaw`) and send them text, images, videos (normal quality), files up to 25 MB and voice notes (contributed by @zzojin). Texts, images, videos and files can be forwarded to them one by one, and the chats can be read, marked unread, pinned and muted. Desktop notifications cover them too and show the text of the message. Other kinds of message (including quotes, combined forwards, media sets, files over 25 MB and original-quality video) are refused with `clawbot_send_unsupported`, and OpenClaw agents never answer a ClawBot. In every chat, sending a text over 64 KiB now says that it is too long.

`wechat-protocol` adds the `clawbot` module, the ClawBot methods of `NativeClient` and `AsyncAccountRequest`, `Service::ClawBot`, `push::CLAWBOT_NOTICE`, `push::CLAWBOT_CONTACT_NOTICE`, and the `MediaQuality::Voice` variant, and marks `MediaQuality` as `#[non_exhaustive]`. Code that matches `MediaQuality` exhaustively needs an arm for `MediaQuality::Voice` and a wildcard arm.
