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

// `router.ts` snapshots `globalThis.location` and `history` at import time, so the
// minimal browser globals must exist before the report modules are imported.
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

const { reportGenerationKey, reportStore } = await import("../src/apps/report/report-store.ts");
const { ReportPanel } = await import("../src/apps/report/report-panel.tsx");
const { WorkplaceReportView } = await import("../src/workplace/workplace-report-view.tsx");

function todayString() {
  const date = new Date();
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

function makeReport(overrides = {}) {
  const today = todayString();
  return {
    serverId: "srv",
    accountId: "acc",
    threadId: "chat-1",
    threadName: "Chat One",
    kind: "direct",
    day: today,
    content: "Plain report body",
    generation: 1,
    createdAt: 1,
    updatedAt: 2,
    ...overrides,
  };
}

function makeDigest(overrides = {}) {
  return {
    messages: [
      {
        chatName: "Chat One",
        chatKind: "direct",
        senderName: "Alice",
        isSelf: false,
        text: "Ship it Friday",
        at: 10,
      },
    ],
    ...overrides,
  };
}

function makeClient(handlers) {
  const calls = [];
  return {
    calls,
    async request(method, path, body) {
      calls.push({ method, path, body });
      return handlers(method, path, body, calls.length);
    },
  };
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

test("reportStore.load fetches reports and status together and stores availability and engine", async () => {
  const scope = { serverId: "srv-load", accountId: "acc-load", threadId: "chat-load" };
  const report = makeReport({ serverId: scope.serverId, accountId: scope.accountId, threadId: scope.threadId });
  const client = makeClient((method, path) => {
    if (method === "GET" && path.startsWith("/v1/apps/report/reports?")) {
      assert.match(path, /serverId=srv-load/);
      assert.match(path, /accountId=acc-load/);
      return { reports: [report] };
    }
    if (method === "GET" && path === "/v1/apps/report/status") {
      return { availability: "unconfigured", engine: "byok" };
    }
    throw new Error(`unexpected request: ${method} ${path}`);
  });

  await reportStore.load(client, scope);

  const state = reportStore.forScope(reportStore.snapshot(), scope);
  assert.equal(state.status, "ready");
  assert.deepEqual(state.reports, [report]);
  assert.equal(state.availability, "unconfigured");
  assert.equal(state.engine, "byok");
  assert.equal(client.calls.filter((call) => call.path.startsWith("/v1/apps/report/reports?")).length, 1);
  assert.equal(client.calls.filter((call) => call.path === "/v1/apps/report/status").length, 1);
});

test("reportStore.load keeps reports when status fails and does not mark the account as errored", async () => {
  const scope = { serverId: "srv-status-fail", accountId: "acc-status-fail", threadId: "chat-status" };
  const report = makeReport({ serverId: scope.serverId, accountId: scope.accountId, threadId: scope.threadId, content: "Loaded despite status failure" });
  const client = makeClient((method, path) => {
    if (method === "GET" && path.startsWith("/v1/apps/report/reports?")) return { reports: [report] };
    if (method === "GET" && path === "/v1/apps/report/status") throw new Error("status endpoint down");
    throw new Error(`unexpected request: ${method} ${path}`);
  });

  await reportStore.load(client, scope);

  const state = reportStore.forScope(reportStore.snapshot(), scope);
  assert.equal(state.status, "ready");
  assert.equal(state.error, null);
  assert.deepEqual(state.reports, [report]);
  assert.equal(state.availability, undefined);
  assert.equal(state.engine, undefined);
});

test("reportStore.load on a cached-ready account refreshes only status and preserves reports, generating, availability, and engine", async () => {
  const scope = { serverId: "srv-cached", accountId: "acc-cached", threadId: "chat-cached" };
  const report = makeReport({ serverId: scope.serverId, accountId: scope.accountId, threadId: scope.threadId, content: "Cached report" });
  let status = { availability: "ready", engine: "byok" };
  let reportRequests = 0;
  const client = makeClient((method, path) => {
    if (method === "GET" && path.startsWith("/v1/apps/report/reports?")) {
      reportRequests += 1;
      return { reports: [report] };
    }
    if (method === "GET" && path === "/v1/apps/report/status") return status;
    throw new Error(`unexpected request: ${method} ${path}`);
  });

  await reportStore.load(client, scope);
  assert.equal(reportRequests, 1);

  await reportStore.load(client, scope);
  assert.equal(reportRequests, 1, "cached-ready load must not refetch reports");
  let state = reportStore.forScope(reportStore.snapshot(), scope);
  assert.deepEqual(state.reports, [report]);
  assert.equal(state.availability, "ready");
  assert.equal(state.engine, "byok");

  status = { availability: "unconfigured", engine: "dsh" };
  await reportStore.load(client, scope);
  assert.equal(reportRequests, 1);
  state = reportStore.forScope(reportStore.snapshot(), scope);
  assert.deepEqual(state.reports, [report]);
  assert.equal(state.availability, "unconfigured");
  assert.equal(state.engine, "dsh");
  assert.equal(state.status, "ready");
});

test("reportStore.load(force) refetches reports, and generate preserves availability/engine and clears its pending key", async () => {
  const scope = { serverId: "srv-generate", accountId: "acc-generate", threadId: "chat-generate" };
  const today = todayString();
  const existing = makeReport({
    serverId: scope.serverId,
    accountId: scope.accountId,
    threadId: scope.threadId,
    day: today,
    content: "Old report",
    updatedAt: 1,
  });
  const generated = makeReport({
    serverId: scope.serverId,
    accountId: scope.accountId,
    threadId: scope.threadId,
    day: today,
    content: "Fresh report",
    updatedAt: 10,
  });
  let reportRequests = 0;
  let shouldFail = false;
  const client = makeClient((method, path, body) => {
    if (method === "GET" && path.startsWith("/v1/apps/report/reports?")) {
      reportRequests += 1;
      return { reports: [existing] };
    }
    if (method === "GET" && path === "/v1/apps/report/status") return { availability: "ready", engine: "byok" };
    if (method === "POST" && path === `/v1/apps/report/reports/${encodeURIComponent(today)}/generate`) {
      assert.equal(body.serverId, scope.serverId);
      assert.equal(body.accountId, scope.accountId);
      assert.equal(body.threadId, scope.threadId);
      assert.equal(body.kind, "direct");
      assert.equal(body.day, today);
      assert.equal(body.chats.length, 1);
      if (shouldFail) throw new Error("provider failed");
      return { report: generated };
    }
    throw new Error(`unexpected request: ${method} ${path}`);
  });

  await reportStore.load(client, scope);
  await reportStore.load(client, scope, true);
  assert.equal(reportRequests, 2, "force load must refetch reports");

  const key = reportGenerationKey(scope.threadId, today);
  const reportPromise = reportStore.generate(client, scope, today, makeDigest(), "Asia/Shanghai", "Chat One");
  const during = reportStore.forScope(reportStore.snapshot(), scope);
  assert.ok(during.generating.includes(key), "generate should mark the report in flight immediately");
  const result = await reportPromise;
  assert.deepEqual(result, generated);
  let state = reportStore.forScope(reportStore.snapshot(), scope);
  assert.equal(state.availability, "ready");
  assert.equal(state.engine, "byok");
  assert.deepEqual(state.generating, []);
  assert.deepEqual(state.reports, [generated]);

  // Failure path: while one generation is in flight, a duplicate call is rejected
  // before any request, and the failure still clears the pending key.
  shouldFail = true;
  const failingPromise = reportStore.generate(client, scope, today, makeDigest(), "Asia/Shanghai", "Chat One");
  assert.ok(reportStore.forScope(reportStore.snapshot(), scope).generating.includes(key));
  await assert.rejects(reportStore.generate(client, scope, today, makeDigest(), "Asia/Shanghai", "Chat One"), /already being generated/);
  await assert.rejects(failingPromise, /provider failed/);
  state = reportStore.forScope(reportStore.snapshot(), scope);
  assert.deepEqual(state.generating, []);
  assert.equal(state.availability, "ready");
  assert.equal(state.engine, "byok");
  assert.deepEqual(state.reports, [generated]);
});

test("reportStore.generate maps thread scope to group/direct kinds and all-chat scope to all", async () => {
  const today = todayString();
  const cases = [
    {
      scope: { serverId: "srv-kind-all", accountId: "acc-kind-all", threadId: "" },
      digest: makeDigest(),
      expected: "all",
    },
    {
      scope: { serverId: "srv-kind-group", accountId: "acc-kind-group", threadId: "group-1" },
      digest: makeDigest({
        messages: [{ chatName: "Group One", chatKind: "group", senderName: "Bob", isSelf: false, text: "Group note", at: 11 }],
      }),
      expected: "group",
    },
  ];
  for (const item of cases) {
    const client = makeClient((method, path, body) => {
      if (method === "POST") {
        assert.equal(body.kind, item.expected);
        return {
          report: makeReport({
            serverId: item.scope.serverId,
            accountId: item.scope.accountId,
            threadId: item.scope.threadId,
            kind: item.expected,
            day: today,
          }),
        };
      }
      throw new Error(`unexpected request: ${method} ${path}`);
    });
    await reportStore.generate(client, item.scope, today, item.digest);
  }
});

test("ReportPanel shows the setup CTA, disables retrieval, preserves reports, and navigates to Settings", async () => {
  const scope = { serverId: "srv-panel", accountId: "acc-panel", threadId: "chat-panel" };
  const report = makeReport({
    serverId: scope.serverId,
    accountId: scope.accountId,
    threadId: scope.threadId,
    day: todayString(),
    content: "Existing panel report body",
  });
  const client = makeClient((method, path) => {
    if (method === "GET" && path.startsWith("/v1/apps/report/reports?")) return { reports: [report] };
    if (method === "GET" && path === "/v1/apps/report/status") return { availability: "unconfigured", engine: "byok" };
    throw new Error(`unexpected request: ${method} ${path}`);
  });
  const view = await renderTree(
    createElement(ReportPanel, {
      scope,
      client,
      conversationTitle: "Chat Panel",
      chatBridge: { isGroup: false },
    }),
  );
  try {
    // Let the mount effect and its two requests settle.
    await view.flush(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    assert.equal(findByClass(view.container, "report-setup-notice").length, 1);
    const notice = findByClass(view.container, "report-setup-notice")[0];
    assert.match(collectText(notice), /Set up AI models to generate reports/);
    const cta = findByClass(view.container, "report-setup-cta")[0];
    assert.ok(cta, "Open Settings CTA should render");
    assert.equal(collectText(cta), "Open Settings");

    const generateBtn = findByClass(view.container, "report-generate-btn")[0];
    assert.ok(generateBtn);
    assert.notEqual(generateBtn.getAttribute("disabled"), null, "Generate should be disabled while unconfigured");
    assert.doesNotMatch(collectText(view.container), /dsh_missing|DSH runtime unavailable/i);

    // The report already cached for today remains visible while unconfigured.
    assert.match(collectText(view.container), /Existing panel report body/);

    await view.flush(async () => clickNode(cta));
    assert.equal(history.entries.at(-1), "#/srv-panel/acc-panel/settings");
  } finally {
    await view.unmount();
  }
});

test("WorkplaceReportView shows the setup CTA, disables Generate All, preserves reports, and navigates to Settings", async () => {
  const report = makeReport({
    serverId: "srv-workplace",
    accountId: "acc-workplace",
    threadId: "chat-workplace",
    threadName: "Workplace Chat",
    day: "2020-01-02",
    content: "Existing workplace report body",
  });
  const client = makeClient((method, path) => {
    if (method === "GET" && path.startsWith("/v1/apps/report/reports?")) return { reports: [report] };
    if (method === "GET" && path === "/v1/apps/report/status") return { availability: "unconfigured", engine: "byok" };
    throw new Error(`unexpected request: ${method} ${path}`);
  });
  let digestCalls = 0;
  const view = await renderTree(
    createElement(WorkplaceReportView, {
      serverId: "srv-workplace",
      accountId: "acc-workplace",
      client,
      resolveThreadName: (threadId) => `Name ${threadId}`,
      onBack: () => {},
      onOpenChat: () => {},
      collectReportDigest: async () => {
        digestCalls += 1;
        return makeDigest();
      },
    }),
  );
  try {
    await view.flush(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    assert.equal(findByClass(view.container, "report-setup-notice").length, 1);
    const notice = findByClass(view.container, "report-setup-notice")[0];
    assert.match(collectText(notice), /Set up AI models to generate reports/);
    const cta = findByClass(view.container, "report-setup-cta")[0];
    assert.ok(cta);
    assert.equal(collectText(cta), "Open Settings");

    const generateAll = findByClass(view.container, "workplace-todo-submit")[0];
    assert.ok(generateAll);
    assert.notEqual(generateAll.getAttribute("disabled"), null, "Generate All should be disabled while unconfigured");
    assert.doesNotMatch(collectText(view.container), /dsh_missing|DSH runtime unavailable/i);

    const rows = findByClass(view.container, "workplace-report-row");
    assert.equal(rows.length, 1, "existing reports remain listed");
    assert.match(collectText(view.container), /Existing workplace report body/);
    assert.equal(digestCalls, 0, "unconfigured view must not collect a digest");

    // Clicking the disabled Generate All is a no-op.
    await view.flush(async () => clickNode(generateAll));
    assert.equal(digestCalls, 0);

    await view.flush(async () => clickNode(cta));
    assert.equal(history.entries.at(-1), "#/srv-workplace/acc-workplace/settings");
  } finally {
    await view.unmount();
  }
});
