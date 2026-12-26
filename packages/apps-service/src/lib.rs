pub mod apps;
pub mod core;

use crate::core::{
    app::{AppContext, AppManifest},
    auth::{require_bearer_token, AuthState},
    cors::{cors_layer, CorsState},
    crypto::MasterCipher,
    db::DbPool,
    indexer,
    llm::{LiveLlmService, LlmService},
    soul,
};
use anyhow::{Context, Result};
use axum::{http::HeaderValue, middleware, routing::get, Json, Router};
use serde::Serialize;
use std::{path::PathBuf, sync::Arc};
use uuid::Uuid;

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

#[derive(Serialize)]
struct AppsResponse {
    apps: Vec<AppManifest>,
}

/// Runtime dependencies passed to every app module when constructing the router.
pub struct ServiceRuntimeOptions {
    pub data_dir: PathBuf,
    pub token: Option<String>,
    pub cors_origin: Option<String>,
    pub cipher: Arc<MasterCipher>,
    pub llm: Arc<dyn LlmService>,
}

/// Runs migrations for every registered app module and builds the HTTP router
/// using an isolated temporary data directory (useful for tests).
pub fn build_router(
    db: DbPool,
    token: Option<String>,
    cors_origin: Option<String>,
) -> Result<Router> {
    let data_dir = std::env::temp_dir().join(format!("apps-service-test-{}", Uuid::new_v4()));
    build_router_with_data_dir(db, data_dir, token, cors_origin)
}

/// Runs migrations for every registered app module and builds the HTTP router
/// with an explicit data directory for module-owned runtime files.
pub fn build_router_with_data_dir(
    db: DbPool,
    data_dir: PathBuf,
    token: Option<String>,
    cors_origin: Option<String>,
) -> Result<Router> {
    build_router_with_modules(apps::registered_apps(), db, data_dir, token, cors_origin)
}

/// Runs migrations for the provided app modules and builds the HTTP router
/// with default disabled encryption and a live LLM service. (Providers saved
/// while encryption is disabled still serve live calls; tests that need to
/// round-trip API keys use [`build_router_with_runtime`].)
pub fn build_router_with_modules(
    modules: Vec<Box<dyn core::app::AppModule>>,
    db: DbPool,
    data_dir: PathBuf,
    token: Option<String>,
    cors_origin: Option<String>,
) -> Result<Router> {
    let cipher = Arc::new(MasterCipher::disabled());
    let llm = Arc::new(LiveLlmService::new(db.clone(), cipher.clone()));
    build_router_with_runtime(
        modules,
        db,
        ServiceRuntimeOptions {
            data_dir,
            token,
            cors_origin,
            cipher,
            llm,
        },
    )
}

/// Runs core and module migrations and builds the HTTP router with explicit
/// encryption and LLM runtime services.
pub fn build_router_with_runtime(
    modules: Vec<Box<dyn core::app::AppModule>>,
    db: DbPool,
    opts: ServiceRuntimeOptions,
) -> Result<Router> {
    db.apply_migrations(indexer::CORE_INDEXER_APP_ID, indexer::MIGRATIONS)
        .context("migrate core indexer")?;
    db.apply_migrations(soul::CORE_SOUL_APP_ID, soul::MIGRATIONS)
        .context("migrate core soul")?;

    let mut manifests = Vec::with_capacity(modules.len());
    let mut sinks = Vec::new();
    let mut router = Router::new().route(
        "/v1/health",
        get(|| async { Json(HealthResponse { status: "ok" }) }),
    );

    let ctx = AppContext {
        db: db.clone(),
        data_dir: opts.data_dir,
        cipher: opts.cipher,
        llm: opts.llm,
    };
    for module in modules {
        let id = module.id();
        db.apply_migrations(id, module.migrations())
            .with_context(|| format!("migrate app module {id}"))?;
        manifests.push(module.manifest());
        if let Some(sink) = module.indexer_sink() {
            sinks.push(sink);
        }
        router = router.nest(&format!("/v1/apps/{id}"), module.router(ctx.clone()));
    }

    router = router
        .nest("/v1/apps/indexer", indexer::router(db.clone(), sinks))
        .route(
            "/v1/apps",
            get(move || {
                let apps = manifests.clone();
                async move { Json(AppsResponse { apps }) }
            }),
        );

    let auth_state = AuthState {
        token: opts
            .token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .map(Arc::new),
    };
    let cors_origins = match opts.cors_origin {
        Some(origins) if !origins.trim().is_empty() => origins
            .split(',')
            .map(str::trim)
            .filter(|origin| !origin.is_empty())
            .map(|origin| HeaderValue::from_str(origin).context("invalid CORS origin header value"))
            .collect::<Result<Vec<_>>>()?,
        _ => Vec::new(),
    };

    Ok(router
        .layer(middleware::from_fn_with_state(
            auth_state,
            require_bearer_token,
        ))
        .layer(middleware::from_fn_with_state(
            CorsState {
                origins: cors_origins,
            },
            cors_layer,
        )))
}
