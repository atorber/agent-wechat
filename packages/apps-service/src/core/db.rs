use crate::core::app::Migration;
use crate::core::error::ApiError;
use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Shared SQLite pool (single connection behind a mutex, executed via `spawn_blocking`).
#[derive(Clone)]
pub struct DbPool {
    conn: Arc<Mutex<Connection>>,
}

#[cfg(unix)]
fn restrict(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .with_context(|| format!("restrict permissions of {}", path.display()))
}

impl DbPool {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("create apps db directory {}", parent.display()))?;
                #[cfg(unix)]
                restrict(parent, 0o700)?;
            }
        }
        let conn = Connection::open(path)
            .with_context(|| format!("open apps database {}", path.display()))?;
        #[cfg(unix)]
        restrict(path, 0o600)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("open in-memory apps database")?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS app_migrations (
               app_id     TEXT NOT NULL,
               version    INTEGER NOT NULL,
               applied_at INTEGER NOT NULL,
               PRIMARY KEY (app_id, version)
             );",
        )
        .context("initialize apps database pragmas and migrations table")?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub async fn run<F, T>(&self, f: F) -> Result<T, ApiError>
    where
        F: FnOnce(&mut Connection) -> Result<T, ApiError> + Send + 'static,
        T: Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn
                .lock()
                .map_err(|_| ApiError::internal("database lock poisoned"))?;
            f(&mut guard)
        })
        .await
        .map_err(|err| ApiError::internal(format!("database task failed: {err}")))?
    }

    pub fn apply_migrations(&self, app_id: &str, migrations: &[Migration]) -> Result<()> {
        let mut sorted: Vec<&Migration> = migrations.iter().collect();
        sorted.sort_by_key(|m| m.version);

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("database lock poisoned"))?;

        for migration in sorted {
            let applied: bool = conn
                .query_row(
                    "SELECT 1 FROM app_migrations WHERE app_id = ?1 AND version = ?2",
                    params![app_id, migration.version],
                    |_| Ok(true),
                )
                .unwrap_or(false);
            if applied {
                continue;
            }

            let tx = conn
                .transaction()
                .with_context(|| format!("start migration {} v{}", app_id, migration.version))?;
            tx.execute_batch(migration.sql)
                .with_context(|| format!("apply migration {} v{}", app_id, migration.version))?;
            tx.execute(
                "INSERT INTO app_migrations (app_id, version, applied_at) VALUES (?1, ?2, ?3)",
                params![app_id, migration.version, now_millis()],
            )
            .with_context(|| format!("record migration {} v{}", app_id, migration.version))?;
            tx.commit()
                .with_context(|| format!("commit migration {} v{}", app_id, migration.version))?;
        }
        Ok(())
    }
}
