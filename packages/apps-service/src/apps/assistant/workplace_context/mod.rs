//! Read-only Workplace context and Today Cockpit aggregation for the Assistant.
//!
//! Mode 2 privacy boundary: everything here reads `apps.db` Workplace tables
//! only. Raw chat messages outside the Work Circle are never queried.

mod prompt;
mod query;
mod summary;
#[cfg(test)]
mod tests;
mod types;

pub use summary::today_summary;

use crate::core::{db::DbPool, error::ApiError};

/// Builds the size-bounded `<workplace_knowledge>` block for a Global Copilot
/// turn, or `None` when no Workplace knowledge has been stored yet.
pub async fn build_workplace_knowledge(
    db: &DbPool,
    server_id: &str,
    account_id: &str,
    prompt: &str,
) -> Result<Option<String>, ApiError> {
    let server_id = server_id.to_string();
    let account_id = account_id.to_string();
    let prompt = prompt.to_string();
    db.run(move |conn| prompt::build(conn, &server_id, &account_id, &prompt))
        .await
}
