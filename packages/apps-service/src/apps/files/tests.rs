use super::{category_for_ext, file_ext};
use crate::{build_router, core::db::DbPool};
use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;

async fn send(
    app: &axum::Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(value) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(value.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

async fn ingest_files(
    app: &axum::Router,
    server_id: &str,
    account_id: &str,
    files: Value,
) -> Value {
    let (status, body) = send(
        app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        None,
        Some(json!({
            "serverId": server_id,
            "accountId": account_id,
            "files": files,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    body
}

async fn list_items(app: &axum::Router, query: &str) -> Vec<Value> {
    let (status, body) = send(
        app,
        Method::GET,
        &format!("/v1/apps/files/items?{query}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    body["items"].as_array().cloned().unwrap_or_default()
}

#[test]
fn categories_are_derived_from_file_extensions() {
    for (name, expected_ext, expected_category) in [
        ("report.pdf", "pdf", "pdf"),
        ("notes.docx", "docx", "document"),
        ("sheet.XLSX", "xlsx", "spreadsheet"),
        ("deck.key", "key", "presentation"),
        ("backup.tar.gz", "gz", "archive"),
        ("no-extension", "", "other"),
    ] {
        let ext = file_ext(name);
        assert_eq!(ext, expected_ext);
        assert_eq!(category_for_ext(&ext), expected_category);
    }
}

#[tokio::test]
async fn ingest_fans_out_into_files_items() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    let (status, manifest) = send(&app, Method::GET, "/v1/apps", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(manifest["apps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|app| app["id"] == "files"));

    let (status, ingested) = send(
        &app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "files": [
                { "threadId": "group-1@chatroom", "messageId": "m1", "fileName": "report.pdf", "senderName": "Alice", "messageAt": 1000 },
                { "threadId": "group-1@chatroom", "messageId": "m2", "fileName": "data.xlsx", "fileSize": 123, "messageAt": 2000 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ingested["upsertedFiles"], 2);

    let items = list_items(
        &app,
        "serverId=srv-1&accountId=acc-1&threadId=group-1%40chatroom",
    )
    .await;
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["fileName"], "data.xlsx");
    assert_eq!(items[0]["category"], "spreadsheet");
    assert!(items[0]["senderId"].is_null());
    assert_eq!(items[1]["fileName"], "report.pdf");
    assert_eq!(items[1]["category"], "pdf");
    assert_eq!(items[1]["senderName"], "Alice");
}

#[tokio::test]
async fn reingest_preserves_starred_archived_and_archive_path() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    ingest_files(
        &app,
        "srv-1",
        "acc-1",
        json!([{ "threadId": "t1", "messageId": "m1", "fileName": "spec.pdf", "messageAt": 1000 }]),
    )
    .await;

    let items = list_items(&app, "serverId=srv-1&accountId=acc-1&threadId=t1").await;
    let id = items[0]["id"].as_str().unwrap().to_string();

    let (status, updated) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/files/items/{id}"),
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "isStarred": true,
            "isArchived": true,
            "archiveRelPath": "2026-12/spec.pdf"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["item"]["isStarred"], true);
    assert_eq!(updated["item"]["isArchived"], true);
    assert_eq!(updated["item"]["archiveRelPath"], "2026-12/spec.pdf");

    // Re-ingest the same message with different metadata.
    ingest_files(
        &app,
        "srv-1",
        "acc-1",
        json!([{ "threadId": "t1", "messageId": "m1", "fileName": "spec-v2.pdf", "fileSize": 999, "messageAt": 5000 }]),
    )
    .await;

    let items = list_items(&app, "serverId=srv-1&accountId=acc-1&threadId=t1").await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["fileName"], "spec-v2.pdf");
    assert_eq!(items[0]["isStarred"], true);
    assert_eq!(items[0]["isArchived"], true);
    assert_eq!(items[0]["archiveRelPath"], "2026-12/spec.pdf");
}

#[tokio::test]
async fn recall_marks_matching_rows_without_deleting_them() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    ingest_files(
        &app,
        "srv-1",
        "acc-1",
        json!([
            { "threadId": "t1", "messageId": "m1", "fileName": "a.pdf", "messageAt": 1000 },
            { "threadId": "t1", "messageId": "m2", "fileName": "b.pdf", "messageAt": 2000 }
        ]),
    )
    .await;

    let (status, recalled) = send(
        &app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "recalledMessageIds": [{ "threadId": "t1", "messageId": "m1" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(recalled["markedRecalled"], 1);

    let items = list_items(&app, "serverId=srv-1&accountId=acc-1&threadId=t1").await;
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["messageId"], "m2");
    assert_eq!(items[0]["isRecalled"], false);
    assert_eq!(items[1]["messageId"], "m1");
    assert_eq!(items[1]["isRecalled"], true);
}

#[tokio::test]
async fn filters_search_pagination_stats_and_scope_isolation() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    ingest_files(
        &app,
        "srv-1",
        "acc-1",
        json!([
            { "threadId": "group-1@chatroom", "messageId": "g1", "fileName": "quarterly-report.pdf", "messageAt": 1000 },
            { "threadId": "group-1@chatroom", "messageId": "g2", "fileName": "budget.xlsx", "messageAt": 2000 },
            { "threadId": "group-1@chatroom", "messageId": "g3", "fileName": "handout.docx", "messageAt": 3000 },
            { "threadId": "friend-2", "messageId": "d1", "fileName": "holiday-photo.jpg", "messageAt": 1500 }
        ]),
    )
    .await;
    ingest_files(
        &app,
        "srv-1",
        "acc-2",
        json!([{ "threadId": "group-1@chatroom", "messageId": "o1", "fileName": "other.pdf", "messageAt": 4000 }]),
    )
    .await;

    // Scope isolation: another account sees nothing of acc-1.
    let other = list_items(&app, "serverId=srv-1&accountId=acc-2").await;
    assert_eq!(other.len(), 1);
    assert_eq!(other[0]["fileName"], "other.pdf");
    assert!(other.iter().all(|item| item["accountId"] == "acc-2"));

    // Category filter.
    let pdfs = list_items(&app, "serverId=srv-1&accountId=acc-1&category=pdf").await;
    assert_eq!(pdfs.len(), 1);
    assert_eq!(pdfs[0]["fileName"], "quarterly-report.pdf");

    // Search.
    let searched = list_items(&app, "serverId=srv-1&accountId=acc-1&q=budget").await;
    assert_eq!(searched.len(), 1);
    assert_eq!(searched[0]["fileName"], "budget.xlsx");

    // Star the pdf, then filter by starred.
    let pdfs = list_items(
        &app,
        "serverId=srv-1&accountId=acc-1&threadId=group-1%40chatroom",
    )
    .await;
    let pdf_id = pdfs
        .iter()
        .find(|i| i["fileName"] == "quarterly-report.pdf")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, _) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/files/items/{pdf_id}"),
        None,
        Some(json!({ "serverId": "srv-1", "accountId": "acc-1", "isStarred": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let starred = list_items(&app, "serverId=srv-1&accountId=acc-1&starred=true").await;
    assert_eq!(starred.len(), 1);
    assert_eq!(starred[0]["fileName"], "quarterly-report.pdf");

    // Pagination: three account-scoped items, two per page.
    let (status, page1) = send(
        &app,
        Method::GET,
        "/v1/apps/files/items?serverId=srv-1&accountId=acc-1&limit=2",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page1["items"].as_array().unwrap().len(), 2);
    let cursor = page1["nextCursor"].as_str().unwrap().to_string();
    assert!(!cursor.is_empty());

    let (status, page2) = send(
        &app,
        Method::GET,
        &format!("/v1/apps/files/items?serverId=srv-1&accountId=acc-1&limit=2&cursor={cursor}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page2["items"].as_array().unwrap().len(), 2);
    assert!(page2["nextCursor"].is_null());

    // The two pages are disjoint and ordered.
    let ids1: Vec<String> = page1["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect();
    let ids2: Vec<String> = page2["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect();
    for id in &ids2 {
        assert!(!ids1.contains(id));
    }

    // Stats for the account.
    let (status, stats) = send(
        &app,
        Method::GET,
        "/v1/apps/files/stats?serverId=srv-1&accountId=acc-1",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stats["total"], 4);
    assert_eq!(stats["starred"], 1);
    assert_eq!(stats["byCategory"]["pdf"], 1);
    assert_eq!(stats["byCategory"]["spreadsheet"], 1);
    assert_eq!(stats["byCategory"]["document"], 1);
    assert_eq!(stats["byCategory"]["other"], 1);
}

#[tokio::test]
async fn update_requires_a_field_and_rejects_unknown_items() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    let (status, _) = send(
        &app,
        Method::PATCH,
        "/v1/apps/files/items/missing",
        None,
        Some(json!({ "serverId": "srv-1", "accountId": "acc-1" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = send(
        &app,
        Method::PATCH,
        "/v1/apps/files/items/missing",
        None,
        Some(json!({ "serverId": "srv-1", "accountId": "acc-1", "isStarred": true })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
