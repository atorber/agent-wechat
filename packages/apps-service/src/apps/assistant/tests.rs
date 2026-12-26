use crate::{
    apps::{
        assistant::{
            config::{parse_cordis_patch_yaml, select_default_route, AssistantRuntimeOptions},
            runtime::SharedSupervisor,
            AssistantApp,
        },
        llm::LlmApp,
        report::ReportApp,
    },
    build_router_with_modules, build_router_with_runtime,
    core::{
        crypto::MasterCipher,
        db::DbPool,
        llm::{service::UNCONFIGURED_MESSAGE, LiveLlmService},
    },
    ServiceRuntimeOptions,
};
use axum::{
    body::Body,
    extract::State,
    http::{header, Method, Request, StatusCode},
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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

const MASTER_KEY: &str = "9f2c4a7be1d30586c74e2ab90d16f3b85a7ce4d20b691f38e5c07a4d2b68e131";

/// Records the chat-completion bodies a mock BYOK provider receives.
#[derive(Clone, Default)]
struct MockByok {
    bodies: Arc<Mutex<Vec<Value>>>,
}

async fn mock_completion(
    State(state): State<MockByok>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    state.bodies.lock().unwrap().push(body.clone());
    if body["stream"] == json!(true) {
        let prompt = body["messages"]
            .as_array()
            .and_then(|messages| messages.last())
            .and_then(|message| message["content"].as_str())
            .unwrap_or_default();
        if prompt.contains("SLOW") {
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
        let frames = [
            r#"data: {"choices":[{"delta":{"content":"He"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"llo"}}]}"#,
            "data: [DONE]",
        ];
        let body = format!("{}\n\n", frames.join("\n\n"));
        return ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response();
    }
    Json(json!({
        "model": "mock-model-2026",
        "choices": [{ "message": { "role": "assistant", "content": "## 日报\n\n今日总结" } }]
    }))
    .into_response()
}

/// A full app router (assistant + report + llm) with encryption enabled and a
/// mock BYOK provider available at `/v1/chat/completions`.
async fn byok_app(dir: &TempDir, db: &DbPool, mock: MockByok) -> Router {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    fs::write(
        dir.path().join("provider-url"),
        format!("http://127.0.0.1:{port}/v1"),
    )
    .unwrap();
    let provider = Router::new()
        .route("/v1/chat/completions", post(mock_completion))
        .with_state(mock);
    tokio::spawn(async move {
        let _ = axum::serve(listener, provider).await;
    });
    let options = AssistantRuntimeOptions {
        dsh_bin: Some(dir.path().join("nonexistent-dsh")),
        dsh_home: Some(dir.path().join("dsh-home")),
        default_provider: None,
        default_model: None,
    };
    let supervisor = SharedSupervisor::new(options.clone());
    let cipher = Arc::new(MasterCipher::from_hex(MASTER_KEY).unwrap());
    let llm = Arc::new(LiveLlmService::new(db.clone(), cipher.clone()));
    let app = build_router_with_runtime(
        vec![
            Box::new(AssistantApp::with_shared_supervisor(supervisor.clone())),
            Box::new(ReportApp::with_shared_supervisor(supervisor)),
            Box::new(LlmApp::with_dsh_options(options)),
        ],
        db.clone(),
        ServiceRuntimeOptions {
            data_dir: dir.path().join("data"),
            token: None,
            cors_origin: None,
            cipher,
            llm,
        },
    )
    .unwrap();
    app
}

#[tokio::test]
async fn byok_status_unconfigured_cta_and_provider_flow() {
    let dir = TempDir::new().unwrap();
    let db = DbPool::open_in_memory().unwrap();
    let mock = MockByok::default();
    let app = byok_app(&dir, &db, mock.clone()).await;
    let provider_url = fs::read_to_string(dir.path().join("provider-url")).unwrap();

    let (status, initial) = send(&app, Method::GET, "/v1/apps/assistant/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(initial["engine"], "byok");
    assert_eq!(initial["availability"], "unconfigured");
    assert_eq!(initial["providers"], json!([]));
    assert_eq!(initial["reason"], UNCONFIGURED_MESSAGE);

    let (status, report_status) = send(&app, Method::GET, "/v1/apps/report/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(report_status["engine"], "byok");
    assert_eq!(report_status["availability"], "unconfigured");

    let (status, created) = send(
        &app,
        Method::POST,
        "/v1/apps/assistant/sessions",
        Some(json!({ "serverId": "srv-1", "accountId": "acc-1", "threadId": "chat-1" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let sid = created["session"]["id"].as_str().unwrap().to_string();

    let (status, err) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/messages"),
        Some(json!({
            "serverId": "srv-1", "accountId": "acc-1", "threadId": "chat-1",
            "text": "Hello"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(err["error"]["message"], UNCONFIGURED_MESSAGE);

    let (status, unconfigured_report) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-25/generate",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "chats": [{ "name": "张三", "messages": [{ "senderName": "张三", "text": "今天完成 M1", "at": 0 }] }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        unconfigured_report["error"]["message"],
        UNCONFIGURED_MESSAGE
    );

    // Save a provider; the assistant turns ready without restarting.
    let (status, saved) = send(
        &app,
        Method::POST,
        "/v1/apps/llm/providers",
        Some(json!({
            "presetId": "custom",
            "displayName": "Mock BYOK",
            "baseUrl": provider_url,
            "apiKey": "sk-test-secret-123456",
            "defaultModel": "mock-model"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {saved}");
    let provider_id = saved["provider"]["id"].as_str().unwrap().to_string();

    let (_, ready) = send(&app, Method::GET, "/v1/apps/assistant/status", None).await;
    assert_eq!(ready["engine"], "byok");
    assert_eq!(ready["availability"], "ready");
    assert_eq!(ready["providers"][0]["id"], provider_id);
    assert_eq!(ready["providers"][0]["models"][0], "mock-model");

    let (status, queued) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/messages"),
        Some(json!({
            "serverId": "srv-1", "accountId": "acc-1", "threadId": "chat-1",
            "text": "Hello"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "body: {queued}");
    assert_eq!(queued["session"]["provider"], provider_id);
    assert_eq!(queued["session"]["model"], "mock-model");
    assert_eq!(queued["event"]["kind"], "user_message");
    let mut after_seq = queued["event"]["seq"].as_i64().unwrap();

    let mut assistant_text = None;
    for _ in 0..20 {
        let (status, polled) = send(
            &app,
            Method::GET,
            &format!(
                "/v1/apps/assistant/sessions/{sid}/events?serverId=srv-1&accountId=acc-1&threadId=chat-1&afterSeq={after_seq}&waitMs=2000"
            ),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        after_seq = polled["latestSeq"].as_i64().unwrap();
        for event in polled["events"].as_array().unwrap() {
            if event["kind"] == "assistant_message" {
                assistant_text = event["payload"]["text"].as_str().map(str::to_string);
            }
        }
        if polled["session"]["status"] == "idle" && assistant_text.is_some() {
            break;
        }
    }
    assert_eq!(assistant_text.as_deref(), Some("Hello"));
    let bodies = mock.bodies.lock().unwrap().clone();
    assert_eq!(bodies.last().unwrap()["model"], "mock-model");
    assert!(bodies.last().unwrap()["messages"][1]["content"]
        .as_str()
        .unwrap()
        .contains("Hello"));

    // The report app now generates through the BYOK provider.
    let (status, generated) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-25/generate",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "chats": [{ "name": "张三", "messages": [{ "senderName": "张三", "text": "今天完成 M1", "at": 0 }] }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {generated}");
    assert_eq!(generated["report"]["content"], "## 日报\n\n今日总结");

    // Assistant model dropdown updates the shared default, not report overrides.
    let (status, patched) = send(
        &app,
        Method::PATCH,
        "/v1/apps/assistant/settings",
        Some(json!({ "provider": provider_id, "model": "mock-model-alt" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(patched["model"], "mock-model-alt");
    let (_, llm_settings) = send(&app, Method::GET, "/v1/apps/llm/settings", None).await;
    assert_eq!(llm_settings["defaultProviderId"], provider_id);
    assert_eq!(llm_settings["defaultModel"], "mock-model-alt");

    // Explicit dsh keeps the Advanced mode switch and reports dsh_missing.
    let (status, switched) = send(
        &app,
        Method::PATCH,
        "/v1/apps/llm/settings",
        Some(json!({ "activeEngine": "dsh" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {switched}");
    let (_, dsh_status) = send(&app, Method::GET, "/v1/apps/assistant/status", None).await;
    assert_eq!(dsh_status["engine"], "dsh");
    assert_eq!(dsh_status["availability"], "dsh_missing");
    let (_, dsh_report) = send(&app, Method::GET, "/v1/apps/report/status", None).await;
    assert_eq!(dsh_report["engine"], "dsh");
    assert_eq!(dsh_report["availability"], "dsh_missing");
}

#[tokio::test]
async fn byok_turn_can_be_stopped_and_settles_idle() {
    let dir = TempDir::new().unwrap();
    let db = DbPool::open_in_memory().unwrap();
    let mock = MockByok::default();
    let app = byok_app(&dir, &db, mock).await;
    let provider_url = fs::read_to_string(dir.path().join("provider-url")).unwrap();
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/llm/providers",
        Some(json!({
            "presetId": "custom",
            "baseUrl": provider_url,
            "apiKey": "sk-test-secret-123456",
            "defaultModel": "mock-model"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, created) = send(
        &app,
        Method::POST,
        "/v1/apps/assistant/sessions",
        Some(json!({ "serverId": "srv-1", "accountId": "acc-1", "threadId": "chat-1" })),
    )
    .await;
    let sid = created["session"]["id"].as_str().unwrap().to_string();
    let (status, queued) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/messages"),
        Some(json!({
            "serverId": "srv-1", "accountId": "acc-1", "threadId": "chat-1",
            "text": "SLOW please"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "body: {queued}");
    assert_eq!(queued["session"]["status"], "running");

    let (status, stopped) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/assistant/sessions/{sid}/stop"),
        Some(json!({ "serverId": "srv-1", "accountId": "acc-1", "threadId": "chat-1" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {stopped}");
    assert_eq!(stopped["session"]["status"], "idle");

    let (status, polled) = send(
        &app,
        Method::GET,
        &format!(
            "/v1/apps/assistant/sessions/{sid}/events?serverId=srv-1&accountId=acc-1&threadId=chat-1&afterSeq=0&waitMs=0"
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let kinds: Vec<&str> = polled["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"status"), "events: {kinds:?}");
    assert!(!kinds.contains(&"assistant_message"), "events: {kinds:?}");
}

#[tokio::test]
async fn dsh_prompts_inject_soul_for_work_circle_only_and_workplace_knowledge_for_global_copilot() {
    let dir = TempDir::new().unwrap();
    let log_path = dir.path().join("dsh-knowledge.log");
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
        db.clone(),
        dir.path().join("data"),
        None,
        None,
    )
    .unwrap();

    // Seed Work Circle + Soul and a todo through the same apps.db the router owns.
    db.run(|conn| {
        conn.execute_batch(
            r#"
            INSERT INTO work_circle_items
              (server_id, account_id, thread_id, kind, display_name, company, stage, pinned_note,
               next_followup_at, followup_reminded_at, created_at, updated_at)
            VALUES
              ('srv-1', 'acc-1', 'chat-1', 'direct', 'Alice Chen', 'Acme', 'renewal',
               'Prefers a short executive summary', NULL, NULL, 100, 100),
              ('srv-1', 'acc-1', 'chat-2', 'direct', 'Bob Li', 'Contoso', 'proposal',
               'Follow up on pricing', NULL, NULL, 100, 100);
            INSERT INTO persona_profiles
              (server_id, account_id, thread_id, kind, relationship, attitude_and_style,
               my_role, ai_guidance, updated_at)
            VALUES
              ('srv-1', 'acc-1', 'chat-1', 'direct', 'Long-term customer', 'Direct and pragmatic',
               'Account owner', 'Lead with the decision', 100);
            CREATE TABLE todo_items (
              id TEXT PRIMARY KEY, server_id TEXT NOT NULL DEFAULT '', account_id TEXT NOT NULL,
              thread_id TEXT NOT NULL, text TEXT NOT NULL, completed INTEGER NOT NULL DEFAULT 0,
              source_message_id TEXT, source_sender_name TEXT, created_at INTEGER NOT NULL,
              updated_at INTEGER NOT NULL, due_at INTEGER, remind_at INTEGER, reminded_at INTEGER,
              priority TEXT NOT NULL DEFAULT 'normal'
            );
            INSERT INTO todo_items
              (id, server_id, account_id, thread_id, text, completed, created_at, updated_at,
               due_at, priority)
            VALUES
              ('todo-wc', 'srv-1', 'acc-1', 'chat-1', 'Send Alice renewal options', 0,
               100, 100, 1700000000000, 'high');
            "#,
        )?;
        Ok(())
    })
    .await
    .unwrap();

    // Helper: create a scoped session, submit one turn, and wait for the idle session.
    async fn run_turn(app: &Router, log_path: &Path, thread_id: &str, text: &str) -> String {
        let (status, created) = send(
            app,
            Method::POST,
            "/v1/apps/assistant/sessions",
            Some(json!({
                "serverId": "srv-1", "accountId": "acc-1", "threadId": thread_id
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "create body: {created}");
        let sid = created["session"]["id"].as_str().unwrap().to_string();
        let (status, queued) = send(
            app,
            Method::POST,
            &format!("/v1/apps/assistant/sessions/{sid}/messages"),
            Some(json!({
                "serverId": "srv-1", "accountId": "acc-1", "threadId": thread_id,
                "text": text
            })),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "queued body: {queued}");
        let mut after_seq = queued["event"]["seq"].as_i64().unwrap();
        for _ in 0..20 {
            let (_, polled) = send(
                app,
                Method::GET,
                &format!(
                    "/v1/apps/assistant/sessions/{sid}/events?serverId=srv-1&accountId=acc-1&threadId={thread_id}&afterSeq={after_seq}&waitMs=1000"
                ),
                None,
            )
            .await;
            after_seq = polled["latestSeq"].as_i64().unwrap();
            if polled["session"]["status"] == "idle" {
                break;
            }
        }
        // DSH receives the knowledge prefix in the session/query content block.
        let raw = fs::read_to_string(log_path).unwrap();
        raw.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|frame| frame["method"] == "session/query")
            .filter_map(|frame| {
                frame["params"]["contentBlocks"][0]["text"]
                    .as_str()
                    .map(str::to_string)
            })
            .rfind(|prompt| prompt.contains(text))
            .expect("session/query prompt should be logged")
    }

    // Single chat in the Work Circle gets its own <soul_context>.
    let work_circle_prompt = run_turn(&app, &log_path, "chat-1", "First turn").await;
    assert!(work_circle_prompt.contains("<soul_context>"));
    assert!(work_circle_prompt.contains("Alice Chen"));
    assert!(work_circle_prompt.contains("Long-term customer"));
    assert!(work_circle_prompt.contains("Lead with the decision"));
    assert!(!work_circle_prompt.contains("<workplace_knowledge>"));
    assert!(
        !work_circle_prompt.contains("Bob Li"),
        "other threads never leak into a chat"
    );

    // A regular chat outside the Work Circle gets no injected context.
    let outside_prompt = run_turn(&app, &log_path, "chat-outside", "Outside turn").await;
    assert!(!outside_prompt.contains("<soul_context>"));
    assert!(!outside_prompt.contains("<workplace_knowledge>"));
    assert!(outside_prompt.contains("Outside turn"));

    // Global Copilot gets Workplace tables but not raw chats or single-chat Soul blocks.
    let global_prompt = run_turn(&app, &log_path, "__workplace__", "Prepare my morning").await;
    assert!(global_prompt.contains("<workplace_knowledge>"));
    assert!(global_prompt.contains("</workplace_knowledge>"));
    assert!(global_prompt.contains("Alice Chen"));
    assert!(global_prompt.contains("Bob Li"));
    assert!(global_prompt.contains("Send Alice renewal options"));
    assert!(global_prompt.contains("Prepare my morning"));
    assert!(!global_prompt.contains("<soul_context>"));
}
