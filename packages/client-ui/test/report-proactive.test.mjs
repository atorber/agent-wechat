import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { ensureFakeDom } from "./fixtures/react-dom-harness.mjs";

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

const doc = ensureFakeDom();
if (typeof doc.createElementNS !== "function") {
  doc.createElementNS = (_ns, tag) => doc.createElement(tag);
}
if (!doc.head) {
  doc.head = doc.createElement("head");
  doc.documentElement.appendChild(doc.head);
}
const location = { hash: "#/srv/acc/chats/chat-1" };
const history = {
  state: null,
  entries: [],
  pushState(state, _title, url) {
    this.state = state;
    location.hash = String(url);
    this.entries.push(String(url));
  },
  replaceState(state, _title, url) {
    this.state = state;
    location.hash = String(url);
  },
  back() {},
};
globalThis.location = location;
globalThis.history = history;
globalThis.window = globalThis;
globalThis.addEventListener = () => {};
globalThis.removeEventListener = () => {};
if (typeof globalThis.IntersectionObserver !== "function") {
  globalThis.IntersectionObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof globalThis.ResizeObserver !== "function") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}

const { extractWorkCircleThreadIds, runSchedulerCycle, shouldAutoReport, shouldOfflineCatchup, localDayString, shiftDay } = await import(
  "../src/apps/report/report-scheduler.ts"
);
const { CatchUpBanner } = await import("../src/apps/report/catch-up-banner.tsx");
const { reportStore } = await import("../src/apps/report/report-store.ts");

function todayString() {
  return localDayString(new Date());
}

function walkNodes(node, out = []) {
  if (!node) return out;
  out.push(node);
  for (const child of node.childNodes ?? []) walkNodes(child, out);
  return out;
}

function findByClass(root, className) {
  return walkNodes(root).filter((node) => {
    const cls = node.getAttribute?.("class") ?? node.className ?? "";
    return cls.split(/\s+/).includes(className);
  });
}

function collectText(node) {
  if (!node) return "";
  if (node.nodeType === 3) return String(node.nodeValue ?? node._text ?? "");
  if (node.childNodes?.length) return node.childNodes.map((child) => collectText(child)).join("");
  return typeof node._text === "string" ? node._text : "";
}

function clickNode(node) {
  const propsKey = Object.keys(node).find((key) => key.startsWith("__reactProps$"));
  const onClick = propsKey ? node[propsKey]?.onClick : undefined;
  assert.equal(typeof onClick, "function", "expected React onClick handler");
  onClick({ type: "click", target: node, currentTarget: node, preventDefault() {}, stopPropagation() {} });
}

async function renderTree(element) {
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    async flush(fn = async () => {}) {
      await act(async () => {
        await fn();
      });
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    },
  };
}

// --- Scheduler pure helpers -------------------------------------------------

const ACTIVATED_SCHEDULE = {
  serverId: "srv",
  accountId: "acc",
  autoEnabled: true,
  autoTime: "18:30",
  workCircleOnly: true,
  lastAutoDay: null,
  lastCatchupDay: null,
  updatedAt: 0,
};

function makeEnv({
  schedule = ACTIVATED_SCHEDULE,
  workCircle = [],
  reports = new Set(),
  collectResult = () => true,
  now = new Date("2026-12-26T19:00:00"),
} = {}) {
  const calls = { saves: [], workCircleCount: 0, reportProbes: [], collects: [] };
  const env = {
    now: () => now,
    async loadSchedule() {
      return { ...schedule };
    },
    async saveSchedule(patch) {
      calls.saves.push(patch);
    },
    async fetchWorkCircleThreadIds() {
      calls.workCircleCount += 1;
      return workCircle;
    },
    async hasReportForDay(day) {
      calls.reportProbes.push(day);
      return reports.has(day);
    },
    async collectAndGenerate(day, since, until, threadIds) {
      assert.ok(since < until, "the scheduler must pass a valid calendar-day range");
      calls.collects.push({ day, threadIds });
      return collectResult(day);
    },
  };
  return { env, calls };
}

