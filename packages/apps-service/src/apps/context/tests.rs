//! Route tests for the Context app: Work Circle sync, follow-up re-arming,
//! Soul profiles with group inheritance, the per-chat overview and AI drafts.

use super::ContextApp;
use crate::{
    apps::{files::FilesApp, links::LinksApp, notes::NotesApp, test_support::send, todo::TodoApp},
    build_router_with_runtime,
    core::{
        crypto::MasterCipher,
        db::DbPool,
        llm::{
            BoxFuture, CompletionRequest, CompletionResponse, LlmService, LlmStreamChunk,
            StubLlmService, UnconfiguredLlmService,
        },
    },
    ServiceRuntimeOptions,
};
use axum::http::{Method, StatusCode};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

const SERVER: &str = "srv-1";
const ACCOUNT: &str = "acc-1";

/// The Context app plus the apps whose tables the overview reads.
fn build_context_router(llm: Arc<dyn LlmService>) -> axum::Router {
    let db = DbPool::open_in_memory().unwrap();
    let dir = tempfile::tempdir().unwrap();
    build_router_with_runtime(
        vec![
            Box::new(TodoApp),
            Box::new(FilesApp),
            Box::new(LinksApp),
            Box::new(NotesApp),
            Box::new(ContextApp),
        ],
        db,
        ServiceRuntimeOptions {
            data_dir: dir.keep(),
            token: None,
            cors_origin: None,
            cipher: Arc::new(MasterCipher::disabled()),
            llm,
        },
    )
    .unwrap()
}

/// Records every completion request so a test can assert what the model saw.
struct RecordingLlmService {
    inner: StubLlmService,
    requests: Arc<Mutex<Vec<CompletionRequest>>>,
}

impl LlmService for RecordingLlmService {
    fn complete(
        &self,
        req: CompletionRequest,
    ) -> BoxFuture<'_, Result<CompletionResponse, crate::core::error::ApiError>> {
        self.requests.lock().unwrap().push(req.clone());
        self.inner.complete(req)
    }

    fn stream(
        &self,
        req: CompletionRequest,
    ) -> BoxFuture<'_, Result<mpsc::UnboundedReceiver<LlmStreamChunk>, crate::core::error::ApiError>>
    {
        self.inner.stream(req)
    }
}

fn work_circle_body(display_name: &str, stage: &str) -> Value {
    json!({
        "serverId": SERVER,
        "accountId": ACCOUNT,
        "kind": "direct",
        "displayName": display_name,
        "company": "Acme",
        "stage": stage,
        "pinnedNote": "Prefers bottom-line numbers"
    })
}

async fn put_work_circle(app: &axum::Router, thread_id: &str, body: Value) -> (StatusCode, Value) {
    send(
        app,
        Method::PUT,
        &format!("/v1/apps/context/work-circle/{thread_id}"),
        Some(body),
    )
    .await
}

