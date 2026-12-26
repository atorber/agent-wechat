import assert from "node:assert/strict";
import test from "node:test";
import { notesStore } from "../src/apps/notes/notes-store.ts";
import { classifyTodo, todoStore } from "../src/apps/todo/todo-store.ts";

function makeClient(responses = []) {
  const calls = [];
  return {
    calls,
    client: {
      async request(method, path, body) {
        calls.push({ method, path, body });
        const next = responses.length ? responses.shift() : undefined;
        if (next instanceof Error) throw next;
        return next;
      },
    },
  };
}

function note(overrides = {}) {
  return {
    id: "n1",
    serverId: "srv",
    accountId: "acc",
    threadId: "th",
    title: "A note",
    contentMd: "Body",
    tags: [],
    pinned: false,
    createdAt: 1,
    updatedAt: 1,
    ...overrides,
  };
}

test("notesStore.add posts a note with its source message and prepends it", async () => {
  const created = note({ title: "", contentMd: "remember the milk", sourceMessageId: "m42", sourceExcerpt: "remember" });
  const { client, calls } = makeClient([{ item: created }]);
  const scope = { serverId: "srv", accountId: "acc", threadId: "th" };

  const result = await notesStore.add(client, scope, {
    contentMd: "remember the milk",
    sourceMessageId: "m42",
    sourceExcerpt: "remember",
  });

  assert.equal(result.id, "n1");
  assert.equal(calls.length, 1);
  assert.equal(calls[0].method, "POST");
  assert.equal(calls[0].path, "/v1/apps/notes/items");
  assert.deepEqual(calls[0].body, {
    serverId: "srv",
    accountId: "acc",
    threadId: "th",
    contentMd: "remember the milk",
    sourceMessageId: "m42",
    sourceExcerpt: "remember",
  });

  const state = notesStore.snapshot();
  assert.equal(state["srv:acc:th"].items.length, 1);
  assert.equal(state["srv:acc:th"].items[0].sourceMessageId, "m42");
});

test("notesStore.update patches the note and reconciles", async () => {
  const before = note({ id: "n2", pinned: false });
  const after = note({ id: "n2", pinned: true, title: "Pinned" });
  const { client, calls } = makeClient([{ item: after }]);
  const scope = { serverId: "srv", accountId: "acc", threadId: "th2" };

  // Seed the cache for the scope so the optimistic update has something to patch.
  await notesStore.add(client, scope, { title: before.title, contentMd: before.contentMd });

  await notesStore.update(client, scope, "n2", { pinned: true });

  assert.equal(calls[calls.length - 1].method, "PATCH");
  assert.equal(calls[calls.length - 1].path, "/v1/apps/notes/items/n2");
  assert.equal(calls[calls.length - 1].body.pinned, true);
  assert.equal(notesStore.snapshot()["srv:acc:th2"].items[0].pinned, true);
});

test("notesStore.search encodes account, tag and query parameters", async () => {
  const { client, calls } = makeClient([{ items: [note()] }]);
  const items = await notesStore.search(client, { serverId: "srv", accountId: "acc", q: "hello world", tag: "work" });

  assert.equal(items.length, 1);
  const url = new URL(calls[0].path, "http://localhost");
  assert.equal(url.pathname, "/v1/apps/notes/items");
  assert.equal(url.searchParams.get("serverId"), "srv");
  assert.equal(url.searchParams.get("accountId"), "acc");
  assert.equal(url.searchParams.get("q"), "hello world");
  assert.equal(url.searchParams.get("tag"), "work");
});

test("notesStore.remove deletes a note from the thread cache", async () => {
  const item = note({ id: "n3" });
  const { client, calls } = makeClient([{ item }, undefined]);
  const scope = { serverId: "srv", accountId: "acc", threadId: "th3" };

  await notesStore.add(client, scope, { title: item.title });
  await notesStore.remove(client, scope, "n3");

  const del = calls.find((call) => call.method === "DELETE");
  assert.ok(del);
  assert.equal(del.path, "/v1/apps/notes/items/n3?serverId=srv&accountId=acc&threadId=th3");
  assert.equal(notesStore.snapshot()["srv:acc:th3"].items.length, 0);
});

test("classifyTodo buckets by due date relative to now", () => {
  const now = new Date("2026-12-26T12:00:00").getTime();
  const todo = (overrides = {}) => ({
    id: "x",
    serverId: "srv",
    accountId: "acc",
    threadId: "th",
    text: "x",
    completed: false,
    createdAt: 0,
    updatedAt: 0,
    priority: "normal",
    ...overrides,
  });

  assert.equal(classifyTodo(todo({ dueAt: new Date("2026-12-26T23:00:00").getTime() }), now), "today");
  assert.equal(classifyTodo(todo({ dueAt: new Date("2026-12-27T09:00:00").getTime() }), now), "upcoming");
  assert.equal(classifyTodo(todo({ dueAt: new Date("2026-12-25T09:00:00").getTime() }), now), "overdue");
  assert.equal(classifyTodo(todo(), now), "pending");
  assert.equal(classifyTodo(todo({ completed: true }), now), "completed");
});

test("todoStore.add sends priority and reminder dates", async () => {
  const item = {
    id: "t1",
    serverId: "srv",
    accountId: "acc",
    threadId: "th",
    text: "Ship it",
    completed: false,
    createdAt: 0,
    updatedAt: 0,
    priority: "high",
    dueAt: 1000,
    remindAt: 900,
  };
  const { client, calls } = makeClient([{ item, alreadyExists: false }]);
  const scope = { serverId: "srv", accountId: "acc", threadId: "th" };

  await todoStore.add(client, scope, "Ship it", { priority: "high", dueAt: 1000, remindAt: 900 });

  assert.equal(calls[0].body.priority, "high");
  assert.equal(calls[0].body.dueAt, 1000);
  assert.equal(calls[0].body.remindAt, 900);
});

test("todoStore.update clears the due date with an explicit null", async () => {
  const item = {
    id: "t2",
    serverId: "srv",
    accountId: "acc",
    threadId: "th",
    text: "Clear me",
    completed: false,
    createdAt: 0,
    updatedAt: 0,
    priority: "normal",
    dueAt: 1000,
  };
  const cleared = { ...item, dueAt: undefined };
  const { client, calls } = makeClient([{ item: cleared }]);
  const scope = { serverId: "srv", accountId: "acc", threadId: "th" };

  await todoStore.update(client, scope, "t2", { dueAt: null });

  assert.equal(calls[0].method, "PATCH");
  assert.equal(calls[0].path, "/v1/apps/todo/items/t2");
  assert.equal(calls[0].body.dueAt, null);
  assert.deepEqual(calls[0].body, { serverId: "srv", accountId: "acc", threadId: "th", dueAt: null });
});
