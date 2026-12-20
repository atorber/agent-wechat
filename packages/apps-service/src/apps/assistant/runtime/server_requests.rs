//! Server-initiated JSON-RPC requests from the DSH runtime: tool approvals and
//! user questions. Kept apart from the frame dispatch in `mod.rs` so both stay
//! small.

use super::{PendingApproval, PendingQuestion, RunningDsh, SharedState};
use crate::apps::assistant::protocol::{
    ApprovalOutcome, ApprovalRequestParams, ApprovalRequestResult, AskUserQuestionAnswer,
    AssistantEventKind, SdkUserQuestionRequest, SdkUserQuestionResult,
};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::oneshot;
use uuid::Uuid;

/// Answer one request the DSH runtime sent to us. A request for a DSH session
/// that no assistant session tracks is refused at once: a one-off turn runs
/// unattended, so it may neither run tools nor ask the user anything.
pub(super) async fn handle_server_request(
    rt: Arc<RunningDsh>,
    shared: Arc<SharedState>,
    id: Value,
    method: String,
    params: Value,
) {
    match method.as_str() {
        "approval/request" => {
            let Ok(req) = serde_json::from_value::<ApprovalRequestParams>(params) else {
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "invalid approval/request params" }
                    }))
                    .await;
                return;
            };
            let Some(local_id) = shared.resolve_local_session_id(&req.session_id).await else {
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": ApprovalRequestResult { outcome: ApprovalOutcome::Rejected }
                    }))
                    .await;
                return;
            };
            let request_id = Uuid::new_v4().to_string();
            let (tx, rx) = oneshot::channel();
            shared.pending_approvals.lock().await.insert(
                request_id.clone(),
                PendingApproval {
                    session_id: local_id.clone(),
                    tx,
                },
            );
            shared
                .record_and_notify(
                    &local_id,
                    AssistantEventKind::ApprovalRequest,
                    json!({
                        "requestId": request_id,
                        "toolName": req.tool_name,
                        "callId": req.call_id,
                        "reason": req.reason,
                    }),
                )
                .await;
            tokio::spawn(async move {
                let outcome = rx.await.unwrap_or(ApprovalOutcome::Cancelled);
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": ApprovalRequestResult { outcome },
                    }))
                    .await;
            });
        }
        "user-question/ask" => {
            let Ok(req) = serde_json::from_value::<SdkUserQuestionRequest>(params) else {
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "invalid user-question/ask params" }
                    }))
                    .await;
                return;
            };
            let Some(local_id) = shared.resolve_local_session_id(&req.session_id).await else {
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "cancelled": true }
                    }))
                    .await;
                return;
            };
            let request_id = req.request_id.clone();
            let (tx, rx) = oneshot::channel();
            shared.pending_questions.lock().await.insert(
                request_id.clone(),
                PendingQuestion {
                    session_id: local_id.clone(),
                    tx,
                },
            );
            shared
                .record_and_notify(
                    &local_id,
                    AssistantEventKind::QuestionRequest,
                    json!({
                        "requestId": request_id,
                        "questions": req.questions,
                    }),
                )
                .await;
            tokio::spawn(async move {
                let result = rx
                    .await
                    .unwrap_or(SdkUserQuestionResult::Cancelled { cancelled: true });
                let result_val = match result {
                    SdkUserQuestionResult::Answered(AskUserQuestionAnswer { answers }) => {
                        json!({ "answers": answers })
                    }
                    SdkUserQuestionResult::Cancelled { cancelled } => {
                        json!({ "cancelled": cancelled })
                    }
                };
                let _ = rt
                    .send_json(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": result_val,
                    }))
                    .await;
            });
        }
        _ => {
            let _ = rt
                .send_json(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("method not found: {method}") }
                }))
                .await;
        }
    }
}
