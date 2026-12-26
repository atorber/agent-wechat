use super::{
    normalize::{classify_domain, normalize_url, SourceKind},
    LinksApp,
};
use crate::{
    apps::test_support::send,
    build_router_with_runtime,
    core::{
        crypto::MasterCipher,
        db::DbPool,
        llm::{
            BoxFuture, CompletionRequest, CompletionResponse, LlmPurpose, LlmService,
            LlmStreamChunk, StubLlmService, UnconfiguredLlmService,
        },
    },
    ServiceRuntimeOptions,
};
use axum::http::{Method, StatusCode};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

fn build_links_router(llm: Arc<dyn LlmService>) -> axum::Router {
    let db = DbPool::open_in_memory().unwrap();
    let dir = tempfile::tempdir().unwrap();
    build_router_with_runtime(
        vec![Box::new(LinksApp)],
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

#[test]
fn normalize_strips_tracking_params_and_canonicalizes_wechat_articles() {
    let web = normalize_url(
        "https://Example.COM:443/blog/post?utm_source=wechat&id=42&spm=a1.b2&chksm=abc&scene=126&subscene=0&clicktime=1700&ref=nav#top",
    );
    assert_eq!(
        web.normalized_url,
        "https://example.com/blog/post?id=42&ref=nav"
    );
    assert_eq!(web.domain, "example.com");
    assert_eq!(web.source_kind, SourceKind::WebLink);

    let mp_a = normalize_url(
        "https://mp.weixin.qq.com/s?sn=abc123&chksm=deadbeef&mid=265001&__biz=MzA5&idx=1&scene=21&subscene=10000#wechat_redirect",
    );
    let mp_b = normalize_url(
        "https://MP.WEIXIN.QQ.COM/s?__biz=MzA5&mid=265001&idx=1&sn=abc123&clicktime=999#rd",
    );
    assert_eq!(
        mp_a.normalized_url,
        "https://mp.weixin.qq.com/s?__biz=MzA5&idx=1&mid=265001&sn=abc123"
    );
    assert_eq!(mp_a.normalized_url, mp_b.normalized_url);
    assert_eq!(mp_a.domain, "mp.weixin.qq.com");
    assert_eq!(mp_a.source_kind, SourceKind::WechatArticle);

    let mp_short = normalize_url("https://mp.weixin.qq.com/s/ShortId_123?chksm=zzz&scene=126#rd");
    assert_eq!(
        mp_short.normalized_url,
        "https://mp.weixin.qq.com/s/ShortId_123"
    );
    assert_eq!(mp_short.source_kind, SourceKind::WechatArticle);

    let mp_short_clean = normalize_url("https://mp.weixin.qq.com/s/ShortId_123");
    assert_eq!(mp_short_clean.normalized_url, mp_short.normalized_url);

    let root_a = normalize_url("http://EXAMPLE.org:80/");
    let root_b = normalize_url("http://example.org");
    assert_eq!(root_a.normalized_url, "http://example.org");
    assert_eq!(root_a.normalized_url, root_b.normalized_url);

    let spa = normalize_url("https://app.example.com/#/doc/42");
    assert_eq!(spa.normalized_url, "https://app.example.com/#/doc/42");
}

#[test]
fn normalize_handles_malformed_urls_safely() {
    for raw in [
        "",
        "   ",
        "not a url",
        "https://",
        "https://:8080/bad",
        "https://bad host/path",
        "https://example.com:notaport/x",
        "javascript:alert(1)",
        "https://[::1/unclosed",
    ] {
        let out = normalize_url(raw);
        assert_eq!(out.source_kind, SourceKind::WebLink);
        assert!(out.domain.is_empty());
    }
}

#[test]
fn classify_domain_handles_exact_subdomain_and_spoofed_hosts() {
    assert_eq!(
        classify_domain("mp.weixin.qq.com"),
        SourceKind::WechatArticle
    );
    assert_eq!(
        classify_domain("MP.WEIXIN.QQ.COM"),
        SourceKind::WechatArticle
    );

    for doc_host in [
        "feishu.cn",
        "bytedance.feishu.cn",
        "a.b.larkoffice.com",
        "docs.qq.com",
        "team.docs.qq.com",
        "kdocs.cn",
        "www.kdocs.cn",
        "shimo.im",
        "yuque.com",
        "www.yuque.com",
        "notion.so",
        "workspace.notion.so",
        "docs.google.com",
        "alidocs.dingtalk.com",
    ] {
        assert_eq!(
            classify_domain(doc_host),
            SourceKind::OnlineDoc,
            "expected online_doc for {doc_host}"
        );
    }

    for spoofed in [
        "evil-feishu.cn",
        "feishu.cn.evil.com",
        "larkoffice.com.attacker.io",
        "notdocs.google.com",
        "docs.google.com.evil.com",
        "fake-mp.weixin.qq.com",
        "mp.weixin.qq.com.evil.com",
        "github.com",
    ] {
        assert_eq!(
            classify_domain(spoofed),
            SourceKind::WebLink,
            "expected web_link for {spoofed}"
        );
    }
}

#[tokio::test]
async fn ingest_upsert_preserves_user_state_and_deduplicates_tracking_urls() {
    let app = build_links_router(Arc::new(StubLlmService::new(
        "Persisted summary",
        "stub",
        "stub-1",
    )));

    let (status, ingested) = send(
        &app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "links": [{
                "threadId": "group-1@chatroom",
                "messageId": "msg-1",
                "url": "https://mp.weixin.qq.com/s?sn=xyz&mid=10&__biz=MzA=&idx=1&chksm=111&scene=21#rd",
                "title": "Deep Dive into Rust",
                "description": "Original desc",
                "accountName": "Rust Weekly",
                "senderId": "wxid_alice",
                "senderName": "Alice",
                "messageAt": 1700000100000i64
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ingested["upsertedLinks"], 1);

    let (status, listed) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let id = items[0]["id"].as_str().unwrap().to_string();
    assert_eq!(items[0]["sourceKind"], "wechat_article");
    assert_eq!(
        items[0]["normalizedUrl"],
        "https://mp.weixin.qq.com/s?__biz=MzA=&idx=1&mid=10&sn=xyz"
    );

    // Mutate user-owned fields via PATCH and summarize.
    let (status, patched) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/links/items/{id}"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "isRead": true,
            "isStarred": true,
            "tags": ["rust", "reading"],
            "title": "Custom Edited Title"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(patched["item"]["isRead"], true);
    assert_eq!(patched["item"]["isStarred"], true);
    assert_eq!(patched["item"]["tags"], json!(["rust", "reading"]));

    let (status, summarized) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/links/items/{id}/summarize"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "contentMarkdown": "# Rust\nOwnership and borrowing."
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summarized["item"]["aiSummary"], "Persisted summary");

    // Re-ingest same message with reordered params & extra tracking params.
    let (status, reingested) = send(
        &app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "links": [{
                "threadId": "group-1@chatroom",
                "messageId": "msg-1",
                "url": "https://MP.WEIXIN.QQ.COM/s?__biz=MzA=&idx=1&mid=10&sn=xyz&clicktime=9999#wechat_redirect",
                "title": "Raw Title Again",
                "description": "Updated desc",
                "messageAt": 1700000100000i64
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reingested["upsertedLinks"], 1);

    let (status, after) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let rows = after["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], id);
    assert_eq!(rows[0]["isRead"], true);
    assert_eq!(rows[0]["isStarred"], true);
    assert_eq!(rows[0]["tags"], json!(["rust", "reading"]));
    assert_eq!(rows[0]["aiSummary"], "Persisted summary");
    assert_eq!(rows[0]["title"], "Custom Edited Title");
}

#[tokio::test]
async fn recall_propagation_marks_and_hides_recalled_links() {
    let app = build_links_router(Arc::new(UnconfiguredLlmService));

    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "links": [
                {
                    "threadId": "t-1",
                    "messageId": "m-1",
                    "url": "https://example.com/a",
                    "title": "Link A",
                    "messageAt": 1000
                },
                {
                    "threadId": "t-1",
                    "messageId": "m-2",
                    "url": "https://example.com/b",
                    "title": "Link B",
                    "messageAt": 2000
                }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, recall_resp) = send(
        &app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "recalledMessageIds": [{ "threadId": "t-1", "messageId": "m-1" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(recall_resp["markedRecalled"], 1);

    // Default listing hides recalled rows.
    let (status, active) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let items = active["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["messageId"], "m-2");

    // Re-ingesting the recalled message does not clear `isRecalled`.
    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "links": [{
                "threadId": "t-1",
                "messageId": "m-1",
                "url": "https://example.com/a",
                "title": "Link A",
                "messageAt": 1000
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, with_recalled) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&includeRecalled=true",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let all = with_recalled["items"].as_array().unwrap();
    assert_eq!(all.len(), 2);
    let recalled_row = all.iter().find(|r| r["messageId"] == "m-1").unwrap();
    assert_eq!(recalled_row["isRecalled"], true);
}

#[tokio::test]
async fn filters_and_keyset_pagination_work_accurately() {
    let app = build_links_router(Arc::new(UnconfiguredLlmService));

    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "links": [
                {
                    "threadId": "t-1",
                    "messageId": "m-1",
                    "url": "https://mp.weixin.qq.com/s/art1",
                    "title": "WeChat Article One",
                    "accountName": "Tech Daily",
                    "messageAt": 1000
                },
                {
                    "threadId": "t-1",
                    "messageId": "m-2",
                    "url": "https://team.feishu.cn/docx/abc",
                    "title": "Q4 Roadmap Doc",
                    "messageAt": 2000
                },
                {
                    "threadId": "t-2",
                    "messageId": "m-3",
                    "url": "https://github.com/org/repo?utm_source=share",
                    "title": "Open Source Repo",
                    "messageAt": 2000
                },
                {
                    "threadId": "t-2",
                    "messageId": "m-4",
                    "url": "https://docs.google.com/document/d/123",
                    "title": "Design Spec",
                    "messageAt": 3000
                }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Fetch all to grab IDs for PATCHing tags/read/star.
    let (_, all) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    let rows = all["items"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let doc_id = rows.iter().find(|r| r["messageId"] == "m-2").unwrap()["id"]
        .as_str()
        .unwrap();
    let repo_id = rows.iter().find(|r| r["messageId"] == "m-3").unwrap()["id"]
        .as_str()
        .unwrap();

    // Mark m-2 as read + starred + tag "ai"; mark m-3 with tag "email" (to verify exact tag match).
    let (status, _) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/links/items/{doc_id}"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "isRead": true,
            "isStarred": true,
            "tags": ["ai", "roadmap"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = send(
        &app,
        Method::PATCH,
        &format!("/v1/apps/links/items/{repo_id}"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "tags": ["email"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Filter by sourceKind=online_doc.
    let (_, docs) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&sourceKind=online_doc",
        None,
    )
    .await;
    assert_eq!(docs["items"].as_array().unwrap().len(), 2);

    // Filter by unreadOnly=true (m-2 is read, so 3 remain).
    let (_, unread) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&unreadOnly=true",
        None,
    )
    .await;
    assert_eq!(unread["items"].as_array().unwrap().len(), 3);

    // Filter by starred=true.
    let (_, starred) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&starred=true",
        None,
    )
    .await;
    assert_eq!(starred["items"].as_array().unwrap().len(), 1);
    assert_eq!(starred["items"][0]["id"], doc_id);

    // Filter by tag=ai must match only "ai" and NOT "email".
    let (_, tagged) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&tag=ai",
        None,
    )
    .await;
    assert_eq!(tagged["items"].as_array().unwrap().len(), 1);
    assert_eq!(tagged["items"][0]["id"], doc_id);

    // Filter by q=Tech Daily (accountName) and threadId=t-1.
    let (_, searched) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&threadId=t-1&q=Tech",
        None,
    )
    .await;
    assert_eq!(searched["items"].as_array().unwrap().len(), 1);
    assert_eq!(searched["items"][0]["messageId"], "m-1");

    // Keyset pagination with limit=2 across equal messageAt ties (2000).
    let (_, page1) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&limit=2",
        None,
    )
    .await;
    let p1_items = page1["items"].as_array().unwrap();
    assert_eq!(p1_items.len(), 2);
    let cursor1 = page1["nextCursor"].as_str().unwrap();

    let (_, page2) = send(
        &app,
        Method::GET,
        &format!("/v1/apps/links/items?serverId=srv-1&accountId=acc-1&limit=2&cursor={cursor1}"),
        None,
    )
    .await;
    let p2_items = page2["items"].as_array().unwrap();
    assert_eq!(p2_items.len(), 2);
    assert!(page2.get("nextCursor").is_none());

    let mut seen_ids: Vec<&str> = p1_items
        .iter()
        .chain(p2_items.iter())
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    seen_ids.sort();
    seen_ids.dedup();
    assert_eq!(seen_ids.len(), 4);

    // Invalid filter params return 400.
    let (status, _) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&sourceKind=bogus",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&cursor=malformed",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1&limit=0",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn summarize_uses_link_summary_purpose_and_handles_unconfigured_llm() {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let llm = Arc::new(RecordingLlmService {
        inner: StubLlmService::new("- Key point one\n- Key point two", "stub", "model-x"),
        requests: recorded.clone(),
    });
    let app = build_links_router(llm);

    let (status, _) = send(
        &app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "links": [{
                "threadId": "t-1",
                "messageId": "m-1",
                "url": "https://mp.weixin.qq.com/s/article-99",
                "title": "Architecture Notes",
                "description": "How the system scales",
                "accountName": "Eng Blog",
                "messageAt": 5000
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, list) = send(
        &app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    let id = list["items"][0]["id"].as_str().unwrap().to_string();

    let (status, resp) = send(
        &app,
        Method::POST,
        &format!("/v1/apps/links/items/{id}/summarize"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "contentMarkdown": "## Heading\nDetailed body text from hub."
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        resp["item"]["aiSummary"],
        "- Key point one\n- Key point two"
    );

    {
        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].purpose, LlmPurpose::LinkSummary);
        assert!(reqs[0].messages[1]
            .content
            .contains("Detailed body text from hub."));
    }

    // Unconfigured LLM returns 503 unavailable without mutating the item.
    let unconfigured_app = build_links_router(Arc::new(UnconfiguredLlmService));
    let (status, _) = send(
        &unconfigured_app,
        Method::POST,
        "/v1/apps/indexer/ingest",
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1",
            "links": [{
                "threadId": "t-1",
                "messageId": "m-1",
                "url": "https://example.com/doc",
                "title": "Doc",
                "messageAt": 5000
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, list) = send(
        &unconfigured_app,
        Method::GET,
        "/v1/apps/links/items?serverId=srv-1&accountId=acc-1",
        None,
    )
    .await;
    let missing_llm_id = list["items"][0]["id"].as_str().unwrap();

    let (status, err) = send(
        &unconfigured_app,
        Method::POST,
        &format!("/v1/apps/links/items/{missing_llm_id}/summarize"),
        Some(json!({
            "serverId": "srv-1",
            "accountId": "acc-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(err["error"]["code"], "unavailable");
}
