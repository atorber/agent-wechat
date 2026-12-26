import assert from "node:assert/strict";
import test from "node:test";
import { WECHAT_APP_SUBTYPE, WECHAT_MESSAGE_TYPE } from "@agent-wechat/shared";
import { extractLinksFromMessage, isIndexableTextUrl, trimUrlTrailingPunctuation } from "../src/apps/links/extract-links.ts";
import {
  backfillAccountLinks,
  backfillThreadLinks,
  isLinksCursorKey,
  LINKS_CURSOR_PREFIX,
  linksCursorKey,
  LinksLiveIndexer,
  stripLinksCursorPrefix,
} from "../src/apps/links/links-indexer.ts";
import { createLinksStore } from "../src/apps/links/links-store.ts";

function makeMessage(overrides = {}) {
  return {
    id: "msg-1",
    accountId: "acc-1",
    threadId: "group-1@chatroom",
    serverId: "1001",
    senderId: "wxid_alice",
    type: WECHAT_MESSAGE_TYPE.TEXT,
    direction: "incoming",
    createdAt: "2026-12-26T04:00:00Z",
    body: "",
    ...overrides,
  };
}

test("extractLinksFromMessage extracts link cards and preserves metadata", () => {
  const msg = makeMessage({
    type: WECHAT_MESSAGE_TYPE.APP,
    appMessageType: WECHAT_APP_SUBTYPE.LINK,
    link: {
      title: "WeChat Architecture Deep Dive",
      description: "How syncing works",
      url: "https://mp.weixin.qq.com/s?__biz=MzA=&mid=10&idx=1&sn=abc",
      sourceName: "Systems Weekly",
    },
  });

  const extracted = extractLinksFromMessage(msg, { senderName: "Alice" });
  assert.equal(extracted.length, 1);
  assert.equal(extracted[0].url, "https://mp.weixin.qq.com/s?__biz=MzA=&mid=10&idx=1&sn=abc");
  assert.equal(extracted[0].title, "WeChat Architecture Deep Dive");
  assert.equal(extracted[0].description, "How syncing works");
  assert.equal(extracted[0].accountName, "Systems Weekly");
  assert.equal(extracted[0].senderName, "Alice");
  assert.equal(extracted[0].messageAt, Date.parse("2026-12-26T04:00:00Z"));
  assert.equal(extracted[0].isRecalled, false);
});

test("extractLinksFromMessage strips CJK/ASCII punctuation and filters noisy text URLs", () => {
  const longUrl = `https://example.com/${"a".repeat(2050)}`;
  const msg = makeMessage({
    body: [
      "看看这篇文章（https://example.com/wiki/Rust_(lang)），顺便看 https://team.feishu.cn/docx/xyz。",
      "忽略图片 https://cdn.example.com/photo.png 和 https://cdn.example.com/pic.WEBP",
      "保留带文档参数的图片链接 https://docs.example.com/preview.png?doc=123",
      "忽略本地 http://localhost:3000/test 和 http://127.0.0.1:8080/api",
      `忽略超长链接 ${longUrl}`,
      "重复链接 https://team.feishu.cn/docx/xyz!",
    ].join("\n"),
  });

  const extracted = extractLinksFromMessage(msg);
  assert.deepEqual(
    extracted.map((item) => item.url),
    ["https://example.com/wiki/Rust_(lang)", "https://team.feishu.cn/docx/xyz", "https://docs.example.com/preview.png?doc=123"],
  );
  assert.equal(trimUrlTrailingPunctuation("https://example.com/a，。！？）"), "https://example.com/a");
  assert.equal(isIndexableTextUrl("http://localhost:5173/app"), false);
  assert.equal(isIndexableTextUrl("http://127.0.0.1/status"), false);
  assert.equal(isIndexableTextUrl("https://cdn.example.com/banner.jpg"), false);
  assert.equal(isIndexableTextUrl(longUrl), false);
});

test("extractLinksFromMessage ignores recalled and non-link messages", () => {
  const recalled = makeMessage({
    body: "https://example.com/recalled",
    recall: { observedAt: "2026-12-26T04:01:00Z" },
  });
  assert.deepEqual(extractLinksFromMessage(recalled), []);

  const imageMsg = makeMessage({
    type: WECHAT_MESSAGE_TYPE.IMAGE,
    body: "https://example.com/not-text",
  });
  assert.deepEqual(extractLinksFromMessage(imageMsg), []);
});

