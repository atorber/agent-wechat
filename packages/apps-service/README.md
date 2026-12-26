# apps-service

Standalone backend for the client UI's Workplace and side-panel apps: AI Assistant, Daily
report, Todo, Files, Links, Notes, and AI Models. It is a small Axum + SQLite service. The
desktop app bundles it as a sidecar and talks to it over IPC; in the browser the client UI
calls it over HTTP.

- Rust toolchain: `1.93.1` (see `rust-toolchain.toml`)
- Default address: `http://127.0.0.1:6180`
- Data: `<data-dir>/apps.db` (SQLite, migrations run at start-up)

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
| `--token-stdin` | none | none | Read the bearer token from the first line of standard input; closing standard input asks the service to shut down |
| `--bootstrap-stdin` | none | none | Read a JSON object (`{"token":"...","masterKey":"..."}`) from the first line of standard input; closing standard input asks the service to shut down; conflicts with `--token` and `--token-stdin` |
| `--master-key` | `APPS_SERVICE_MASTER_KEY` | none | 64-character hex AES-256-GCM master key for encrypting stored secrets |
| `--cors-origin` | `APPS_SERVICE_CORS_ORIGIN` | none | Allowed browser origins, comma-separated |

**CORS.** A browser origin is compared as an exact string, so `http://localhost:5173` and
`http://127.0.0.1:5173` are different origins. List every address you actually open in the
browser. A request from an origin that is not listed gets no `Access-Control-Allow-Origin`
header and the browser blocks it. Without `--cors-origin` no CORS header is sent, which is
fine for the desktop app (it uses IPC) and for same-origin deployments.

**Secrets.** To save provider API keys in a development database, set a stable 64-character
hex master key with `--master-key` or `APPS_SERVICE_MASTER_KEY`, and reuse the same value for
that data directory. Without a master key, encryption fails closed: saving a keyed provider
returns an unavailable error instead of writing the key in plaintext.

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

## Encryption and bootstrap

Saved provider keys are stored encrypted in `apps.db` with AES-256-GCM as
`v1:<base64-nonce>:<base64-ciphertext>`. If no master key is loaded, encryption and
decryption fail closed with an unavailable error. The desktop app reads or creates a random
master key in the OS keyring and passes it with the bearer token over standard input using
`--bootstrap-stdin`; the desktop app does not put secrets in process arguments. No API route
returns a plaintext key; provider views expose `hasApiKey` and a masked `apiKeyHint` only.

## AI Models (`llm`)

The `llm` module stores providers in `llm_providers` and shared defaults in `llm_settings`.
Presets are DeepSeek, DashScope/Qwen, Moonshot/Kimi, Volcengine Ark/Doubao, OpenAI,
Anthropic/Claude, Ollama (no API key required), and Custom; provider kinds are
`openai_compat`, `anthropic`, and `ollama`. Routes under `/v1/apps/llm`: `GET /catalog`,
`GET`/`POST /providers`, `PATCH`/`DELETE /providers/{id}`,
`POST /providers/{id}/test`, `POST /test`, and `GET`/`PATCH /settings`. Settings hold the
active engine, default provider/model, and optional Daily Report provider/model.

Engine resolution (`resolve_engine`) is: an explicit `byok` or `dsh` choice wins; otherwise
BYOK when any usable provider exists; otherwise a detected local `dsh` (executable and DSH
profile); otherwise BYOK reported as `unconfigured`. Test connection always returns HTTP 200
with `ok` plus latency and model, or an error message.

## AI Assistant (`assistant`)

Assistant uses the active engine. In BYOK mode it streams responses from the configured
provider and persists turns in the session timeline. In DSH mode it drives a DeepSeek Harness
(`dsh`) child process over its SDK profile, starting lazily on the first message and stopping
after 20 idle minutes; the DSH path is preserved.

