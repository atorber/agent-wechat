//! The Context app: `/v1/apps/context`.
//!
//! Owns the Work Circle whitelist (the customers and project groups the AI may
//! reason about), the Contact / Group Soul profiles that shape every AI turn,
//! and one fast per-chat overview that puts the top Todo, Files, Links and
//! Notes rows next to that context. Soul drafts are written by the configured
//! LLM provider and are never saved automatically: the user reviews and saves
//! them. The tables themselves belong to [`crate::core::soul`].

mod draft;
mod overview;
mod routes;
mod store;

#[cfg(test)]
mod tests;

use crate::core::app::{AppContext, AppManifest, AppModule, Migration};
use axum::{
    routing::{get, post, put},
    Router,
};

pub struct ContextApp;

impl AppModule for ContextApp {
    fn id(&self) -> &'static str {
        "context"
    }

    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "context",
            name: "Context",
            version: "0.1.0",
        }
    }

    /// The Work Circle and Soul tables are migrated by `core_soul`, so this app
    /// adds no migration of its own.
    fn migrations(&self) -> &'static [Migration] {
        &[]
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/work-circle", get(routes::list_work_circle))
            .route("/work-circle/batch", post(routes::batch_work_circle))
            .route(
                "/work-circle/{threadId}",
                put(routes::upsert_work_circle).delete(routes::delete_work_circle),
            )
            .route(
                "/work-circle/{threadId}/ack-followup",
                post(routes::ack_followup),
            )
            .route("/due-followups", get(routes::due_followups))
            .route("/overview", get(routes::overview))
            .route("/soul", get(routes::get_soul).put(routes::upsert_soul))
            .route("/soul/draft", post(routes::draft_soul))
            .route(
                "/soul/members/{memberId}",
                put(routes::upsert_member).delete(routes::delete_member),
            )
            .with_state(ctx)
    }
}
