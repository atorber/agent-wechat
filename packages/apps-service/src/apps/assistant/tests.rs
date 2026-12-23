use crate::{
    apps::assistant::{
        config::{parse_cordis_patch_yaml, select_default_route, AssistantRuntimeOptions},
        AssistantApp,
    },
    build_router_with_modules,
    core::db::DbPool,
};
use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;
use tower::ServiceExt;

async fn send(
    app: &axum::Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder().method(method).uri(uri);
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

fn write_mock_dsh(dir: &TempDir, log_path: &Path, mode: &str) -> PathBuf {
    let script_path = dir.path().join("mock-dsh");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time

log_path = {log_path:?}
mode = {mode:?}

def log(entry):
    with open(log_path, "a", encoding="utf-8") as f:
        f.write(json.dumps(entry) + "\n")

def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

patch = sys.argv[sys.argv.index("--patch") + 1] if "--patch" in sys.argv else ""
log({{"argv": sys.argv, "cwd": os.getcwd(), "patch": patch, "patchReadable": bool(patch) and os.path.isfile(patch)}})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    log(frame)
    method = frame.get("method")
    rid = frame.get("id")
    params = frame.get("params") or {{}}
    if method == "initialize":
        emit({{"jsonrpc": "2.0", "id": rid, "result": {{"serverInfo": {{"name": "deepseek-harness-sdk-runtime", "version": "0.0.1"}}}}}})
    elif method == "session/resume":
        emit({{"jsonrpc": "2.0", "id": rid, "result": {{}}}})
    elif method == "session/query":
        sid = params["sessionId"]
        emit({{"jsonrpc": "2.0", "id": rid, "result": {{"kind": "prompt", "messageId": "m-1"}}}})
        emit({{"jsonrpc": "2.0", "method": "session.status", "params": {{"sessionId": sid, "status": "running"}}}})
        if mode == "approval":
            emit({{"jsonrpc": "2.0", "id": "srv-1", "method": "approval/request", "params": {{"sessionId": sid, "toolName": "bash", "callId": "call-1", "reason": "List workspace files"}}}})
            # Wait for host response line before finishing turn.
            resp_line = sys.stdin.readline()
            resp = json.loads(resp_line)
            log({{"approvalResponse": resp}})
            outcome = resp.get("result", {{}}).get("outcome", "rejected")
            emit({{"jsonrpc": "2.0", "method": "session.event", "params": {{"sessionId": sid, "event": {{"type": "tool/call", "data": {{"callId": "call-1", "name": "bash", "arguments": json.dumps({{"cmd": "ls"}})}}}}}}}})
            emit({{"jsonrpc": "2.0", "method": "session.event", "params": {{"sessionId": sid, "event": {{"type": "tool/result", "data": {{"message": {{"toolCallId": "call-1", "content": [{{"type": "text", "text": "outcome=" + outcome}}]}}}}}}}}}})
            emit({{"jsonrpc": "2.0", "method": "session.event", "params": {{"sessionId": sid, "event": {{"type": "assistant/message", "data": {{"message": {{"role": "assistant", "content": [{{"type": "reasoning", "text": "Checked tool approval"}}, {{"type": "text", "text": "Done: " + outcome}}], "source": {{"model": "deepseek-v4.1-flash-1214"}}}}}}}}}}}})
            emit({{"jsonrpc": "2.0", "method": "session.status", "params": {{"sessionId": sid, "status": "idle"}}}})
        elif mode == "hang_then_reply":
            text = params["contentBlocks"][0]["text"]
            if "SLOW" in text:
                time.sleep(30)
            else:
                emit({{"jsonrpc": "2.0", "method": "session.event", "params": {{"sessionId": sid, "event": {{"type": "assistant/message", "data": {{"message": {{"role": "assistant", "content": [{{"type": "text", "text": "Resumed reply"}}], "source": {{"model": "deepseek-v4.1-flash-1214"}}}}}}}}}}}})
                emit({{"jsonrpc": "2.0", "method": "session.status", "params": {{"sessionId": sid, "status": "idle"}}}})
"#,
        log_path = log_path.to_string_lossy(),
        mode = mode,
    );
    fs::write(&script_path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script_path, perms).unwrap();
    }
    script_path
}

