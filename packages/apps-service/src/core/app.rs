use crate::core::db::DbPool;
use axum::Router;
use serde::Serialize;
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex},
};

/// A single versioned SQL migration owned by an app module.
pub struct Migration {
    pub version: u32,
    pub sql: &'static str,
}

/// Public metadata returned by `GET /v1/apps` for each registered app.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppManifest {
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
}

/// One cleanup step an app module runs when the service shuts down.
type ShutdownHook = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The cleanup steps app modules registered while their routers were built.
/// Clones share one list, so a module that mounts its router after the service
/// was assembled still adds to the registry the service holds.
#[derive(Clone, Default)]
pub struct ShutdownRegistry {
    hooks: Arc<Mutex<Vec<ShutdownHook>>>,
}

impl ShutdownRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register one cleanup step. Steps run in registration order.
    pub fn register<F>(&self, hook: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.hooks
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .push(Box::pin(hook));
    }

    /// Run every registered step. A step that panics does not stop the others.
    pub async fn run(self) {
        let hooks = std::mem::take(&mut *self.hooks.lock().unwrap_or_else(|err| err.into_inner()));
        for hook in hooks {
            if let Err(err) = tokio::spawn(hook).await {
                eprintln!("apps-service shutdown step failed: {err}");
            }
        }
    }
}

/// Shared runtime services passed to every app module when mounting its router.
#[derive(Clone)]
pub struct AppContext {
    pub db: DbPool,
    pub data_dir: PathBuf,
    pub shutdown: ShutdownRegistry,
}

/// Uniform interface implemented by every backend app hosted in `apps-service`.
pub trait AppModule: Send + Sync {
    fn id(&self) -> &'static str;
    fn manifest(&self) -> AppManifest;
    fn migrations(&self) -> &'static [Migration];
    fn router(&self, ctx: AppContext) -> Router;
}
