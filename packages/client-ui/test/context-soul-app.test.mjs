import assert from "node:assert/strict";
import test from "node:test";
import { contextStore, stageLabel, WORK_CIRCLE_STAGES } from "../src/apps/context/context-store.ts";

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

function scope(overrides = {}) {
  return { serverId: "srv", accountId: "acc", threadId: "wxid_boss", ...overrides };
}

test("stageLabel maps every known stage and falls back for unknown values", () => {
  assert.deepEqual(WORK_CIRCLE_STAGES, ["contacting", "quoting", "contracting", "delivering", "followup"]);
  assert.equal(stageLabel("contracting"), "context.stage.contracting");
  assert.equal(stageLabel("delivering"), "context.stage.delivering");
  assert.equal(stageLabel(""), "context.stage.contacting");
  assert.equal(stageLabel("unknown"), "context.stage.contacting");
});

test("contextStore.saveWorkCircle PUTs the chat with camelCase fields", async () => {
  const item = {
    serverId: "srv",
    accountId: "acc",
    threadId: "wxid_boss",
    kind: "direct",
    displayName: "Zhang",
    company: "Acme",
    stage: "contracting",
    pinnedNote: "Bottom line first",
    createdAt: 1,
    updatedAt: 2,
  };
  const { client, calls } = makeClient([{ item }]);

  const result = await contextStore.saveWorkCircle(client, scope(), {
    kind: "direct",
    displayName: "Zhang",
    company: "Acme",
    stage: "contracting",
    pinnedNote: "Bottom line first",
    nextFollowupAt: 1700000000000,
  });

  assert.equal(result.threadId, "wxid_boss");
  assert.equal(calls.length, 1);
  assert.equal(calls[0].method, "PUT");
  assert.equal(calls[0].path, "/v1/apps/context/work-circle/wxid_boss");
  assert.deepEqual(calls[0].body, {
    serverId: "srv",
    accountId: "acc",
    threadId: "wxid_boss",
    kind: "direct",
    displayName: "Zhang",
    company: "Acme",
    stage: "contracting",
    pinnedNote: "Bottom line first",
    nextFollowupAt: 1700000000000,
  });
});

test("contextStore.removeWorkCircle deletes the chat but keeps its Soul state", async () => {
  const { client, calls } = makeClient([undefined]);
  await contextStore.removeWorkCircle(client, scope());

  const del = calls.find((call) => call.method === "DELETE");
  assert.ok(del);
  assert.equal(del.path, "/v1/apps/context/work-circle/wxid_boss?serverId=srv&accountId=acc&threadId=wxid_boss");
});

test("contextStore.saveSoul PUTs the four Soul fields", async () => {
  const profile = {
    serverId: "srv",
    accountId: "acc",
    threadId: "wxid_boss",
    kind: "direct",
    relationship: "Client",
    attitudeAndStyle: "Fast",
    myRole: "PM",
    aiGuidance: "Lead with conclusions",
    updatedAt: 1,
  };
  const { client, calls } = makeClient([{ profile }]);

  await contextStore.saveSoul(client, scope(), {
    kind: "direct",
    relationship: "Client",
    attitudeAndStyle: "Fast",
    myRole: "PM",
    aiGuidance: "Lead with conclusions",
  });

  assert.equal(calls[0].method, "PUT");
  assert.equal(calls[0].path, "/v1/apps/context/soul");
  assert.deepEqual(calls[0].body, {
    serverId: "srv",
    accountId: "acc",
    threadId: "wxid_boss",
    kind: "direct",
    relationship: "Client",
    attitudeAndStyle: "Fast",
    myRole: "PM",
    aiGuidance: "Lead with conclusions",
  });
});

test("contextStore.draftSoul posts the chat transcript and returns the draft without saving", async () => {
  const draft = {
    relationship: "Client decision-maker",
    attitudeAndStyle: "Fast-paced",
    myRole: "Vendor PM",
    aiGuidance: "Lead with conclusions",
    suggestedMembers: [{ memberId: "wxid_boss", displayName: "Zhang", roleTag: "Decision maker", personaNote: "Approves milestones" }],
  };
  const { client, calls } = makeClient([{ draft }]);
  const messages = [{ senderName: "Zhang", isSelf: false, text: "Send the quote." }];

  const result = await contextStore.draftSoul(client, scope({ threadId: "proj@chatroom" }), {
    kind: "group",
    chatName: "Q4 delivery",
    messages,
    currentSoul: { kind: "group", relationship: "", attitudeAndStyle: "", myRole: "", aiGuidance: "" },
  });

  assert.equal(result.suggestedMembers.length, 1);
  assert.equal(calls[0].method, "POST");
  assert.equal(calls[0].path, "/v1/apps/context/soul/draft");
  assert.deepEqual(calls[0].body.messages, messages);
  assert.equal(calls[0].body.threadId, "proj@chatroom");
});

test("contextStore.loadThread reads one overview and caches work circle and soul", async () => {
  const overview = {
    workCircle: {
      serverId: "srv",
      accountId: "acc",
      threadId: "wxid_boss",
      kind: "direct",
      displayName: "Zhang",
      company: "Acme",
      stage: "delivering",
      pinnedNote: "",
      createdAt: 1,
      updatedAt: 2,
    },
    soul: { profile: null, groupMembers: [] },
    groupMembers: [],
    todos: [],
    files: [],
    links: [],
    notes: [],
  };
  const { client, calls } = makeClient([overview]);
  const thread = scope({ threadId: "wxid_boss" });

  await contextStore.loadThread(client, thread);

  assert.equal(calls[0].method, "GET");
  assert.equal(calls[0].path, "/v1/apps/context/overview?serverId=srv&accountId=acc&threadId=wxid_boss");
  const state = contextStore.forThread(contextStore.snapshot(), thread);
  assert.equal(state.status, "ready");
  assert.equal(state.workCircle.stage, "delivering");
  assert.equal(state.overview.todos.length, 0);
});
