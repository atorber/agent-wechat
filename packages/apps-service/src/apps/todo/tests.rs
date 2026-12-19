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
