import assert from "node:assert/strict";
import test from "node:test";
import { act, createElement } from "react";
import { makeClient, makeSummary, todayViewProps } from "./fixtures/workplace-today-fixtures.mjs";
import {
  classNames,
  clickNode,
  changeNode,
  collectText,
  findByClass,
  findButtonByText,
  findOneByClass,
  findByTag,
  history,
  location,
  mountElement,
  mountWith,
  reactProps,
  submitForm,
  uid,
} from "./fixtures/workplace-react.mjs";

const { assistantStore } = await import("../src/apps/assistant/assistant-store.ts");
const { WorkplaceAssistantEntry } = await import("../src/apps/assistant/workplace-assistant-view.tsx");
const { APP_REGISTRY, getApp } = await import("../src/apps/registry.ts");
const { WorkplaceWorkspace, workplaceNavigationTabs } = await import("../src/workplace/workplace-workspace.tsx");
const { WorkplaceTodayView } = await import("../src/workplace/workplace-today-view.tsx");

function makeApp(id, overrides = {}) {
  return {
    id,
    icon: getApp("notes").icon,
    label: () => `Label ${id}`,
    description: (name) => `Description for ${name}`,
    ...overrides,
  };
}

const NoopWorkplaceView = () => null;

test("workplaceNavigationTabs keeps fixed product order and filters by workplace availability", () => {
  assert.deepEqual(
    workplaceNavigationTabs().map((tab) => tab.id),
    ["today", "context", "assistant", "report", "todo", "files", "links", "notes"],
  );
  assert.equal(workplaceNavigationTabs()[0].label, "Today");

  // Registry order does not duplicate or reorder shipped entries when a custom Context is appended.
  const withContext = [...APP_REGISTRY, makeApp("context", { workplaceEnabled: true, WorkplaceView: NoopWorkplaceView })];
  assert.deepEqual(
    workplaceNavigationTabs(withContext).map((tab) => tab.id),
    ["today", "context", "assistant", "report", "todo", "files", "links", "notes"],
  );

  // Disabled apps and enabled apps without a WorkplaceView are omitted.
  const filtered = [
    makeApp("today"),
    makeApp("context", { workplaceEnabled: true }),
    makeApp("assistant", { workplaceEnabled: false, WorkplaceView: NoopWorkplaceView }),
    makeApp("report", { workplaceEnabled: true, WorkplaceView: NoopWorkplaceView }),
    makeApp("todo", { workplaceEnabled: true, WorkplaceView: NoopWorkplaceView }),
  ];
  assert.deepEqual(
    workplaceNavigationTabs(filtered).map((tab) => tab.id),
    ["today", "report", "todo"],
  );

  // Supplying a registry never leaks the shipped apps back in; custom order cannot change product order.
  const reversed = [...APP_REGISTRY].reverse();
  assert.deepEqual(
    workplaceNavigationTabs(reversed).map((tab) => tab.id),
    ["today", "context", "assistant", "report", "todo", "files", "links", "notes"],
  );

  const enabledOnly = APP_REGISTRY.map((app) => makeApp(app.id, { workplaceEnabled: true }));
  assert.deepEqual(
    workplaceNavigationTabs(enabledOnly).map((tab) => tab.id),
    ["today"],
  );
});

function workspaceProps(overrides = {}) {
  return {
    here: { server: "ws-srv", account: "ws-acc" },
    view: { name: "workplace", server: "ws-srv", account: "ws-acc" },
    client: makeClient((method, path) => {
      if (method === "GET" && path.startsWith("/v1/apps/assistant/today-summary?")) return makeSummary({ workCircleCount: 1 });
      throw new Error(`unexpected workspace request: ${method} ${path}`);
    }),
    connection: {},
    resolveThreadName: (threadId) => `Chat ${threadId}`,
    onOpenChat: () => {},
    onJumpToMessage: () => {},
    onReportDigest: undefined,
    collectReportDigest: async () => ({ messages: [] }),
    ...overrides,
  };
}

test("WorkplaceWorkspace renders Today by default with aria-current on the Today tab", async () => {
  history.entries.length = 0;
  location.hash = "#/ws-srv/ws-acc/workplace";
  await mountWith([WorkplaceWorkspace, workspaceProps()], async ({ container, settle }) => {
    await settle();
    const tabs = findByClass(container, "workplace-nav-tab");
    assert.deepEqual(
      tabs.map((tab) => collectText(tab)),
      ["Today", "Customers & Projects", "AI Copilot", "Daily Report", "Todo", "Files", "Links", "Notes"],
    );
    assert.equal(tabs[0].getAttribute("aria-current"), "page");
    assert.equal(
      tabs.slice(1).every((tab) => tab.getAttribute("aria-current") === null),
      true,
    );
    assert.equal(findByClass(container, "workplace-today").length, 1);
    assert.match(collectText(container), /Today’s actions/);
    assert.equal(findByClass(container, "workplace-copilot").length, 0);
  });
});