| What | Where |
| --- | --- |
| `dsh` binary (DSH mode) | Saved `dshPath` setting → `APPS_DSH_BIN` → `PATH` → common install locations |
| DSH home | `DSH_HOME`, otherwise `~/.dsh` |
| BYOK providers | `llm_providers` in `apps.db`, keys encrypted with the master key |
| DSH model providers | Read from `<dsh-home>/profiles/{web,desktop,sdk}/cordis.patch.yml`, written to `<data-dir>/assistant/dsh-llm.patch.yml` (DSH mode only) |
| Default provider / model | BYOK uses `llm_settings`; DSH uses `APPS_DSH_PROVIDER` / `APPS_DSH_MODEL`, otherwise the profile. `PATCH /v1/apps/assistant/settings` saves `dshPath`, `provider`, `model` |
| Working directory | `<data-dir>/assistant/workspace` |

The DSH patch file is generated by the service, which never reads or logs DSH credentials;
`dsh` loads its own. `GET /v1/apps/assistant/status` reports `availability` (`ready`,
`unconfigured`, `dsh_missing`, `error`), `engine` (`byok` or `dsh`), the resolved `dshPath`,
`provider`, `model`, usable providers, `runtimeActive`, and saved settings. In BYOK mode the
assistant's model selector updates the shared default provider/model without changing the
Daily Report override.

Routes are mounted under `/v1/apps/assistant`: `GET /status`, `PATCH /settings`,
`GET|POST /sessions`, `DELETE /sessions/{id}`, `POST /sessions/{id}/messages`,
`GET /sessions/{id}/events`, `POST /sessions/{id}/stop`,
`POST /sessions/{id}/approvals/{requestId}`, `POST /sessions/{id}/questions/{requestId}`.

## Shared chat indexer (`core_indexer`)

The core indexer owns `indexer_thread_cursors`. `POST /v1/apps/indexer/ingest` runs one
SQLite transaction and fans `files`, `links`, and `recalledMessageIds` out to every registered
`IndexerSink`. `GET`/`PUT /v1/apps/indexer/cursors` read and save per-thread backfill
watermarks. Clients namespace cursor thread IDs (`files:<threadId>`, `links:<threadId>`) so
each app keeps its own progress; both indexers batch live events in a 500 ms window and
backfill with at most two concurrent threads.

## Apps

- **Daily report (`report`)**: stores Markdown reports per account, day, and scope (all chats,
  one private chat, one group chat) in `report_documents`. Uses the active engine: a
  non-streaming BYOK completion (`LlmPurpose::Report`, so the Daily Report override applies) or
  a one-off DSH turn. `GET /v1/apps/report/status` returns `availability` (`ready`,
  `unconfigured`, `dsh_missing`) and `engine`; generating again updates the stored report and
  increments its generation. Routes are under `/v1/apps/report`: `/status`, `/reports`,
  `/reports/{day}`, and `/reports/{day}/generate`.
- **Todo (`todo`)**: stores todos per chat or `__workplace__`, with optional source message.
  Migration v2 adds `due_at`, `remind_at`, `reminded_at`, and `priority` (`low`, `normal`,
  `high`). `GET /v1/apps/todo/due-reminders` returns incomplete reminders at or before `now`
  that have not been reminded; `POST /v1/apps/todo/items/{id}/ack-reminder` records
  `reminded_at`, and editing `remindAt` re-arms the reminder. The desktop poller
  (`packages/desktop/src-tauri/src/todo_reminders.rs`) checks every 30 seconds only when
  notifications are enabled and either a remote apps-service is configured or the local
  sidecar is already running; it shows one OS notification per due todo and acknowledges it
  after the notification succeeds. The client panel sets due dates, priority, and the reminder
  toggle; Workplace groups todos into Today, Upcoming, Overdue, All pending, and Completed and
  jumps to the source message.
