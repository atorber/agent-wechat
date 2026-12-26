//! HTTP-level tests for the daily report app against a mock DSH runtime.

use crate::{
    apps::{
        assistant::{config::AssistantRuntimeOptions, runtime::SharedSupervisor, AssistantApp},
        llm::LlmApp,
        report::ReportApp,
        test_support::send,
    },
    build_router_with_modules, build_router_with_runtime,
    core::{
        crypto::MasterCipher,
        db::DbPool,
        error::ApiError,
        llm::{
            catalog::ProviderKind, store as llm_store, ActiveEngine, BoxFuture, CompletionRequest,
            CompletionResponse, LlmPurpose, LlmService, LlmStreamChunk, StubLlmService,
            UnconfiguredLlmService,
        },
    },
    ServiceRuntimeOptions,
};
use axum::http::{Method, StatusCode};
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::TempDir;
use tokio::sync::mpsc;

/// A mock DSH runtime that answers one prompt per `session/query`:
/// - a prompt for the day `2026-12-21` ends its turn with the error
///   `model unavailable`;
/// - a prompt containing `SLOW` waits before answering, so a second request
///   for the same report finds the first one still generating;
/// - a prompt containing `APPROVE` asks the host for a tool approval and a
///   user question first, and records how both were answered;
/// - otherwise it answers with a fixed Markdown report. A prompt carrying a
///   previous report answers "更新后的总结".
fn write_mock_dsh(dir: &TempDir, log_path: &Path) -> PathBuf {
    let script_path = dir.path().join("mock-dsh");
    let script = format!(
        r###"#!/usr/bin/env python3
import json, sys, time

log_path = {log_path:?}

def log(entry):
    with open(log_path, "a", encoding="utf-8") as f:
        f.write(json.dumps(entry, ensure_ascii=False) + "\n")

def emit(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

def event(sid, frame):
    emit({{"jsonrpc": "2.0", "method": "session.event", "params": {{"sessionId": sid, "event": frame}}}})

while True:
    line = sys.stdin.readline()
    if not line:
        break
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    log(frame)
    method = frame.get("method")
    rid = frame.get("id")
    params = frame.get("params") or {{}}
    if method == "initialize":
        emit({{"jsonrpc": "2.0", "id": rid, "result": {{"serverInfo": {{"name": "deepseek-harness-sdk-runtime"}}}}}})
    elif method == "session/query":
        sid = params["sessionId"]
        prompt = params["contentBlocks"][0]["text"]
        emit({{"jsonrpc": "2.0", "id": rid, "result": {{"kind": "prompt", "messageId": "m-1"}}}})
        if "SLOW" in prompt:
            time.sleep(2)
        if "APPROVE" in prompt:
            emit({{"jsonrpc": "2.0", "id": "srv-1", "method": "approval/request", "params": {{"sessionId": sid, "toolName": "bash", "callId": "call-1", "reason": "List files"}}}})
            emit({{"jsonrpc": "2.0", "id": "srv-2", "method": "user-question/ask", "params": {{"sessionId": sid, "requestId": "q-1", "questions": [{{"id": "q", "question": "Which chat?"}}]}}}})
            pending = {{}}
            deadline = time.time() + 10
            while time.time() < deadline and len(pending) < 2:
                reply = json.loads(sys.stdin.readline())
                log(reply)
                pending[reply.get("id")] = reply
        if 'day="2026-12-21"' in prompt:
            event(sid, {{"type": "turn/end", "data": {{"turn": 1, "reason": {{"kind": "error", "error": {{"message": "model unavailable"}}}}}}}})
        else:
            if "<previous_report>" in prompt:
                text = "## 一句话总结\n\n更新后的总结。\n\n## 重点内容\n\n- 新的要点"
            else:
                text = "## 一句话总结\n\n今天的总结。\n\n## 重点内容\n\n- 要点一\n- 要点二"
            event(sid, {{"type": "assistant/message", "data": {{"turn": 1, "message": {{"role": "assistant", "content": [{{"type": "reasoning", "text": "thinking"}}, {{"type": "text", "text": text}}]}}}}}})
            event(sid, {{"type": "turn/end", "data": {{"turn": 1, "reason": {{"kind": "completed"}}}}}})
"###,
        log_path = log_path.to_string_lossy(),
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

fn write_patch(dsh_home: &Path) {
    fs::create_dir_all(dsh_home.join("profiles/web")).unwrap();
    fs::write(
        dsh_home.join("profiles/web/cordis.patch.yml"),
        "- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    providers:\n      qianfan-2:\n        displayName: Qianfan\n        models:\n          - id: deepseek-v4.1-flash-1214\n",
    )
    .unwrap();
}

/// A router with the assistant and the report app sharing one supervisor, and
/// the `dshHome` + mock binary options that the mock runtime needs.
fn report_app(dir: &TempDir, mock_bin: Option<PathBuf>, dsh_home: Option<PathBuf>) -> axum::Router {
    report_app_db(dir, mock_bin, dsh_home).0
}

/// Like [`report_app`], but also hands back the database so a test can seed
/// Work Circle / Soul rows before generating a report.
fn report_app_db(
    dir: &TempDir,
    mock_bin: Option<PathBuf>,
    dsh_home: Option<PathBuf>,
) -> (axum::Router, DbPool) {
    let options = AssistantRuntimeOptions {
        dsh_bin: mock_bin,
        dsh_home,
        default_provider: None,
        default_model: None,
    };
    let supervisor = SharedSupervisor::new(options);
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router_with_modules(
        vec![
            Box::new(AssistantApp::with_shared_supervisor(supervisor.clone())),
            Box::new(ReportApp::with_shared_supervisor(supervisor)),
        ],
        db.clone(),
        dir.path().join("data"),
        None,
        None,
    )
    .unwrap();
    (app, db)
}

fn logged_frames(log_path: &Path) -> Vec<Value> {
    fs::read_to_string(log_path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn report_prompts(log_path: &Path) -> Vec<String> {
    logged_frames(log_path)
        .into_iter()
        .filter(|frame| frame.get("method").and_then(Value::as_str) == Some("session/query"))
        .filter_map(|frame| {
            frame["params"]["contentBlocks"][0]["text"]
                .as_str()
                .map(str::to_string)
        })
        .collect()
}

#[tokio::test]
async fn report_routes_need_an_account_and_a_real_day() {
    let dir = TempDir::new().unwrap();
    let app = report_app(&dir, Some(dir.path().join("nonexistent-dsh")), None);

    let (status, body) = send(&app, Method::GET, "/v1/apps/report/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["availability"], "dsh_missing");

    let (status, listing) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listing["reports"], json!([]));

    let (status, _) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports?serverId=hub1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports/2026-02-30?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Generating without a DSH binary is unavailable, not a server error.
    let (status, error) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({
            "serverId": "hub1",
            "accountId": "acct",
            "chats": [{ "name": "张三", "messages": [{ "senderName": "张三", "text": "明天见", "at": 0 }] }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        error["error"]["message"],
        "DSH CLI is not installed or could not be found. Install @deepseek-ai/dsh or set dshPath."
    );
}

#[tokio::test]
async fn generates_lists_and_updates_reports_per_scope() {
    let dir = TempDir::new().unwrap();
    let log_path = dir.path().join("dsh.log");
    let mock_bin = write_mock_dsh(&dir, &log_path);
    let dsh_home = dir.path().join("dsh-home");
    write_patch(&dsh_home);
    let app = report_app(&dir, Some(mock_bin), Some(dsh_home));

    let (status, body) = send(&app, Method::GET, "/v1/apps/report/status", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["availability"], "ready");

    let chats = json!([{
        "name": "张三",
        "messages": [
            { "senderName": "", "isSelf": true, "text": "早上好", "at": 1797728700000i64 },
            { "senderName": "张三", "isSelf": false, "text": "明天见", "at": 1797733800000i64 }
        ]
    }]);
    let first = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({
            "serverId": "hub1", "accountId": "acct", "timezone": "Asia/Shanghai", "chats": chats
        })),
    )
    .await;
    assert_eq!(first.0, StatusCode::OK, "body: {}", first.1);
    assert_eq!(first.1["report"]["generation"], 1);
    assert_eq!(first.1["report"]["kind"], "all");
    assert!(first.1["report"]["content"]
        .as_str()
        .unwrap()
        .contains("今天的总结"));
    assert!(!first.1["report"]["content"]
        .as_str()
        .unwrap()
        .contains("thinking"));

    let prompt = report_prompts(&log_path).pop().unwrap();
    assert!(prompt.contains("### 与 张三 的私聊"), "{prompt}");
    assert!(prompt.contains("[09:05] 我: 早上好"), "{prompt}");
    assert!(prompt.contains("[10:30] 张三: 明天见"), "{prompt}");
    assert!(prompt.contains("2026-12-20"), "{prompt}");
    assert!(prompt.contains("## 一句话总结"), "{prompt}");
    assert!(prompt.contains("## 重点内容"), "{prompt}");
    assert!(prompt.contains("## 可能待办"), "{prompt}");
    assert!(prompt.contains("- [ ]"), "{prompt}");
    assert!(prompt.contains("重点内容最多 5 条"), "{prompt}");
    assert!(prompt.contains("这是所有聊天的总日报"), "{prompt}");
    assert!(!prompt.contains("<previous_report>"), "{prompt}");

    let (status, listed) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["reports"].as_array().unwrap().len(), 1);
    assert_eq!(listed["reports"][0]["day"], "2026-12-20");

    let (status, one) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports/2026-12-20?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(one["report"]["generation"], 1);

    let (status, none) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports/2026-12-19?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(none["report"], Value::Null);

    // A private chat report names its chat, asks for up to 8 points and does
    // not inherit the all-chats report.
    let thread = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({
            "serverId": "hub1", "accountId": "acct", "threadId": "zs", "threadName": "张三",
            "timezone": "Asia/Shanghai", "chats": chats
        })),
    )
    .await;
    assert_eq!(thread.0, StatusCode::OK, "body: {}", thread.1);
    assert_eq!(thread.1["report"]["threadId"], "zs");
    assert_eq!(thread.1["report"]["threadName"], "张三");
    assert_eq!(thread.1["report"]["kind"], "direct");
    let thread_prompt = report_prompts(&log_path).pop().unwrap();
    assert!(
        thread_prompt.contains("与「张三」这个微信私聊会话"),
        "{thread_prompt}"
    );
    assert!(
        thread_prompt.contains("重点内容最多 8 条"),
        "{thread_prompt}"
    );
    assert!(
        !thread_prompt.contains("<previous_report>"),
        "{thread_prompt}"
    );

    // A group chat report names the group.
    let group_chats = json!([{
        "name": "家庭群",
        "kind": "group",
        "messages": [
            { "senderName": "", "isSelf": true, "text": "周六聚餐", "at": 1797735600000i64 },
            { "senderName": "李四", "isSelf": false, "text": "我来订餐厅", "at": 1797735900000i64 }
        ]
    }]);
    let group = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({
            "serverId": "hub1", "accountId": "acct", "threadId": "family@chatroom",
            "threadName": "家庭群", "kind": "group", "chats": group_chats
        })),
    )
    .await;
    assert_eq!(group.0, StatusCode::OK, "body: {}", group.1);
    assert_eq!(group.1["report"]["kind"], "group");
    assert_eq!(group.1["report"]["threadId"], "family@chatroom");
    let group_prompt = report_prompts(&log_path).pop().unwrap();
    assert!(
        group_prompt.contains("微信群聊「家庭群」"),
        "{group_prompt}"
    );
    assert!(
        group_prompt.contains("### 群聊「家庭群」"),
        "{group_prompt}"
    );

    // A threadId without kind is inferred from its shape.
    let (status, inferred) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports/2026-12-20?serverId=hub1&accountId=acct&threadId=family@chatroom",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(inferred["report"]["kind"], "group");

    let (status, by_kind) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports?serverId=hub1&accountId=acct&kind=group",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(by_kind["reports"].as_array().unwrap().len(), 1);
    assert_eq!(by_kind["reports"][0]["threadId"], "family@chatroom");

    let (status, _) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports?serverId=hub1&accountId=acct&kind=weird",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "kind": "group", "chats": group_chats })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "threadId": "zs", "kind": "all", "chats": chats })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, thread_list) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports?serverId=hub1&accountId=acct&threadId=zs",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(thread_list["reports"].as_array().unwrap().len(), 1);
    assert_eq!(thread_list["reports"][0]["threadId"], "zs");

    let (status, all_list) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(all_list["reports"].as_array().unwrap().len(), 3);

    let (status, other) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports?serverId=hub1&accountId=acct&threadId=nobody",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(other["reports"], json!([]));

    // Generating the same scope again hands the previous report to the model
    // and stores the new text as the next generation.
    let second = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "chats": chats })),
    )
    .await;
    assert_eq!(second.0, StatusCode::OK, "body: {}", second.1);
    assert_eq!(second.1["report"]["generation"], 2);
    assert!(second.1["report"]["content"]
        .as_str()
        .unwrap()
        .contains("更新后的总结"));
    let second_prompt = report_prompts(&log_path).pop().unwrap();
    assert!(
        second_prompt.contains("<previous_report>"),
        "{second_prompt}"
    );
    assert!(second_prompt.contains("第 1 次生成"), "{second_prompt}");
    assert!(second_prompt.contains("今天的总结"), "{second_prompt}");

    // Regenerating a chat report bumps only that chat's version.
    let thread_second = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({
            "serverId": "hub1", "accountId": "acct", "threadId": "zs", "threadName": "张三", "chats": chats
        })),
    )
    .await;
    assert_eq!(thread_second.0, StatusCode::OK, "body: {}", thread_second.1);
    assert_eq!(thread_second.1["report"]["generation"], 2);
    let thread_second_prompt = report_prompts(&log_path).pop().unwrap();
    assert!(
        thread_second_prompt.contains("<previous_report>"),
        "{thread_second_prompt}"
    );
    assert!(
        thread_second_prompt.contains("与张三的私聊总结")
            || thread_second_prompt.contains("今天的总结")
    );

    let (status, all_after) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports/2026-12-20?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(all_after["report"]["kind"], "all");
    assert_eq!(all_after["report"]["generation"], 2);
    assert_eq!(all_after["report"]["threadId"], "");
    assert!(all_after["report"]["content"]
        .as_str()
        .unwrap()
        .contains("更新后的总结"));

    // Bad input is refused before any model call.
    let prompts_before = report_prompts(&log_path).len();
    let (status, empty) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({
            "serverId": "hub1", "accountId": "acct",
            "chats": [{ "name": "张三", "messages": [{ "senderName": "张三", "text": "   ", "at": 0 }] }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(empty["error"]["message"], "chats contain no messages");

    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(
            json!({ "serverId": "hub1", "accountId": "acct", "day": "2026-12-19", "chats": chats }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(report_prompts(&log_path).len(), prompts_before);

    // A failed turn surfaces as unavailable and leaves no report.
    let failed = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-21/generate",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "chats": chats })),
    )
    .await;
    assert_eq!(failed.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed.1["error"]["message"], "model unavailable");
    let (status, missing) = send(
        &app,
        Method::GET,
        "/v1/apps/report/reports/2026-12-21?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(missing["report"], Value::Null);
}

#[tokio::test]
async fn a_one_off_turn_refuses_approvals_and_questions_and_keeps_the_assistant_out() {
    let dir = TempDir::new().unwrap();
    let log_path = dir.path().join("dsh.log");
    let mock_bin = write_mock_dsh(&dir, &log_path);
    let dsh_home = dir.path().join("dsh-home");
    write_patch(&dsh_home);
    let app = report_app(&dir, Some(mock_bin), Some(dsh_home));

    let chats = json!([{
        "name": "张三",
        "messages": [{ "senderName": "张三", "text": "明天见 APPROVE", "at": 0 }]
    }]);
    let generated = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "chats": chats })),
    )
    .await;
    assert_eq!(generated.0, StatusCode::OK, "body: {}", generated.1);

    // The prompt carries APPROVE because the mock keys off it; the runtime
    // must have answered the approval as rejected and the question cancelled.
    let prompts = report_prompts(&log_path);
    assert!(prompts.last().unwrap().contains("APPROVE"));
    let frames = logged_frames(&log_path);
    let approval = frames
        .iter()
        .find(|frame| frame.get("id").and_then(Value::as_str) == Some("srv-1"))
        .expect("the approval request was answered");
    assert_eq!(approval["result"]["outcome"], "rejected");
    let question = frames
        .iter()
        .find(|frame| frame.get("id").and_then(Value::as_str) == Some("srv-2"))
        .expect("the question request was answered");
    assert_eq!(question["result"]["cancelled"], true);

    // The one-off session never appears in the assistant's session list.
    let (status, sessions) = send(
        &app,
        Method::GET,
        "/v1/apps/assistant/sessions?serverId=hub1&accountId=acct&threadId=zs",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sessions["sessions"], json!([]));
}

