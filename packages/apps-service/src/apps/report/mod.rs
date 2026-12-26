//! The daily report app: `/v1/apps/report/reports...`.
//!
//! A report belongs to one account, one calendar day and one scope: all chats
//! of the account, one private chat, or one group chat. The panel or the
//! workplace view collects that scope's messages of the day from the hub and
//! posts them here; the app turns them into a prompt for a one-off DSH turn
//! and stores the Markdown the model returns. Generating again the same day
//! hands the previous report back to the model and asks it to update that text
//! instead of starting over.

mod catchup;
mod digest;
mod generate;
mod prompt;
mod routes;
mod store;

#[cfg(test)]
mod tests;

use crate::{
    apps::assistant::runtime::{DshSupervisor, SharedSupervisor},
    core::app::{AppContext, AppManifest, AppModule, Migration},
};
use axum::{
    extract::DefaultBodyLimit,
    routing::{get, post},
    Router,
};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: "CREATE TABLE report_documents (
  server_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  thread_id TEXT NOT NULL DEFAULT '',
  thread_name TEXT NOT NULL DEFAULT '',
  kind TEXT NOT NULL DEFAULT 'all',
  day TEXT NOT NULL,
  content TEXT NOT NULL,
  generation INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (server_id, account_id, thread_id, day)
);",
    },
    Migration {
        version: 2,
        sql: "CREATE TABLE IF NOT EXISTS report_schedules (
  server_id        TEXT NOT NULL DEFAULT '',
  account_id       TEXT NOT NULL,
  auto_enabled     INTEGER NOT NULL DEFAULT 0,
  auto_time        TEXT NOT NULL DEFAULT '18:30',
  work_circle_only INTEGER NOT NULL DEFAULT 1,
  last_auto_day    TEXT,
  last_catchup_day TEXT,
  updated_at       INTEGER NOT NULL,
  PRIMARY KEY (server_id, account_id)
);",
    },
];

/// A digest is up to 600 messages of 2,000 characters each; the body limit
/// leaves room for their UTF-8 encoding.
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

/// State shared by the report routes.
#[derive(Clone)]
pub(super) struct ReportState {
    pub ctx: AppContext,
    pub supervisor: DshSupervisor,
    /// The report keys whose generation is in flight, so the same report is
    /// never generated twice at once.
    pub running: Arc<Mutex<HashSet<String>>>,
}

pub struct ReportApp {
    supervisor: SharedSupervisor,
}

impl ReportApp {
    /// A report app that shares one DSH runtime with the assistant and the
    /// other apps built on `supervisor`.
    pub fn with_shared_supervisor(supervisor: SharedSupervisor) -> Self {
        Self { supervisor }
    }
}

impl AppModule for ReportApp {
    fn id(&self) -> &'static str {
        "report"
    }

    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "report",
            name: "Daily report",
            version: "1.0.0",
        }
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }

    fn router(&self, ctx: AppContext) -> Router {
        let state = ReportState {
            supervisor: self.supervisor.get_or_init(ctx.db.clone()),
            ctx,
            running: Arc::new(Mutex::new(HashSet::new())),
        };
        Router::new()
            .route("/status", get(routes::status))
            .route(
                "/schedule",
                get(routes::get_schedule).patch(routes::patch_schedule),
            )
            .route(
                "/catch-up",
                post(routes::catch_up).layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
            )
            .route("/reports", get(routes::list_reports))
            .route("/reports/{day}", get(routes::get_report))
            .route(
                "/reports/{day}/generate",
                post(routes::generate_report).layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
            )
            .with_state(state)
    }
}
