# apps-service

Standalone backend for the client UI's right-side apps (Todo, AI Assistant). It is a small
Axum + SQLite service. The desktop app bundles it as a sidecar and talks to it over IPC; in
the browser the client UI calls it over HTTP.

- Rust toolchain: `1.93.1` (see `rust-toolchain.toml`)
- Default address: `http://127.0.0.1:6180`
- Data: `<data-dir>/apps.db` (SQLite, migrations run at start-up), plus app-owned runtime
  files under `<data-dir>/assistant` (see [Trust boundary](#trust-boundary))

Install the workspace dependencies once with `pnpm install` at the repository root.

## Run in development

### 1. Start the service

From the repository root:

```bash
cargo run --manifest-path packages/apps-service/Cargo.toml -- \
  --port 6180 \
  --data-dir ./data \
  --cors-origin 'http://127.0.0.1:5173,http://127.0.0.1:5174'
```

It prints `{"endpoint":"http://127.0.0.1:6180","state":"ready"}` once it is listening.

| Flag | Environment variable | Default | Purpose |
| --- | --- | --- | --- |
| `--host` | `APPS_SERVICE_HOST` | `127.0.0.1` | Interface to bind |
| `--port` | `APPS_SERVICE_PORT` | `6180` | Port (`0` picks a free one) |
| `--data-dir` | `APPS_SERVICE_DATA_DIR` | `./data` | Directory holding `apps.db` and app-owned runtime files |
| `--token` | `APPS_SERVICE_TOKEN` | none | Bearer token required on every `/v1/*` route except `/v1/health` |
| `--cors-origin` | `APPS_SERVICE_CORS_ORIGIN` | none | Allowed browser origins, comma-separated |

**CORS.** A browser origin is compared as an exact string, so `http://localhost:5173` and
`http://127.0.0.1:5173` are different origins. List every address you actually open in the
browser. A request from an origin that is not listed gets no `Access-Control-Allow-Origin`
header and the browser blocks it. Without `--cors-origin` no CORS header is sent, which is
fine for the desktop app (it uses IPC) and for same-origin deployments.

### 2. Start a frontend

The browser calls `apps-service` directly at `http://127.0.0.1:6180` (override with
`VITE_APPS_SERVICE_URL`, plus `VITE_APPS_SERVICE_TOKEN` when `--token` is set), while `/v1`
is proxied by the Vite server to the WeChat hub. That is why the frontend's origin has to be
listed in step 1.

**Against an existing native hub (real WeChat data).** Start the hub first — the desktop app
starts it on `127.0.0.1:6174`, or run `wx daemon start` — then:

```bash
CLIENT_UI_PORT=5174 pnpm --filter @agent-wechat/client-ui connect \
  --server http://127.0.0.1:6174 \
  --token-file /absolute/private/hub-token \
  --state-dir /absolute/private/browser-preview
```

`--token-file` is an owner-only file holding the hub's connection key. For the desktop app,
export its key with **Settings → Export key for CLI**; for a daemon, create one with
`wx tokens create` (see [API tokens](../../docs/src/content/docs/api/tokens.mdx)).
`--state-dir` holds the preview's own secret and Vite cache. Open the printed
`http://127.0.0.1:5174/#dev=…` link once, then navigate to
`http://127.0.0.1:5174/#/<serverId>/<accountId>/chats`.

**Against the simulator (synthetic data).**

```bash
pnpm client:dev --seed
```

This serves `http://127.0.0.1:5173` with seeded chats. The apps still run for real; only the
WeChat data is synthetic.

### 3. Check that it is up

```bash
curl -s http://127.0.0.1:6180/v1/health                    # {"status":"ok"}
curl -s http://127.0.0.1:6180/v1/apps                      # app manifests
curl -s http://127.0.0.1:6180/v1/apps/assistant/status     # assistant availability, dsh path, provider, model
```

## AI Assistant

The assistant app drives a DeepSeek Harness (`dsh`) child process over its SDK profile. It
starts lazily on the first message and is stopped again after 20 idle minutes.

| What | Where |
| --- | --- |
| `dsh` binary | Saved `dshPath` setting → `APPS_DSH_BIN` → `PATH` → common install locations |
| DSH home | `DSH_HOME`, otherwise `~/.dsh` |
| Model providers | Read from `<dsh-home>/profiles/{web,desktop,sdk}/cordis.patch.yml`, written to `<data-dir>/assistant/dsh-llm.patch.yml` |
| Default provider / model | `APPS_DSH_PROVIDER` / `APPS_DSH_MODEL`, otherwise derived from the profile; `PATCH /v1/apps/assistant/settings` saves `dshPath`, `provider`, `model` |
| Working directory | `<data-dir>/assistant/workspace` |

The service copies the allow-listed `dsh-llm-*` blocks of the profile patch into the
generated patch file and hands `dsh` only the file's path; it never logs the file's
contents. `GET /v1/apps/assistant/status` reports `availability` (`ready`, `dsh_missing`,
`error`), the resolved `dshPath`, `provider`, `model` and `runtimeActive`.

Routes are mounted under `/v1/apps/assistant`: `GET /status`, `PATCH /settings`,
`GET|POST /sessions`, `DELETE /sessions/{id}`, `POST /sessions/{id}/messages`,
`GET /sessions/{id}/events`, `POST /sessions/{id}/stop`,
`POST /sessions/{id}/approvals/{requestId}`, `POST /sessions/{id}/questions/{requestId}`.
Todo is mounted under `/v1/apps/todo`.

## Trust boundary

`<data-dir>/assistant/dsh-llm.patch.yml` holds a credential. It is a copy of the
`dsh-llm-*` plugin blocks of `<dsh-home>/profiles/{web,desktop,sdk}/cordis.patch.yml`,
which includes `@deepseek-ai/dsh-llm-deepseek-api-key`, so the file carries the provider
key configured in DSH. The service writes it owner-only (mode `0600`) inside
`<data-dir>/assistant`, which it creates owner-only (mode `0700`); a directory that
already exists keeps the mode it has. The file is passed to the `dsh` child on its
command line as `--patch <path>`, so the path is visible in the process list, not the key.
Those modes are applied on Unix only; on Windows the service sets neither and the
file's access follows the directory's ACL.

`<data-dir>` itself is not restricted by this service. The desktop app creates it with a
plain `create_dir_all`, so its mode follows the process umask; only `<data-dir>/assistant`
and the patch file inside it are owner-only.

Everything else the service stores (`apps.db`, todo items, assistant sessions and their
events) is readable by whoever can read `<data-dir>`.

## Verify changes

```bash
cargo +1.93.1 fmt --all --check --manifest-path packages/apps-service/Cargo.toml
cargo +1.93.1 clippy --all-targets --locked --manifest-path packages/apps-service/Cargo.toml -- -D warnings
cargo +1.93.1 test --locked --manifest-path packages/apps-service/Cargo.toml
```

## Desktop sidecar

The desktop app runs a release build of this binary. After changing it:

```bash
cargo build --release --manifest-path packages/apps-service/Cargo.toml
```

Copy `packages/apps-service/target/release/apps-service` over
`packages/desktop/src-tauri/binaries/apps-service-<target-triple>` (or run
`node packages/desktop/scripts/prepare-sidecars.mjs --apps-service packages/apps-service/target/release/apps-service`,
which also needs the native `wx` release build), then restart the desktop app.

## Troubleshooting

- **CORS error in the browser console.** Compare the `Access-Control-Allow-Origin` response
  header with the address bar: they must be identical. Add the missing origin to
  `--cors-origin` and restart.
- **`401` from the hub on `127.0.0.1:6174`.** Expected for an unauthenticated `curl`; the
  frontend uses its token file.
- **`availability: dsh_missing`.** Set `APPS_DSH_BIN` to the `dsh` executable, or save
  `dshPath` through the assistant settings.
- **Wrong `dsh` version picked from `PATH`.** Point `APPS_DSH_BIN` at the intended binary;
  `status.dshPath` shows which one was resolved.

See [App architecture](../../docs/src/content/docs/apps/architecture.mdx) for the architecture and
[Develop an app](../../docs/src/content/docs/apps/develop.mdx) for adding a new app.
