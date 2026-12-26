//! The HTTP routes of the daily report app.

use super::{
    catchup::{read_catchup, run_catchup, CatchupResult},
    digest::{optional_string, read_digest, DigestMessage},
    generate::generate_report as run_generation,
    prompt::{build_prompt, PreviousReport},
    store::{
        find_report, list_reports as query_reports, now_ms, parse_report_kind, report_scope,
        save_report, valid_auto_time, valid_day, ReportSchedule, ReportScope,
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
        soul::{
            format_multi_thread_soul_prompt, format_thread_soul_prompt, load_thread_soul_bundle,
        },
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
    let soul_context = load_soul_context(&state, &scope, &messages).await?;
    let prompt = build_prompt(
        &day,
        &messages,
        time_zone,
        previous.as_ref(),
        scope.kind,
        scope.display_name(),
        soul_context.as_deref(),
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

/// The Work Circle / Soul context to attach to a report prompt. A single-chat
/// report reads that chat's own profile; an account-wide report assembles the
/// profiles of every chat the digest names.
async fn load_soul_context(
    state: &ReportState,
    scope: &ReportScope,
    messages: &[DigestMessage],
) -> Result<Option<String>, ApiError> {
    if !scope.thread_id.is_empty() {
        let server_id = scope.server_id.clone();
        let account_id = scope.account_id.clone();
        let thread_id = scope.thread_id.clone();
        return state
            .ctx
            .db
            .run(move |conn| {
                let bundle = load_thread_soul_bundle(conn, &server_id, &account_id, &thread_id)?;
                Ok(format_thread_soul_prompt(&bundle))
            })
            .await;
    }
    let mut thread_ids = Vec::new();
    let mut seen = HashSet::new();
    for message in messages {
        if let Some(thread_id) = message.thread_id.as_deref() {
            if seen.insert(thread_id.to_string()) {
                thread_ids.push(thread_id.to_string());
            }
        }
    }
    if thread_ids.is_empty() {
        return Ok(None);
    }
    let server_id = scope.server_id.clone();
    let account_id = scope.account_id.clone();
    state
        .ctx
        .db
        .run(move |conn| {
            format_multi_thread_soul_prompt(conn, &server_id, &account_id, &thread_ids)
        })
        .await
}

/// The query of the schedule routes. Every field is read as text.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScheduleQuery {
    #[serde(default)]
    server_id: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
}

/// `GET /schedule`: the auto-report schedule of one account, with sensible
/// defaults when nothing has been saved yet.
pub(super) async fn get_schedule(
    State(state): State<ReportState>,
    Query(query): Query<ScheduleQuery>,
) -> Result<Json<Value>, ApiError> {
    let server_id = query.server_id.unwrap_or_default().trim().to_string();
    let account_id = query
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|account_id| !account_id.is_empty())
        .ok_or_else(|| ApiError::bad_request("accountId is required"))?;
    let account_id = account_id.to_string();
    let schedule = state
        .ctx
        .db
        .run(move |conn| {
            let loaded =
                ReportSchedule::load(conn, &server_id, &account_id).map_err(ApiError::from)?;
            Ok(loaded
                .unwrap_or_else(|| ReportSchedule::defaults(server_id.clone(), account_id.clone())))
        })
        .await?;
    Ok(Json(json!({ "schedule": schedule })))
}

/// `PATCH /schedule`: update any provided schedule field. `autoTime` must be a
/// valid `HH:MM` time between `00:00` and `23:59`.
pub(super) async fn patch_schedule(
    State(state): State<ReportState>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let body: Value = serde_json::from_slice(&body)
        .map_err(|_| ApiError::bad_request("request body must be a JSON object"))?;
    if !body.is_object() {
        return Err(ApiError::bad_request("request body must be a JSON object"));
    }
    let server_id = optional_string(body.get("serverId"), "serverId")?
        .unwrap_or_default()
        .trim()
        .to_string();
    let account_id = optional_string(body.get("accountId"), "accountId")?
        .map(str::trim)
        .filter(|account_id| !account_id.is_empty())
        .ok_or_else(|| ApiError::bad_request("accountId is required"))?;
    let account_id = account_id.to_string();

    let mut schedule = state
        .ctx
        .db
        .run(move |conn| {
            let loaded =
                ReportSchedule::load(conn, &server_id, &account_id).map_err(ApiError::from)?;
            Ok(loaded
                .unwrap_or_else(|| ReportSchedule::defaults(server_id.clone(), account_id.clone())))
        })
        .await?;

    if let Some(value) = body.get("autoEnabled").and_then(Value::as_bool) {
        schedule.auto_enabled = value;
    }
    if let Some(value) = optional_string(body.get("autoTime"), "autoTime")? {
        schedule.auto_time = value.trim().to_string();
    }
    if let Some(value) = body.get("workCircleOnly").and_then(Value::as_bool) {
        schedule.work_circle_only = value;
    }
    for (field, target) in [
        ("lastAutoDay", &mut schedule.last_auto_day),
        ("lastCatchupDay", &mut schedule.last_catchup_day),
    ] {
        match body.get(field) {
            Some(Value::Null) => *target = None,
            Some(Value::String(value)) => {
                let value = value.trim();
                *target = if value.is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            }
            Some(_) => {
                return Err(ApiError::bad_request(format!(
                    "{field} must be a string or null"
                )));
            }
            None => {}
        }
    }
    if !valid_auto_time(&schedule.auto_time) {
        return Err(ApiError::bad_request(
            "autoTime must be an HH:MM time between 00:00 and 23:59",
        ));
    }
    schedule.updated_at = now_ms();
    let saved = schedule.clone();
    state
        .ctx
        .db
        .run(move |conn| saved.save(conn).map_err(ApiError::from))
        .await?;
    Ok(Json(json!({ "schedule": schedule })))
}

/// `POST /catch-up`: a structured catch-up summary of one chat's unread
/// messages, weighted by the chat's Work Circle / Soul profile.
pub(super) async fn catch_up(
    State(state): State<ReportState>,
    body: Bytes,
) -> Result<Json<CatchupResult>, ApiError> {
    let body: Value = serde_json::from_slice(&body)
        .map_err(|_| ApiError::bad_request("request body must be a JSON object"))?;
    if !body.is_object() {
        return Err(ApiError::bad_request("request body must be a JSON object"));
    }
    let input = read_catchup(&body)?;
    let result = run_catchup(&state, input).await?;
    Ok(Json(result))
}
