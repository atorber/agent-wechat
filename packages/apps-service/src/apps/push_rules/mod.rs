//! The `push_rules` app module: visual message routing rules that forward live
//! incoming WeChat messages to Feishu, DingTalk, WeCom or a generic JSON webhook.
//! Mounted at `/v1/apps/push-rules`.

mod matcher;
mod routes;
mod store;
mod templates;

#[cfg(test)]
mod tests;

use crate::core::app::{AppContext, AppManifest, AppModule, Migration};
use axum::Router;
use serde::{Deserialize, Serialize};

/// Where a rule applies: the Work Circle whitelist, a selected chat list, or
/// every non-system incoming chat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeMode {
    #[default]
    WorkCircle,
    Selected,
    All,
}

impl ScopeMode {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::WorkCircle => "work_circle",
            Self::Selected => "selected",
            Self::All => "all",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "selected" => Self::Selected,
            "all" => Self::All,
            _ => Self::WorkCircle,
        }
    }
}

/// The card template used when delivering a matched message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    #[default]
    Feishu,
    Dingtalk,
    Wecom,
    GenericJson,
}

impl TargetKind {
    pub fn as_db(self) -> &'static str {
        match self {
            Self::Feishu => "feishu",
            Self::Dingtalk => "dingtalk",
            Self::Wecom => "wecom",
            Self::GenericJson => "generic_json",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw {
            "dingtalk" => Self::Dingtalk,
            "wecom" => Self::Wecom,
            "generic_json" => Self::GenericJson,
            _ => Self::Feishu,
        }
    }
}

const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: r#"
CREATE TABLE IF NOT EXISTS push_rules (
  id               TEXT PRIMARY KEY,
  server_id        TEXT NOT NULL DEFAULT '',
  account_id       TEXT NOT NULL,
  name             TEXT NOT NULL,
  enabled          INTEGER NOT NULL DEFAULT 1,
  scope_mode       TEXT NOT NULL DEFAULT 'work_circle',
  thread_ids_json  TEXT NOT NULL DEFAULT '[]',
  keywords_json    TEXT NOT NULL DEFAULT '[]',
  match_mention_me INTEGER NOT NULL DEFAULT 0,
  match_files      INTEGER NOT NULL DEFAULT 0,
  match_links      INTEGER NOT NULL DEFAULT 0,
  target_kind      TEXT NOT NULL DEFAULT 'feishu',
  webhook_url_enc  TEXT NOT NULL,
  webhook_url_hint TEXT NOT NULL,
  created_at       INTEGER NOT NULL,
  updated_at       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS push_deliveries (
  id            TEXT PRIMARY KEY,
  server_id     TEXT NOT NULL DEFAULT '',
  account_id    TEXT NOT NULL,
  rule_id       TEXT NOT NULL,
  message_id    TEXT NOT NULL,
  status        TEXT NOT NULL,
  http_status   INTEGER,
  error_message TEXT,
  created_at    INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_push_deliveries_unique
  ON push_deliveries (server_id, account_id, rule_id, message_id);
"#,
}];

pub struct PushRulesApp;

impl AppModule for PushRulesApp {
    fn id(&self) -> &'static str {
        "push-rules"
    }

    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "push-rules",
            name: "Push Rules",
            version: "0.1.0",
        }
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }

    fn router(&self, ctx: AppContext) -> Router {
        routes::router(ctx)
    }
}
