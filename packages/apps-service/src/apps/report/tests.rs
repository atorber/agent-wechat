//! HTTP-level tests for the daily report app against a mock DSH runtime.

use crate::{
    apps::{
        assistant::{
            config::{AssistantRuntimeOptions, RuntimeEnv, USER_RESPONSE_TIMEOUT},
            runtime::SharedSupervisor,
            AssistantApp,
        },
        report::ReportApp,
        test_support::send,
    },
    build_router_with_modules,
    core::db::DbPool,
};
use axum::http::{Method, StatusCode};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;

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
/// the `dshHome` + mock binary options that the mock runtime needs. The
/// shutdown registry is returned so a test can stop the mock runtime.
fn report_app(
    dir: &TempDir,
    mock_bin: Option<PathBuf>,
    dsh_home: Option<PathBuf>,
) -> (axum::Router, crate::core::app::ShutdownRegistry) {
    let options = AssistantRuntimeOptions {
        dsh_bin: mock_bin,
        dsh_home,
        default_provider: None,
        default_model: None,
        env: RuntimeEnv::default(),
        user_response_timeout: USER_RESPONSE_TIMEOUT,
    };
    let supervisor = SharedSupervisor::new(options);
    let db = DbPool::open_in_memory().unwrap();
    build_router_with_modules(
        vec![
            Box::new(AssistantApp::with_shared_supervisor(supervisor.clone())),
            Box::new(ReportApp::with_shared_supervisor(supervisor)),
        ],
        db,
        dir.path().join("data"),
        None,
        None,
    )
    .unwrap()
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
    let (app, _shutdown) = report_app(&dir, Some(dir.path().join("nonexistent-dsh")), None);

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
    let (app, _shutdown) = report_app(&dir, Some(mock_bin), Some(dsh_home));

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
    let (app, _shutdown) = report_app(&dir, Some(mock_bin), Some(dsh_home));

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
    let (app, _shutdown) = report_app(&dir, Some(mock_bin), Some(dsh_home));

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

    // Wait until the prompt reached the runtime. The mock is a separate process,
    // so allow for a slow spawn when the whole test binary runs in parallel.
    let mut started = false;
    for _ in 0..300 {
        if !report_prompts(&log_path).is_empty() {
            started = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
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
