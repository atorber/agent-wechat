use super::{
    prompt::{self, CLOSE_TAG, OPEN_TAG},
    query,
    types::SummaryTodo,
};
use crate::{
    apps::{files::FilesApp, links::LinksApp, notes::NotesApp, todo::TodoApp},
    build_router_with_modules,
    core::{app::AppModule, db::DbPool, soul},
};
use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use rusqlite::params;
use serde_json::{json, Value};
use std::path::PathBuf;
use tower::ServiceExt;

async fn send(app: &Router, method: Method, uri: &str) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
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

fn seed_all_tables(db: &DbPool) {
    let pool = db.clone();
    pool.apply_migrations("core_soul", soul::MIGRATIONS)
        .unwrap();
    for module in [
        Box::new(TodoApp) as Box<dyn AppModule>,
        Box::new(FilesApp),
        Box::new(LinksApp),
        Box::new(NotesApp),
    ] {
        db.apply_migrations(module.id(), module.migrations())
            .unwrap();
    }
    db.apply_migrations(
        "report",
        &[crate::core::app::Migration {
            version: 1,
            sql: "CREATE TABLE report_documents (
                server_id TEXT NOT NULL,
                account_id TEXT NOT NULL,
                thread_id TEXT NOT NULL DEFAULT '',
                thread_name TEXT NOT NULL DEFAULT '',
                kind TEXT NOT NULL DEFAULT 'all',
                day TEXT NOT NULL,
                content TEXT NOT NULL,
                generation INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (server_id, account_id, thread_id, day)
            )",
        }],
    )
    .unwrap();
}