#[test]
fn patch_extractor_filters_market_plugins_and_picks_valid_pi_ai_model() {
    let sample = r#"
- id: ui-settings-general
  name: "@deepseek-ai/dsh-client-ui-settings-general"
  config:
    welcomeNoticeVersion: 2026-09-28.1
- id: agent-default-model
  name: "@deepseek-ai/dsh-agent-default-model"
  config:
    provider: antigravity
    model: gemini-pro-orchestrator
- id: llm-deepseek
  name: "@deepseek-ai/dsh-llm-deepseek-api-key"
  config:
    models: []
- id: llm-pi-ai
  name: "@deepseek-ai/dsh-llm-pi-ai"
  config:
    providers:
      qianfan:
        displayName: Qianfan 01
        models:
          - id: deepseek-v4-pro-0813
      qianfan-2:
        displayName: Baidu Qianfan
        models:
          - id: glm-5.3
          - id: deepseek-v4.1-flash-1214
- id: dsh-agent-wechat-extension
  name: "@atorber/dsh-agent-wechat-extension"
  config:
    enabled: true
- id: permission
  name: "@deepseek-ai/dsh-permission-presets"
  config:
    defaultPreset: danger-full-access
"#;
    let catalog = parse_cordis_patch_yaml(sample);
    assert!(catalog.patch_yaml.contains("@deepseek-ai/dsh-llm-pi-ai"));
    assert!(catalog
        .patch_yaml
        .contains("@deepseek-ai/dsh-llm-deepseek-api-key"));
    assert!(catalog
        .patch_yaml
        .contains("defaultPreset: workspace-write"));
    assert!(!catalog.patch_yaml.contains("danger-full-access"));
    assert!(!catalog.patch_yaml.contains("dsh-agent-wechat-extension"));
    assert!(!catalog.patch_yaml.contains("ui-settings-general"));

    let (provider, model) =
        select_default_route(&catalog, &AssistantRuntimeOptions::default(), None, None);
    assert_eq!(provider, "qianfan-2");
    assert_eq!(model, "deepseek-v4.1-flash-1214");

    // When agent-default-model points to a valid pi-ai provider, honor it directly.
    let valid_default = sample
        .replace("provider: antigravity", "provider: qianfan")
        .replace(
            "model: gemini-pro-orchestrator",
            "model: deepseek-v4-pro-0813",
        );
    let catalog2 = parse_cordis_patch_yaml(&valid_default);
    let (p2, m2) = select_default_route(&catalog2, &AssistantRuntimeOptions::default(), None, None);
    assert_eq!(p2, "qianfan");
    assert_eq!(m2, "deepseek-v4-pro-0813");
}