test("WorkplaceWorkspace renders the active enabled app, validates fallback routes, and pushes tab and open-app routes", async () => {
  const opened = [];
  const calls = [];
  const client = makeClient((method, path, body) => {
    calls.push({ method, path, body });
    if (method === "GET" && path.startsWith("/v1/apps/assistant/today-summary?")) return makeSummary();
    if (method === "GET" && path === "/v1/apps/assistant/status") return readyRuntime();
    if (method === "GET" && path.startsWith("/v1/apps/assistant/sessions?")) return { sessions: [] };
    throw new Error(`unexpected request: ${method} ${path}`);
  });
  const apps = [
    ...APP_REGISTRY,
    makeApp("context", { workplaceEnabled: true, WorkplaceView: NoopWorkplaceView }),
    makeApp("disabledOnly", {
      id: "notes",
      workplaceEnabled: false,
      WorkplaceView: NoopWorkplaceView,
    }),
  ];
  // Keep one notes definition with the shipped enabled metadata while testing a disabled candidate fallback.
  const customApps = [...APP_REGISTRY.filter((app) => app.id !== "notes"), makeApp("context", { workplaceEnabled: true, WorkplaceView: NoopWorkplaceView })];
  const disabledNotes = makeApp("notes", { workplaceEnabled: false, WorkplaceView: NoopWorkplaceView });
  const disabledRegistry = [...customApps, disabledNotes];

  // Unknown app route falls back to Today.
  const unknownProps = workspaceProps({ view: { name: "workplace-app", server: "ws-srv", account: "ws-acc", app: "unknown" }, apps });
  history.entries.length = 0;
  location.hash = "#/ws-srv/ws-acc/workplace/unknown";
  await mountWith([WorkplaceWorkspace, unknownProps], async ({ container, settle }) => {
    await settle();
    const tabs = findByClass(container, "workplace-nav-tab");
    assert.equal(collectText(tabs[0]), "Today");
    assert.equal(tabs[0].getAttribute("aria-current"), "page");
    assert.equal(findByClass(container, "workplace-today").length, 1);
    assert.equal(collectText(tabs).includes("Label disabledOnly"), false);
  });

  // Disabled app route falls back to Today and is omitted from navigation.
  const disabledProps = workspaceProps({ view: { name: "workplace-app", server: "ws-srv", account: "ws-acc", app: "notes" }, apps: disabledRegistry });
  await mountWith([WorkplaceWorkspace, disabledProps], async ({ container, settle }) => {
    await settle();
    const tabs = findByClass(container, "workplace-nav-tab");
    assert.equal(
      tabs.some((tab) => collectText(tab) === "Notes"),
      false,
    );
    assert.equal(findByClass(container, "workplace-today").length, 1);
    assert.equal(tabs[0].getAttribute("aria-current"), "page");
  });

  // Enabled custom Context app routes to its WorkplaceView and appears between Today and Copilot.
  const contextProps = workspaceProps({ view: { name: "workplace-app", server: "ws-srv", account: "ws-acc", app: "context" }, apps: customApps });
  await mountWith([WorkplaceWorkspace, contextProps], async ({ container, settle }) => {
    await settle();
    const tabs = findByClass(container, "workplace-nav-tab");
    assert.deepEqual(
      tabs.map((tab) => collectText(tab)),
      ["Today", "Customers & Projects", "AI Copilot", "Daily Report", "Todo", "Files", "Links"],
    );
    assert.equal(tabs[1].getAttribute("aria-current"), "page");
    assert.equal(tabs[0].getAttribute("aria-current"), null);
    assert.equal(findByClass(container, "workplace-today").length, 0);
  });

  // Tapping tabs pushes routes; tapping the assistant tab renders the Copilot entry.
  const assistantProps = workspaceProps({
    view: { name: "workplace", server: "ws-srv", account: "ws-acc" },
    apps: customApps,
    client,
    onOpenWorkplaceApp: (id) => opened.push(id),
  });
  history.entries.length = 0;
  await mountWith([WorkplaceWorkspace, assistantProps], async ({ container, settle }) => {
    await settle();
    const tabs = findByClass(container, "workplace-nav-tab");
    await act(async () => {
      clickNode(tabs[1]);
    });
    assert.equal(history.entries.at(-1), "#/ws-srv/ws-acc/workplace/context");

    await act(async () => {
      clickNode(tabs[0]);
    });
    // The current hash is already workplace, so selecting Today does not add a duplicate entry.
    assert.equal(history.entries.at(-1), "#/ws-srv/ws-acc/workplace/context");

    history.state = null;
    location.hash = "#/ws-srv/ws-acc/workplace";
    const copilotProps = workspaceProps({ view: { name: "workplace-app", server: "ws-srv", account: "ws-acc", app: "assistant" }, client, apps: customApps });
    await mountWith([WorkplaceWorkspace, copilotProps], async ({ container: copilotContainer, settle: settleCopilot }) => {
      await settleCopilot();
      const copilotTabs = findByClass(copilotContainer, "workplace-nav-tab");
      assert.equal(copilotTabs[2].getAttribute("aria-current"), "page");
      assert.equal(findByClass(copilotContainer, "workplace-copilot").length, 1);
    });
  });
  assert.equal(
    calls.some((call) => call.method === "GET" && call.path.startsWith("/v1/apps/assistant/today-summary?")),
    true,
  );
});