#[tokio::test]
async fn knowledge_block_contains_all_sections_and_isolates_accounts() {
    let db = DbPool::open_in_memory().unwrap();
    seed_all_tables(&db);
    let pool = db.clone();
    pool.run(|conn| {
        let insert_wc = "INSERT INTO work_circle_items \
            (server_id, account_id, thread_id, kind, display_name, company, stage, pinned_note, \
             next_followup_at, followup_reminded_at, created_at, updated_at) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, 1, ?10)";
        conn.execute(insert_wc, params!["srv-1", "acc-1", "customer-a", "direct", "Alice", "Acme", "proposal", "Prefers concise decks", 1000i64, 50i64])?;
        conn.execute(insert_wc, params!["srv-1", "acc-1", "group-b", "group", "Alpha Project", "Contoso", "delivery", "Weekly delivery review", 2000i64, 60i64])?;
        conn.execute(insert_wc, params!["srv-1", "acc-2", "other-account", "direct", "Isolation Customer", "Hidden Inc", "lead", "Secret", None::<i64>, 70i64])?;
        conn.execute(
            "INSERT INTO persona_profiles (server_id, account_id, thread_id, kind, relationship, attitude_and_style, my_role, ai_guidance, updated_at)
             VALUES ('srv-1', 'acc-1', 'customer-a', 'direct', 'Long-term buyer', 'Direct and data-driven', 'Account owner', 'Get to the point', 1)",
            [],
        )?;
        conn.execute(
            "INSERT INTO persona_group_members (server_id, account_id, thread_id, member_id, display_name, role_tag, persona_note, updated_at)
             VALUES ('srv-1', 'acc-1', 'group-b', 'member-1', 'Bob', 'CTO', 'Approves architecture', 2)",
            [],
        )?;
        conn.execute(
            "INSERT INTO todo_items (id, server_id, account_id, thread_id, text, completed, due_at, priority, created_at, updated_at)
             VALUES ('todo-1', 'srv-1', 'acc-1', 'customer-a', 'Send alpha pricing', 0, ?1, 'high', 1, 100)",
            params![10_000i64],
        )?;
        conn.execute(
            "INSERT INTO todo_items (id, server_id, account_id, thread_id, text, completed, due_at, priority, created_at, updated_at)
             VALUES ('todo-done', 'srv-1', 'acc-1', 'customer-a', 'Completed item', 1, NULL, 'low', 1, 110)",
            [],
        )?;
        conn.execute(
            "INSERT INTO notes_items (id, server_id, account_id, thread_id, title, content_md, tags_json, pinned, created_at, updated_at)
             VALUES ('note-alpha', 'srv-1', 'acc-1', 'customer-a', 'Alpha notes', 'Alpha decision log', '[\"alpha\"]', 1, 1, 200),
                    ('note-recent', 'srv-1', 'acc-1', 'group-b', 'Recent general note', 'Standup summary', '[]', 0, 1, 210),
                    ('note-other', 'srv-1', 'acc-2', 'other-account', 'Alpha other account', 'must not leak', '[]', 1, 1, 220)",
            [],
        )?;
        conn.execute(
            "INSERT INTO files_items (id, server_id, account_id, thread_id, message_id, file_name, file_ext, category, message_at, sender_name, is_recalled, created_at, updated_at)
             VALUES ('file-alpha', 'srv-1', 'acc-1', 'customer-a', 'msg-1', 'Alpha-quote.pdf', 'pdf', 'pdf', 300, 'Alice', 0, 300, 300),
                    ('file-recalled', 'srv-1', 'acc-1', 'customer-a', 'msg-2', 'Alpha-secret.pdf', 'pdf', 'pdf', 400, 'Alice', 1, 400, 400),
                    ('file-recent', 'srv-1', 'acc-1', 'group-b', 'msg-3', 'Weekly-plan.docx', 'docx', 'document', 250, 'Bob', 0, 250, 250)",
            [],
        )?;
        conn.execute(
            "INSERT INTO links_items (id, server_id, account_id, thread_id, message_id, url, normalized_url, domain, source_kind, title, description, sender_name, message_at, is_read, is_starred, ai_summary, is_recalled, created_at, updated_at)
             VALUES ('link-alpha', 'srv-1', 'acc-1', 'customer-a', 'msg-l1', 'https://example.com/a', 'https://example.com/a', 'example.com', 'web_link', 'Alpha market report', 'Market sizing', 'Alice', 500, 0, 1, 'Cached alpha insight', 0, 500, 500),
                    ('link-read', 'srv-1', 'acc-1', 'customer-a', 'msg-l2', 'https://example.com/b', 'https://example.com/b', 'example.com', 'web_link', 'Alpha read article', NULL, 'Alice', 510, 1, 0, NULL, 0, 510, 510),
                    ('link-recalled', 'srv-1', 'acc-1', 'customer-a', 'msg-l3', 'https://example.com/c', 'https://example.com/c', 'example.com', 'web_link', 'Alpha recalled', NULL, 'Alice', 520, 0, 0, NULL, 1, 520, 520)",
            [],
        )?;
        conn.execute(
            "INSERT INTO report_documents (server_id, account_id, thread_id, thread_name, kind, day, content, generation, created_at, updated_at)
             VALUES ('srv-1', 'acc-1', '', '', 'all', '2026-12-26', 'Today summary', 1, 600, 600),
                    ('srv-1', 'acc-1', '', '', 'all', '2026-12-25', 'Yesterday summary', 1, 590, 590),
                    ('srv-1', 'acc-2', '', '', 'all', '2026-12-26', 'Other account report', 1, 601, 601)",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();

    let prompt = db
        .run(|conn| prompt::build(conn, "srv-1", "acc-1", "Alpha"))
        .await
        .unwrap()
        .expect("knowledge block");
    for section in [
        OPEN_TAG,
        "## Work Circle (customers & project groups)",
        "## Open todos",
        "## Notes",
        "## Recent / relevant files",
        "## Recent / relevant links",
        "## Latest daily reports (all chats)",
        CLOSE_TAG,
    ] {
        assert!(prompt.contains(section), "missing {section}: {prompt}");
    }
    for expected in [
        "Alice",
        "Acme",
        "proposal",
        "Long-term buyer",
        "Direct and data-driven",
        "Account owner",
        "Get to the point",
        "Alpha Project",
        "Bob",
        "CTO",
        "Approves architecture",
        "Send alpha pricing",
        "Alpha notes",
        "Alpha-quote.pdf",
        "Alpha market report",
        "Cached alpha insight",
        "Today summary",
        "Yesterday summary",
        "raw non-Work-Circle chat messages are never included",
        "follow-up-due=1000",
    ] {
        assert!(prompt.contains(expected), "missing {expected}: {prompt}");
    }
    for forbidden in [
        "Completed item",
        "file-recalled",
        "Alpha-secret.pdf",
        "Alpha recalled",
        "Alpha other account",
        "Isolation Customer",
        "Other account report",
        "link-read",
    ] {
        assert!(!prompt.contains(forbidden), "leaked {forbidden}: {prompt}");
    }
    assert!(prompt.chars().count() <= prompt::MAX_KNOWLEDGE_CHARS);
    assert!(prompt.ends_with(CLOSE_TAG));
}

#[tokio::test]
async fn keyword_matches_precede_recent_fallback_and_prompts_are_deduped() {
    let db = DbPool::open_in_memory().unwrap();
    seed_all_tables(&db);
    db.run(|conn| {
        for (id, title, updated) in [
            ("newest-unrelated", "Budget", 500),
            ("old-alpha", "Alpha playbook", 100),
            ("newer-unrelated", "Hiring", 400),
        ] {
            conn.execute(
                "INSERT INTO notes_items (id, server_id, account_id, thread_id, title, content_md, tags_json, pinned, created_at, updated_at)
                 VALUES (?1, 'srv-1', 'acc-1', 'thread-note', ?2, 'body', '[]', 0, 1, ?3)",
                params![id, title, updated],
            )?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let result = db
        .run(|conn| {
            let keywords = query::prompt_keywords("Please find ALPHA, alpha items 12 ab %%");
            let notes = query::load_notes(conn, "srv-1", "acc-1", &keywords, 2)?;
            Ok((keywords, notes))
        })
        .await
        .unwrap();
    assert_eq!(result.0, vec!["please", "find", "alpha", "items"]);
    assert_eq!(result.1.len(), 2);
    assert_eq!(result.1[0].id, "old-alpha");
    assert_eq!(result.1[1].id, "newest-unrelated");
    assert_ne!(result.1[0].id, result.1[1].id);
}

#[tokio::test]
async fn oversized_knowledge_is_clamped_with_open_and_closing_tags() {
    let db = DbPool::open_in_memory().unwrap();
    seed_all_tables(&db);
    db.run(|conn| {
        conn.execute(
            "INSERT INTO work_circle_items (server_id, account_id, thread_id, kind, display_name, company, stage, pinned_note, next_followup_at, created_at, updated_at)
             VALUES ('srv-1', 'acc-1', 'large-customer', 'group', 'Large Customer', '公司', '阶段', ?1, 1, 1, 1)",
            params!["阿".repeat(3_000)],
        )?;
        for i in 0..80 {
            conn.execute(
                "INSERT INTO persona_group_members (server_id, account_id, thread_id, member_id, display_name, role_tag, persona_note, updated_at)
                 VALUES ('srv-1', 'acc-1', 'large-customer', ?1, ?2, '角色', ?3, ?4)",
                params![format!("member-{i}"), format!("成员{i}"), "阿".repeat(500), 100 + i],
            )?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let prompt = db
        .run(|conn| prompt::build(conn, "srv-1", "acc-1", ""))
        .await
        .unwrap()
        .unwrap();
    assert!(prompt.chars().count() <= 12_000);
    assert_eq!(prompt.chars().count(), 12_000);
    assert!(prompt.starts_with(OPEN_TAG));
    assert!(prompt.ends_with(CLOSE_TAG));
    assert!(prompt.contains("... (truncated)"));
    assert_eq!(prompt.matches(OPEN_TAG).count(), 1);
    assert_eq!(prompt.matches(CLOSE_TAG).count(), 1);
}

const SHANGHAI_TODAY_START: i64 = 1_798_214_400_000;
const HOUR_MS: i64 = 3_600_000;

#[tokio::test]
async fn today_summary_returns_filtered_sorted_capped_actions_and_report_catchup() {
    let db = DbPool::open_in_memory().unwrap();
    seed_all_tables(&db);
    let today_end = SHANGHAI_TODAY_START + 24 * HOUR_MS;
    let pool = db.clone();
    pool.run(move |conn| {
        // Todos: overdue, due today, future, completed, undated high/normal, other account.
        let mut id = 0;
        for (due, priority, completed, server, account, updated) in [
            (Some(SHANGHAI_TODAY_START - 2 * HOUR_MS), "normal", 0, "srv-1", "acc-1", 10),
            (Some(SHANGHAI_TODAY_START - HOUR_MS), "low", 0, "srv-1", "acc-1", 11),
            (Some(today_end - HOUR_MS), "high", 0, "srv-1", "acc-1", 12),
            (Some(today_end - HOUR_MS), "normal", 0, "srv-1", "acc-1", 13),
            (Some(today_end), "high", 0, "srv-1", "acc-1", 14),
            (Some(today_end - HOUR_MS), "high", 1, "srv-1", "acc-1", 15),
            (None, "high", 0, "srv-1", "acc-1", 20),
            (None, "high", 0, "srv-1", "acc-1", 19),
            (None, "high", 0, "srv-1", "acc-1", 18),
            (None, "high", 0, "srv-1", "acc-1", 17),
            (None, "normal", 0, "srv-1", "acc-1", 30),
            (Some(SHANGHAI_TODAY_START - HOUR_MS), "high", 0, "srv-2", "acc-1", 40),
            (Some(SHANGHAI_TODAY_START - HOUR_MS), "high", 0, "srv-1", "acc-2", 41),
        ] {
            id += 1;
            conn.execute(
                "INSERT INTO todo_items (id, server_id, account_id, thread_id, text, completed, source_message_id, source_sender_name, due_at, priority, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'thread-a', ?4, ?5, ?6, 'Sender', ?7, ?8, 1, ?9)",
                params![format!("t-{id}"), server, account, format!("Todo {id}"), completed, if id == 1 { Some("m-1") } else { None }, due, priority, updated],
            )?;
        }
        // Work Circle followups: overdue, due today, due tomorrow, undated, other account.
        for (thread, kind, name, due, updated) in [
            ("c-overdue", "direct", "Alice", Some(SHANGHAI_TODAY_START - HOUR_MS), 10),
            ("c-today", "direct", "Bob", Some(today_end - HOUR_MS), 20),
            ("p-tomorrow", "group", "Project Later", Some(today_end), 30),
            ("c-undated", "direct", "No Date", None, 40),
            ("c-other", "direct", "Other Account", Some(SHANGHAI_TODAY_START - HOUR_MS), 50),
        ] {
            let (server, account) = if thread == "c-other" { ("srv-1", "acc-2") } else { ("srv-1", "acc-1") };
            conn.execute(
                "INSERT INTO work_circle_items (server_id, account_id, thread_id, kind, display_name, company, stage, pinned_note, next_followup_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'Company', 'Stage', 'Pinned', ?6, 1, ?7)",
                params![server, account, thread, kind, name, due, updated],
            )?;
        }
        // Files: five newest non-recalled for acc-1, plus recalled that would outrank them.
        for i in 0..8 {
            conn.execute(
                "INSERT INTO files_items (id, server_id, account_id, thread_id, message_id, file_name, file_ext, category, message_at, sender_name, is_recalled, created_at, updated_at)
                 VALUES (?1, 'srv-1', ?2, 'thread-a', ?3, ?4, 'pdf', 'pdf', ?5, 'Alice', ?6, ?5, ?5)",
                params![format!("f-{i}"), if i == 7 { "acc-2" } else { "acc-1" }, format!("mf-{i}"), format!("File {i}.pdf"), 100 + i, if i == 2 || i == 6 { 1 } else { 0 }],
            )?;
        }
        // Links: read, unread, starred unread, recalled unread, other account.
        for (i, read, recalled, account) in [(0, 0, 0, "acc-1"), (1, 1, 0, "acc-1"), (2, 0, 1, "acc-1"), (3, 0, 0, "acc-2"), (4, 0, 0, "acc-1"), (5, 0, 0, "acc-1"), (6, 0, 0, "acc-1"), (7, 0, 0, "acc-1")] {
            conn.execute(
                "INSERT INTO links_items (id, server_id, account_id, thread_id, message_id, url, normalized_url, domain, source_kind, title, description, sender_name, message_at, is_read, is_starred, ai_summary, is_recalled, created_at, updated_at)
                 VALUES (?1, 'srv-1', ?2, 'thread-a', ?3, ?4, ?4, 'example.com', 'web_link', ?5, 'Desc', 'Alice', ?6, ?7, ?8, 'AI summary', ?9, ?6, ?6)",
                params![format!("l-{i}"), account, format!("ml-{i}"), format!("https://example.com/{i}"), format!("Link {i}"), 200 + i, read, if i == 0 || i == 4 { 1 } else { 0 }, recalled],
            )?;
        }
        // Reports: today + yesterday for all chats, plus a chat-specific decoy.
        conn.execute_batch(
            "INSERT INTO report_documents (server_id, account_id, thread_id, thread_name, kind, day, content, generation, created_at, updated_at)
             VALUES ('srv-1', 'acc-1', '', '', 'all', '2026-12-26', 'Today all chats', 2, 500, 500),
                    ('srv-1', 'acc-1', '', '', 'all', '2026-12-25', 'Yesterday all chats', 1, 490, 490),
                    ('srv-1', 'acc-1', 'thread-a', 'Alice', 'direct', '2026-12-26', 'Chat-only decoy', 1, 510, 510);",
        )?;
        Ok(())
    })
    .await
    .unwrap();

    for module in [
        Box::new(TodoApp) as Box<dyn AppModule>,
        Box::new(FilesApp),
        Box::new(LinksApp),
        Box::new(NotesApp),
    ] {
        db.apply_migrations(module.id(), module.migrations())
            .unwrap();
    }

    let uri = "/v1/apps/assistant/today-summary?serverId=srv-1&accountId=acc-1&today=2026-12-26&yesterday=2026-12-25&tzOffsetMinutes=-480";
    let app = build_router_with_modules(
        vec![Box::new(crate::apps::assistant::AssistantApp::default())],
        db.clone(),
        PathBuf::from("/tmp/workplace-summary-test"),
        None,
        None,
    )
    .unwrap();
    let (status, body) = send(&app, Method::GET, uri).await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["serverId"], "srv-1");
    assert_eq!(body["accountId"], "acc-1");
    assert_eq!(body["overdueCount"], 2);

    let todos = body["dueTodos"].as_array().unwrap();
    assert_eq!(todos.len(), 7);
    assert_eq!(todos[0]["id"], "t-1");
    assert_eq!(todos[0]["dueAt"], SHANGHAI_TODAY_START - 2 * HOUR_MS);
    assert_eq!(todos[0]["completed"], false);
    assert_eq!(todos[0]["sourceMessageId"], "m-1");
    assert_eq!(todos[1]["id"], "t-2");
    assert_eq!(todos[2]["id"], "t-3", "high priority wins same due_at");
    assert_eq!(todos[3]["id"], "t-4");
    assert_eq!(todos[4]["id"], "t-7", "undated high newest first");
    assert_eq!(todos[5]["id"], "t-8");
    assert_eq!(todos[6]["id"], "t-9");
    assert!(
        !todos.iter().any(|t| t["id"] == "t-10"),
        "undated high fill capped at 3"
    );
    let todo_ids: Vec<&str> = todos.iter().filter_map(|t| t["id"].as_str()).collect();
    assert!(
        !todo_ids.contains(&"t-5"),
        "due exactly at today's end must not show"
    );
    assert!(!todo_ids.contains(&"t-6"), "completed todos must not show");
    assert!(
        !todo_ids.contains(&"t-11"),
        "normal undated backlog omitted"
    );
    assert!(!todo_ids.contains(&"t-12") && !todo_ids.contains(&"t-13"));

    assert_eq!(body["workCircleCount"], 4);
    let followups = body["dueFollowups"].as_array().unwrap();
    assert_eq!(followups.len(), 2);
    assert_eq!(followups[0]["threadId"], "c-overdue");
    assert_eq!(followups[1]["threadId"], "c-today");
    assert_eq!(followups[1]["displayName"], "Bob");
    assert_eq!(followups[1]["company"], "Company");
    assert_eq!(followups[1]["stage"], "Stage");
    assert_eq!(followups[1]["pinnedNote"], "Pinned");

    let files = body["recentFiles"].as_array().unwrap();
    assert_eq!(files.len(), 5);
    let file_ids: Vec<&str> = files.iter().filter_map(|f| f["id"].as_str()).collect();
    assert_eq!(file_ids, vec!["f-5", "f-4", "f-3", "f-1", "f-0"]);
    let links = body["unreadLinks"].as_array().unwrap();
    assert_eq!(links.len(), 5);
    let link_ids: Vec<&str> = links.iter().filter_map(|l| l["id"].as_str()).collect();
    assert_eq!(link_ids, vec!["l-7", "l-6", "l-5", "l-4", "l-0"]);
    assert_eq!(links[3]["isStarred"], true);
    assert_eq!(links[0]["aiSummary"], "AI summary");
    assert_eq!(body["todayReport"]["content"], "Today all chats");
    assert_eq!(body["todayReport"]["generation"], 2);
    assert_eq!(body["yesterdayReport"]["content"], "Yesterday all chats");
    assert_eq!(body["todayReport"]["threadId"], "");

    // Catch-up: omitting today's report still returns yesterday's all-chats report and null today.
    db.run(|conn| {
            conn.execute(
                "DELETE FROM report_documents WHERE server_id='srv-1' AND account_id='acc-1' AND thread_id='' AND day='2026-12-26'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, body) = send(&app, Method::GET, uri).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["todayReport"].is_null());
    assert_eq!(body["yesterdayReport"]["content"], "Yesterday all chats");
}

#[tokio::test]
async fn summary_validation_and_missing_tables_are_safe() {
    let db = DbPool::open_in_memory().unwrap();
    let app = build_router_with_modules(
        vec![Box::new(crate::apps::assistant::AssistantApp::default())],
        db.clone(),
        PathBuf::from("/tmp/workplace-summary-empty"),
        None,
        None,
    )
    .unwrap();

    for uri in [
        "/v1/apps/assistant/today-summary?today=2026-12-26&yesterday=2026-12-25",
        "/v1/apps/assistant/today-summary?accountId=%20%20&today=2026-12-26&yesterday=2026-12-25",
        "/v1/apps/assistant/today-summary?accountId=acc-1&today=2026-2-26&yesterday=2026-12-25",
        "/v1/apps/assistant/today-summary?accountId=acc-1&today=2026-02-30&yesterday=2026-12-25",
        "/v1/apps/assistant/today-summary?accountId=acc-1&today=2026-12-26&yesterday=nope",
        "/v1/apps/assistant/today-summary?accountId=acc-1&today=2026-12-26&yesterday=2026-12-25&tzOffsetMinutes=abc",
    ] {
        let (status, body) = send(&app, Method::GET, uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "uri={uri}, body={body}");
        assert_eq!(body["error"]["code"], "bad_request");
    }

    // Timezone offsets are clamped to ±840 minutes.
    for offset in ["-9999", "9999"] {
        let uri = format!("/v1/apps/assistant/today-summary?accountId=acc-1&today=2026-12-26&yesterday=2026-12-25&tzOffsetMinutes={offset}");
        let (status, body) = send(&app, Method::GET, &uri).await;
        assert_eq!(status, StatusCode::OK, "body: {body}");
    }

    // Assistant-only router: all sibling tables are absent and still returns empty defaults.
    let (status, body) = send(
        &app,
        Method::GET,
        "/v1/apps/assistant/today-summary?serverId=srv-1&accountId=acc-1&today=2026-12-26&yesterday=2026-12-25&tzOffsetMinutes=-480",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["serverId"], "srv-1");
    assert_eq!(body["accountId"], "acc-1");
    assert_eq!(body["dueTodos"], json!([]));
    assert_eq!(body["dueFollowups"], json!([]));
    assert_eq!(body["recentFiles"], json!([]));
    assert_eq!(body["unreadLinks"], json!([]));
    assert_eq!(body["overdueCount"], 0);
    assert_eq!(body["workCircleCount"], 0);
    assert!(body["todayReport"].is_null());
    assert!(body["yesterdayReport"].is_null());

    // Prompt builder on the same minimal schema returns no block.
    let prompt = db
        .run(|conn| prompt::build(conn, "srv-1", "acc-1", "anything"))
        .await
        .unwrap();
    assert!(prompt.is_none());
}

// Serialization smoke test for the camelCase contract used by client-ui.
#[test]
fn summary_todo_serializes_optional_fields_absent() {
    let todo = SummaryTodo {
        id: "t".into(),
        server_id: "s".into(),
        account_id: "a".into(),
        thread_id: "th".into(),
        text: "Text".into(),
        completed: false,
        source_message_id: None,
        source_sender_name: None,
        due_at: None,
        priority: "high".into(),
        updated_at: 1,
    };
    let value = serde_json::to_value(todo).unwrap();
    assert!(value.get("sourceMessageId").is_none());
    assert!(value.get("dueAt").is_none());
    assert_eq!(value["updatedAt"], 1);
}
