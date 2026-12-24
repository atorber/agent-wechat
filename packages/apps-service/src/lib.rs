pub mod apps;
pub mod core;

use crate::core::{
    app::{AppContext, AppManifest, ShutdownRegistry},
    auth::{require_bearer_token, AuthState},
    cors::{cors_layer, CorsState},
    db::DbPool,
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
    let (router, _shutdown) =
        build_router_with_modules(apps::registered_apps(), db, data_dir, token, cors_origin)?;
    Ok(router)
}

/// Builds the HTTP router for every registered app module together with the
/// registry of cleanup steps those modules registered. The service runs the
/// registry after it stops serving, so a module-owned child process does not
/// outlive it.
pub fn build_service_with_data_dir(
    db: DbPool,
    data_dir: PathBuf,
    token: Option<String>,
    cors_origin: Option<String>,
) -> Result<(Router, ShutdownRegistry)> {
    build_router_with_modules(apps::registered_apps(), db, data_dir, token, cors_origin)
}

/// Runs migrations for the provided app modules and builds the HTTP router.
pub fn build_router_with_modules(
    modules: Vec<Box<dyn core::app::AppModule>>,
    db: DbPool,
    data_dir: PathBuf,
    token: Option<String>,
    cors_origin: Option<String>,
) -> Result<(Router, ShutdownRegistry)> {
    let mut manifests = Vec::with_capacity(modules.len());
    let mut router = Router::new().route(
        "/v1/health",
        get(|| async { Json(HealthResponse { status: "ok" }) }),
    );

    let ctx = AppContext {
        db: db.clone(),
        data_dir,
        shutdown: ShutdownRegistry::new(),
    };
    for module in modules {
        let id = module.id();
        db.apply_migrations(id, module.migrations())
            .with_context(|| format!("migrate app module {id}"))?;
        manifests.push(module.manifest());
        router = router.nest(&format!("/v1/apps/{id}"), module.router(ctx.clone()));
    }

    router = router.route(
        "/v1/apps",
        get(move || {
            let apps = manifests.clone();
            async move { Json(AppsResponse { apps }) }
        }),
    );

    let auth_state = AuthState {
        token: token
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .map(Arc::new),
    };
    let cors_origins = match cors_origin {
        Some(origins) if !origins.trim().is_empty() => origins
            .split(',')
            .map(str::trim)
            .filter(|origin| !origin.is_empty())
            .map(|origin| HeaderValue::from_str(origin).context("invalid CORS origin header value"))
            .collect::<Result<Vec<_>>>()?,
        _ => Vec::new(),
    };

    let shutdown = ctx.shutdown.clone();
    let router = router
        .layer(middleware::from_fn_with_state(
            auth_state,
            require_bearer_token,
        ))
        .layer(middleware::from_fn_with_state(
            CorsState {
                origins: cors_origins,
            },
            cors_layer,
        ));
    Ok((router, shutdown))
}
