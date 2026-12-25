use crate::core::error::ApiError;
use serde::{Deserialize, Serialize};

/// Conversation scope shared by all apps so data is isolated per hub, account, and thread.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppScope {
    #[serde(default)]
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
}

impl AppScope {
    pub fn validate(&self) -> Result<(), ApiError> {
        if self.account_id.trim().is_empty() {
            return Err(ApiError::bad_request("accountId is required"));
        }
        if self.thread_id.trim().is_empty() {
            return Err(ApiError::bad_request("threadId is required"));
        }
        Ok(())
    }

    pub fn normalized(&self) -> Result<Self, ApiError> {
        self.validate()?;
        Ok(Self {
            server_id: self.server_id.trim().to_string(),
            account_id: self.account_id.trim().to_string(),
            thread_id: self.thread_id.trim().to_string(),
        })
    }
}