function readyRuntime(overrides = {}) {
  return {
    availability: "ready",
    engine: "byok",
    dshHome: "/tmp/.dsh",
    workspaceDir: "/tmp/ws",
    provider: "prov-alpha",
    model: "model-one",
    providers: [
      { id: "prov-alpha", displayName: "Provider Alpha", models: ["model-one", "model-two"] },
      { id: "prov-beta", displayName: "Provider Beta", models: ["model-three"] },
    ],
    runtimeActive: true,
    settings: { provider: "prov-alpha", model: "model-one" },
    ...overrides,
  };
}

function makeSession(overrides = {}) {
  return {
    id: "sess-1",
    dshSessionId: "dsh-1",
    serverId: "copilot-srv",
    accountId: "copilot-acc",
    threadId: "__workplace__",
    title: "Workplace research",
    status: "idle",
    provider: "prov-alpha",
    model: "model-one",
    cwd: "/tmp/ws",
    turnCount: 1,
    createdAt: 1,
    updatedAt: 2,
    ...overrides,
  };
}

function copilotScope(serverId, accountId) {
  return { serverId, accountId, threadId: "__workplace__" };
}

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeCopilotClient(options = {}) {
  const sessions = options.sessions ? [...options.sessions] : [];
  const status = options.status ? [...options.status] : [];
  const runtime = options.runtime ?? readyRuntime();
  const calls = [];
  const eventsBySession = options.eventsBySession ?? {};
  let nextSession = 1;

  const client = {
    calls,
    async request(method, path, body) {
      calls.push({ method, path, body });
      if (method === "GET" && path === "/v1/apps/assistant/status") {
        if (status.length > 0) return status.shift();
        return runtime;
      }
      if (method === "PATCH" && path === "/v1/apps/assistant/settings") {
        return { ...runtime, provider: body.provider, model: body.model, settings: { provider: body.provider, model: body.model } };
      }
      if (method === "GET" && path.startsWith("/v1/apps/assistant/sessions?")) {
        return { sessions: [...sessions] };
      }
      if (method === "POST" && path === "/v1/apps/assistant/sessions") {
        const created = makeSession({
          id: `sess-created-${nextSession++}`,
          title: "New conversation",
          threadId: new URLSearchParams(path.split("?")[1] ?? "").get("threadId") ?? "__workplace__",
          turnCount: 0,
        });
        sessions.unshift(created);
        return { session: created };
      }
      const messageMatch = path.match(/^\/v1\/apps\/assistant\/sessions\/([^/]+)\/messages$/);
      if (method === "POST" && messageMatch) {
        const sessionId = decodeURIComponent(messageMatch[1]);
        const existing = sessions.find((item) => item.id === sessionId) ?? makeSession({ id: sessionId });
        const updated = { ...existing, status: "running", turnCount: existing.turnCount + 1 };
        const index = sessions.findIndex((item) => item.id === sessionId);
        if (index >= 0) sessions[index] = updated;
        else sessions.push(updated);
        const event = {
          sessionId,
          seq: 1,
          kind: "user_message",
          payload: {
            text: body.text,
            ...(body.quotedMessage ? { quotedMessage: body.quotedMessage } : {}),
            ...(body.chatContext ? { contextCount: body.chatContext.length } : {}),
          },
          createdAt: 5,
        };
        eventsBySession[sessionId] = [event];
        return { session: updated, event };
      }
      const stopMatch = path.match(/^\/v1\/apps\/assistant\/sessions\/([^/]+)\/stop$/);
      if (method === "POST" && stopMatch) {
        const sessionId = decodeURIComponent(stopMatch[1]);
        const existing = sessions.find((item) => item.id === sessionId) ?? makeSession({ id: sessionId });
        const updated = { ...existing, status: "idle" };
        const index = sessions.findIndex((item) => item.id === sessionId);
        if (index >= 0) sessions[index] = updated;
        else sessions.push(updated);
        return { session: updated };
      }
      const eventMatch = path.match(/^\/v1\/apps\/assistant\/sessions\/([^/]+)\/events\?(.*)$/);
      if (method === "GET" && eventMatch) {
        const sessionId = decodeURIComponent(eventMatch[1]);
        const params = new URLSearchParams(eventMatch[2]);
        if (params.get("waitMs") !== "0") {
          // A running session starts the store's long poll; keep it pending to avoid timers.
          return new Promise(() => {});
        }
        const existing = sessions.find((item) => item.id === sessionId) ?? makeSession({ id: sessionId });
        const events = eventsBySession[sessionId] ?? [];
        return { session: existing, events, latestSeq: events.at(-1)?.seq ?? 0 };
      }
      const deleteMatch = path.match(/^\/v1\/apps\/assistant\/sessions\/([^/?]+)\?/);
      if (method === "DELETE" && deleteMatch) {
        const sessionId = decodeURIComponent(deleteMatch[1]);
        const index = sessions.findIndex((item) => item.id === sessionId);
        if (index >= 0) sessions.splice(index, 1);
        return undefined;
      }
      throw new Error(`unexpected copilot request: ${method} ${path}`);
    },
  };
  return client;
}

