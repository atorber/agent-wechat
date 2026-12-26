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
    if let Some(t) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = match body {
        Some(value) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(value.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, json)
}

#[tokio::test]
async fn todo_crud_dedup_and_scope_isolation() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    // Manifest lists todo.
    let (status, apps) = send(&app, Method::GET, "/v1/apps", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(apps["apps"][0]["id"], "todo");

    // Create item from message.
    let (status, created) = send(
        &app,
        Method::POST,
        "/v1/apps/todo/items",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom",
            "text": "Prepare slides",
            "sourceMessageId": "msg-42",
            "sourceSenderName": "Alice"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(created["alreadyExists"], false);
    let id = created["item"]["id"].as_str().unwrap().to_string();

    // Duplicate sourceMessageId in same scope returns 200 with alreadyExists=true.
    let (status, dup) = send(
        &app,
        Method::POST,
        "/v1/apps/todo/items",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom",
            "text": "Prepare slides",
            "sourceMessageId": "msg-42"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dup["alreadyExists"], true);
    assert_eq!(dup["item"]["id"], id);

    // Different thread does not see it and can use the same sourceMessageId.
    let (status, other_list) = send(
        &app,
        Method::GET,
        "/v1/apps/todo/items?serverId=srv-1&accountId=acc-1&threadId=friend-2",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(other_list["items"].as_array().unwrap().len(), 0);

    // Toggle completed.
    let (status, updated) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/todo/items/{id}"),
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom",
            "completed": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["item"]["completed"], true);

    // Add a second active item.
    let (status, second) = send(
        &app,
        Method::POST,
        "/v1/apps/todo/items",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom",
            "text": "Send recap"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let second_id = second["item"]["id"].as_str().unwrap().to_string();

    // Clear completed removes only the completed item.
    let (status, cleared) = send(
        &app,
        Method::DELETE,
        "/v1/apps/todo/items/completed?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cleared["deleted"], 1);

    let (status, list) = send(
        &app,
        Method::GET,
        "/v1/apps/todo/items?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["id"], second_id);

    // Delete remaining item.
    let (status, _) = send(
        &app,
        Method::DELETE,
        &format!(
            "/v1/apps/todo/items/{second_id}?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom"
        ),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn bearer_auth_protects_app_routes_but_allows_health() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, Some("secret-token".into()), None).unwrap();

    let (status, _) = send(&app, Method::GET, "/v1/health", None, None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = send(&app, Method::GET, "/v1/apps", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(&app, Method::GET, "/v1/apps", Some("wrong"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(&app, Method::GET, "/v1/apps", Some("secret-token"), None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn list_items_without_thread_returns_all_threads_for_account() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    for (account_id, thread_id, text) in [
        ("acc-1", "group-1@chatroom", "Group task"),
        ("acc-1", "friend-2", "DM task"),
        ("acc-2", "group-1@chatroom", "Other account task"),
    ] {
        let (status, _) = send(
            &app,
            Method::POST,
            "/v1/apps/todo/items",
            None,
            Some(json!({
                "serverId": "srv-1",
                "accountId": account_id,
                "threadId": thread_id,
                "text": text
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }

    let (status, list) = send(
        &app,
        Method::GET,
        "/v1/apps/todo/items?serverId=srv-1&accountId=acc-1",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|item| item["accountId"] == "acc-1"));
}

const V1_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS todo_items (
  id                 TEXT PRIMARY KEY,
  server_id          TEXT NOT NULL DEFAULT '',
  account_id         TEXT NOT NULL,
  thread_id          TEXT NOT NULL,
  text               TEXT NOT NULL,
  completed          INTEGER NOT NULL DEFAULT 0,
  source_message_id  TEXT,
  source_sender_name TEXT,
  created_at         INTEGER NOT NULL,
  updated_at         INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_todo_items_scope_created
  ON todo_items (server_id, account_id, thread_id, created_at DESC);

CREATE UNIQUE INDEX IF NOT EXISTS idx_todo_items_source_message
  ON todo_items (server_id, account_id, thread_id, source_message_id)
  WHERE source_message_id IS NOT NULL;
"#;

#[tokio::test]
async fn v1_database_upgrades_to_v2_preserving_rows() {
    let db = DbPool::open_in_memory().unwrap();
    // Simulate a database already on migration v1: create the v1 schema,
    // record v1 as applied, and insert a legacy row.
    db.run(|conn| {
        conn.execute_batch(V1_SQL)?;
        conn.execute(
            "INSERT INTO app_migrations (app_id, version, applied_at) VALUES ('todo', 1, 0)",
            [],
        )?;
        conn.execute(
            "INSERT INTO todo_items \
             (id, server_id, account_id, thread_id, text, completed, \
              source_message_id, source_sender_name, created_at, updated_at) \
             VALUES ('old-1', 'srv-1', 'acc-1', 't1', 'Legacy row', 0, NULL, NULL, 1, 2)",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    // Building the router applies migration v2 on top.
    let app = build_router(db, None, None).unwrap();

    let (status, list) = send(
        &app,
        Method::GET,
        "/v1/apps/todo/items?serverId=srv-1&accountId=acc-1&threadId=t1",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "old-1");
    assert_eq!(items[0]["text"], "Legacy row");
    assert_eq!(items[0]["completed"], false);
    assert_eq!(items[0]["priority"], "normal");
    assert_eq!(items[0].get("dueAt"), None);
    assert_eq!(items[0].get("remindAt"), None);
}

#[tokio::test]
async fn todo_due_remind_priority_and_clearing() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    let (_, created) = send(
        &app,
        Method::POST,
        "/v1/apps/todo/items",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "t1",
            "text": "Ship it",
            "priority": "high",
            "dueAt": 1000,
            "remindAt": 900
        })),
    )
    .await;
    let id = created["item"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["item"]["priority"], "high");
    assert_eq!(created["item"]["dueAt"], 1000);
    assert_eq!(created["item"]["remindAt"], 900);
    assert_eq!(created["item"].get("remindedAt"), None);

    // An explicit null clears the due date; omitting remindAt leaves it intact.
    let (_, updated) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/todo/items/{id}"),
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "t1",
            "dueAt": null
        })),
    )
    .await;
    assert_eq!(updated["item"].get("dueAt"), None);
    assert_eq!(updated["item"]["remindAt"], 900);

    // Change the priority.
    let (_, updated) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/todo/items/{id}"),
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "t1",
            "priority": "low"
        })),
    )
    .await;
    assert_eq!(updated["item"]["priority"], "low");
}

#[tokio::test]
async fn due_reminders_ack_and_rearm() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    let (_, due) = send(
        &app,
        Method::POST,
        "/v1/apps/todo/items",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "t1",
            "text": "Remind me",
            "remindAt": 100
        })),
    )
    .await;
    let due_id = due["item"]["id"].as_str().unwrap().to_string();
    let (_, _) = send(
        &app,
        Method::POST,
        "/v1/apps/todo/items",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "t1",
            "text": "No reminder"
        })),
    )
    .await;

    // Nothing is due before its remindAt.
    let (_, before) = send(
        &app,
        Method::GET,
        "/v1/apps/todo/due-reminders?now=50",
        None,
        None,
    )
    .await;
    assert_eq!(before["items"].as_array().unwrap().len(), 0);

    // Due at its remindAt (inclusive).
    let (_, due_list) = send(
        &app,
        Method::GET,
        "/v1/apps/todo/due-reminders?now=100",
        None,
        None,
    )
    .await;
    assert_eq!(due_list["items"].as_array().unwrap().len(), 1);
    assert_eq!(due_list["items"][0]["id"], due_id);

    // Acknowledging it stops it from being delivered again.
    let (status, ack) = send(
        &app,
        Method::POST,
        &format!(
            "/v1/apps/todo/items/{due_id}/ack-reminder?serverId=srv-1&accountId=acc-1&threadId=t1"
        ),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ack["acknowledged"], true);

    let (_, after) = send(
        &app,
        Method::GET,
        "/v1/apps/todo/due-reminders?now=200",
        None,
        None,
    )
    .await;
    assert_eq!(after["items"].as_array().unwrap().len(), 0);

    // Editing remindAt re-arms the reminder.
    let (_, _) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/todo/items/{due_id}"),
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "t1",
            "remindAt": 150
        })),
    )
    .await;
    let (_, rearmed) = send(
        &app,
        Method::GET,
        "/v1/apps/todo/due-reminders?now=200",
        None,
        None,
    )
    .await;
    assert_eq!(rearmed["items"].as_array().unwrap().len(), 1);
    assert_eq!(rearmed["items"][0]["id"], due_id);
}