#[tokio::test]
async fn a_second_generation_of_the_same_report_is_refused_while_one_runs() {
    let dir = TempDir::new().unwrap();
    let log_path = dir.path().join("dsh.log");
    let mock_bin = write_mock_dsh(&dir, &log_path);
    let dsh_home = dir.path().join("dsh-home");
    write_patch(&dsh_home);
    let app = report_app(&dir, Some(mock_bin), Some(dsh_home));

    // SLOW makes the mock hold its reply for two seconds.
    let chats = json!([{
        "name": "张三",
        "messages": [{ "senderName": "张三", "text": "SLOW", "at": 0 }]
    }]);
    let first_app = app.clone();
    let chats_first = chats.clone();
    let pending = tokio::spawn(async move {
        send(
            &first_app,
            Method::POST,
            "/v1/apps/report/reports/2026-12-22/generate",
            Some(json!({ "serverId": "hub1", "accountId": "acct", "chats": chats_first })),
        )
        .await
    });

    // Wait until the prompt reached the runtime.
    let mut started = false;
    for _ in 0..500 {
        if !report_prompts(&log_path).is_empty() {
            started = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(started, "the first generation never reached the runtime");

    let conflict = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-22/generate",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "chats": chats })),
    )
    .await;
    assert_eq!(conflict.0, StatusCode::CONFLICT, "body: {}", conflict.1);
    assert_eq!(
        conflict.1["error"]["message"],
        "a daily report is already being generated"
    );

    let settled = pending.await.unwrap();
    assert_eq!(settled.0, StatusCode::OK, "body: {}", settled.1);
    assert_eq!(settled.1["report"]["generation"], 1);
}

/// Seed one direct-contact Soul profile for `hub1`/`acct`.
async fn seed_persona(db: &DbPool, thread_id: &str, relationship: &str, my_role: &str) {
    let thread_id = thread_id.to_string();
    let relationship = relationship.to_string();
    let my_role = my_role.to_string();
    db.run(move |conn| {
        conn.execute(
            "INSERT INTO persona_profiles \
               (server_id, account_id, thread_id, kind, relationship, attitude_and_style, \
                my_role, ai_guidance, updated_at) \
             VALUES ('hub1', 'acct', ?1, 'direct', ?2, '', ?3, '', 100)",
            params![thread_id, relationship, my_role],
        )
        .map_err(ApiError::from)?;
        Ok(())
    })
    .await
    .unwrap();
}

/// A [`LlmService`] that records every completion request and defers to a stub.
struct RecordingLlmService {
    inner: StubLlmService,
    requests: Arc<Mutex<Vec<CompletionRequest>>>,
}

impl LlmService for RecordingLlmService {
    fn complete(
        &self,
        req: CompletionRequest,
    ) -> BoxFuture<'_, Result<CompletionResponse, ApiError>> {
        self.requests.lock().unwrap().push(req.clone());
        self.inner.complete(req)
    }

    fn stream(
        &self,
        req: CompletionRequest,
    ) -> BoxFuture<'_, Result<mpsc::UnboundedReceiver<LlmStreamChunk>, ApiError>> {
        self.inner.stream(req)
    }
}