function copilotProps(client, serverId = uid("copilot-srv"), accountId = uid("copilot-acc"), overrides = {}) {
  return {
    serverId,
    accountId,
    client,
    connection: {},
    resolveThreadName: () => "",
    onBack: () => {},
    onOpenChat: () => {},
    onJumpToMessage: () => {},
    onOpenWorkplaceApp: () => {},
    collectReportDigest: async () => ({ messages: [] }),
    ...overrides,
  };
}

test("Workplace Copilot loads the account-wide scope and renders its Workplace-specific empty state", async () => {
  const client = makeCopilotClient({ runtime: readyRuntime() });
  const serverId = uid("copilot-srv");
  const accountId = uid("copilot-acc");
  const props = copilotProps(client, serverId, accountId);

  await mountWith([WorkplaceAssistantEntry, props], async ({ container, settle }) => {
    await settle();

    const scope = copilotScope(serverId, accountId);
    const statusCalls = client.calls.filter((call) => call.method === "GET" && call.path === "/v1/apps/assistant/status");
    assert.equal(statusCalls.length, 1);
    const sessionCalls = client.calls.filter((call) => call.method === "GET" && call.path.startsWith("/v1/apps/assistant/sessions?"));
    assert.equal(sessionCalls.length, 1);
    const params = new URLSearchParams(sessionCalls[0].path.split("?")[1]);
    assert.equal(params.get("serverId"), scope.serverId);
    assert.equal(params.get("accountId"), scope.accountId);
    assert.equal(params.get("threadId"), "__workplace__");

    assert.equal(findOneByClass(container, "workplace-copilot").getAttribute("aria-label"), "Workplace Copilot");
    assert.match(collectText(container), /Your Workplace Copilot/);
    assert.match(collectText(container), /Ask across customers, todos, reports, files, links, and notes from all chats\./);
    assert.equal(findByClass(container, "assistant-empty").length, 1);

    // Workplace never exposes chat-only affordances.
    assert.equal(findByClass(container, "assistant-quick-prompts").length, 0);
    assert.equal(findByClass(container, "assistant-context-toggle").length, 0);
    assert.equal(findByClass(container, "assistant-staged-quote").length, 0);
    assert.equal(collectText(container).includes("Summarize chat"), false);
    assert.equal(collectText(container).includes("Draft a reply"), false);
    assert.equal(collectText(container).includes("Insert into chat"), false);

    // The three suggested prompts remain available in the Copilot empty state.
    const chips = findByClass(container, "workplace-copilot-prompts")[0];
    assert.deepEqual(
      findByClass(chips, "assistant-chip-btn").map((chip) => collectText(chip)),
      ["Key customers", "Recent files", "Plan my day"],
    );
    assert.equal(findByClass(container, "assistant-send-btn").length, 1);
    assert.equal(findByClass(container, "assistant-stop-btn").length, 0);
    assert.equal(reactProps(findByClass(container, "assistant-send-btn")[0]).disabled, true);
  });
});

test("Workplace Copilot Quick Ask consumes a staged prompt once and never lets later store changes overwrite the draft", async () => {
  const serverId = uid("copilot-srv");
  const accountId = uid("copilot-acc");
  const scope = copilotScope(serverId, accountId);
  assistantStore.stagePrompt(scope, "  What slipped yesterday?  ");
  assert.equal(assistantStore.forScope(assistantStore.snapshot(), scope).stagedPrompt, "  What slipped yesterday?  ");

  const client = makeCopilotClient();
  const props = copilotProps(client, serverId, accountId);
  const mounted = await mountElement(createElement(WorkplaceAssistantEntry, props));
  try {
    await mounted.settle();
    const textarea = findOneByClass(mounted.container, "assistant-textarea");
    assert.equal(reactProps(textarea).value, "  What slipped yesterday?  ");
    assert.equal(assistantStore.forScope(assistantStore.snapshot(), scope).stagedPrompt, null);
    assert.equal(findByClass(mounted.container, "assistant-quick-prompts").length, 0);

    await act(async () => {
      changeNode(textarea, "My own edited draft");
    });
    assert.equal(reactProps(findOneByClass(mounted.container, "assistant-textarea")).value, "My own edited draft");

    await act(async () => {
      assistantStore.stagePrompt(scope, "A later staged prompt that must be ignored");
    });
    assert.equal(reactProps(findOneByClass(mounted.container, "assistant-textarea")).value, "My own edited draft");
    assert.equal(assistantStore.forScope(assistantStore.snapshot(), scope).stagedPrompt, "A later staged prompt that must be ignored");
  } finally {
    await mounted.unmount();
  }

  // The clear-only-on-mount effect also runs when the view is opened again later.
  await act(async () => {
    assistantStore.clearPrompt(scope);
  });
  await mountWith([WorkplaceAssistantEntry, copilotProps(client, serverId, accountId)], async ({ container, settle }) => {
    await settle();
    assert.equal(reactProps(findOneByClass(container, "assistant-textarea")).value, "");
  });
});

