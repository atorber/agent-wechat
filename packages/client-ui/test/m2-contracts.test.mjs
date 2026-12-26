import assert from "node:assert/strict";
import test from "node:test";
import { collectReportDigest, reportChats } from "../src/apps/report/report-source.ts";

test("collectReportDigest respects threadIds allowlist and attaches threadId", async () => {
  const since = Date.parse("2026-12-26T00:00:00Z");
  const until = Date.parse("2026-12-27T00:00:00Z");
  const requestedThreads = [];
  const fakeClient = {
    async threads() {
      return {
        items: [
          { id: "work-1", kind: "direct", displayName: "Client A", lastMessage: { createdAt: "2026-12-26T09:00:00Z" } },
          { id: "private-1", kind: "direct", displayName: "Family", lastMessage: { createdAt: "2026-12-26T09:30:00Z" } },
          { id: "proj@chatroom", kind: "group", displayName: "Q4 Project", lastMessage: { createdAt: "2026-12-26T10:00:00Z" } },
        ],
        nextCursor: null,
      };
    },
    async messages(_account, threadId) {
      requestedThreads.push(threadId);
      return {
        items: [
          {
            id: `msg-${threadId}`,
            threadId,
            senderId: threadId === "proj@chatroom" ? "wxid_pm" : threadId,
            direction: "incoming",
            type: 1,
            body: `Hello from ${threadId}`,
            createdAt: "2026-12-26T09:15:00Z",
          },
        ],
        nextCursor: null,
      };
    },
  };

  const digest = await collectReportDigest(fakeClient, "acc-1", since, until, {
    threadIds: new Set(["work-1", "proj@chatroom"]),
    resolveName: (id) => (id === "wxid_pm" ? "PM" : undefined),
  });

  assert.deepEqual(requestedThreads.sort(), ["proj@chatroom", "work-1"]);
  assert.equal(digest.messages.length, 2);

  const chats = reportChats(digest);
  assert.equal(chats.length, 2);
  assert.deepEqual(chats.map((c) => c.threadId).sort(), ["proj@chatroom", "work-1"]);
});

test("reportChats separates distinct threads even when display names match", () => {
  const chats = reportChats({
    messages: [
      { threadId: "t1", chatName: "Acme", chatKind: "direct", senderName: "Acme", isSelf: false, text: "First", at: 1 },
      { threadId: "t2", chatName: "Acme", chatKind: "direct", senderName: "Acme", isSelf: false, text: "Second", at: 2 },
    ],
  });
  assert.equal(chats.length, 2);
  assert.equal(chats[0].threadId, "t1");
  assert.equal(chats[1].threadId, "t2");
});