- **Files (`files`)**: `FilesIndexerSink` upserts indexed files and marks recalls in
  `files_items`, categorized by extension (`pdf`, `document`, `spreadsheet`, `presentation`,
  `archive`, `other`). Routes under `/v1/apps/files`: `GET /items` (thread, category, search,
  starred, and archived filters with keyset paging), `PATCH /items/{id}`, and `GET /stats`.
  The side panel indexes live events and backfills its thread under the
  `files:<threadId>` cursor; the Workplace hub backfills every chat and can pause or resume
  scanning. The Files side panel and Workplace view archive a hub file with the desktop
  `apps_archive_download` command, which streams it into
  `<app_local_data_dir>/apps/archive/<account>/<YYYY-MM>/<name>` and marks the indexed item
  archived; `apps_reveal_archived_file` reveals an archived path in the file manager. The
  generic `apps_archive_file` command copies a file that already lives on this device.
- **Links (`links`)**: `LinksIndexerSink` normalizes and stores links in `links_items`, strips
  tracking parameters, canonicalizes `mp.weixin.qq.com` article URLs, and marks recalls.
  Source kinds are `wechat_article`, `online_doc`, and `web_link`. Routes under
  `/v1/apps/links`: `GET /items` (filters, search, and keyset paging), `PATCH /items/{id}`, and
  `POST /items/{id}/summarize`. Summaries use `LlmPurpose::LinkSummary`, persist in
  `ai_summary`, and return `unavailable` (503) when no usable provider is configured; the
  client sends article Markdown from the hub article reader when available. The panels index
  live events and backfill history under the `links:<threadId>` cursors.
- **Notes (`notes`)**: stores Markdown notes per chat or `__workplace__` in `notes_items`, with
  an FTS5 index (`notes_fts`) and triggers; search uses FTS5 for plain ASCII terms and falls
  back to `LIKE` for CJK substrings and punctuation. Routes under `/v1/apps/notes`:
  `GET`/`POST /items` and `GET`/`PATCH`/`DELETE /items/{id}`; listing accepts `threadId`,
  `tag`, and `q`. The side panel edits the title, tags, and Markdown body; the Workplace view
  searches, filters by tag, creates, pins, deletes, and jumps to source messages. The message
  menu adds Save to Notes.

## Verify changes

```bash
cargo +1.93.1 fmt --all --check --manifest-path packages/apps-service/Cargo.toml
cargo +1.93.1 clippy --all-targets --locked --manifest-path packages/apps-service/Cargo.toml -- -D warnings
cargo +1.93.1 test --locked --manifest-path packages/apps-service/Cargo.toml
```

## Desktop sidecar

The desktop app runs a release build of this binary, spawning it with `--bootstrap-stdin` and
writing `{"token":"...","masterKey":"..."}` (the master key comes from the system keyring and
is omitted when unavailable). The stdin pipe stays open for the service lifetime; EOF asks it
to shut down. Desktop-only features include the local archive commands in `apps_archive.rs`
and the Todo reminder poller in `todo_reminders.rs`.

After changing this service:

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
- **`availability: dsh_missing`.** Only applies when DSH mode is selected. Set
  `APPS_DSH_BIN` to the `dsh` executable and keep a DSH profile, or save `dshPath` through
  the assistant settings.
- **`availability: unconfigured`.** BYOK is active without a usable provider. Add one under
  **Settings → AI Models**; if you meant to use local `dsh`, select Advanced Agent mode.
- **`Encryption master key is unavailable`.** Set `--master-key` / `APPS_SERVICE_MASTER_KEY`
  or unlock the system keyring and restart the desktop app. A missing master key never falls
  back to plaintext storage.
- **Wrong `dsh` version picked from `PATH`.** Point `APPS_DSH_BIN` at the intended binary;
  `status.dshPath` shows which one was resolved.

See [App architecture](../../docs/src/content/docs/apps/architecture.mdx) for the architecture and
[Develop an app](../../docs/src/content/docs/apps/develop.mdx) for adding a new app.
