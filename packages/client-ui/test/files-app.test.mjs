import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import ts from "typescript";

registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith(".css")) {
      return { format: "module", shortCircuit: true, source: "export {};" };
    }
    if (url.endsWith(".tsx")) {
      const sourceText = readFileSync(fileURLToPath(url), "utf8");
      const transpiled = ts.transpileModule(sourceText, {
        fileName: fileURLToPath(url),
        compilerOptions: {
          jsx: ts.JsxEmit.ReactJSX,
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
        },
      });
      return { format: "module", shortCircuit: true, source: transpiled.outputText };
    }
    return nextLoad(url, context);
  },
});

const idx = await import("../src/apps/files/files-indexer.ts");
const store = await import("../src/apps/files/files-store.ts");

const fileMessage = (overrides = {}) => ({
  id: "msg-1",
  threadId: "general@chatroom",
  serverId: "123456",
  senderId: "wxid_alice",
  type: 49,
  appMessageType: 6,
  direction: "incoming",
  createdAt: "2026-12-20T10:00:00Z",
  body: "[File] report.pdf",
  recall: undefined,
  ...overrides,
});

test("fileRecordFromMessage extracts file fields and rejects non-files", () => {
  const record = idx.fileRecordFromMessage(fileMessage(), "Alice");
  assert.ok(record, "a file message yields a record");
  assert.equal(record.fileName, "report.pdf");
  assert.equal(record.messageId, "msg-1");
  assert.equal(record.threadId, "general@chatroom");
  assert.equal(record.serverMsgId, "123456");
  assert.equal(record.senderId, "wxid_alice");
  assert.equal(record.senderName, "Alice");
  assert.equal(record.direction, "incoming");
  assert.equal(record.messageAt, Date.parse("2026-12-20T10:00:00Z"));

  assert.equal(idx.fileRecordFromMessage(fileMessage({ appMessageType: 5 })), null, "a link card is not a file");
  assert.equal(idx.fileRecordFromMessage(fileMessage({ recall: { replacementText: "Message recalled" } })), null, "a recalled message is not a file");
  assert.equal(idx.fileRecordFromMessage(fileMessage({ body: "" })), null, "a file without a readable name yields nothing");
});

test("recalledRefFromMessage maps recalls to references", () => {
  assert.deepEqual(idx.recalledRefFromMessage(fileMessage({ recall: { replacementText: "Message recalled" } })), {
    threadId: "general@chatroom",
    messageId: "msg-1",
  });
  assert.equal(idx.recalledRefFromMessage(fileMessage()), null);
});

test("fileExt and category helpers classify names", () => {
  assert.equal(idx.fileExt("report.pdf"), "pdf");
  assert.equal(idx.fileExt("notes.docx"), "docx");
  assert.equal(idx.fileExt("no-extension"), "");
  assert.equal(idx.categoryForName("report.pdf"), "pdf");
  assert.equal(idx.categoryForName("notes.docx"), "document");
  assert.equal(idx.categoryForName("Sheet.XLSX"), "spreadsheet");
  assert.equal(idx.categoryForName("deck.key"), "presentation");
  assert.equal(idx.categoryForName("backup.tar.gz"), "archive");
  assert.equal(idx.categoryForName("photo.jpg"), "other");
});

test("cursor namespacing keeps the Links track apart", () => {
  assert.equal(idx.cursorThreadId("general@chatroom"), "files:general@chatroom");
});

test("buildIngestBody formats the idempotent batch payload", () => {
  const files = [{ threadId: "t1", messageId: "m1", fileName: "a.pdf", direction: "incoming", messageAt: 1 }];
  const body = idx.buildIngestBody("srv", "acc", files, [{ threadId: "t1", messageId: "m0" }]);
  assert.equal(body.serverId, "srv");
  assert.equal(body.accountId, "acc");
  assert.deepEqual(body.files, files);
  assert.deepEqual(body.recalledMessageIds, [{ threadId: "t1", messageId: "m0" }]);
  assert.deepEqual(idx.buildIngestBody("srv", "acc", files), { serverId: "srv", accountId: "acc", files, recalledMessageIds: [] });
});

test("fileChangeKind maps message.updated change values", () => {
  assert.equal(idx.fileChangeKind("file_upload_completed"), "file");
  assert.equal(idx.fileChangeKind("file_upload_removed"), "recalled");
  assert.equal(idx.fileChangeKind("payment_status_changed"), null);
  assert.equal(idx.fileChangeKind(undefined), null);
});

const item = (overrides = {}) => ({
  id: "i1",
  threadId: "general@chatroom",
  category: "pdf",
  isStarred: false,
  isArchived: false,
  fileName: "report.pdf",
  messageAt: 2000,
  ...overrides,
});

test("filterFileItems applies category, search, starred and archived filters", () => {
  const items = [
    item({ id: "a", category: "pdf", fileName: "report.pdf", isStarred: true }),
    item({ id: "b", category: "spreadsheet", fileName: "budget.xlsx", threadId: "other@chatroom" }),
    item({ id: "c", category: "pdf", fileName: "notes.pdf", isArchived: true }),
  ];

  assert.deepEqual(
    store.filterFileItems(items, { category: "pdf" }).map((i) => i.id),
    ["a", "c"],
  );
  assert.deepEqual(
    store.filterFileItems(items, { q: "budget" }).map((i) => i.id),
    ["b"],
  );
  assert.deepEqual(
    store.filterFileItems(items, { starred: true }).map((i) => i.id),
    ["a"],
  );
  assert.deepEqual(
    store.filterFileItems(items, { archived: true }).map((i) => i.id),
    ["c"],
  );
  assert.deepEqual(
    store.filterFileItems(items, { threadId: "other@chatroom" }).map((i) => i.id),
    ["b"],
  );
});

test("mergeFileItems deduplicates and orders newest first", () => {
  const existing = [item({ id: "a", messageAt: 1000 }), item({ id: "b", messageAt: 3000 })];
  const incoming = [item({ id: "b", messageAt: 5000, fileName: "b-v2.pdf" }), item({ id: "c", messageAt: 2000 })];
  const merged = store.mergeFileItems(existing, incoming);
  assert.deepEqual(
    merged.map((i) => i.id),
    ["b", "c", "a"],
  );
  assert.equal(merged.find((i) => i.id === "b").fileName, "b-v2.pdf");
});

test("applyStarred toggles one row optimistically", () => {
  const items = [item({ id: "a" }), item({ id: "b" })];
  const next = store.applyStarred(items, "a", true);
  assert.equal(next.find((i) => i.id === "a").isStarred, true);
  assert.equal(next.find((i) => i.id === "b").isStarred, false);
});

test("filesScopeKey and itemsQuery encode scope and filters", () => {
  assert.equal(store.filesScopeKey("srv", "acc", "t1"), "srv:acc:t1");
  assert.equal(store.filesScopeKey("srv", "acc"), "srv:acc");
  const query = store.itemsQuery("srv", "acc", { threadId: "t1", category: "pdf", q: "report" }, 50, "cursor-token");
  assert.match(query, /serverId=srv/);
  assert.match(query, /accountId=acc/);
  assert.match(query, /threadId=t1/);
  assert.match(query, /category=pdf/);
  assert.match(query, /q=report/);
  assert.match(query, /limit=50/);
  assert.match(query, /cursor=cursor-token/);
});