test("links cursor namespace isolates links:<threadId> from files:<threadId>", async () => {
  assert.equal(LINKS_CURSOR_PREFIX, "links:");
  assert.equal(linksCursorKey("group-1@chatroom"), "links:group-1@chatroom");
  assert.equal(isLinksCursorKey("links:group-1@chatroom"), true);
  assert.equal(isLinksCursorKey("files:group-1@chatroom"), false);
  assert.equal(stripLinksCursorPrefix("links:group-1@chatroom"), "group-1@chatroom");

  const calls = [];
  const fakeApps = {
    async request(method, path, body) {
      calls.push({ method, path, body });
      if (method === "GET" && path.startsWith("/v1/apps/indexer/cursors")) {
        return {
          cursors: [
            {
              serverId: "srv-1",
              accountId: "acc-1",
              threadId: "files:thread-1",
              backfillComplete: true,
              updatedAt: 100,
            },
          ],
        };
      }
      if (method === "POST" && path === "/v1/apps/indexer/ingest") {
        return { upsertedFiles: 0, upsertedLinks: body.links.length, markedRecalled: 0 };
      }
      if (method === "PUT" && path === "/v1/apps/indexer/cursors") {
        return { cursor: { ...body, updatedAt: 200 } };
      }
      throw new Error(`Unexpected call: ${method} ${path}`);
    },
  };

  const fakeHub = {
    async threads() {
      return {
        items: [{ id: "thread-1", kind: "direct", displayName: "Bob" }],
        nextCursor: null,
      };
    },
    async messages() {
      return {
        items: [makeMessage({ id: "m-1", threadId: "thread-1", body: "Check https://example.com/guide" })],
        nextCursor: null,
      };
    },
  };

  // Even though `files:thread-1` has backfillComplete=true, links backfill MUST still run
  // and write under `links:thread-1`.
  const progress = await backfillThreadLinks({
    appsClient: fakeApps,
    hubClient: fakeHub,
    serverId: "srv-1",
    accountId: "acc-1",
    threadId: "thread-1",
  });
  assert.equal(progress.indexedLinks, 1);
  assert.equal(progress.error, null);

  const putCall = calls.find((call) => call.method === "PUT" && call.path === "/v1/apps/indexer/cursors");
  assert.ok(putCall);
  assert.equal(putCall.body.threadId, "links:thread-1");
  assert.equal(putCall.body.backfillComplete, true);

  // Account backfill also respects existing `links:<threadId>` completion watermark.
  let messagesFetched = 0;
  const completedApps = {
    async request(method, path) {
      if (method === "GET" && path.startsWith("/v1/apps/indexer/cursors")) {
        return {
          cursors: [
            {
              serverId: "srv-1",
              accountId: "acc-1",
              threadId: "links:thread-1",
              backfillComplete: true,
              updatedAt: 300,
            },
          ],
        };
      }
      throw new Error(`Unexpected call: ${method} ${path}`);
    },
  };
  const countingHub = {
    ...fakeHub,
    async messages() {
      messagesFetched += 1;
      return { items: [], nextCursor: null };
    },
  };
  const acctProgress = await backfillAccountLinks({
    appsClient: completedApps,
    hubClient: countingHub,
    serverId: "srv-1",
    accountId: "acc-1",
  });
  assert.equal(acctProgress.completedThreads, 1);
  assert.equal(messagesFetched, 0);
});

test("LinksLiveIndexer batches live message and recall events with 500ms throttle", async () => {
  const ingests = [];
  let listener = null;
  const indexer = new LinksLiveIndexer({
    appsClient: {
      async request(method, path, body) {
        if (method === "POST" && path === "/v1/apps/indexer/ingest") {
          ingests.push(body);
          return { upsertedFiles: 0, upsertedLinks: body.links.length, markedRecalled: body.recalledMessageIds.length };
        }
        throw new Error(`Unexpected ${method} ${path}`);
      },
    },
    session: {
      client: {
        async message(_accountId, messageId) {
          return makeMessage({ id: messageId, body: `See https://example.com/${messageId}` });
        },
      },
      onEvent(fn) {
        listener = fn;
        return () => {
          listener = null;
        };
      },
    },
    serverId: "srv-1",
    accountId: "acc-1",
    flushIntervalMs: 500,
  });

  indexer.start();
  listener({ kind: "message.committed", data: { threadId: "group-1@chatroom", messageId: "m-live-1", direction: "incoming", origin: "live" } }, "acc-1");
  listener(
    {
      kind: "message.recalled",
      data: { threadId: "group-1@chatroom", messageId: "m-old-1", serverId: "99", observedAt: "2026-12-26T04:00:00Z", origin: "live" },
    },
    "acc-1",
  );
  // Wait for message fetch promise microtask, then flush explicitly.
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(ingests.length, 0);
  await indexer.flushNow();
  assert.equal(ingests.length, 1);
  assert.equal(ingests[0].links.length, 1);
  assert.equal(ingests[0].links[0].url, "https://example.com/m-live-1");
  assert.deepEqual(ingests[0].recalledMessageIds, [{ threadId: "group-1@chatroom", messageId: "m-old-1" }]);
  indexer.stop();
});