test("extractWorkCircleThreadIds reads threadId from common reply shapes", () => {
  assert.deepEqual(extractWorkCircleThreadIds({ items: [{ threadId: "a" }, { threadId: "b" }] }), ["a", "b"]);
  assert.deepEqual(extractWorkCircleThreadIds({ workCircle: [{ threadId: "a" }] }), ["a"]);
  assert.deepEqual(extractWorkCircleThreadIds([{ threadId: "a" }, { thread_id: "b" }, {}]), ["a", "b"]);
  assert.deepEqual(extractWorkCircleThreadIds(null), []);
  assert.deepEqual(extractWorkCircleThreadIds({}), []);
});

test("scheduler decisions gate on the day markers and local clock", () => {
  const now = new Date("2026-12-26T19:00:00");
  assert.equal(shouldAutoReport({ ...ACTIVATED_SCHEDULE, lastAutoDay: "2026-12-26" }, now), false, "same-day already ran");
  assert.equal(shouldAutoReport({ ...ACTIVATED_SCHEDULE, lastAutoDay: "2026-12-25" }, now), true);
  assert.equal(shouldAutoReport({ ...ACTIVATED_SCHEDULE, autoEnabled: false }, now), false);
  assert.equal(shouldAutoReport({ ...ACTIVATED_SCHEDULE, lastAutoDay: null }, new Date("2026-12-26T08:00:00")), false, "still before the scheduled time");

  assert.equal(shouldOfflineCatchup({ ...ACTIVATED_SCHEDULE, lastCatchupDay: "2026-12-25" }, now, false), false, "catchup already ran");
  assert.equal(shouldOfflineCatchup(ACTIVATED_SCHEDULE, now, false), true);
  assert.equal(shouldOfflineCatchup(ACTIVATED_SCHEDULE, now, true), false, "yesterday's report already exists");
});

test("shiftDay crosses the month boundary", () => {
  assert.equal(shiftDay("2026-12-26", -1), "2026-12-25");
  assert.equal(shiftDay("2026-01-01", -1), "2025-12-31");
});

test("runSchedulerCycle runs the scheduled auto-report and marks the day", async () => {
  const { env, calls } = makeEnv({
    workCircle: ["cid-1", "proj@chatroom"],
    schedule: { ...ACTIVATED_SCHEDULE, lastCatchupDay: "2026-12-25" },
  });
  await runSchedulerCycle(env);
  assert.deepEqual(calls.collects, [{ day: "2026-12-26", threadIds: ["cid-1", "proj@chatroom"] }]);
  assert.deepEqual(calls.saves, [{ lastAutoDay: "2026-12-26" }]);
});

test("runSchedulerCycle is idempotent when the day is already marked", async () => {
  const { env, calls } = makeEnv({
    workCircle: ["cid-1"],
    schedule: { ...ACTIVATED_SCHEDULE, lastAutoDay: "2026-12-26", lastCatchupDay: "2026-12-25" },
  });
  await runSchedulerCycle(env);
  assert.deepEqual(calls.collects, []);
  assert.deepEqual(calls.saves, []);
});

test("runSchedulerCycle skips an empty Work Circle whitelist", async () => {
  const { env, calls } = makeEnv({ workCircle: [] });
  await runSchedulerCycle(env);
  assert.equal(calls.workCircleCount, 1);
  assert.deepEqual(calls.collects, []);
  assert.deepEqual(calls.saves, []);
});

test("runSchedulerCycle runs the offline next-day catch-up", async () => {
  const { env, calls } = makeEnv({
    workCircle: ["cid-1"],
    schedule: { ...ACTIVATED_SCHEDULE, lastAutoDay: "2026-12-26" },
    reports: new Set(),
  });
  await runSchedulerCycle(env);
  assert.deepEqual(calls.collects, [{ day: "2026-12-25", threadIds: ["cid-1"] }]);
  assert.deepEqual(calls.saves, [{ lastCatchupDay: "2026-12-25" }]);
});

test("runSchedulerCycle skips the catch-up when yesterday already has a report", async () => {
  const { env, calls } = makeEnv({
    workCircle: ["cid-1"],
    schedule: { ...ACTIVATED_SCHEDULE, lastAutoDay: "2026-12-26" },
    reports: new Set(["2026-12-25"]),
  });
  await runSchedulerCycle(env);
  assert.deepEqual(calls.collects, []);
  assert.deepEqual(calls.saves, []);
});

test("runSchedulerCycle does not mark a day that produced no report", async () => {
  const { env, calls } = makeEnv({
    workCircle: ["cid-1"],
    schedule: { ...ACTIVATED_SCHEDULE, lastAutoDay: "2026-12-26", lastCatchupDay: null },
    collectResult: (day) => day !== "2026-12-25",
  });
  await runSchedulerCycle(env);
  // Yesterday is collected but empty, so its marker is not saved.
  assert.deepEqual(calls.saves, []);
});