test("Today Quick Ask stages a trimmed prompt and opens the Copilot route", async () => {
  history.entries.length = 0;
  location.hash = "#/qa-srv/qa-acc/workplace";
  const opened = [];
  const client = makeClient(() => makeSummary());
  const props = todayViewProps({ client, onOpenWorkplaceApp: (appId) => opened.push(appId) });
  const scope = copilotScope(props.serverId, props.accountId);

  await mountWith([WorkplaceTodayView, props], async ({ container, settle }) => {
    await settle();
    const quickAsk = findOneByClass(container, "today-quick-ask");
    assert.equal(quickAsk.getAttribute("aria-label"), "Ask Workplace Copilot");
    const input = findOneByClass(quickAsk, "today-quick-ask-input");
    assert.equal(reactProps(input).value, "");
    assert.equal(reactProps(findOneByClass(quickAsk, "today-quick-ask-submit")).disabled, true);

    await act(async () => {
      changeNode(input, "   Summarize what I owe Maya today   ");
    });
    assert.equal(reactProps(findOneByClass(quickAsk, "today-quick-ask-submit")).disabled, false);
    await act(async () => {
      submitForm(findOneByClass(quickAsk, "today-quick-ask-form"));
    });

    assert.deepEqual(opened, ["assistant"]);
    assert.equal(assistantStore.forScope(assistantStore.snapshot(), scope).stagedPrompt, "Summarize what I owe Maya today");
    assert.equal(reactProps(findOneByClass(quickAsk, "today-quick-ask-input")).value, "");
  });
  await act(async () => {
    assistantStore.clearPrompt(scope);
  });
});

test("Today Quick Ask ignores empty submissions and supports the Enter key without overriding Shift+Enter or IME composition", async () => {
  const opened = [];
  const client = makeClient(() => makeSummary());
  const props = todayViewProps({ client, onOpenWorkplaceApp: (appId) => opened.push(appId) });
  const scope = copilotScope(props.serverId, props.accountId);

  await mountWith([WorkplaceTodayView, props], async ({ container, settle }) => {
    await settle();
    const input = findOneByClass(container, "today-quick-ask-input");
    await act(async () => {
      submitForm(findOneByClass(container, "today-quick-ask-form"));
    });
    assert.equal(opened.length, 0);
    assert.equal(assistantStore.forScope(assistantStore.snapshot(), scope).stagedPrompt, null);

    await act(async () => {
      changeNode(input, "   ");
    });
    await act(async () => {
      submitForm(findOneByClass(container, "today-quick-ask-form"));
    });
    assert.equal(opened.length, 0);

    await act(async () => {
      changeNode(input, "Plan tomorrow");
    });
    const keydown = (key, shiftKey = false) => {
      const event = { key, shiftKey, preventDefault() {} };
      reactProps(findOneByClass(container, "today-quick-ask-input")).onKeyDown(event);
    };
    await act(async () => {
      keydown("Enter", true);
    });
    assert.equal(opened.length, 0);
    await act(async () => {
      reactProps(findOneByClass(container, "today-quick-ask-input")).onCompositionStart();
      keydown("Enter");
    });
    assert.equal(opened.length, 0);
    await act(async () => {
      reactProps(findOneByClass(container, "today-quick-ask-input")).onCompositionEnd();
      keydown("Enter");
    });
    assert.deepEqual(opened, ["assistant"]);
    assert.equal(assistantStore.forScope(assistantStore.snapshot(), scope).stagedPrompt, "Plan tomorrow");
  });
  await act(async () => {
    assistantStore.clearPrompt(scope);
  });
});

