import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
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

const { assistantStore } = await import("../src/apps/assistant/assistant-store.ts");
const { AssistantTimeline } = await import("../src/apps/assistant/assistant-timeline.tsx");
const { assistantApp } = await import("../src/apps/assistant/index.ts");

function createFakeClient(handlers) {
  const calls = [];
  return {
    calls,
    async request(method, path, body) {
      calls.push({ method, path, body });
      return handlers(method, path, body, calls.length);
    },
  };
}

test("assistantStore stages quote via messageAction, creates session, sends prompt with chatContext, and settles afterSeq poll", async () => {
  const scope = { serverId: "srv-1", accountId: "acc-1", threadId: "group-test@chatroom" };
  let opened = false;
  await assistantApp.messageAction.execute({
    scope,
    message: {
      id: "msg-10",
      accountId: "acc-1",
      threadId: scope.threadId,
      serverId: "100",
      senderId: "alice",
      type: 1,
      direction: "incoming",
      body: "Can we launch Friday?",
      createdAt: "2026-12-20T01:00:00Z",
      mentions: { all: false, users: [] },
      version: "1",
      media: [],
    },
    senderName: "Alice",
    client: createFakeClient(() => {
      throw new Error("should not call backend when staging quote");
    }),
    openApp: () => {
      opened = true;
    },
  });

  assert.equal(opened, true);
  assert.deepEqual(assistantStore.forScope(assistantStore.snapshot(), scope).stagedQuote, {
    messageId: "msg-10",
    senderName: "Alice",
    text: "Can we launch Friday?",
  });

  const session = {
    id: "sess-1",
    dshSessionId: "aw-1",
    serverId: scope.serverId,
    accountId: scope.accountId,
    threadId: scope.threadId,
    title: "New conversation",
    status: "idle",
    provider: "qianfan-2",
    model: "deepseek-v4.1-flash-1214",
    cwd: "/tmp/ws",
    turnCount: 0,
    createdAt: 1,
    updatedAt: 1,
  };

  const client = createFakeClient((method, path, body) => {
    if (method === "POST" && path === "/v1/apps/assistant/sessions") {
      return { session };
    }
    if (method === "POST" && path === "/v1/apps/assistant/sessions/sess-1/messages") {
      assert.equal(body.quotedMessage.messageId, "msg-10");
      assert.equal(body.chatContext.length, 1);
      return {
        session: { ...session, status: "running", turnCount: 1, title: "Draft reply" },
        event: {
          sessionId: "sess-1",
          seq: 1,
          kind: "user_message",
          payload: { text: body.text, quotedMessage: body.quotedMessage, contextCount: 1 },
          createdAt: 2,
        },
      };
    }
    if (method === "GET" && path.startsWith("/v1/apps/assistant/sessions/sess-1/events?")) {
      assert.match(path, /afterSeq=1/);
      return {
        session: { ...session, status: "idle", turnCount: 1, title: "Draft reply" },
        events: [
          {
            sessionId: "sess-1",
            seq: 2,
            kind: "assistant_message",
            payload: { text: "Friday works well!" },
            createdAt: 3,
          },
        ],
        latestSeq: 2,
      };
    }
    throw new Error(`unexpected request: ${method} ${path}`);
  });

  const ok = await assistantStore.sendPrompt(client, scope, "Draft reply", [{ senderName: "Alice", isSelf: false, text: "Can we launch Friday?" }]);
  assert.equal(ok, true);

  // Let the async poll loop complete one iteration.
  await new Promise((resolve) => setTimeout(resolve, 10));

  const threadState = assistantStore.forScope(assistantStore.snapshot(), scope);
  assert.equal(threadState.stagedQuote, null);
  assert.equal(threadState.events.length, 2);
  assert.equal(threadState.events[1].kind, "assistant_message");
  assert.equal(threadState.events[1].payload.text, "Friday works well!");
  assert.equal(threadState.sessions[0].status, "idle");

  // Scope isolation check.
  const otherScope = { serverId: "srv-1", accountId: "acc-1", threadId: "other-chat" };
  assert.equal(assistantStore.forScope(assistantStore.snapshot(), otherScope).events.length, 0);
});

test("AssistantTimeline shows a friendly setup CTA for BYOK unconfigured and keeps existing history visible", () => {
  const scope = { serverId: "srv-2", accountId: "acc-2", threadId: "chat-2" };
  const client = createFakeClient(() => ({}));
  const runtime = {
    availability: "unconfigured",
    engine: "byok",
    dshHome: "/tmp/.dsh",
    workspaceDir: "/tmp/ws",
    provider: "",
    model: "",
    providers: [],
    runtimeActive: false,
    settings: {},
  };
  const emptyHtml = renderToStaticMarkup(
    createElement(AssistantTimeline, {
      scope,
      client,
      conversationTitle: "Project Room",
      events: [],
      running: false,
      loading: false,
      runtime,
      resolvingRequestIds: [],
      onQuickPrompt: () => {},
      onRetryStatus: () => {},
    }),
  );
  assert.match(emptyHtml, /Set up AI models to use the assistant/);
  assert.match(emptyHtml, /Open Settings/);
  assert.match(emptyHtml, /assistant-setup-empty/);
  assert.doesNotMatch(emptyHtml, /DSH runtime unavailable/);
  assert.doesNotMatch(emptyHtml, /Install @deepseek-ai\/dsh/);

  const historyHtml = renderToStaticMarkup(
    createElement(AssistantTimeline, {
      scope,
      client,
      conversationTitle: "Project Room",
      events: [
        {
          sessionId: "sess-9",
          seq: 1,
          kind: "user_message",
          payload: { text: "Summarize yesterday" },
          createdAt: 1,
        },
        {
          sessionId: "sess-9",
          seq: 2,
          kind: "assistant_message",
          payload: { text: "Yesterday shipped the settings tab." },
          createdAt: 2,
        },
      ],
      running: false,
      loading: false,
      runtime,
      resolvingRequestIds: [],
      onQuickPrompt: () => {},
      onRetryStatus: () => {},
    }),
  );
  assert.match(historyHtml, /Yesterday shipped the settings tab\./);
  assert.match(historyHtml, /assistant-setup-banner/);
  assert.match(historyHtml, /Open Settings/);
  assert.doesNotMatch(historyHtml, /DSH runtime unavailable/);
});

