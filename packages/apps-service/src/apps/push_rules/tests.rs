use crate::build_router;
use crate::{
    apps::push_rules::{
        routes::router_with_policy,
        store::{decrypt_url, encrypt_url, validate_webhook_url},
    },
    core::{
        app::AppContext,
        crypto::MasterCipher,
        db::DbPool,
        llm::UnconfiguredLlmService,
        soul::{CORE_SOUL_APP_ID, MIGRATIONS as SOUL_MIGRATIONS},
    },
};
use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

const CIPHER_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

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

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn parse_content_length(headers: &[u8]) -> usize {
    let text = String::from_utf8_lossy(headers);
    for line in text.split("\r\n") {
        if let Some((key, value)) = line.split_once(':') {
            if key.trim().eq_ignore_ascii_case("content-length") {
                return value.trim().parse().unwrap_or(0);
            }
        }
    }
    0
}

/// Binds a loopback socket, responds 200 to every request, and returns the
/// webhook URL plus a channel of the raw requests it received.
async fn spawn_mock_webhook() -> (String, tokio::sync::mpsc::Receiver<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(8);
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 2048];
                loop {
                    let Ok(n) = stream.read(&mut tmp).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                        let headers_end = pos + 4;
                        let content_length = parse_content_length(&buf[..headers_end]);
                        if buf.len() >= headers_end + content_length {
                            break;
                        }
                    }
                    if buf.len() > 1_000_000 {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&buf).to_string();
                let _ = tx.send(request).await;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (format!("http://{addr}/hook"), rx)
}

fn webhook_rule(webhook_url: &str) -> Value {
    json!({
        "serverId": "srv-1",
        "accountId": "acc-1",
        "name": "Deals channel",
        "targetKind": "generic_json",
        "webhookUrl": webhook_url,
        "keywords": ["urgent"],
        "scopeMode": "all"
    })
}

fn incoming_message(thread_id: &str, body: &str) -> Value {
    json!({
        "id": "msg-1",
        "accountId": "acc-1",
        "threadId": thread_id,
        "senderId": "wxid_alice",
        "senderName": "Alice",
        "direction": "incoming",
        "body": body,
        "mentions": { "state": "known", "userIds": [], "self": false, "all": false, "source": null }
    })
}

/// Builds an isolated push-rules router with an enabled test cipher and
/// loopback allowed only inside unit tests so mock webhooks on `127.0.0.1` work.
fn test_push_router(db: DbPool) -> axum::Router {
    use crate::core::app::AppModule;
    db.apply_migrations(CORE_SOUL_APP_ID, SOUL_MIGRATIONS)
        .unwrap();
    let app_mod = super::PushRulesApp;
    db.apply_migrations(app_mod.id(), app_mod.migrations())
        .unwrap();
    let ctx = AppContext {
        db,
        data_dir: std::env::temp_dir(),
        cipher: Arc::new(MasterCipher::from_hex(CIPHER_HEX).unwrap()),
        llm: Arc::new(UnconfiguredLlmService),
    };
    axum::Router::new().nest("/v1/apps/push-rules", router_with_policy(ctx, true))
}

#[test]
fn webhook_url_encrypts_and_decrypts_round_trip() {
    let cipher = MasterCipher::from_hex(CIPHER_HEX).unwrap();
    let url = "https://open.feishu.cn/open-apis/bot/v2/hook/secret-token";
    let (enc, hint) = encrypt_url(&cipher, url).unwrap();
    assert!(enc.starts_with("v1:"));
    assert!(!enc.contains("secret-token"));
    assert_eq!(decrypt_url(&cipher, &enc).unwrap(), url);
    assert!(!hint.contains("secret-token"));

    // Fail-closed: disabled cipher must never fall back to plaintext storage.
    let disabled = MasterCipher::disabled();
    assert!(encrypt_url(&disabled, "https://example.test/hook").is_err());
    assert!(decrypt_url(&disabled, "plain:https://example.test/hook").is_err());
}

#[test]
fn webhook_url_validation_rejects_unsafe_forms() {
    assert!(validate_webhook_url("https://open.feishu.cn/open-apis/bot/v2/hook/x").is_ok());
    assert!(validate_webhook_url("ftp://example.test/hook").is_err());
    assert!(validate_webhook_url("https://host/hook#frag").is_err());
    assert!(validate_webhook_url("https://user:pass@host/hook").is_err());
    assert!(validate_webhook_url("https://example.test/hook\r\ninjected").is_err());
    assert!(validate_webhook_url("http://127.0.0.1:8080/hook").is_err());
    assert!(validate_webhook_url("http://localhost:6174/v1/health").is_err());
    assert!(validate_webhook_url("http://169.254.169.254/latest/meta-data/").is_err());
    assert!(validate_webhook_url("http://10.0.0.1/hook").is_err());
    assert!(validate_webhook_url("http://192.168.1.1/hook").is_err());
    assert!(validate_webhook_url("http://[::1]:8080/hook").is_err());
    assert!(validate_webhook_url("http://metadata.google.internal/computeMetadata/v1/").is_err());
    assert!(validate_webhook_url("not-a-url").is_err());
    assert!(validate_webhook_url("   ").is_err());
}

