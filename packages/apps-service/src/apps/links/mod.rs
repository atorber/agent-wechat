//! The Links app: `/v1/apps/links`.
//!
//! Collects shared link cards, Official Account (`mp.weixin.qq.com`) articles,
//! online docs, and plain-text URLs via the shared indexer pipeline, provides
//! filtered keyset-paginated queries and metadata edits, and persists 1-click
//! AI summaries produced via [`crate::core::llm::LlmService`].

pub mod normalize;
mod routes;
pub mod store;

#[cfg(test)]
mod tests;

use crate::core::{
    app::{AppContext, AppManifest, AppModule, Migration},
    indexer::IndexerSink,
};
use axum::{
    routing::{get, patch, post},
    Router,
};
use std::sync::Arc;

pub struct LinksApp;

impl AppModule for LinksApp {
    fn id(&self) -> &'static str {
        "links"
    }

    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "links",
            name: "Links",
            version: "0.1.0",
        }
    }

    fn migrations(&self) -> &'static [Migration] {
        store::MIGRATIONS
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/items", get(routes::handle_list_items))
            .route("/items/{id}", patch(routes::handle_patch_item))
            .route("/items/{id}/summarize", post(routes::handle_summarize_item))
            .with_state(ctx)
    }

    fn indexer_sink(&self) -> Option<Arc<dyn IndexerSink>> {
        Some(Arc::new(store::LinksIndexerSink))
    }
}
