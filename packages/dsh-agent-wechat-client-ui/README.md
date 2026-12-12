# @agent-wechat/client-ui-dsh

DeepSeek Harness plugin that hosts the `agent-wechat` client UI in a dedicated
main panel, with a sidebar entry that opens it. The panel runs a full copy of the
app in `app/`; its connect flow, routing, caches and chat features are unchanged.

## Development

```sh
# from this directory
node scripts/build.mjs        # emit lib/client.js and lib/index.js
node scripts/smoke.mjs        # load the client bundle the way DSH does
node scripts/check-scope.mjs  # assert no page-level CSS escaped the panel
node scripts/test-hub-proxy.mjs   # host bridge against a real hub
node scripts/test-hub-bridge.mjs  # client URL rewriting
node scripts/css-scope.test.mjs   # selector rewriting rules
```

`lib/client.js` is the DSH module-loader bundle (app code plus its CSS in
`meta.stylesheets`); React, React DOM and the JSX runtime stay external so the
app shares the GUI's renderer. Every other dependency is bundled.

## Connecting to a hub

The hub (`wechat-api`) sends no CORS headers and its call sockets compare
`Origin` with `Host`, so a page served by the GUI cannot reach a hub on another
port. The plugin therefore bridges traffic through the GUI origin:

- the host half registers `POST|GET /__agent-wechat-hub` (HTTP) and
  `/__agent-wechat-hub/ws` (one WebSocket tunnel) and injects
  `__AGENT_WECHAT_HUB_PROXY__` into the page;
- the client half (`app/src/hub-bridge.ts`) rewrites hub URLs onto those routes;
- both routes accept loopback targets only, `/v1/` paths only, and require the
  per-session nonce from that injected descriptor.

### Automatic connection to the desktop hub

When the DSH Host finds the desktop app's settings, the panel opens already
connected to the same hub as the desktop app — no address or access key to type:

- the Host reads the active `endpoint` from
  `%APPDATA%\io.github.thisnick.agent-wechat\settings\desktop.json` (`XDG_CONFIG_HOME`
  on Linux/macOS) and publishes it in the injected descriptor;
- the client connects with the placeholder token `desktop-native-session`; the
  Host replaces that placeholder with the real owner token from DSH's
  `WECHAT_DAEMON_TOKEN` credential before forwarding any request, so the secret
  never reaches page JavaScript;
- the token is resolved on every request, so rotating the credential takes
  effect without a restart. The desktop app's own keyring is never touched.

If the desktop settings or the credential are missing, the panel falls back to
the manual connect form, which still defaults to `http://127.0.0.1:6174`.
Outside DSH the global is absent and everything behaves as before.

## Install

Install the plugin into a DSH profile from this absolute directory path:
`node scripts/build.mjs` must have run first, because the profile links `lib/`.