#[tokio::test]
async fn push_rule_crud_never_leaks_the_webhook_url() {
    let db = DbPool::open_in_memory().unwrap();
    let app = test_push_router(db);
    let secret_url = "https://open.feishu.cn/open-apis/bot/v2/hook/SECRET123456789";

    let (status, created) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/rules",
        None,
        Some(webhook_rule(secret_url)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(created["rule"]["webhookUrlHint"].is_string());
    assert!(created["rule"].get("webhookUrl").is_none());
    assert!(!created.to_string().contains("SECRET123456789"));
    let id = created["rule"]["id"].as_str().unwrap().to_string();

    let (status, list) = send(
        &app,
        Method::GET,
        "/v1/apps/push-rules/rules?serverId=srv-1&accountId=acc-1",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["rules"].as_array().unwrap().len(), 1);
    assert!(list["rules"][0].get("webhookUrl").is_none());
    assert!(!list.to_string().contains("SECRET123456789"));

    let (status, patched) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/push-rules/rules/{id}?serverId=srv-1&accountId=acc-1"),
        None,
        Some(json!({ "name": "Renamed", "enabled": false, "scopeMode": "selected", "threadIds": ["wxid_boss"] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(patched["rule"]["name"], "Renamed");
    assert_eq!(patched["rule"]["enabled"], false);
    assert_eq!(patched["rule"]["scopeMode"], "selected");
    assert_eq!(patched["rule"]["threadIds"][0], "wxid_boss");
    assert!(!patched.to_string().contains("SECRET123456789"));

    let (status, _) = send(
        &app,
        Method::DELETE,
        &format!("/v1/apps/push-rules/rules/{id}?serverId=srv-1&accountId=acc-1"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, list) = send(
        &app,
        Method::GET,
        "/v1/apps/push-rules/rules?serverId=srv-1&accountId=acc-1",
        None,
        None,
    )
    .await;
    assert_eq!(list["rules"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn disabled_cipher_fails_closed_on_create() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router(db, None, None).unwrap();
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/rules",
        None,
        Some(webhook_rule(
            "https://open.feishu.cn/open-apis/bot/v2/hook/SECRET",
        )),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn failed_webhook_request_never_leaks_secret_url_and_allows_retry() {
    let db = DbPool::open_in_memory().unwrap();
    let app = test_push_router(db.clone());
    // Bind and immediately drop to guarantee connection refused on localhost.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let secret = "SECRET_TOKEN_NEVER_LEAK_XYZ";
    let dead_url = format!("http://127.0.0.1:{port}/hook/{secret}");

    let (status, created) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/rules",
        None,
        Some(webhook_rule(&dead_url)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let rule_id = created["rule"]["id"].as_str().unwrap().to_string();

    let (_, test_resp) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/test",
        None,
        Some(json!({ "serverId": "srv-1", "accountId": "acc-1", "ruleId": rule_id })),
    )
    .await;
    assert_eq!(test_resp["ok"], false);
    assert!(!test_resp.to_string().contains(secret));

    let (_, deliver_resp) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/deliver",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "messageId": "msg-retry",
            "message": incoming_message("proj@chatroom", "Urgent retry test")
        })),
    )
    .await;
    assert_eq!(deliver_resp["matched"], 1);
    assert_eq!(deliver_resp["sent"], 0);
    assert_eq!(deliver_resp["failed"], 1);

    let (_, log) = send(
        &app,
        Method::GET,
        "/v1/apps/push-rules/deliveries?serverId=srv-1&accountId=acc-1",
        None,
        None,
    )
    .await;
    assert!(!log.to_string().contains(secret));
    assert_eq!(log["deliveries"][0]["status"], "failed");

    // Failed row is reclaimable when the webhook recovers.
    let (live_url, mut rx) = spawn_mock_webhook().await;
    let (_, _) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/push-rules/rules/{rule_id}?serverId=srv-1&accountId=acc-1"),
        None,
        Some(json!({ "webhookUrl": live_url })),
    )
    .await;
    let (_, retried) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/deliver",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "messageId": "msg-retry",
            "message": incoming_message("proj@chatroom", "Urgent retry test")
        })),
    )
    .await;
    assert_eq!(retried["sent"], 1);
    assert_eq!(retried["failed"], 0);
    assert!(rx.recv().await.is_some());
}

