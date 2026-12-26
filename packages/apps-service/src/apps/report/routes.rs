//! The HTTP routes of the daily report app.

use super::{
    digest::{optional_string, read_digest},
    generate::generate_report as run_generation,
    prompt::{build_prompt, PreviousReport},
    store::{
        find_report, list_reports as query_reports, now_ms, parse_report_kind, report_scope,
        save_report, valid_day,
    },
    ReportState,
};
use crate::{
    apps::assistant::{
        config::{has_usable_dsh, resolve_dsh_home},
        protocol::AssistantAvailability,
        store as assistant_store,
    },
    core::{
        error::ApiError,
        llm::{service::engine_status, store as llm_store, ActiveEngine},
    },
};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

/// The query of the report routes. Every field is read as text, so a value of
/// another type is simply absent.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReportsQuery {
    #[serde(default)]
    server_id: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    limit: Option<String>,
}

/// The page size: a leading integer clamped to 1..=200, or 60 when the value
/// has none.
fn clamp_limit(raw: Option<&str>) -> i64 {
    let text = raw.unwrap_or_default().trim_start();
    let (sign, rest) = match text.strip_prefix('-') {
        Some(rest) => (-1i128, rest),
        None => (1i128, text.strip_prefix('+').unwrap_or(text)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return 60;
    }
    let wanted = digits.parse::<i128>().unwrap_or(i128::MAX);
    (sign * wanted).clamp(1, 200) as i64
}

/// Marks one report key as being generated for as long as the guard lives.
struct RunningGuard {
    running: Arc<Mutex<HashSet<String>>>,
    key: String,
}

impl RunningGuard {
    fn acquire(running: &Arc<Mutex<HashSet<String>>>, key: String) -> Result<Self, ApiError> {
        let mut in_flight = running.lock().unwrap_or_else(|err| err.into_inner());
        if !in_flight.insert(key.clone()) {
            return Err(ApiError::conflict(
                "a daily report is already being generated",
            ));
        }
        drop(in_flight);
        Ok(Self {
            running: running.clone(),
            key,
        })
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.running
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(&self.key);
    }
}

/// `GET /status`: whether the effective engine can generate a report.
///
/// With BYOK active and no usable provider the answer is `unconfigured`. DSH
/// mode reports `ready` or `dsh_missing`, which existing clients understand.
/// Routers without the `llm` module keep the legacy DSH answer.
pub(super) async fn status(State(state): State<ReportState>) -> Result<Json<Value>, ApiError> {
    let has_llm = llm_store::tables_exist(&state.ctx.db).await?;
    if !has_llm {
        return legacy_status(&state).await;
    }
    let settings = assistant_store::load_settings(&state.ctx.db).await?;
    let dsh_home = resolve_dsh_home(&state.supervisor.options);
    let dsh_available = has_usable_dsh(
        &state.supervisor.options,
        settings.dsh_path.as_deref(),
        &dsh_home,
    );
    let resolved = engine_status(&state.ctx.db, dsh_available).await?;
    let availability = match (resolved.engine, resolved.availability) {
        (_, "ready") => AssistantAvailability::Ready,
        (ActiveEngine::Dsh, _) => AssistantAvailability::DshMissing,
        (ActiveEngine::Byok, _) => AssistantAvailability::Unconfigured,
    };
    Ok(Json(json!({
        "availability": availability,
        "engine": resolved.engine,
    })))
}

async fn legacy_status(state: &ReportState) -> Result<Json<Value>, ApiError> {
    let settings = assistant_store::load_settings(&state.ctx.db).await?;
    let cfg = crate::apps::assistant::config::resolve_runtime_config(
        &state.ctx.data_dir,
        &state.supervisor.options,
        settings.dsh_path.as_deref(),
        settings.provider.as_deref(),
        settings.model.as_deref(),
    )
    .map_err(|err| ApiError::internal(err.to_string()))?;
    let availability = if cfg.dsh_bin.is_some() {
        AssistantAvailability::Ready
    } else {
        AssistantAvailability::DshMissing
    };
    Ok(Json(json!({ "availability": availability })))
}

/// `GET /reports`: the stored reports of one account, newest day first.
pub(super) async fn list_reports(
    State(state): State<ReportState>,
    Query(query): Query<ReportsQuery>,
) -> Result<Json<Value>, ApiError> {
    let scope = report_scope(
        query.server_id.as_deref(),
        query.account_id.as_deref(),
        query.thread_id.as_deref(),
        None,
        None,
    )?;
    let kind_value = query.kind.as_ref().map(|kind| Value::String(kind.clone()));
    let kind = parse_report_kind(kind_value.as_ref())?;
    let limit = clamp_limit(query.limit.as_deref());
    let thread_filter = query.thread_id.as_ref().map(|_| scope.thread_id.clone());
    let reports = state
        .ctx
        .db
        .run(move |conn| {
            query_reports(conn, &scope, thread_filter.as_deref(), kind, limit)
                .map_err(ApiError::from)
        })
        .await?;
    Ok(Json(json!({ "reports": reports })))
}

/// `GET /reports/{day}`: the report of one scope and day, or `null`.
pub(super) async fn get_report(
    State(state): State<ReportState>,
    Path(day): Path<String>,
    Query(query): Query<ReportsQuery>,
) -> Result<Json<Value>, ApiError> {
    if !valid_day(&day) {
        return Err(ApiError::bad_request("day must be a valid YYYY-MM-DD date"));
    }
    let kind_value = query.kind.as_ref().map(|kind| Value::String(kind.clone()));
    let scope = report_scope(
        query.server_id.as_deref(),
        query.account_id.as_deref(),
        query.thread_id.as_deref(),
        None,
        kind_value.as_ref(),
    )?;
    let report = state
        .ctx
        .db
        .run(move |conn| find_report(conn, &scope, &day).map_err(ApiError::from))
        .await?;
    Ok(Json(json!({ "report": report })))
}

/// `POST /reports/{day}/generate`: write the report of one scope and day from
/// the digest in the body, or update the report already stored for it.
pub(super) async fn generate_report(
    State(state): State<ReportState>,
    Path(day): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    if !valid_day(&day) {
        return Err(ApiError::bad_request("day must be a valid YYYY-MM-DD date"));
    }
    let body: Value = serde_json::from_slice(&body)
        .map_err(|_| ApiError::bad_request("request body must be a JSON object"))?;
    if !body.is_object() {
        return Err(ApiError::bad_request("request body must be a JSON object"));
    }
    let scope = report_scope(
        body.get("serverId").and_then(Value::as_str),
        body.get("accountId").and_then(Value::as_str),
        body.get("threadId").and_then(Value::as_str),
        body.get("threadName").and_then(Value::as_str),
        body.get("kind"),
    )?;
    let day_in_body = optional_string(body.get("day"), "day")?
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(day_in_body) = day_in_body {
        if day_in_body != day {
            return Err(ApiError::bad_request("day in the path and body must agree"));
        }
    }
    let messages = read_digest(&body)?;
    let time_zone = optional_string(body.get("timezone"), "timezone")?
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let key = format!(
        "{}\n{}\n{}\n{}",
        scope.server_id, scope.account_id, scope.thread_id, day
    );
    let _guard = RunningGuard::acquire(&state.running, key)?;

    let stored = {
        let scope = scope.clone();
        let day = day.clone();
        state
            .ctx
            .db
            .run(move |conn| find_report(conn, &scope, &day).map_err(ApiError::from))
            .await?
    };
    let previous = stored
        .as_ref()
        .filter(|report| !report.content.trim().is_empty())
        .map(|report| PreviousReport {
            content: report.content.clone(),
            generation: report.generation,
        });
    let prompt = build_prompt(
        &day,
        &messages,
        time_zone,
        previous.as_ref(),
        scope.kind,
        scope.display_name(),
    );
    let content = run_generation(&state, prompt).await?;

    let now = now_ms();
    let saved = state
        .ctx
        .db
        .run(move |conn| {
            save_report(conn, &scope, &day, &content, now)?;
            find_report(conn, &scope, &day).map_err(ApiError::from)
        })
        .await?;
    let Some(saved) = saved else {
        return Err(ApiError::internal("the report was not saved"));
    };
    Ok(Json(json!({ "report": saved })))
}