test("linksStore handles filtering query params, pagination, and WeChat article summarization", async () => {
  const store = createLinksStore();
  const requests = [];
  const sampleItem = {
    id: "link-1",
    serverId: "srv-1",
    accountId: "acc-1",
    threadId: "t-1",
    messageId: "m-1",
    url: "https://mp.weixin.qq.com/s/art1",
    normalizedUrl: "https://mp.weixin.qq.com/s/art1",
    domain: "mp.weixin.qq.com",
    sourceKind: "wechat_article",
    title: "Article One",
    messageAt: 5000,
    isRead: false,
    isStarred: false,
    tags: ["tech"],
    isRecalled: false,
    createdAt: 5000,
    updatedAt: 5000,
  };

  const fakeClient = {
    async request(method, path, body) {
      requests.push({ method, path, body });
      if (method === "GET" && path.startsWith("/v1/apps/links/items?")) {
        if (path.includes("cursor=5000%3Alink-1")) {
          return { items: [{ ...sampleItem, id: "link-2", title: "Article Two", messageAt: 4000 }] };
        }
        return { items: [sampleItem], nextCursor: "5000:link-1" };
      }
      if (method === "PATCH") {
        return { item: { ...sampleItem, ...body } };
      }
      if (method === "POST" && path.endsWith("/summarize")) {
        return { item: { ...sampleItem, aiSummary: "Concise AI summary" } };
      }
      throw new Error(`Unexpected ${method} ${path}`);
    },
  };

  const query = {
    serverId: "srv-1",
    accountId: "acc-1",
    filter: { sourceKind: "wechat_article", unreadOnly: true, starred: true, tag: "tech", q: "Article" },
  };
  await store.load(fakeClient, query);
  const firstReq = requests[0].path;
  assert.match(firstReq, /sourceKind=wechat_article/);
  assert.match(firstReq, /unreadOnly=true/);
  assert.match(firstReq, /starred=true/);
  assert.match(firstReq, /tag=tech/);
  assert.match(firstReq, /q=Article/);

  let list = store.forQuery(store.snapshot(), query);
  assert.equal(list.items.length, 1);
  assert.equal(list.nextCursor, "5000:link-1");

  await store.load(fakeClient, query, { append: true });
  list = store.forQuery(store.snapshot(), query);
  assert.equal(list.items.length, 2);
  assert.equal(list.nextCursor, null);

  // Summarize fetches article Markdown via hub client before POSTing /summarize.
  const summarized = await store.summarize(fakeClient, sampleItem, {
    async messageArticle() {
      return {
        url: sampleItem.url,
        title: sampleItem.title,
        markdown: "# Full Article\nBody content here.",
      };
    },
  });
  assert.equal(summarized?.aiSummary, "Concise AI summary");
  const summarizeCall = requests.find((r) => r.method === "POST" && r.path.endsWith("/summarize"));
  assert.equal(summarizeCall.body.contentMarkdown, "# Full Article\nBody content here.");
  assert.equal(store.forQuery(store.snapshot(), query).items[0].aiSummary, "Concise AI summary");

  // Fallback when article fetch fails: still calls /summarize without contentMarkdown, and stores error if LLM fails.
  const failingClient = {
    async request() {
      throw new Error("No LLM provider is configured");
    },
  };
  const failed = await store.summarize(failingClient, sampleItem, {
    async messageArticle() {
      throw new Error("Article unavailable");
    },
  });
  assert.equal(failed, null);
  assert.equal(store.snapshot().summaryErrors["link-1"], "No LLM provider is configured");
  assert.equal(store.snapshot().summarizingIds["link-1"], undefined);
});
