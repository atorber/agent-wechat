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
            let wait = shared.user_response_timeout;
            let shared_for_wait = shared.clone();
            let local_for_wait = local_id.clone();
            let request_for_wait = request_id.clone();
            tokio::spawn(async move {
                let outcome = match tokio::time::timeout(wait, rx).await {
                    Ok(Ok(outcome)) => outcome,
                    Ok(Err(_)) => ApprovalOutcome::Cancelled,
                    Err(_) => {
                        // The user never answered: take the entry back so a
                        // later answer is refused, and record the cancellation
                        // the UI would have recorded.
                        if shared_for_wait
                            .pending_approvals
                            .lock()
                            .await
                            .remove(&request_for_wait)
                            .is_some()
                        {
                            shared_for_wait
                                .record_and_notify(
                                    &local_for_wait,
                                    AssistantEventKind::ApprovalResolved,
                                    json!({
                                        "requestId": request_for_wait,
                                        "outcome": ApprovalOutcome::Cancelled
                                    }),
                                )
                                .await;
                        }
                        ApprovalOutcome::Cancelled
                    }
                };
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
            let wait = shared.user_response_timeout;
            let shared_for_wait = shared.clone();
            let local_for_wait = local_id.clone();
            let request_for_wait = request_id.clone();
            tokio::spawn(async move {
                let result = match tokio::time::timeout(wait, rx).await {
                    Ok(Ok(result)) => result,
                    Ok(Err(_)) => SdkUserQuestionResult::Cancelled { cancelled: true },
                    Err(_) => {
                        // The user never answered: take the entry back so a
                        // later answer is refused, and record the cancellation
                        // the UI would have recorded.
                        if shared_for_wait
                            .pending_questions
                            .lock()
                            .await
                            .remove(&request_for_wait)
                            .is_some()
                        {
                            shared_for_wait
                                .record_and_notify(
                                    &local_for_wait,
                                    AssistantEventKind::QuestionResolved,
                                    json!({ "requestId": request_for_wait, "cancelled": true }),
                                )
                                .await;
                        }
                        SdkUserQuestionResult::Cancelled { cancelled: true }
                    }
                };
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