/// A router with the `llm` and `report` apps, a BYOK engine with one usable
/// provider, and the given [`LlmService`] as the completion backend.
async fn catchup_app(llm: Arc<dyn LlmService>) -> (axum::Router, DbPool) {
    let db = DbPool::open_in_memory().unwrap();
    let dir = tempfile::tempdir().unwrap().keep();
    let cipher = Arc::new(MasterCipher::disabled());
    let supervisor = SharedSupervisor::new(AssistantRuntimeOptions::default());
    let app = build_router_with_runtime(
        vec![
            Box::new(AssistantApp::with_shared_supervisor(supervisor.clone())),
            Box::new(LlmApp::default()),
            Box::new(ReportApp::with_shared_supervisor(supervisor)),
        ],
        db.clone(),
        ServiceRuntimeOptions {
            data_dir: dir,
            token: None,
            cors_origin: None,
            cipher: cipher.clone(),
            llm,
        },
    )
    .unwrap();

    // The `llm` app creates the settings/providers tables; seed them now so
    // `engine_status` resolves a ready BYOK engine for every request.
    llm_store::create_provider(
        &db,
        cipher.as_ref(),
        llm_store::NewProvider {
            kind: Some(ProviderKind::OpenaiCompat),
            base_url: Some("http://127.0.0.1:1/v1".to_string()),
            default_model: Some("stub-model".to_string()),
            enabled: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    llm_store::save_settings(
        &db,
        llm_store::LlmSettings {
            active_engine: Some(ActiveEngine::Byok),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    (app, db)
}

#[tokio::test]
async fn report_migrations_upgrade_a_v1_database() {
    let db = DbPool::open_in_memory().unwrap();
    let table_exists = |name: &'static str| {
        let db = db.clone();
        async move {
            db.run(move |conn| {
                let exists: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                    params![name],
                    |row| row.get(0),
                )?;
                Ok(exists)
            })
            .await
            .unwrap()
        }
    };

    // A v1 database has report_documents but no report_schedules.
    db.apply_migrations("report", &super::MIGRATIONS[..1])
        .unwrap();
    assert!(table_exists("report_documents").await);
    assert!(!table_exists("report_schedules").await);

    // Applying the full migration set adds the v2 schedule table in place.
    db.apply_migrations("report", super::MIGRATIONS).unwrap();
    assert!(table_exists("report_schedules").await);
    let has_auto_time: bool = db
        .run(|conn| {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('report_schedules') WHERE name = 'auto_time')",
                [],
                |row| row.get(0),
            )?;
            Ok(exists)
        })
        .await
        .unwrap();
    assert!(has_auto_time, "v2 schedule table was not created");
}

