//! What one frame from DSH's stdout means: a reply to a request this service
//! sent, a request from DSH, or a notification about a session.

use super::server_requests::handle_server_request;
use super::{RunningDsh, SharedState};
use crate::apps::assistant::{
    protocol::{
        project_dsh_event, AssistantEventKind, SdkUserQuestionCancelled, SessionEventNotification,
        SessionStatusNotification, TurnErrorCode, TurnErrorPayload,
    },
    store,
};
use serde_json::{json, Value};
use std::sync::Arc;

/// Route one stdout frame: a response, a server request (which has an id) or a
/// notification (which has none).
pub(super) async fn dispatch_frame(rt: &Arc<RunningDsh>, shared: &Arc<SharedState>, frame: Value) {
    let has_id = frame.get("id").is_some_and(|v| !v.is_null());
    let method = frame
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);

    if has_id && method.is_none() {
        handle_rpc_response(rt, &frame).await;
        return;
    }
    if let Some(method_name) = method {
        let params = frame.get("params").cloned().unwrap_or(json!({}));
        if has_id {
            let id = frame.get("id").cloned().unwrap_or(Value::Null);
            handle_server_request(rt.clone(), shared.clone(), id, method_name, params).await;
        } else {
            handle_notification(shared, &method_name, params).await;
        }
    }
}

async fn handle_rpc_response(rt: &RunningDsh, frame: &Value) {
    let Some(id) = frame.get("id").and_then(Value::as_u64) else {
        return;
    };
    let waiter = rt.pending_rpc.lock().await.remove(&id);
    let Some(tx) = waiter else {
        return;
    };
    if let Some(err) = frame.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("JSON-RPC error")
            .to_string();
        let _ = tx.send(Err(msg));
    } else {
        let _ = tx.send(Ok(frame.get("result").cloned().unwrap_or(Value::Null)));
    }
}

async fn handle_notification(shared: &SharedState, method: &str, params: Value) {
    match method {
        "session.event" => {
            match serde_json::from_value::<SessionEventNotification>(params.clone()) {
                Ok(note) => {
                    shared.forward_event(&note.session_id, &note.event).await;
                    let Some(local_id) = shared.resolve_local_session_id(&note.session_id).await
                    else {
                        return;
                    };
                    if let Some((kind, payload)) = project_dsh_event(&note.event) {
                        shared.record_and_notify(&local_id, kind, payload).await;
                    }
                }
                Err(_) => {
                    let Some(dsh_session_id) = params.get("sessionId").and_then(Value::as_str)
                    else {
                        return;
                    };
                    let Some(local_id) = shared.resolve_local_session_id(dsh_session_id).await
                    else {
                        return;
                    };
                    shared
                        .record_and_notify(
                            &local_id,
                            AssistantEventKind::TurnError,
                            TurnErrorPayload::new(TurnErrorCode::UnsupportedEvent, None).to_value(),
                        )
                        .await;
                }
            }
        }
        "session.status" => {
            let Ok(note) = serde_json::from_value::<SessionStatusNotification>(params) else {
                return;
            };
            let Some(local_id) = shared.resolve_local_session_id(&note.session_id).await else {
                return;
            };
            let _ =
                store::set_session_status(&shared.db, local_id.clone(), note.status, None).await;
            shared
                .record_and_notify(
                    &local_id,
                    AssistantEventKind::Status,
                    json!({ "status": note.status.as_str() }),
                )
                .await;
        }
        "user-question.cancelled" => {
            let Ok(note) = serde_json::from_value::<SdkUserQuestionCancelled>(params) else {
                return;
            };
            let removed = shared
                .pending_questions
                .lock()
                .await
                .remove(&note.request_id);
            if let Some(entry) = removed {
                shared
                    .record_and_notify(
                        &entry.session_id,
                        AssistantEventKind::QuestionResolved,
                        json!({ "requestId": note.request_id, "cancelled": true }),
                    )
                    .await;
            }
        }
        _ => {}
    }
}
