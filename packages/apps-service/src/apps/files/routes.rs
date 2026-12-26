//! HTTP routes of the Files app: `/items` (list + patch) and `/stats`.

use super::now_millis;
use crate::core::{app::AppContext, error::ApiError};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use rusqlite::{params, types::ToSql, Row};
use serde::{Deserialize, Serialize};

/// One indexed file row, as returned by the `/items` routes.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileItem {
    pub id: String,
    pub server_id: String,
    pub account_id: String,
    pub thread_id: String,
    pub message_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_msg_id: Option<String>,
    pub file_name: String,
    pub file_ext: String,
    pub category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_size: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_name: Option<String>,
    pub direction: String,
    pub message_at: i64,
    pub is_starred: bool,
    pub is_archived: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive_rel_path: Option<String>,
    pub is_recalled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListItemsResponse {
    pub items: Vec<FileItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemResponse {
    pub item: FileItem,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CategoryStats {
    pub pdf: i64,
    pub document: i64,
    pub spreadsheet: i64,
    pub presentation: i64,
    pub archive: i64,
    pub other: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsResponse {
    pub total: i64,
    pub archived: i64,
    pub starred: i64,
    pub by_category: CategoryStats,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListItemsQuery {
    #[serde(default)]
    pub server_id: String,
    pub account_id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub starred: Option<bool>,
    #[serde(default)]
    pub archived: Option<bool>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateItemRequest {
    #[serde(default)]
    pub server_id: String,
    pub account_id: String,
    #[serde(default)]
    pub is_starred: Option<bool>,
    #[serde(default)]
    pub is_archived: Option<bool>,
    #[serde(default)]
    pub archive_rel_path: Option<Option<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsQuery {
    #[serde(default)]
    pub server_id: String,
    pub account_id: String,
    #[serde(default)]
    pub thread_id: Option<String>,
}

const SELECT_COLS: &str = "id, server_id, account_id, thread_id, message_id, server_msg_id, \
     file_name, file_ext, category, file_size, sender_id, sender_name, direction, message_at, \
     is_starred, is_archived, archive_rel_path, is_recalled, created_at, updated_at";

fn map_row(row: &Row<'_>) -> rusqlite::Result<FileItem> {
    Ok(FileItem {
        id: row.get(0)?,
        server_id: row.get(1)?,
        account_id: row.get(2)?,
        thread_id: row.get(3)?,
        message_id: row.get(4)?,
        server_msg_id: row.get(5)?,
        file_name: row.get(6)?,
        file_ext: row.get(7)?,
        category: row.get(8)?,
        file_size: row.get(9)?,
        sender_id: row.get(10)?,
        sender_name: row.get(11)?,
        direction: row.get(12)?,
        message_at: row.get(13)?,
        is_starred: row.get::<_, i64>(14)? != 0,
        is_archived: row.get::<_, i64>(15)? != 0,
        archive_rel_path: row.get(16)?,
        is_recalled: row.get::<_, i64>(17)? != 0,
        created_at: row.get(18)?,
        updated_at: row.get(19)?,
    })
}

fn normalize(value: Option<String>) -> Option<String> {
    value.and_then(|raw| {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

fn encode_cursor(item: &FileItem) -> String {
    format!("{}:{}", item.message_at, item.id)
}

fn parse_cursor(raw: &str) -> Option<(i64, String)> {
    let (at, id) = raw.rsplit_once(':')?;
    let at = at.parse::<i64>().ok()?;
    if id.is_empty() {
        return None;
    }
    Some((at, id.to_string()))
}

fn boxed_params(params: &[Box<dyn ToSql>]) -> impl Iterator<Item = &dyn ToSql> {
    params.iter().map(|value| value.as_ref())
}

/// `GET /items`: keyset-paged files with optional conversation, category,
/// search and starred/archived filters.
pub async fn list_items(
    State(ctx): State<AppContext>,
    Query(query): Query<ListItemsQuery>,
) -> Result<Json<ListItemsResponse>, ApiError> {
    let server_id = query.server_id.trim().to_string();
    let account_id = query.account_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    let thread_id = normalize(query.thread_id);
    let category = normalize(query.category);
    let search = normalize(query.q);
    let starred = query.starred;
    let archived = query.archived;
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let cursor = query.cursor.as_deref().and_then(parse_cursor);

    let (items, next_cursor) = ctx
        .db
        .run(move |conn| {
            let mut sql = String::from("SELECT ");
            sql.push_str(SELECT_COLS);
            sql.push_str(" FROM files_items WHERE server_id = ? AND account_id = ?");
            let mut params: Vec<Box<dyn ToSql>> = vec![Box::new(server_id), Box::new(account_id)];
            if let Some(value) = thread_id {
                sql.push_str(" AND thread_id = ?");
                params.push(Box::new(value));
            }
            if let Some(value) = category {
                sql.push_str(" AND category = ?");
                params.push(Box::new(value));
            }
            if let Some(value) = search {
                sql.push_str(" AND file_name LIKE ?");
                params.push(Box::new(format!("%{value}%")));
            }
            if let Some(value) = starred {
                sql.push_str(" AND is_starred = ?");
                params.push(Box::new(i64::from(value)));
            }
            if let Some(value) = archived {
                sql.push_str(" AND is_archived = ?");
                params.push(Box::new(i64::from(value)));
            }
            if let Some((at, id)) = cursor {
                sql.push_str(" AND (message_at < ? OR (message_at = ? AND id < ?))");
                params.push(Box::new(at));
                params.push(Box::new(at));
                params.push(Box::new(id));
            }
            sql.push_str(" ORDER BY message_at DESC, id DESC LIMIT ?");
            params.push(Box::new(limit + 1));

            let mut stmt = conn.prepare(&sql)?;
            let rows =
                stmt.query_map(rusqlite::params_from_iter(boxed_params(&params)), map_row)?;
            let mut items = Vec::new();
            for row in rows {
                items.push(row?);
            }
            let has_more = items.len() as i64 > limit;
            if has_more {
                items.truncate(limit as usize);
            }
            let next_cursor = if has_more {
                items.last().map(encode_cursor)
            } else {
                None
            };
            Ok((items, next_cursor))
        })
        .await?;

    Ok(Json(ListItemsResponse { items, next_cursor }))
}

/// `PATCH /items/{id}`: scoped update for starred, archived and archive path.
pub async fn update_item(
    State(ctx): State<AppContext>,
    Path(id): Path<String>,
    Json(body): Json<UpdateItemRequest>,
) -> Result<Json<ItemResponse>, ApiError> {
    let server_id = body.server_id.trim().to_string();
    let account_id = body.account_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    let archive_rel_path = match body.archive_rel_path {
        Some(Some(raw)) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                Some(None)
            } else {
                Some(Some(trimmed))
            }
        }
        other => other,
    };
    if body.is_starred.is_none() && body.is_archived.is_none() && archive_rel_path.is_none() {
        return Err(ApiError::bad_request(
            "isStarred, isArchived or archiveRelPath is required",
        ));
    }

    let item = ctx
        .db
        .run(move |conn| {
            let mut sets: Vec<String> = Vec::new();
            let mut values: Vec<Box<dyn ToSql>> = Vec::new();
            let mut next = 1usize;
            if let Some(value) = body.is_starred {
                sets.push(format!("is_starred = ?{next}"));
                next += 1;
                values.push(Box::new(i64::from(value)));
            }
            if let Some(value) = body.is_archived {
                sets.push(format!("is_archived = ?{next}"));
                next += 1;
                values.push(Box::new(i64::from(value)));
            }
            if let Some(value) = archive_rel_path {
                sets.push(format!("archive_rel_path = ?{next}"));
                next += 1;
                values.push(Box::new(value));
            }
            sets.push(format!("updated_at = ?{next}"));
            next += 1;
            values.push(Box::new(now_millis()));

            let sql = format!(
                "UPDATE files_items SET {} WHERE id = ?{next} AND server_id = ?{} AND account_id = ?{}",
                sets.join(", "),
                next + 1,
                next + 2,
            );
            values.push(Box::new(id.clone()));
            values.push(Box::new(server_id.clone()));
            values.push(Box::new(account_id.clone()));

            let changed = conn.execute(
                &sql,
                rusqlite::params_from_iter(boxed_params(&values)),
            )?;
            if changed == 0 {
                return Err(ApiError::not_found("file not found"));
            }

            let mut stmt = conn.prepare(&format!(
                "SELECT {SELECT_COLS} FROM files_items \
                 WHERE id = ?1 AND server_id = ?2 AND account_id = ?3"
            ))?;
            let item = stmt
                .query_row(params![id, server_id, account_id], map_row)
                .map_err(|error| match error {
                    rusqlite::Error::QueryReturnedNoRows => {
                        ApiError::not_found("file not found")
                    }
                    other => ApiError::from(other),
                })?;
            Ok(item)
        })
        .await?;

    Ok(Json(ItemResponse { item }))
}

fn scope_filter(
    server_id: &str,
    account_id: &str,
    thread_id: Option<&str>,
) -> (String, Vec<Box<dyn ToSql>>) {
    let mut sql = String::from("WHERE server_id = ? AND account_id = ?");
    let mut params: Vec<Box<dyn ToSql>> = vec![
        Box::new(server_id.to_string()),
        Box::new(account_id.to_string()),
    ];
    if let Some(value) = thread_id {
        sql.push_str(" AND thread_id = ?");
        params.push(Box::new(value.to_string()));
    }
    (sql, params)
}

/// `GET /stats`: file counts for a scope, broken down by category.
pub async fn stats(
    State(ctx): State<AppContext>,
    Query(query): Query<StatsQuery>,
) -> Result<Json<StatsResponse>, ApiError> {
    let server_id = query.server_id.trim().to_string();
    let account_id = query.account_id.trim().to_string();
    if account_id.is_empty() {
        return Err(ApiError::bad_request("accountId is required"));
    }
    let thread_id = normalize(query.thread_id);

    let response = ctx
        .db
        .run(move |conn| {
            let (filter, params) = scope_filter(&server_id, &account_id, thread_id.as_deref());
            let (total, archived, starred) = conn.query_row(
                &format!(
                    "SELECT COUNT(*), COALESCE(SUM(is_archived), 0), COALESCE(SUM(is_starred), 0) \
                     FROM files_items {filter}"
                ),
                rusqlite::params_from_iter(boxed_params(&params)),
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )?;

            let mut by_category = CategoryStats::default();
            let mut stmt = conn.prepare(&format!(
                "SELECT category, COUNT(*) FROM files_items {filter} GROUP BY category"
            ))?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(boxed_params(&params)), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })?;
            for row in rows {
                let (category, count) = row?;
                match category.as_str() {
                    "pdf" => by_category.pdf = count,
                    "document" => by_category.document = count,
                    "spreadsheet" => by_category.spreadsheet = count,
                    "presentation" => by_category.presentation = count,
                    "archive" => by_category.archive = count,
                    _ => by_category.other = count,
                }
            }

            Ok(StatsResponse {
                total,
                archived,
                starred,
                by_category,
            })
        })
        .await?;

    Ok(Json(response))
}