test("AssistantTimeline renders a ready BYOK state and the panel exposes provider/model controls", () => {
  const scope = { serverId: "srv-2", accountId: "acc-2", threadId: "chat-2" };
  const client = createFakeClient(() => ({}));
  const provider = { id: "p1", displayName: "DeepSeek", models: ["deepseek-chat", "deepseek-reasoner"] };
  const runtime = {
    availability: "ready",
    engine: "byok",
    dshHome: "/tmp/.dsh",
    workspaceDir: "/tmp/ws",
    provider: "p1",
    model: "deepseek-chat",
    providers: [provider],
    runtimeActive: false,
    settings: {},
  };
  const emptyHtml = renderToStaticMarkup(
    createElement(AssistantTimeline, {
      scope,
      client,
      conversationTitle: "Project Room",
      events: [],
      running: false,
      loading: false,
      runtime,
      resolvingRequestIds: [],
      onQuickPrompt: () => {},
      onRetryStatus: () => {},
    }),
  );
  assert.match(emptyHtml, /AI Assistant/);
  assert.doesNotMatch(emptyHtml, /assistant-setup-empty/);
  assert.doesNotMatch(emptyHtml, /Set up AI models/);

  const chatBridge = { isGroup: true, getRecentMessages: () => [], insertDraft: () => {} };
  const promptHtml = renderToStaticMarkup(
    createElement(AssistantTimeline, {
      scope,
      client,
      chatBridge,
      conversationTitle: "Project Room",
      events: [],
      running: false,
      loading: false,
      runtime,
      resolvingRequestIds: [],
      onQuickPrompt: () => {},
      onRetryStatus: () => {},
    }),
  );
  assert.match(promptHtml, /Summarize chat/);
  assert.doesNotMatch(promptHtml, /assistant-setup-empty/);

  const panelSrc = readFileSync(fileURLToPath(new URL("../src/apps/assistant/assistant-panel.tsx", import.meta.url)), "utf8");
  assert.match(panelSrc, /provider\.displayName.*model/);
  assert.match(panelSrc, /value=\{selectedModelValue\}/);
  assert.match(panelSrc, /assistantStore\.updateModel\(client, provider, model\)/);
});

test("AssistantTimeline renders unavailable state, quick chips, and approval cards safely", () => {
  const scope = { serverId: "srv-1", accountId: "acc-1", threadId: "chat-1" };
  const client = createFakeClient(() => ({}));

  const unavailableHtml = renderToStaticMarkup(
    createElement(AssistantTimeline, {
      scope,
      client,
      conversationTitle: "Project Room",
      events: [],
      running: false,
      loading: false,
      runtime: {
        availability: "dsh_missing",
        reason: "DSH CLI executable not found.",
        dshHome: "/tmp/.dsh",
        workspaceDir: "/tmp/ws",
        provider: "deepseek-official",
        model: "deepseek-chat",
        providers: [],
        runtimeActive: false,
        settings: {},
      },
      resolvingRequestIds: [],
      onQuickPrompt: () => {},
      onRetryStatus: () => {},
    }),
  );
  assert.match(unavailableHtml, /DSH runtime unavailable/);
  assert.match(unavailableHtml, /Install @deepseek-ai\/dsh and configure a provider to enable the AI Assistant\./);

  const emptyHtml = renderToStaticMarkup(
    createElement(AssistantTimeline, {
      scope,
      client,
      chatBridge: { isGroup: true, getRecentMessages: () => [], insertDraft: () => {} },
      conversationTitle: "Project Room",
      events: [],
      running: false,
      loading: false,
      runtime: null,
      resolvingRequestIds: [],
      onQuickPrompt: () => {},
      onRetryStatus: () => {},
    }),
  );
  assert.match(emptyHtml, /Summarize chat/);
  assert.match(emptyHtml, /Draft a reply/);
  assert.match(emptyHtml, /Extract todos/);

  const approvalHtml = renderToStaticMarkup(
    createElement(AssistantTimeline, {
      scope,
      client,
      chatBridge: { isGroup: true, getRecentMessages: () => [], insertDraft: () => {} },
      conversationTitle: "Project Room",
      events: [
        {
          sessionId: "sess-1",
          seq: 1,
          kind: "approval_request",
          payload: { requestId: "req-1", toolName: "bash", reason: "Read workspace file" },
          createdAt: 1,
        },
        {
          sessionId: "sess-1",
          seq: 2,
          kind: "assistant_message",
          payload: { text: "**Summary** ready <script>alert(1)</script>" },
          createdAt: 2,
        },
      ],
      running: false,
      loading: false,
      runtime: null,
      resolvingRequestIds: [],
      onQuickPrompt: () => {},
      onRetryStatus: () => {},
    }),
  );
  assert.match(approvalHtml, /Allow once/);
  assert.match(approvalHtml, /Deny/);
  assert.match(approvalHtml, /Insert into chat/);
  assert.match(approvalHtml, /&lt;script&gt;alert\(1\)&lt;\/script&gt;/);
  assert.doesNotMatch(approvalHtml, /<script>/);
});
