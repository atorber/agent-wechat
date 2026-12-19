pub mod config;
pub mod protocol;
pub mod routes;
pub mod runtime;
pub mod store;

use crate::{
    apps::assistant::{
        config::AssistantRuntimeOptions, routes::AssistantState, runtime::DshSupervisor,
    },
    core::app::{AppContext, AppManifest, AppModule, Migration},
};
use axum::{
    routing::{delete, get, patch, post},
    Router,
};

const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: r#"
CREATE TABLE IF NOT EXISTS assistant_sessions (
  id             TEXT PRIMARY KEY,
  dsh_session_id TEXT NOT NULL UNIQUE,
  server_id      TEXT NOT NULL DEFAULT '',
  account_id     TEXT NOT NULL,
  thread_id      TEXT NOT NULL,
  title          TEXT NOT NULL,
  status         TEXT NOT NULL DEFAULT 'idle',
  provider       TEXT NOT NULL,
  model          TEXT NOT NULL,
  cwd            TEXT NOT NULL,
  turn_count     INTEGER NOT NULL DEFAULT 0,
  last_error     TEXT,
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_assistant_sessions_scope_updated
  ON assistant_sessions (server_id, account_id, thread_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS assistant_events (
  session_id   TEXT NOT NULL,
  seq          INTEGER NOT NULL,
  kind         TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  created_at   INTEGER NOT NULL,
  PRIMARY KEY (session_id, seq),
  FOREIGN KEY (session_id) REFERENCES assistant_sessions(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS assistant_settings (
  key        TEXT PRIMARY KEY,
  value_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);
"#,
}];

#[derive(Default)]
pub struct AssistantApp {
    options: AssistantRuntimeOptions,
}

impl AssistantApp {
    pub fn with_options(options: AssistantRuntimeOptions) -> Self {
        Self { options }
    }
}

impl AppModule for AssistantApp {
    fn id(&self) -> &'static str {
        "assistant"
    }

    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "assistant",
            name: "AI Assistant",
            version: "0.1.0",
        }
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }

    fn router(&self, ctx: AppContext) -> Router {
        let supervisor = DshSupervisor::new(ctx.db.clone(), self.options.clone());
        let state = AssistantState { ctx, supervisor };
        Router::new()
            .route("/status", get(routes::get_status))
            .route("/settings", patch(routes::update_settings))
            .route(
                "/sessions",
                get(routes::list_sessions).post(routes::create_session),
            )
            .route("/sessions/{id}", delete(routes::delete_session))
            .route("/sessions/{id}/messages", post(routes::send_message))
            .route("/sessions/{id}/events", get(routes::poll_events))
            .route("/sessions/{id}/stop", post(routes::stop_session))
            .route(
                "/sessions/{id}/approvals/{request_id}",
                post(routes::respond_approval),
            )
            .route(
                "/sessions/{id}/questions/{request_id}",
                post(routes::respond_question),
            )
            .with_state(state)
    }
}

#[cfg(test)]
mod tests;