test("reportStore.generate forwards threadId on each chat", async () => {
  const today = todayString();
  let capturedBody = null;
  const client = {
    async request(method, _path, body) {
      if (method === "POST") {
        capturedBody = body;
        return {
          report: {
            serverId: "srv",
            accountId: "acc",
            threadId: "",
            threadName: "",
            kind: "all",
            day: today,
            content: "c",
            generation: 1,
            createdAt: 1,
            updatedAt: 1,
          },
        };
      }
      throw new Error(`unexpected request: ${method}`);
    },
  };
  const digest = {
    messages: [
      { threadId: "t1", chatName: "Acme", chatKind: "direct", senderName: "Acme", isSelf: false, text: "First", at: 1 },
      { threadId: "t2", chatName: "Acme", chatKind: "direct", senderName: "Acme", isSelf: false, text: "Second", at: 2 },
    ],
  };
  await reportStore.generate(client, { serverId: "srv", accountId: "acc", threadId: "" }, today, digest);
  assert.equal(capturedBody.chats.length, 2);
  assert.deepEqual(capturedBody.chats.map((chat) => chat.threadId).sort(), ["t1", "t2"]);
});

test("CatchUpBanner renders the single line and adds a suggested todo", async () => {
  const calls = [];
  const client = {
    calls,
    async request(method, path, body) {
      calls.push({ method, path, body });
      if (method === "POST" && path === "/v1/apps/report/catch-up") {
        return {
          summary: "The boss set Friday",
          mentionsAndActions: ["Reply to the boss"],
          decisions: ["Ship Friday"],
          filesAndLinks: ["spec.docx"],
          suggestedTodos: ["Draft the plan"],
        };
      }
      if (method === "GET" && path.startsWith("/v1/apps/todo/items?")) {
        return { items: [] };
      }
      if (method === "POST" && path === "/v1/apps/todo/items") {
        return {
          item: {
            id: "t-1",
            serverId: "srv",
            accountId: "acc",
            threadId: "grp",
            text: body.text,
            completed: false,
            sourceMessageId: body.sourceMessageId,
            createdAt: 1,
            updatedAt: 1,
            priority: "normal",
          },
          alreadyExists: false,
        };
      }
      throw new Error(`unexpected request: ${method} ${path}`);
    },
  };

  const messages = [
    {
      id: "m1",
      threadId: "grp",
      senderId: "wxid_boss",
      direction: "incoming",
      type: 1,
      body: "周五必须交付",
      createdAt: "2026-12-26T10:00:00Z",
      mentions: { state: "known", userIds: [], self: true, all: false, source: null },
    },
  ];

  const view = await renderTree(
    createElement(CatchUpBanner, {
      serverId: "srv",
      accountId: "acc",
      threadId: "grp",
      chatName: "项目群",
      isGroup: true,
      unreadCount: 42,
      client,
      messages,
      resolveName: (id) => (id === "wxid_boss" ? "老板" : id),
      onDismiss: () => {},
    }),
  );

  try {
    const bannerText = collectText(view.container);
    assert.match(bannerText, /42 unread messages/);
    assert.match(bannerText, /AI Catch-up/);

    const action = findByClass(view.container, "catchup-action")[0];
    await view.flush(async () => clickNode(action));

    const cardText = collectText(view.container);
    assert.match(cardText, /The boss set Friday/);
    assert.match(cardText, /Mentions & Actions/);
    assert.match(cardText, /Decisions/);
    assert.match(cardText, /Files & Links/);
    assert.match(cardText, /Suggested todos/);

    const addBtn = findByClass(view.container, "catchup-todo-add")[0];
    assert.ok(addBtn, "a suggested todo should render an Add button");
    await view.flush(async () => clickNode(addBtn));

    const todoPost = calls.find((call) => call.method === "POST" && call.path === "/v1/apps/todo/items");
    assert.ok(todoPost, "clicking +Todo must post to the Todo app");
    assert.equal(todoPost.body.text, "Draft the plan");
    assert.equal(todoPost.body.threadId, "grp");
    assert.equal(typeof todoPost.body.sourceMessageId, "string");
  } finally {
    await view.unmount();
  }
});