test("Workplace Copilot suggested prompts send exact account-wide questions without chat context", async () => {
  const cases = [
    ["Key customers", "Which key customers have due follow-ups or open todos?"],
    ["Recent files", "Summarize key files and notes from this week."],
    ["Plan my day", "Prioritize my day from yesterday's report and open todos."],
    ["Key customers", "Which key customers have due follow-ups or open todos?"],
  ];

  for (const [chipLabel, expectedPrompt] of cases) {
    const client = makeCopilotClient();
    const serverId = uid("copilot-srv");
    const accountId = uid("copilot-acc");
    const props = copilotProps(client, serverId, accountId);
    await mountWith([WorkplaceAssistantEntry, props], async ({ container, settle }) => {
      await settle();
      const chip = findButtonByText(findOneByClass(container, "workplace-copilot-prompts"), chipLabel);
      await act(async () => {
        clickNode(chip);
      });
      await settle();

      const posts = client.calls.filter((call) => call.method === "POST" && call.path.endsWith("/messages"));
      assert.equal(posts.length, 1, chipLabel);
      const body = posts[0].body;
      assert.equal(body.serverId, serverId);
      assert.equal(body.accountId, accountId);
      assert.equal(body.threadId, "__workplace__");
      assert.equal(body.text, expectedPrompt);
      assert.equal(Object.hasOwn(body, "chatContext"), false);
      assert.equal(Object.hasOwn(body, "quotedMessage"), false);
      assert.equal(Object.hasOwn(body, "contextCount"), false);

      // The new user message is rendered in the timeline immediately.
      assert.equal(findByClass(container, "assistant-msg-user").length, 1);
      assert.match(collectText(findByClass(container, "assistant-msg-user")[0]), new RegExp(expectedPrompt.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
    });
  }
});

test("Workplace Copilot submit trims text, ignores blank input, blocks a second submit while sending, and clears on success", async () => {
  const firstPost = deferred();
  const sessions = [makeSession({ id: "sess-1" })];
  const client = makeCopilotClient({ sessions });
  const originalRequest = client.request.bind(client);
  client.request = async (method, path, body) => {
    if (method === "POST" && path.endsWith("/messages")) {
      client.calls.push({ method, path, body });
      return firstPost.promise;
    }
    return originalRequest(method, path, body);
  };
  const props = copilotProps(client, uid("copilot-srv"), uid("copilot-acc"));

  await mountWith([WorkplaceAssistantEntry, props], async ({ container, settle }) => {
    await settle();
    const form = findOneByClass(container, "assistant-input-row");
    await act(async () => {
      submitForm(form);
    });
    assert.equal(client.calls.filter((call) => call.method === "POST" && call.path.endsWith("/messages")).length, 0);

    const textarea = findOneByClass(container, "assistant-textarea");
    await act(async () => {
      changeNode(textarea, "   Draft the Q1 update   ");
    });
    await act(async () => {
      submitForm(form);
      submitForm(findOneByClass(container, "assistant-input-row"));
    });
    const posts = client.calls.filter((call) => call.method === "POST" && call.path.endsWith("/messages"));
    assert.equal(posts.length, 1);
    assert.equal(posts[0].body.text, "Draft the Q1 update");
    assert.equal(reactProps(findOneByClass(container, "assistant-textarea")).disabled, true);

    await act(async () => {
      firstPost.resolve({
        session: makeSession({ id: "sess-1", status: "running", turnCount: 2 }),
        event: { sessionId: "sess-1", seq: 1, kind: "user_message", payload: { text: "Draft the Q1 update" }, createdAt: 3 },
      });
    });
    await settle();
    assert.equal(reactProps(findOneByClass(container, "assistant-textarea")).value, "");
  });
});

test("Workplace Copilot keeps a typed composer draft when a suggested prompt is sent instead", async () => {
  const post = deferred();
  const sessions = [makeSession({ id: "sess-1" })];
  const client = makeCopilotClient({ sessions });
  const originalRequest = client.request.bind(client);
  client.request = async (method, path, body) => {
    if (method === "POST" && path.endsWith("/messages")) {
      client.calls.push({ method, path, body });
      return post.promise;
    }
    return originalRequest(method, path, body);
  };
  const props = copilotProps(client, uid("copilot-srv"), uid("copilot-acc"));

  await mountWith([WorkplaceAssistantEntry, props], async ({ container, settle }) => {
    await settle();
    await act(async () => {
      changeNode(findOneByClass(container, "assistant-textarea"), "My unfinished private notes");
    });
    await act(async () => {
      clickNode(findButtonByText(findOneByClass(container, "workplace-copilot-prompts"), "Plan my day"));
    });
    const postCall = client.calls.find((call) => call.method === "POST" && call.path.endsWith("/messages"));
    assert.equal(postCall.body.text, "Prioritize my day from yesterday's report and open todos.");

    await act(async () => {
      post.resolve({
        session: makeSession({ id: "sess-1", status: "running", turnCount: 2 }),
        event: { sessionId: "sess-1", seq: 1, kind: "user_message", payload: { text: postCall.body.text }, createdAt: 3 },
      });
    });
    await settle();
    // The chip's text differs from the typed draft, so the user's draft is preserved.
    assert.equal(reactProps(findOneByClass(container, "assistant-textarea")).value, "My unfinished private notes");
  });
});

test("Workplace Copilot session and model controls switch conversation data and patch assistant settings", async () => {
  const sessions = [
    makeSession({ id: "sess-one", title: "New conversation", status: "idle", model: "model-one" }),
    makeSession({ id: "sess-two", title: "Customer risks", status: "idle", model: "model-two" }),
  ];
  const eventsBySession = {
    "sess-one": [
      { sessionId: "sess-one", seq: 1, kind: "user_message", payload: { text: "First conversation question" }, createdAt: 1 },
      { sessionId: "sess-one", seq: 2, kind: "assistant_message", payload: { text: "First conversation answer" }, createdAt: 2 },
    ],
    "sess-two": [
      { sessionId: "sess-two", seq: 1, kind: "user_message", payload: { text: "Second conversation question" }, createdAt: 1 },
      { sessionId: "sess-two", seq: 2, kind: "assistant_message", payload: { text: "Second conversation answer" }, createdAt: 2 },
    ],
  };
  const client = makeCopilotClient({ sessions, eventsBySession });
  const props = copilotProps(client, uid("copilot-srv"), uid("copilot-acc"));

  await mountWith([WorkplaceAssistantEntry, props], async ({ container, settle }) => {
    await settle();

    // Default title placeholder is localized, and the initial session's events are loaded.
    const sessionSelect = findOneByClass(container, "assistant-session-select");
    assert.equal(sessionSelect.getAttribute("aria-label"), "Select assistant conversation");
    const options = findByTag(sessionSelect, "option");
    assert.deepEqual(
      options.map((option) => collectText(option)),
      ["New conversation", "Customer risks"],
    );
    assert.match(collectText(container), /First conversation question/);
    assert.match(collectText(container), /First conversation answer/);
    assert.doesNotMatch(collectText(container), /Second conversation answer/);

    // Switching sessions loads that session's events and empties the previous ones.
    await act(async () => {
      changeNode(findOneByClass(container, "assistant-session-select"), "sess-two");
    });
    await settle();
    assert.match(collectText(container), /Second conversation question/);
    assert.match(collectText(container), /Second conversation answer/);
    assert.doesNotMatch(collectText(container), /First conversation answer/);
    const eventCalls = client.calls.filter((call) => call.method === "GET" && call.path.includes("/events?"));
    assert.equal(eventCalls.length, 2);
    assert.match(eventCalls[1].path, /sess-two\/events\?/);

    // Model selection sends a settings PATCH with the split provider/model pair.
    const modelSelect = findOneByClass(container, "assistant-model-select");
    assert.equal(modelSelect.getAttribute("aria-label"), "Select model");
    assert.equal(reactProps(modelSelect).value, "prov-alpha::model-one");
    assert.deepEqual(
      findByTag(modelSelect, "option").map((option) => collectText(option)),
      ["Provider Alpha / model-one", "Provider Alpha / model-two", "Provider Beta / model-three"],
    );
    await act(async () => {
      changeNode(modelSelect, "prov-beta::model-three");
    });
    await settle();
    const patch = client.calls.find((call) => call.method === "PATCH" && call.path === "/v1/apps/assistant/settings");
    assert.deepEqual(patch.body, { provider: "prov-beta", model: "model-three" });
    assert.equal(reactProps(findOneByClass(container, "assistant-model-select")).value, "prov-beta::model-three");

    // The configured model is reflected in the select; an unknown configured model falls back to the first option.
    const fallbackClient = makeCopilotClient({
      runtime: readyRuntime({ provider: "unknown", model: "unknown", settings: { provider: "unknown", model: "unknown" } }),
    });
    await mountWith(
      [WorkplaceAssistantEntry, copilotProps(fallbackClient, uid("copilot-srv"), uid("copilot-acc"))],
      async ({ container: fallbackContainer, settle: settleFallback }) => {
        await settleFallback();
        assert.equal(reactProps(findOneByClass(fallbackContainer, "assistant-model-select")).value, "prov-alpha::model-one");
      },
    );
  });
});

test("Workplace Copilot shows Stop instead of Send while a session is running and Stop settles the session", async () => {
  const session = makeSession({ id: "sess-running", status: "running", turnCount: 2 });
  const client = makeCopilotClient({
    sessions: [session],
    eventsBySession: {
      "sess-running": [{ sessionId: "sess-running", seq: 1, kind: "user_message", payload: { text: "Still working" }, createdAt: 1 }],
    },
  });
  const props = copilotProps(client, uid("copilot-srv"), uid("copilot-acc"));

  await mountWith([WorkplaceAssistantEntry, props], async ({ container, settle }) => {
    await settle();
    assert.equal(findByClass(container, "assistant-running-indicator").length, 1);
    assert.equal(findByClass(container, "assistant-send-btn").length, 1);
    assert.equal(findByClass(container, "assistant-stop-btn").length, 1);
    const stop = findOneByClass(container, "assistant-stop-btn");
    assert.equal(stop.getAttribute("aria-label"), "Stop generating");
    assert.equal(classNames(stop).includes("assistant-send-btn"), true);

    // Composer submit and suggested chips are blocked while generating.
    const textarea = findOneByClass(container, "assistant-textarea");
    await act(async () => {
      changeNode(textarea, "Should wait");
    });
    await act(async () => {
      submitForm(findOneByClass(container, "assistant-input-row"));
    });
    assert.equal(client.calls.filter((call) => call.method === "POST" && call.path.endsWith("/messages")).length, 0);

    await act(async () => {
      clickNode(stop);
    });
    await settle();
    const stopCall = client.calls.find((call) => call.method === "POST" && call.path === "/v1/apps/assistant/sessions/sess-running/stop");
    assert.ok(stopCall, "expected Stop to call the stop endpoint");
    assert.deepEqual(stopCall.body, { serverId: props.serverId, accountId: props.accountId, threadId: "__workplace__" });
    assert.equal(findByClass(container, "assistant-running-indicator").length, 0);
    assert.equal(findByClass(container, "assistant-stop-btn").length, 0);
    const send = findOneByClass(container, "assistant-send-btn");
    assert.equal(send.getAttribute("aria-label"), "Send prompt");
    assert.equal(reactProps(send).disabled, false);
  });
});

test("Workplace Copilot renders thread and runtime errors as two independent alerts", async () => {
  const sessions = [makeSession({ id: "sess-1" })];
  const client = makeCopilotClient({ sessions });
  let failStatus = true;
  let failEvents = true;
  const originalRequest = client.request.bind(client);
  client.request = async (method, path, body) => {
    if (method === "GET" && path === "/v1/apps/assistant/status" && failStatus) {
      failStatus = false;
      throw new Error("provider credentials rejected");
    }
    if (method === "GET" && path.includes("/events?") && failEvents && path.includes("waitMs=0")) {
      failEvents = false;
      throw new Error("session store unavailable");
    }
    return originalRequest(method, path, body);
  };
  const props = copilotProps(client, uid("copilot-srv"), uid("copilot-acc"));

  await mountWith([WorkplaceAssistantEntry, props], async ({ container, settle }) => {
    await settle();
    const alerts = findByClass(container, "workplace-copilot-alert");
    assert.equal(alerts.length, 2);
    assert.equal(
      alerts.every((alert) => alert.getAttribute("role") === "alert"),
      true,
    );
    assert.equal(
      alerts.every((alert) => classNames(alert).includes("todo-inline-error")),
      true,
    );
    const texts = alerts.map((alert) => collectText(alert));
    assert.equal(texts.includes("provider credentials rejected"), true);
    assert.equal(
      texts.some((text) => text.includes("session store unavailable")),
      true,
    );
  });
});

test("Workplace Copilot disables model switching for running sessions and unconfigured runtimes, and Retry reloads status", async () => {
  const runningRuntime = readyRuntime({ runtimeActive: true });
  const running = makeCopilotClient({ sessions: [makeSession({ id: "sess-run", status: "running" })], runtime: runningRuntime });
  await mountWith([WorkplaceAssistantEntry, copilotProps(running, uid("copilot-srv"), uid("copilot-acc"))], async ({ container, settle }) => {
    await settle();
    assert.equal(reactProps(findOneByClass(container, "assistant-model-select")).disabled, true);
  });

  const unconfiguredRuntime = readyRuntime({
    availability: "unconfigured",
    provider: "",
    model: "",
    providers: [],
    runtimeActive: false,
  });
  const unconfigured = makeCopilotClient({ runtime: unconfiguredRuntime });
  await mountWith([WorkplaceAssistantEntry, copilotProps(unconfigured, uid("copilot-srv"), uid("copilot-acc"))], async ({ container, settle }) => {
    await settle();
    assert.match(collectText(container), /Set up AI models to use the assistant/);
    assert.equal(findByClass(container, "assistant-timeline").length, 0);
    assert.equal(reactProps(findOneByClass(container, "assistant-textarea")).disabled, true);
    const chips = findByClass(container, "workplace-copilot-prompts")[0];
    assert.equal(
      findByClass(chips, "assistant-chip-btn").every((chip) => reactProps(chip).disabled === true),
      true,
    );
    assert.equal(findByClass(container, "assistant-model-select").length, 0);
  });

  // A failed status load keeps the previous unavailable runtime visible and shows the
  // error inline; Retry then reloads the runtime successfully.
  const unavailableRuntime = readyRuntime({ availability: "dsh_missing" });
  const unavailable = makeCopilotClient({ runtime: unavailableRuntime });
  await mountWith([WorkplaceAssistantEntry, copilotProps(unavailable, uid("copilot-srv"), uid("copilot-acc"))], async ({ settle }) => {
    await settle();
  });
  const beforeFailure = assistantStore.snapshot().runtime;
  assert.equal(beforeFailure?.availability, "dsh_missing");
  let attempts = 0;
  const retryingClient = makeCopilotClient();
  const originalRetryRequest = retryingClient.request.bind(retryingClient);
  retryingClient.request = async (method, path, body) => {
    if (method === "GET" && path === "/v1/apps/assistant/status") {
      attempts += 1;
      if (attempts === 1) throw new Error("status endpoint offline");
      return unavailableRuntime;
    }
    return originalRetryRequest(method, path, body);
  };
  await mountWith([WorkplaceAssistantEntry, copilotProps(retryingClient, uid("copilot-srv"), uid("copilot-acc"))], async ({ container, settle }) => {
    await settle();
    assert.equal(findByClass(container, "workplace-copilot-alert").length, 1);
    assert.match(collectText(container), /status endpoint offline/);
    assert.match(collectText(container), /DSH runtime unavailable/);
    const retryButton = findButtonByText(container, "Retry");
    assert.equal(classNames(retryButton).includes("assistant-secondary-btn"), true);
    await act(async () => {
      clickNode(retryButton);
    });
    await settle();
    assert.equal(attempts, 2);
    assert.equal(findByClass(container, "workplace-copilot-alert").length, 0);
    assert.match(collectText(container), /DSH runtime unavailable/);
    assert.equal(findByClass(container, "assistant-model-select").length, 1);
  });
});

test("Workplace Copilot header Back control invokes the supplied navigation handler", async () => {
  let backs = 0;
  const client = makeCopilotClient();
  const props = copilotProps(client, uid("copilot-srv"), uid("copilot-acc"), { onBack: () => (backs += 1) });
  await mountWith([WorkplaceAssistantEntry, props], async ({ container, settle }) => {
    await settle();
    // The header's icon-only Back control sits inside the title group and is labelled via aria-label.
    const back = findByTag(findOneByClass(container, "workplace-copilot-title-group"), "button")[0];
    assert.equal(back.getAttribute("aria-label"), "Back to Workplace");
    await act(async () => {
      clickNode(back);
    });
    assert.equal(backs, 1);
  });
});