#[tokio::test]
async fn status_reports_missing_binary_and_send_returns_503_unavailable() {
    let dir = TempDir::new().unwrap();
    let dsh_home = dir.path().join("dsh-home");
    fs::create_dir_all(&dsh_home).unwrap();
    let options = AssistantRuntimeOptions {
        dsh_bin: Some(dir.path().join("nonexistent-dsh")),
        dsh_home: Some(dsh_home),
        default_provider: Some("deepseek-official".to_string()),
        default_model: Some("deepseek-chat".to_string()),
    };
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router_with_modules(
        vec![Box::new(AssistantApp::with_options(options))],
        db,
        dir.path().join("data"),
        None,
        None,
    )
    .unwrap();

    let (status, body) = send(&app, Method::GET, "/v1/apps/assistant/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["availability"], "dsh_missing");

    let (status, created) = send(
        &app,
        Method::POST,
        "/v1/apps/assistant/sessions",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "chat-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sid = created["session"]["id"].as_str().unwrap();

    let (status, err) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/messages"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "chat-1",
            "text": "Hello"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(err["error"]["code"], "unavailable");
}

#[tokio::test]
async fn end_to_end_mock_dsh_turn_long_poll_approval_and_scope_isolation() {
    let dir = TempDir::new().unwrap();
    let log_path = dir.path().join("dsh.log");
    let mock_bin = write_mock_dsh(&dir, &log_path, "approval");
    let dsh_home = dir.path().join("dsh-home");
    fs::create_dir_all(dsh_home.join("profiles/web")).unwrap();
    fs::write(
        dsh_home.join("profiles/web/cordis.patch.yml"),
        "- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    providers:\n      qianfan-2:\n        displayName: Qianfan\n        models:\n          - id: deepseek-v4.1-flash-1214\n",
    )
    .unwrap();

    let options = AssistantRuntimeOptions {
        dsh_bin: Some(mock_bin),
        dsh_home: Some(dsh_home),
        default_provider: None,
        default_model: None,
    };
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router_with_modules(
        vec![Box::new(AssistantApp::with_options(options))],
        db,
        dir.path().join("data"),
        None,
        None,
    )
    .unwrap();

    let (status, status_body) = send(&app, Method::GET, "/v1/apps/assistant/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(status_body["availability"], "ready");
    assert_eq!(status_body["provider"], "qianfan-2");
    assert_eq!(status_body["model"], "deepseek-v4.1-flash-1214");

    let (status, created) = send(
        &app,
        Method::POST,
        "/v1/apps/assistant/sessions",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sid = created["session"]["id"].as_str().unwrap().to_string();

    // Another thread cannot access this session.
    let (status, _) = send(
        &app,
        Method::GET,
        &format!(
            "/v1/apps/assistant/sessions/{sid}/events?serverId=srv-1&accountId=acc-1&threadId=other&afterSeq=0&waitMs=0"
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Send prompt with quoted message + recent context.
    let (status, queued) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/messages"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom",
            "text": "Summarize this",
            "quotedMessage": { "messageId": "m-9", "senderName": "Alice", "text": "Ship Friday" },
            "chatContext": [
                { "senderName": "Alice", "isSelf": false, "text": "Ship Friday" },
                { "senderName": "Me", "isSelf": true, "text": "Sounds good" }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "queued body: {queued}");
    assert_eq!(queued["event"]["kind"], "user_message");
    assert_eq!(queued["event"]["payload"]["contextCount"], 2);

    // Wait for approval_request via afterSeq long-poll.
    let mut after_seq = queued["event"]["seq"].as_i64().unwrap();
    let mut approval_req_id = None;
    for _ in 0..10 {
        let (status, polled) = send(
            &app,
            Method::GET,
            &format!(
                "/v1/apps/assistant/sessions/{sid}/events?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom&afterSeq={after_seq}&waitMs=2000"
            ),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        after_seq = polled["latestSeq"].as_i64().unwrap();
        for ev in polled["events"].as_array().unwrap() {
            if ev["kind"] == "approval_request" {
                approval_req_id = ev["payload"]["requestId"].as_str().map(str::to_string);
            }
        }
        if approval_req_id.is_some() {
            break;
        }
    }
    let req_id = approval_req_id.expect("expected approval_request event");

    // Approve once.
    let (status, _) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/approvals/{req_id}"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "group-1@chatroom",
            "outcome": "allowed-once"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Poll until assistant message arrives and session settles to idle.
    let mut assistant_text = None;
    let mut settled = false;
    for _ in 0..10 {
        let (status, polled) = send(
            &app,
            Method::GET,
            &format!(
                "/v1/apps/assistant/sessions/{sid}/events?serverId=srv-1&accountId=acc-1&threadId=group-1@chatroom&afterSeq={after_seq}&waitMs=2000"
            ),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        after_seq = polled["latestSeq"].as_i64().unwrap();
        for ev in polled["events"].as_array().unwrap() {
            if ev["kind"] == "assistant_message" {
                assistant_text = ev["payload"]["text"].as_str().map(str::to_string);
            }
        }
        if polled["session"]["status"] == "idle" && assistant_text.is_some() {
            settled = true;
            break;
        }
    }
    assert!(settled, "expected session to settle to idle");
    assert_eq!(assistant_text.as_deref(), Some("Done: allowed-once"));

    // dsh runs with the workspace as its working directory, so the patch it receives
    // must be an absolute path that is readable from there.
    let log_text = fs::read_to_string(&log_path).unwrap();
    let startup = log_text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|entry| entry.get("argv").is_some())
        .expect("mock dsh should log its startup arguments");
    assert_eq!(startup["patchReadable"], true);
    let patch = startup["patch"].as_str().unwrap();
    assert!(Path::new(patch).is_absolute(), "patch path: {patch}");
    let cwd = Path::new(startup["cwd"].as_str().unwrap())
        .canonicalize()
        .unwrap();
    let workspace = dir
        .path()
        .join("data/assistant/workspace")
        .canonicalize()
        .unwrap();
    assert_eq!(cwd, workspace);
}

#[tokio::test]
async fn stop_terminates_turn_and_next_message_triggers_session_resume() {
    let dir = TempDir::new().unwrap();
    let log_path = dir.path().join("dsh-stop.log");
    let mock_bin = write_mock_dsh(&dir, &log_path, "hang_then_reply");
    let dsh_home = dir.path().join("dsh-home");
    fs::create_dir_all(&dsh_home).unwrap();
    let options = AssistantRuntimeOptions {
        dsh_bin: Some(mock_bin),
        dsh_home: Some(dsh_home),
        default_provider: Some("deepseek-official".to_string()),
        default_model: Some("deepseek-chat".to_string()),
    };
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router_with_modules(
        vec![Box::new(AssistantApp::with_options(options))],
        db,
        dir.path().join("data"),
        None,
        None,
    )
    .unwrap();

    let (status, created) = send(
        &app,
        Method::POST,
        "/v1/apps/assistant/sessions",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "chat-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sid = created["session"]["id"].as_str().unwrap().to_string();

    // First turn hangs.
    let (status, q1) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/messages"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "chat-1",
            "text": "SLOW turn"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "q1 body: {q1}");
    tokio::time::sleep(Duration::from_millis(120)).await;

    // Stop terminates child process and settles status to idle.
    let (status, stopped) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/stop"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "chat-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stopped["session"]["status"], "idle");

    // Second turn must call session/resume before replying.
    let (status, queued2) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/messages"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "threadId": "chat-1",
            "text": "Continue"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let mut after_seq = queued2["event"]["seq"].as_i64().unwrap();
    let mut replied = false;
    for _ in 0..10 {
        let (_, polled) = send(
            &app,
            Method::GET,
            &format!(
                "/v1/apps/assistant/sessions/{sid}/events?serverId=srv-1&accountId=acc-1&threadId=chat-1&afterSeq={after_seq}&waitMs=2000"
            ),
            None,
        )
        .await;
        after_seq = polled["latestSeq"].as_i64().unwrap();
        if polled["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|ev| ev["kind"] == "assistant_message" && ev["payload"]["text"] == "Resumed reply")
        {
            replied = true;
            break;
        }
    }
    assert!(replied, "expected resumed reply");
    let log_text = fs::read_to_string(&log_path).unwrap();
    assert!(
        log_text.contains("\"session/resume\""),
        "expected session/resume in log: {log_text}"
    );
}
