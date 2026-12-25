//! Supervisor sharing and one-off turns.
//!
//! The assistant drives long-lived DSH sessions whose events the UI follows
//! through the assistant timeline. Other apps only need a single unattended
//! turn, such as the daily report. Such a turn runs in a DSH session that no
//! assistant session tracks, so its approvals are refused, its questions are
//! cancelled and its events stay out of the assistant timeline. This module
//! holds the slot that lets several apps share one supervisor, and the small
//! API a one-off turn uses to observe its own events.

use super::DshSupervisor;
use crate::{
    apps::assistant::config::{AssistantRuntimeOptions, ResolvedRuntimeConfig},
    core::{db::DbPool, error::ApiError},
};
use serde_json::Value;
use std::sync::{Arc, OnceLock};
use tokio::sync::mpsc;

/// A lazily created supervisor shared by every app that needs the DSH runtime.
/// The first app to build its router creates it; later apps reuse it, so all
/// apps drive one DSH process instead of one each.
#[derive(Clone, Default)]
pub struct SharedSupervisor {
    options: AssistantRuntimeOptions,
    slot: Arc<OnceLock<DshSupervisor>>,
}

impl SharedSupervisor {
    pub fn new(options: AssistantRuntimeOptions) -> Self {
        Self {
            options,
            slot: Arc::new(OnceLock::new()),
        }
    }

    /// The shared supervisor, created with `db` on first use.
    pub fn get_or_init(&self, db: DbPool) -> DshSupervisor {
        self.slot
            .get_or_init(|| DshSupervisor::new(db, self.options.clone()))
            .clone()
    }
}

impl DshSupervisor {
    /// Observe the raw `session.event` payloads of one DSH session that no
    /// assistant session tracks. Register the tap before submitting the
    /// prompt: events can follow the query acknowledgement immediately.
    pub async fn tap_session_events(&self, dsh_session_id: &str) -> mpsc::UnboundedReceiver<Value> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.shared
            .event_taps
            .lock()
            .await
            .insert(dsh_session_id.to_string(), tx);
        rx
    }

    /// Start one prompt in a fresh DSH session without registering it as an
    /// assistant session: no resume, no timeline, approvals refused.
    pub async fn submit_untracked_prompt(
        &self,
        cfg: &ResolvedRuntimeConfig,
        dsh_session_id: String,
        prompt_text: String,
    ) -> Result<(), ApiError> {
        let rt = self.open_turn(cfg).await?;
        self.send_query(&rt, dsh_session_id, prompt_text).await
    }

    /// Forget a one-off turn once it has ended: its tap and its entry in the
    /// runtime's active sessions are no longer needed.
    pub async fn forget_untracked_turn(&self, dsh_session_id: &str) {
        self.shared.event_taps.lock().await.remove(dsh_session_id);
        let rt = { self.shared.runtime.lock().await.clone() };
        if let Some(rt) = rt {
            rt.active_dsh_sessions.lock().await.remove(dsh_session_id);
        }
    }
}
