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

fn note(server_id: &str, account_id: &str, thread_id: &str, title: &str) -> Value {
    json!({
        "serverId": server_id,
        "accountId": account_id,
        "threadId": thread_id,
        "title": title
    })
}

#[tokio::test]
async fn notes_crud_and_scope_isolation() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    // Manifest lists notes.
    let (status, apps) = send(&app, Method::GET, "/v1/apps", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(apps["apps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|app| app["id"] == "notes"));

    // Create a note in one scope.
    let mut body = note("srv-1", "acc-1", "group-1@chatroom", "Meeting notes");
    body["contentMd"] = json!("Bring the slides for Friday.");
    body["tags"] = json!(["work", "friday"]);
    let (status, created) =
        send(&app, Method::POST, "/v1/apps/notes/items", None, Some(body)).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(created["item"]["title"], "Meeting notes");
    assert_eq!(created["item"]["tags"], json!(["work", "friday"]));
    let id = created["item"]["id"].as_str().unwrap().to_string();

    // List within the same thread returns it.
    let (status, list) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    // Get by id with the same scope.
    let (status, got) = send(
        &app,
        Method::GET,
        &format!(
            "/v1/apps/notes/items/{id}?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom"
        ),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["item"]["id"], id);

    // A different account or thread cannot see or fetch it.
    let (status, other) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-2&threadId=group-1@chatroom",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(other["items"].as_array().unwrap().len(), 0);

    let (status, other) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&threadId=friend-2",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(other["items"].as_array().unwrap().len(), 0);

    let (status, _) = send(
        &app,
        Method::GET,
        &format!(
            "/v1/apps/notes/items/{id}?serverId=srv-1&accountId=acc-2&threadId=group-1@chatroom"
        ),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Update title and pinned.
    let (status, updated) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/notes/items/{id}"),
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom",
            "title": "Renamed notes",
            "pinned": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["item"]["title"], "Renamed notes");
    assert_eq!(updated["item"]["pinned"], true);

    // Delete it, then it is gone.
    let (status, _) = send(
        &app,
        Method::DELETE,
        &format!(
            "/v1/apps/notes/items/{id}?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom"
        ),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, list) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom",
        None,
        None,
    )
    .await;
    assert_eq!(list["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn notes_pinning_tag_filtering_and_workplace_notes() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    let (_, first) = send(
        &app,
        Method::POST,
        "/v1/apps/notes/items",
        None,
        Some(note("srv-1", "acc-1", "group-1@chatroom", "First")),
    )
    .await;
    let (_, second) = send(
        &app,
        Method::POST,
        "/v1/apps/notes/items",
        None,
        Some(note("srv-1", "acc-1", "group-1@chatroom", "Second")),
    )
    .await;

    // Pin the first; it must sort ahead even though it was created first.
    let first_id = first["item"]["id"].as_str().unwrap().to_string();
    let (_, _) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/notes/items/{first_id}"),
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom",
            "pinned": true
        })),
    )
    .await;

    let (_, list) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom",
        None,
        None,
    )
    .await;
    let ids: Vec<String> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        ids,
        vec![
            first_id.clone(),
            second["item"]["id"].as_str().unwrap().to_string()
        ]
    );

    // A Workplace note and a second chat's note appear when threadId is absent.
    let mut workplace = note("srv-1", "acc-1", "__workplace__", "Standalone");
    workplace["tags"] = json!(["standalone"]);
    let (_, workplace_item) = send(
        &app,
        Method::POST,
        "/v1/apps/notes/items",
        None,
        Some(workplace),
    )
    .await;
    assert_eq!(workplace_item["item"]["threadId"], "__workplace__");

    let (_, all) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1",
        None,
        None,
    )
    .await;
    assert_eq!(all["items"].as_array().unwrap().len(), 3);

    // Tag filtering narrows the account-wide list.
    let (_, tagged) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&tag=standalone",
        None,
        None,
    )
    .await;
    assert_eq!(tagged["items"].as_array().unwrap().len(), 1);
    assert_eq!(tagged["items"][0]["id"], workplace_item["item"]["id"]);

    let (_, empty) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&tag=missing",
        None,
        None,
    )
    .await;
    assert_eq!(empty["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn notes_fts_search_cjk_fallback_and_trigger_sync() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();

    let mut english = note("srv-1", "acc-1", "group-1@chatroom", "Planning");
    english["contentMd"] = json!("Prepare the quarterly slides for the team.");
    let (_, english_item) = send(
        &app,
        Method::POST,
        "/v1/apps/notes/items",
        None,
        Some(english),
    )
    .await;
    let english_id = english_item["item"]["id"].as_str().unwrap().to_string();

    let mut cjk = note("srv-1", "acc-1", "group-1@chatroom", "准备");
    cjk["contentMd"] = json!("准备季度演示文稿和会议纪要。");
    let (_, cjk_item) = send(&app, Method::POST, "/v1/apps/notes/items", None, Some(cjk)).await;
    let cjk_id = cjk_item["item"]["id"].as_str().unwrap().to_string();

    // FTS5 multi-word search matches both words of the English note.
    let (_, found) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&q=quarterly%20slides",
        None,
        None,
    )
    .await;
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert_eq!(found["items"][0]["id"], english_id);

    // CJK substring search finds the Chinese note.
    let (_, found) = send(
        &app,
        Method::GET,
        // "季度" encoded as a query parameter.
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&q=%E5%AD%A3%E5%BA%A6",
        None,
        None,
    )
    .await;
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert_eq!(found["items"][0]["id"], cjk_id);

    // Updating the English note's body syncs the FTS index: the old word no
    // longer matches, the new one does.
    let (_, _) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/notes/items/{english_id}"),
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom",
            "contentMd": "Write a monthly report instead."
        })),
    )
    .await;
    let (_, gone) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&q=slides",
        None,
        None,
    )
    .await;
    assert_eq!(gone["items"].as_array().unwrap().len(), 0);
    let (_, found) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&q=monthly",
        None,
        None,
    )
    .await;
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert_eq!(found["items"][0]["id"], english_id);

    // Deleting the Chinese note removes it from search too.
    let (_, _) = send(
        &app,
        Method::DELETE,
        &format!(
            "/v1/apps/notes/items/{cjk_id}?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom"
        ),
        None,
        None,
    )
    .await;
    let (_, gone) = send(
        &app,
        Method::GET,
        "/v1/apps/notes/items?serverId=srv-1&accountId=acc-1&q=%E5%AD%A3%E5%BA%A6",
        None,
        None,
    )
    .await;
    assert_eq!(gone["items"].as_array().unwrap().len(), 0);
}