#[tokio::test]
async fn schedule_get_returns_defaults_and_patch_validates() {
    let dir = TempDir::new().unwrap();
    let app = report_app(&dir, Some(dir.path().join("nonexistent-dsh")), None);

    let (status, body) = send(
        &app,
        Method::GET,
        "/v1/apps/report/schedule?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let schedule = &body["schedule"];
    assert_eq!(schedule["autoEnabled"], json!(false));
    assert_eq!(schedule["autoTime"], "18:30");
    assert_eq!(schedule["workCircleOnly"], json!(true));
    assert_eq!(schedule["lastAutoDay"], Value::Null);
    assert_eq!(schedule["lastCatchupDay"], Value::Null);

    let (status, _) = send(
        &app,
        Method::GET,
        "/v1/apps/report/schedule?serverId=hub1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, patched) = send(
        &app,
        Method::PATCH,
        "/v1/apps/report/schedule",
        Some(json!({
            "serverId": "hub1", "accountId": "acct",
            "autoEnabled": true, "autoTime": "09:05", "workCircleOnly": false,
            "lastAutoDay": "2026-12-26"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {patched}");
    assert_eq!(patched["schedule"]["autoEnabled"], json!(true));
    assert_eq!(patched["schedule"]["autoTime"], "09:05");
    assert_eq!(patched["schedule"]["workCircleOnly"], json!(false));
    assert_eq!(patched["schedule"]["lastAutoDay"], "2026-12-26");

    let (status, read) = send(
        &app,
        Method::GET,
        "/v1/apps/report/schedule?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read["schedule"]["autoTime"], "09:05");
    assert_eq!(read["schedule"]["workCircleOnly"], json!(false));

    // A partial patch keeps the untouched fields and clears a day via null.
    let (status, _) = send(
        &app,
        Method::PATCH,
        "/v1/apps/report/schedule",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "lastCatchupDay": "2026-12-25", "lastAutoDay": null })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, read) = send(
        &app,
        Method::GET,
        "/v1/apps/report/schedule?serverId=hub1&accountId=acct",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read["schedule"]["autoEnabled"], json!(true));
    assert_eq!(read["schedule"]["lastAutoDay"], Value::Null);
    assert_eq!(read["schedule"]["lastCatchupDay"], "2026-12-25");

    for bad in ["25:00", "09:60", "9:00", "0900", "ab:cd"] {
        let (status, _) = send(
            &app,
            Method::PATCH,
            "/v1/apps/report/schedule",
            Some(json!({ "serverId": "hub1", "accountId": "acct", "autoTime": bad })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "autoTime {bad} must be refused"
        );
    }
}

#[tokio::test]
async fn soul_context_is_injected_into_single_and_multi_chat_reports() {
    let dir = TempDir::new().unwrap();
    let log_path = dir.path().join("dsh.log");
    let mock_bin = write_mock_dsh(&dir, &log_path);
    let dsh_home = dir.path().join("dsh-home");
    write_patch(&dsh_home);
    let (app, db) = report_app_db(&dir, Some(mock_bin), Some(dsh_home));

    let chats = json!([{ "name": "张三", "messages": [{ "senderName": "张三", "text": "明天见", "at": 0 }] }]);

    // No Soul profile -> no soul block in the prompt.
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "threadId": "zs", "threadName": "张三", "chats": chats })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let prompt = report_prompts(&log_path).pop().unwrap();
    assert!(!prompt.contains("<soul_context>"), "{prompt}");

    // Save a profile and regenerate: the prompt now weights it.
    seed_persona(&db, "zs", "Client decision-maker", "Lead with conclusions").await;
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "threadId": "zs", "threadName": "张三", "chats": chats })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let prompt = report_prompts(&log_path).pop().unwrap();
    assert!(prompt.contains("<soul_context>"), "{prompt}");
    assert!(prompt.contains("Client decision-maker"), "{prompt}");
    assert!(prompt.contains("Lead with conclusions"), "{prompt}");

    // A multi-chat report assembles the profiles of every chat the digest names.
    seed_persona(&db, "boss2", "Engineering lead", "Keep it brief").await;
    let multi_chats = json!([
        { "threadId": "zs", "name": "张三", "messages": [{ "senderName": "张三", "text": "明天见", "at": 0 }] },
        { "threadId": "boss2", "name": "王五", "messages": [{ "senderName": "王五", "text": "需求变了", "at": 0 }] }
    ]);
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/report/reports/2026-12-20/generate",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "chats": multi_chats })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let prompt = report_prompts(&log_path).pop().unwrap();
    assert!(prompt.contains("<soul_context>"), "{prompt}");
    assert!(prompt.contains("Client decision-maker"), "{prompt}");
    assert!(prompt.contains("Engineering lead"), "{prompt}");
}

#[tokio::test]
async fn catch_up_weighs_soul_and_parses_structured_json() {
    let recording = Arc::new(RecordingLlmService {
        inner: StubLlmService::new(
            r#"{"summary":"老板定了交付时间","mentionsAndActions":["回复老板"],"decisions":["周五交付"],"filesAndLinks":["需求文档.docx"],"suggestedTodos":["整理排期"]}"#,
            "stub-provider",
            "stub-model",
        ),
        requests: Arc::new(Mutex::new(Vec::new())),
    });
    let (app, db) = catchup_app(recording.clone()).await;
    seed_persona(&db, "proj@chatroom", "POC for the client", "Be concise").await;

    let (status, res) = send(
        &app,
        Method::POST,
        "/v1/apps/report/catch-up",
        Some(json!({
            "serverId": "hub1", "accountId": "acct", "threadId": "proj@chatroom",
            "chatName": "项目群", "isGroup": true, "unreadCount": 42, "ownName": "我",
            "messages": [
                { "senderName": "老板", "isSelf": false, "text": "周五必须交付", "at": true },
                { "senderName": "我", "isSelf": true, "text": "收到，我排一下", "at": false }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {res}");
    assert_eq!(res["summary"], "老板定了交付时间");
    assert_eq!(res["mentionsAndActions"], json!(["回复老板"]));
    assert_eq!(res["decisions"], json!(["周五交付"]));
    assert_eq!(res["filesAndLinks"], json!(["需求文档.docx"]));
    assert_eq!(res["suggestedTodos"], json!(["整理排期"]));

    let requests = recording.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].purpose, LlmPurpose::CatchUp);
    let prompt = &requests[0].messages[1].content;
    assert!(prompt.contains("<soul_context>"), "{prompt}");
    assert!(prompt.contains("POC for the client"), "{prompt}");
    assert!(prompt.contains("周五必须交付"), "{prompt}");
    assert!(prompt.contains("【@你】"), "{prompt}");
}

#[tokio::test]
async fn catch_up_parses_markdown_and_falls_back_to_plain_text() {
    // A model that wraps its JSON in a Markdown fence still parses.
    let (app, _) = catchup_app(Arc::new(StubLlmService::new(
        "```json\n{\"summary\":\"有结论\",\"decisions\":[\"d\"]}\n```",
        "p",
        "m",
    )))
    .await;
    let (status, res) = send(
        &app,
        Method::POST,
        "/v1/apps/report/catch-up",
        Some(json!({
            "serverId": "hub1", "accountId": "acct", "threadId": "t1",
            "chatName": "群", "isGroup": true,
            "messages": [{ "senderName": "张三", "text": "明天见" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {res}");
    assert_eq!(res["summary"], "有结论");
    assert_eq!(res["decisions"], json!(["d"]));

    // Non-JSON text becomes a plain-text summary with empty sections.
    let (app, _) = catchup_app(Arc::new(StubLlmService::new("只输出了一段话。", "p", "m"))).await;
    let (status, res) = send(
        &app,
        Method::POST,
        "/v1/apps/report/catch-up",
        Some(json!({
            "serverId": "hub1", "accountId": "acct", "threadId": "t1",
            "messages": [{ "senderName": "张三", "text": "明天见" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {res}");
    assert_eq!(res["summary"], "只输出了一段话。");
    assert_eq!(res["mentionsAndActions"], json!([]));
    assert_eq!(res["suggestedTodos"], json!([]));
}

#[tokio::test]
async fn catch_up_returns_503_with_an_unconfigured_engine() {
    let (app, _) = catchup_app(Arc::new(UnconfiguredLlmService)).await;
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/report/catch-up",
        Some(json!({
            "serverId": "hub1", "accountId": "acct", "threadId": "t1",
            "messages": [{ "senderName": "张三", "text": "你好" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn catch_up_validates_its_body() {
    let (app, _) = catchup_app(Arc::new(StubLlmService::new("{}", "p", "m"))).await;

    let (status, res) = send(
        &app,
        Method::POST,
        "/v1/apps/report/catch-up",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "messages": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        res["error"]["message"]
            .as_str()
            .unwrap()
            .contains("threadId"),
        "{res}"
    );

    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/report/catch-up",
        Some(json!({ "serverId": "hub1", "accountId": "acct", "threadId": "t1", "messages": [{ "senderName": "张三", "text": "   " }] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