#[tokio::test]
async fn deliver_sends_once_and_records_the_outcome() {
    let db = DbPool::open_in_memory().unwrap();
    let app = test_push_router(db);
    let (hook_url, mut requests) = spawn_mock_webhook().await;

    let (status, created) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/rules",
        None,
        Some(webhook_rule(&hook_url)),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let deliver = json!({
        "serverId": "srv-1",
        "accountId": "acc-1",
        "messageId": "msg-1",
        "cursor": "c-7",
        "message": incoming_message("proj@chatroom", "Urgent: please approve the quote")
    });

    let (status, result) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/deliver",
        None,
        Some(deliver),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["matched"], 1);
    assert_eq!(result["sent"], 1);
    assert_eq!(result["failed"], 0);

    let request = requests.recv().await.unwrap();
    assert!(request.starts_with("POST /hook"));
    assert!(request.contains("message.committed"));
    assert!(request.contains("urgent") || request.contains("approve the quote"));

    // The same message and rule never sends a second time.
    let (_, second) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/deliver",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "messageId": "msg-1",
            "message": incoming_message("proj@chatroom", "Urgent: please approve the quote")
        })),
    )
    .await;
    assert_eq!(second["matched"], 1);
    assert_eq!(second["sent"], 0);
    assert_eq!(second["failed"], 0);

    // A non-matching message triggers nothing.
    let (_, none) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/deliver",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "messageId": "msg-2",
            "message": incoming_message("proj@chatroom", "just chatting")
        })),
    )
    .await;
    assert_eq!(none["matched"], 0);
    assert_eq!(none["sent"], 0);

    let (_, log) = send(
        &app,
        Method::GET,
        "/v1/apps/push-rules/deliveries?serverId=srv-1&accountId=acc-1",
        None,
        None,
    )
    .await;
    assert_eq!(log["deliveries"].as_array().unwrap().len(), 1);
    assert_eq!(log["deliveries"][0]["status"], "sent");
    assert_eq!(log["deliveries"][0]["ruleId"], created["rule"]["id"]);
}

#[tokio::test]
async fn test_card_reports_status_and_latency() {
    let db = DbPool::open_in_memory().unwrap();
    let app = test_push_router(db);
    let (hook_url, mut requests) = spawn_mock_webhook().await;

    let (status, result) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/test",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "targetKind": "feishu",
            "webhookUrl": hook_url,
            "ruleName": "My rule"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["ok"], true);
    assert_eq!(result["httpStatus"], 200);
    assert!(result["latencyMs"].as_u64().is_some());

    let request = requests.recv().await.unwrap();
    assert!(request.contains("msg_type"));
    assert!(request.contains("interactive"));
    assert!(request.contains("My rule"));
}

#[tokio::test]
async fn work_circle_scope_restricts_delivery_to_whitelisted_threads() {
    let db = DbPool::open_in_memory().unwrap();
    let app = test_push_router(db.clone());
    db.run(|conn| {
        conn.execute(
            "INSERT INTO work_circle_items (\
               server_id, account_id, thread_id, kind, display_name, company, stage, \
               pinned_note, next_followup_at, followup_reminded_at, created_at, updated_at) \
             VALUES (?1, ?2, ?3, 'direct', 'Boss', 'Acme', '', '', NULL, NULL, ?4, ?4)",
            rusqlite::params!["srv-1", "acc-1", "wxid_boss", 0i64],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let (hook_url, _requests) = spawn_mock_webhook().await;

    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/rules",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "name": "Work circle only",
            "targetKind": "generic_json",
            "webhookUrl": hook_url,
            "scopeMode": "work_circle"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (_, in_scope) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/deliver",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "messageId": "m-1",
            "message": incoming_message("wxid_boss", "ping")
        })),
    )
    .await;
    assert_eq!(in_scope["matched"], 1);
    assert_eq!(in_scope["sent"], 1);

    let (_, out_of_scope) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/deliver",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "messageId": "m-2",
            "message": incoming_message("stranger", "ping")
        })),
    )
    .await;
    assert_eq!(out_of_scope["matched"], 0);
    assert_eq!(out_of_scope["sent"], 0);
}

#[tokio::test]
async fn deliver_ignores_outgoing_and_recalled_messages() {
    let db = DbPool::open_in_memory().unwrap();
    let app = test_push_router(db);
    let (hook_url, _requests) = spawn_mock_webhook().await;

    send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/rules",
        None,
        Some(webhook_rule(&hook_url)),
    )
    .await;

    let (_, outgoing) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/deliver",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "messageId": "m-3",
            "message": json!({
                "id": "m-3",
                "threadId": "proj@chatroom",
                "direction": "outgoing",
                "body": "Urgent: yes"
            })
        })),
    )
    .await;
    assert_eq!(outgoing["matched"], 0);

    let (_, recalled) = send(
        &app,
        Method::POST,
        "/v1/apps/push-rules/deliver",
        None,
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "messageId": "m-4",
            "message": json!({
                "id": "m-4",
                "threadId": "proj@chatroom",
                "direction": "incoming",
                "body": "Urgent: yes",
                "recall": { "recalledAt": "2026-01-01T00:00:00Z" }
            })
        })),
    )
    .await;
    assert_eq!(recalled["matched"], 0);
}
