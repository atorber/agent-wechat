//! The `llm` app module: BYOK provider management and engine settings under
//! `/v1/apps/llm`. No route ever returns a plaintext API key.

mod routes;

#[cfg(test)]
mod tests;

use crate::{
    apps::assistant::config::AssistantRuntimeOptions,
    core::{
        app::{AppContext, AppManifest, AppModule, Migration},
        llm::store::MIGRATION_SQL,
    },
};
use axum::{
    routing::{get, patch, post},
    Router,
};

const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: MIGRATION_SQL,
}];

/// The routes' shared state: the service context plus the DSH options the
/// engine resolution asks about.
#[derive(Clone)]
pub struct LlmState {
    pub ctx: AppContext,
    pub dsh: AssistantRuntimeOptions,
}

/// The `llm` app. It is created with the DSH options of the assistant so both
/// agree on whether a local `dsh` exists.
pub struct LlmApp {
    dsh: AssistantRuntimeOptions,
}

impl Default for LlmApp {
    fn default() -> Self {
        Self::with_dsh_options(AssistantRuntimeOptions::default())
    }
}

impl LlmApp {
    pub fn with_dsh_options(dsh: AssistantRuntimeOptions) -> Self {
        Self { dsh }
    }
}

impl AppModule for LlmApp {
    fn id(&self) -> &'static str {
        "llm"
    }

    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "llm",
            name: "AI Models",
            version: "1.0.0",
        }
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }

    fn router(&self, ctx: AppContext) -> Router {
        Router::new()
            .route("/catalog", get(routes::catalog))
            .route(
                "/providers",
                get(routes::list_providers).post(routes::create_provider),
            )
            .route(
                "/providers/{id}",
                patch(routes::update_provider).delete(routes::delete_provider),
            )
            .route("/providers/{id}/test", post(routes::test_provider))
            .route("/test", post(routes::test_unsaved))
            .route(
                "/settings",
                get(routes::get_settings).patch(routes::update_settings),
            )
            .with_state(LlmState {
                ctx,
                dsh: self.dsh.clone(),
            })
    }
}
