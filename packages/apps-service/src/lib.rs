pub mod apps;
pub mod core;

use crate::core::{
    app::{AppContext, AppManifest},
    auth::{require_bearer_token, AuthState},
    cors::{cors_layer, CorsState},
    db::DbPool,
};
use anyhow::{Context, Result};
use axum::{http::HeaderValue, middleware, routing::get, Json, Router};
use serde::Serialize;
use std::sync::Arc;

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

#[derive(Serialize)]
struct AppsResponse {
    apps: Vec<AppManifest>,
}

/// Runs migrations for every registered app module and builds the HTTP router.
pub fn build_router(
    db: DbPool,
    token: Option<String>,
    cors_origin: Option<String>,
) -> Result<Router> {
    let modules = apps::registered_apps();
    let mut manifests = Vec::with_capacity(modules.len());
    let mut router = Router::new().route(
        "/v1/health",
        get(|| async { Json(HealthResponse { status: "ok" }) }),
    );

    let ctx = AppContext { db: db.clone() };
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
    let cors_header = match cors_origin {
        Some(origin) if !origin.trim().is_empty() => Some(Arc::new(
            HeaderValue::from_str(origin.trim()).context("invalid CORS origin header value")?,
        )),
        _ => None,
    };

    Ok(router
        .layer(middleware::from_fn_with_state(
            auth_state,
            require_bearer_token,
        ))
        .layer(middleware::from_fn_with_state(
            CorsState {
                origin: cors_header,
            },
            cors_layer,
        )))
}
