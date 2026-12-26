use crate::core::{crypto::MasterCipher, db::DbPool, indexer::IndexerSink, llm::LlmService};
use axum::Router;
use serde::Serialize;
use std::{path::PathBuf, sync::Arc};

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

/// Shared runtime services passed to every app module when mounting its router.
#[derive(Clone)]
pub struct AppContext {
    pub db: DbPool,
    pub data_dir: PathBuf,
    pub cipher: Arc<MasterCipher>,
    pub llm: Arc<dyn LlmService>,
}

/// Uniform interface implemented by every backend app hosted in `apps-service`.
pub trait AppModule: Send + Sync {
    fn id(&self) -> &'static str;
    fn manifest(&self) -> AppManifest;
    fn migrations(&self) -> &'static [Migration];
    fn router(&self, ctx: AppContext) -> Router;

    /// Optional sink invoked inside `/v1/apps/indexer/ingest` transactions.
    fn indexer_sink(&self) -> Option<Arc<dyn IndexerSink>> {
        None
    }
}