async fn list_work_circle(app: &axum::Router, server: &str, account: &str) -> Value {
    let (status, body) = send(
        app,
        Method::GET,
        &format!("/v1/apps/context/work-circle?serverId={server}&accountId={account}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    body
}

async fn due_followups(app: &axum::Router, now: i64) -> Vec<Value> {
    let (status, body) = send(
        app,
        Method::GET,
        &format!("/v1/apps/context/due-followups?now={now}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    body["items"].as_array().unwrap().clone()
}

#[tokio::test]
async fn work_circle_crud_is_scoped_per_account() {
    let app = build_context_router(Arc::new(UnconfiguredLlmService));

    let (status, created) =
        put_work_circle(&app, "wxid_boss", work_circle_body("Zhang", "contracting")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["item"]["threadId"], "wxid_boss");
    assert_eq!(created["item"]["kind"], "direct");
    assert_eq!(created["item"]["company"], "Acme");
    assert_eq!(created["item"]["stage"], "contracting");
    assert!(created["item"].get("nextFollowupAt").is_none());

    // An update replaces the editable fields.
    let (status, updated) = put_work_circle(
        &app,
        "wxid_boss",
        json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "kind": "direct",
            "displayName": "Zhang Wei",
            "company": "Acme Robotics",
            "stage": "delivering",
            "pinnedNote": "Wants weekly status"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["item"]["displayName"], "Zhang Wei");
    assert_eq!(updated["item"]["stage"], "delivering");

    let listed = list_work_circle(&app, SERVER, ACCOUNT).await;
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);

    // Another account and another server see nothing.
    let other_account = list_work_circle(&app, SERVER, "acc-2").await;
    assert_eq!(other_account["items"].as_array().unwrap().len(), 0);
    let other_server = list_work_circle(&app, "srv-2", ACCOUNT).await;
    assert_eq!(other_server["items"].as_array().unwrap().len(), 0);

    // Removing a chat that is not in the Work Circle is a 404.
    let (status, _) = send(
        &app,
        Method::DELETE,
        "/v1/apps/context/work-circle/wxid_other?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = send(
        &app,
        Method::DELETE,
        "/v1/apps/context/work-circle/wxid_boss?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let listed = list_work_circle(&app, SERVER, ACCOUNT).await;
    assert_eq!(listed["items"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn leaving_the_work_circle_keeps_the_soul() {
    let app = build_context_router(Arc::new(UnconfiguredLlmService));

    let (status, _) = send(
        &app,
        Method::PUT,
        "/v1/apps/context/soul",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": "wxid_boss",
            "kind": "direct",
            "relationship": "Client decision-maker",
            "attitudeAndStyle": "Fast-paced",
            "myRole": "Vendor PM",
            "aiGuidance": "Lead with conclusions"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(
        &app,
        Method::PUT,
        "/v1/apps/context/soul/members/wxid_boss",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": "proj@chatroom",
            "displayName": "Zhang",
            "roleTag": "Decision maker",
            "personaNote": "Approves milestones"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    put_work_circle(&app, "wxid_boss", work_circle_body("Zhang", "contracting")).await;
    let (status, _) = send(
        &app,
        Method::DELETE,
        "/v1/apps/context/work-circle/wxid_boss?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, soul) = send(
        &app,
        Method::GET,
        "/v1/apps/context/soul?serverId=srv-1&accountId=acc-1&threadId=wxid_boss",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(soul["profile"]["relationship"], "Client decision-maker");

    let (status, group) = send(
        &app,
        Method::GET,
        "/v1/apps/context/soul?serverId=srv-1&accountId=acc-1&threadId=proj%40chatroom",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(group["groupMembers"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn batch_sync_adds_and_removes_chats_and_keeps_existing_details() {
    let app = build_context_router(Arc::new(UnconfiguredLlmService));

    put_work_circle(&app, "wxid_boss", work_circle_body("Zhang", "contracting")).await;

    let (status, body) = send(
        &app,
        Method::POST,
        "/v1/apps/context/work-circle/batch",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "add": [
                { "threadId": "wxid_boss", "kind": "direct", "displayName": "Ignored", "stage": "quoting" },
                { "threadId": "proj@chatroom", "kind": "group", "displayName": "Q4 delivery", "stage": "delivering" },
                { "threadId": "  ", "kind": "direct" }
            ],
            "remove": ["wxid_friend", "wxid_boss"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // The existing entry counts as already present, the blank thread is skipped.
    assert_eq!(body["added"], 1);
    // A chat named in both lists stays in the Work Circle.
    assert_eq!(body["removed"], 0);

    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let boss = items
        .iter()
        .find(|item| item["threadId"] == "wxid_boss")
        .unwrap();
    assert_eq!(boss["stage"], "contracting");
    assert_eq!(boss["displayName"], "Zhang");
    let group = items
        .iter()
        .find(|item| item["threadId"] == "proj@chatroom")
        .unwrap();
    assert_eq!(group["kind"], "group");

    // A second batch removes a chat that is in the Work Circle.
    let (status, body) = send(
        &app,
        Method::POST,
        "/v1/apps/context/work-circle/batch",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "add": [],
            "remove": ["wxid_boss"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["removed"], 1);
    assert_eq!(body["items"].as_array().unwrap().len(), 1);

    // A batch without an account is refused.
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/context/work-circle/batch",
        Some(json!({ "serverId": SERVER, "accountId": " ", "add": [], "remove": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn due_followups_fire_once_and_rearm_when_the_date_moves() {
    let app = build_context_router(Arc::new(UnconfiguredLlmService));
    let first_followup = 1_700_000_000_000i64;

    let (status, created) = put_work_circle(
        &app,
        "wxid_boss",
        json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "kind": "direct",
            "displayName": "Zhang",
            "company": "Acme",
            "stage": "contracting",
            "pinnedNote": "",
            "nextFollowupAt": first_followup
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["item"]["nextFollowupAt"], first_followup);

    // Not due yet.
    assert!(due_followups(&app, first_followup - 1).await.is_empty());

    let due = due_followups(&app, first_followup).await;
    assert_eq!(due.len(), 1);
    assert_eq!(due[0]["threadId"], "wxid_boss");
    assert_eq!(due[0]["accountId"], ACCOUNT);

    let (status, ack) = send(
        &app,
        Method::POST,
        "/v1/apps/context/work-circle/wxid_boss/ack-followup?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ack["acknowledged"], true);
    assert!(due_followups(&app, first_followup + 1).await.is_empty());

    // Editing the note keeps the delivered reminder.
    let (status, _) = put_work_circle(
        &app,
        "wxid_boss",
        json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "kind": "direct",
            "displayName": "Zhang",
            "company": "Acme",
            "stage": "contracting",
            "pinnedNote": "Call before Friday",
            "nextFollowupAt": first_followup
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(due_followups(&app, first_followup + 1).await.is_empty());

    // Moving the follow-up date re-arms the reminder.
    let later = first_followup + 86_400_000;
    let (status, moved) = put_work_circle(
        &app,
        "wxid_boss",
        json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "kind": "direct",
            "displayName": "Zhang",
            "company": "Acme",
            "stage": "contracting",
            "pinnedNote": "Call before Friday",
            "nextFollowupAt": later
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(moved["item"].get("followupRemindedAt").is_none());
    assert_eq!(due_followups(&app, later).await.len(), 1);

    // Clearing the date stops it.
    put_work_circle(
        &app,
        "wxid_boss",
        json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "kind": "direct",
            "displayName": "Zhang",
            "company": "Acme",
            "stage": "contracting",
            "pinnedNote": "Call before Friday",
            "nextFollowupAt": null
        }),
    )
    .await;
    assert!(due_followups(&app, later + 1).await.is_empty());

    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/context/work-circle/wxid_missing/ack-followup?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn soul_crud_and_group_members_inherit_the_direct_contact_soul() {
    let app = build_context_router(Arc::new(UnconfiguredLlmService));

    let (status, saved) = send(
        &app,
        Method::PUT,
        "/v1/apps/context/soul",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": "wxid_boss",
            "kind": "direct",
            "relationship": "  Client decision-maker  ",
            "attitudeAndStyle": "Fast-paced, price-sensitive",
            "myRole": "Vendor PM",
            "aiGuidance": "Lead with conclusions"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["profile"]["relationship"], "Client decision-maker");
    assert_eq!(saved["profile"]["kind"], "direct");

    let (status, _) = send(
        &app,
        Method::PUT,
        "/v1/apps/context/soul",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": "proj@chatroom",
            "kind": "group",
            "relationship": "Q4 delivery group",
            "attitudeAndStyle": "Formal external group",
            "myRole": "Vendor PM",
            "aiGuidance": ""
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, member) = send(
        &app,
        Method::PUT,
        "/v1/apps/context/soul/members/wxid_boss",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": "proj@chatroom",
            "displayName": "Zhang",
            "roleTag": "Decision maker",
            "personaNote": "Approves milestones"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(member["member"]["memberId"], "wxid_boss");
    assert_eq!(member["member"]["roleTag"], "Decision maker");

    let (status, group) = send(
        &app,
        Method::GET,
        "/v1/apps/context/soul?serverId=srv-1&accountId=acc-1&threadId=proj%40chatroom",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(group["profile"]["relationship"], "Q4 delivery group");
    let members = group["groupMembers"].as_array().unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0]["inheritedRelationship"], "Client decision-maker");
    assert_eq!(
        members[0]["inheritedAttitudeAndStyle"],
        "Fast-paced, price-sensitive"
    );

    // Another account's chat has no Soul at all.
    let (status, empty) = send(
        &app,
        Method::GET,
        "/v1/apps/context/soul?serverId=srv-1&accountId=acc-2&threadId=proj%40chatroom",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(empty["profile"].is_null());
    assert_eq!(empty["groupMembers"].as_array().unwrap().len(), 0);

    let (status, _) = send(
        &app,
        Method::DELETE,
        "/v1/apps/context/soul/members/wxid_boss?serverId=srv-1&accountId=acc-1&threadId=proj%40chatroom",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = send(
        &app,
        Method::DELETE,
        "/v1/apps/context/soul/members/wxid_boss?serverId=srv-1&accountId=acc-1&threadId=proj%40chatroom",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The contact's own 1v1 Soul survives removing the group member row.
    let (status, direct) = send(
        &app,
        Method::GET,
        "/v1/apps/context/soul?serverId=srv-1&accountId=acc-1&threadId=wxid_boss",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(direct["profile"]["aiGuidance"], "Lead with conclusions");
}

#[tokio::test]
async fn overview_aggregates_the_top_rows_of_every_app() {
    let app = build_context_router(Arc::new(UnconfiguredLlmService));
    let thread = "group-1@chatroom";

    put_work_circle(
        &app,
        thread,
        json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "kind": "group",
            "displayName": "Q4 delivery",
            "company": "Acme",
            "stage": "delivering",
            "pinnedNote": "Milestone 2 on Friday"
        }),
    )
    .await;

    // Four open todos: the three with the soonest due dates come first.
    for (text, due_at) in [
        ("todo-late", Some(3_000i64)),
        ("todo-soon", Some(1_000)),
        ("todo-mid", Some(2_000)),
        ("todo-undated", None),
    ] {
        let (status, _) = send(
            &app,
            Method::POST,
            "/v1/apps/todo/items",
            Some(json!({
                "serverId": SERVER,
                "accountId": ACCOUNT,
                "threadId": thread,
                "text": text,
                "dueAt": due_at
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    // A completed todo is left out.
    let (status, done) = send(
        &app,
        Method::POST,
        "/v1/apps/todo/items",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": thread,
            "text": "todo-done",
            "dueAt": 500
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let done_id = done["item"]["id"].as_str().unwrap().to_string();
    let (status, _) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/todo/items/{done_id}"),
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": thread,
            "completed": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Four files and four links, newest first; the oldest one falls outside the top 3.
    for index in 1..=4 {
        let (status, _) = send(
            &app,
            Method::POST,
            "/v1/apps/indexer/ingest",
            Some(json!({
                "serverId": SERVER,
                "accountId": ACCOUNT,
                "files": [{
                    "threadId": thread,
                    "messageId": format!("msg-{index}"),
                    "fileName": format!("contract-{index}.pdf"),
                    "fileExt": "pdf",
                    "category": "pdf",
                    "senderName": "Zhang",
                    "messageAt": index * 1_000
                }],
                "links": [{
                    "threadId": thread,
                    "messageId": format!("msg-{index}"),
                    "url": format!("https://example.com/doc-{index}"),
                    "title": format!("Doc {index}"),
                    "senderName": "Zhang",
                    "messageAt": index * 1_000
                }]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    // Three notes plus a fourth, pinned one.
    for index in 1..=3 {
        let (status, _) = send(
            &app,
            Method::POST,
            "/v1/apps/notes/items",
            Some(json!({
                "serverId": SERVER,
                "accountId": ACCOUNT,
                "threadId": thread,
                "title": format!("Note {index}"),
                "contentMd": "Body"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/notes/items",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": thread,
            "title": "Pinned note",
            "contentMd": "Body",
            "pinned": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, overview) = send(
        &app,
        Method::GET,
        "/v1/apps/context/overview?serverId=srv-1&accountId=acc-1&threadId=group-1%40chatroom",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(overview["workCircle"]["stage"], "delivering");
    assert!(overview["soul"]["profile"].is_null());
    assert_eq!(overview["groupMembers"].as_array().unwrap().len(), 0);

    let todos: Vec<&str> = overview["todos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["text"].as_str().unwrap())
        .collect();
    assert_eq!(todos, vec!["todo-soon", "todo-mid", "todo-late"]);

    let files: Vec<&str> = overview["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["fileName"].as_str().unwrap())
        .collect();
    assert_eq!(
        files,
        vec!["contract-4.pdf", "contract-3.pdf", "contract-2.pdf"]
    );

    let links: Vec<&str> = overview["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["title"].as_str().unwrap())
        .collect();
    assert_eq!(links, vec!["Doc 4", "Doc 3", "Doc 2"]);

    let notes: Vec<&str> = overview["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["title"].as_str().unwrap())
        .collect();
    assert_eq!(notes[0], "Pinned note");
    assert_eq!(notes.len(), 3);

    // Another thread of the same account has its own, empty overview.
    let (status, other) = send(
        &app,
        Method::GET,
        "/v1/apps/context/overview?serverId=srv-1&accountId=acc-1&threadId=wxid_boss",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(other["workCircle"].is_null());
    assert_eq!(other["todos"].as_array().unwrap().len(), 0);
    assert_eq!(other["files"].as_array().unwrap().len(), 0);

    // A missing thread id is refused.
    let (status, _) = send(
        &app,
        Method::GET,
        "/v1/apps/context/overview?serverId=srv-1&accountId=acc-1&threadId=",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn soul_draft_is_returned_for_review_and_never_saved() {
    let answer = r#"Sure, here is the draft:
```json
{
  "relationship": "Client decision-maker",
  "attitudeAndStyle": "Fast-paced, price-sensitive",
  "myRole": "Vendor PM",
  "aiGuidance": "Lead with conclusions",
  "suggestedMembers": [
    { "memberId": "wxid_boss", "displayName": "Zhang", "roleTag": "Decision maker", "personaNote": "Approves milestones" },
    { "displayName": "", "roleTag": "", "personaNote": "" }
  ]
}
```
"#;
    let requests = Arc::new(Mutex::new(Vec::new()));
    let llm = Arc::new(RecordingLlmService {
        inner: StubLlmService::new(answer, "stub-provider", "stub-model"),
        requests: requests.clone(),
    });
    let app = build_context_router(llm);

    // The saved Soul is sent along so the draft improves it.
    send(
        &app,
        Method::PUT,
        "/v1/apps/context/soul",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": "proj@chatroom",
            "kind": "group",
            "relationship": "Q4 delivery group",
            "attitudeAndStyle": "",
            "myRole": "",
            "aiGuidance": ""
        })),
    )
    .await;

    let (status, body) = send(
        &app,
        Method::POST,
        "/v1/apps/context/soul/draft",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": "proj@chatroom",
            "kind": "group",
            "chatName": "Q4 delivery",
            "messages": [
                { "senderName": "Zhang", "isSelf": false, "text": "Send the quote before Friday." },
                { "senderName": "Me", "isSelf": true, "text": "Will do." }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["draft"]["relationship"], "Client decision-maker");
    assert_eq!(body["draft"]["myRole"], "Vendor PM");
    let members = body["draft"]["suggestedMembers"].as_array().unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0]["memberId"], "wxid_boss");
    assert_eq!(members[0]["roleTag"], "Decision maker");

    let recorded = requests.lock().unwrap().clone();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].purpose, crate::core::llm::LlmPurpose::SoulDraft);
    let prompt = &recorded[0].messages[1].content;
    assert!(prompt.contains("group chat"));
    assert!(prompt.contains("Q4 delivery group"));
    assert!(prompt.contains("Zhang: Send the quote before Friday."));
    assert!(prompt.contains("Me: Will do."));

    // Nothing was written: the saved Soul is unchanged and no member was tagged.
    let (status, soul) = send(
        &app,
        Method::GET,
        "/v1/apps/context/soul?serverId=srv-1&accountId=acc-1&threadId=proj%40chatroom",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(soul["profile"]["relationship"], "Q4 delivery group");
    assert_eq!(soul["profile"]["attitudeAndStyle"], "");
    assert_eq!(soul["groupMembers"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn soul_draft_without_a_provider_is_unavailable() {
    let app = build_context_router(Arc::new(UnconfiguredLlmService));

    let (status, body) = send(
        &app,
        Method::POST,
        "/v1/apps/context/soul/draft",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": "wxid_boss",
            "kind": "direct",
            "chatName": "Zhang",
            "messages": [{ "senderName": "Zhang", "isSelf": false, "text": "Hello" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "unavailable");

    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/context/soul/draft",
        Some(json!({ "serverId": SERVER, "accountId": "", "threadId": "wxid_boss" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn soul_draft_ignores_an_unreadable_answer() {
    let app = build_context_router(Arc::new(StubLlmService::new(
        "I am not JSON at all",
        "stub-provider",
        "stub-model",
    )));

    let (status, body) = send(
        &app,
        Method::POST,
        "/v1/apps/context/soul/draft",
        Some(json!({
            "serverId": SERVER,
            "accountId": ACCOUNT,
            "threadId": "wxid_boss",
            "kind": "direct",
            "chatName": "Zhang",
            "messages": []
        })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "unavailable");
}
