// The right-side panel a chat opens from its header: the AI Assistant, the chat's
// Todo list and its Daily report. All three read from the standalone
// `apps-service` over HTTP, so this file answers that service's routes with fixed
// data exactly as an offline run has to (see workplace-scenes.mjs). Every other
// outside address stays unreachable (capture.spec.mjs blocks it).
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

/** The address the UI's apps client uses in browser mode; see src/apps/client.ts. */
const APPS_SERVICE = "http://127.0.0.1:6180";

/** `FIXED_TIME`'s day in the scenes' UTC time zone, which the report panel calls today. */
const TODAY = "2023-11-14";

/** The chat whose panel each scene opens. */
const CHAT = "sim_mei";

/** The assistant's runtime, ready so the panel shows the conversation rather than its setup hint. */
const ASSISTANT_RUNTIME = {
  availability: "ready",
  dshHome: "~/.dsh",
  workspaceDir: "~/.dsh/workspace",
  provider: "deepseek",
  model: "deepseek-v4.1-flash",
  providers: [{ id: "deepseek", displayName: "DeepSeek", models: ["deepseek-v4.1-flash"] }],
  runtimeActive: false,
  settings: {},
};

const SESSION = {
  id: "session-1",
  dshSessionId: "dsh-session-1",
  serverId: ACCOUNT.id,
  accountId: ACCOUNT.id,
  threadId: CHAT,
  title: "Lunch plans with Mei",
  status: "idle",
  provider: "deepseek",
  model: "deepseek-v4.1-flash",
  cwd: "~/.dsh/workspace",
  turnCount: 1,
  createdAt: Date.parse(`${TODAY}T09:02:00Z`),
  updatedAt: Date.parse(`${TODAY}T09:04:00Z`),
};

/** One finished turn: the question, then the answer with the reasoning it showed. */
const SESSION_EVENTS = [
  {
    sessionId: SESSION.id,
    seq: 1,
    kind: "user_message",
    payload: { text: "What did Mei and I settle for lunch?", contextCount: 3 },
    createdAt: Date.parse(`${TODAY}T09:03:00Z`),
  },
  {
    sessionId: SESSION.id,
    seq: 2,
    kind: "assistant_message",
    payload: {
      text: "You settled on noon on Saturday. Mei booked the place near the station, so the meeting point is the station entrance.",
      reasoning: "Read the last three messages of the chat.",
      model: "deepseek-v4.1-flash",
    },
    createdAt: Date.parse(`${TODAY}T09:03:30Z`),
  },
];

const CHAT_TODOS = [
  {
    id: "todo-1",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    threadId: CHAT,
    text: "Confirm Saturday lunch with Mei",
    completed: false,
    sourceSenderName: "Mei Chen",
    createdAt: Date.parse(`${TODAY}T08:10:00Z`),
    updatedAt: Date.parse(`${TODAY}T08:10:00Z`),
  },
  {
    id: "todo-2",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    threadId: CHAT,
    text: "Send Mei the station entrance pin",
    completed: true,
    createdAt: Date.parse(`${TODAY}T07:40:00Z`),
    updatedAt: Date.parse(`${TODAY}T08:35:00Z`),
  },
];

/**
 * A report in the shape the Host stores: Markdown with the three sections the
 * prompt asks for, parsed by src/apps/report/report-sections.ts.
 */
function reportContent({ summary, points, todos }) {
  return ["## 一句话总结", summary, "", "## 重点内容", ...points.map((point) => `- ${point}`), "", "## 可能待办", ...todos.map((todo) => `- [ ] ${todo}`)].join(
    "\n",
  );
}

const CHAT_REPORT = {
  serverId: ACCOUNT.id,
  accountId: ACCOUNT.id,
  threadId: CHAT,
  threadName: "Mei Chen",
  kind: "direct",
  day: TODAY,
  generation: 1,
  content: reportContent({
    summary: "Mei and you settled on lunch at noon on Saturday near the station.",
    points: ["Mei Chen: booked the place near the station for lunch on Saturday at noon.", "Mei Chen: asked where to meet, so the station entrance works."],
    todos: ["Confirm the headcount before Saturday.", "Share the reservation time with Mei."],
  }),
  createdAt: Date.parse(`${TODAY}T09:15:00Z`),
  updatedAt: Date.parse(`${TODAY}T09:15:00Z`),
};

/** Answers the apps-service routes the side panels read, and nothing else. */
async function serveAppsService(page, { session = SESSION, events = SESSION_EVENTS, todos = CHAT_TODOS, reports = [CHAT_REPORT] } = {}) {
  await page.route(`${APPS_SERVICE}/**`, async (route) => {
    const request = route.request();
    const { pathname } = new URL(request.url());
    const json = (status, body) =>
      route.fulfill({
        status,
        contentType: "application/json",
        // The page is served from another origin, so a fulfilled reply needs CORS.
        headers: { "access-control-allow-origin": "*", "cache-control": "no-store" },
        body: JSON.stringify(body),
      });

    if (request.method() === "GET" && pathname === "/v1/apps/assistant/status") {
      return json(200, ASSISTANT_RUNTIME);
    }
    if (request.method() === "GET" && pathname === "/v1/apps/assistant/sessions") {
      return json(200, { sessions: [session] });
    }
    if (request.method() === "GET" && pathname === `/v1/apps/assistant/sessions/${session.id}/events`) {
      return json(200, { session, events, latestSeq: events.at(-1)?.seq ?? 0 });
    }
    if (request.method() === "GET" && pathname === "/v1/apps/todo/items") {
      return json(200, { items: todos });
    }
    if (request.method() === "GET" && pathname === "/v1/apps/report/reports") {
      return json(200, { reports });
    }
    return json(404, { error: { code: "not_found", message: "not found" } });
  });
}

/** The hub's chat data, with the apps-service answered beside it. */
async function chatWorld(sim) {
  return await standardWorld(sim);
}

/** The chat the panel sits beside, ready before an action opens the panel. */
async function openChat({ page, expect }) {
  await expect(page.getByText("I booked the place near the station")).toBeVisible();
}

export const sidePanelScenes = [
  {
    name: "side-panel-assistant",
    route: "chat",
    description:
      "The AI Assistant panel opened from the chat header beside Mei Chen's chat, with the session selector and a finished answer that offers Copy, Insert into chat and Add to Todo.",
    viewports: ["desktop"],
    setup: chatWorld,
    prepare: ({ page }) => serveAppsService(page),
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: openChat,
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "AI Assistant" }).click();
      const panel = page.locator(".side-panel");
      await expect(panel).toHaveAttribute("aria-label", "AI Assistant");
      await expect(panel.getByRole("combobox", { name: "Select assistant conversation" })).toHaveValue(SESSION.id);
      await expect(panel.getByText("What did Mei and I settle for lunch?")).toBeVisible();
      await expect(panel.getByText("Included 3 chat messages")).toBeVisible();
      await expect(panel.getByText("Thinking")).toBeVisible();
      await expect(panel.getByText(/Mei booked the place near the station/)).toBeVisible();
      await expect(panel.getByRole("button", { name: "Copy" })).toBeEnabled();
      await expect(panel.getByRole("button", { name: "Insert into chat" })).toBeEnabled();
      await expect(panel.getByRole("button", { name: "Add to Todo" })).toBeEnabled();
    },
  },
  {
    name: "side-panel-todo",
    route: "chat",
    description:
      "The Todo panel opened from the chat header's apps menu beside Mei Chen's chat, with the add field, the pending todo it collected from the chat and the completed one below it.",
    viewports: ["desktop"],
    setup: chatWorld,
    prepare: ({ page }) => serveAppsService(page),
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: openChat,
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Apps" }).click();
      await page.getByRole("menuitem", { name: "Todo" }).click();
      const panel = page.locator(".side-panel");
      await expect(panel).toHaveAttribute("aria-label", "Todo");
      await expect(panel.getByRole("textbox", { name: "Add a todo…" })).toBeVisible();
      await expect(panel.getByRole("region", { name: "Pending todos" })).toHaveCount(1);
      await expect(panel.getByText("Todo (1)")).toBeVisible();
      await expect(panel.getByText("Confirm Saturday lunch with Mei")).toBeVisible();
      await expect(panel.getByText("From Mei Chen")).toBeVisible();
      await expect(panel.getByText("Completed (1)")).toBeVisible();
      await expect(panel.getByText("Send Mei the station entrance pin")).toBeVisible();
    },
  },
  {
    name: "side-panel-report",
    route: "chat",
    description:
      "The Daily report panel opened from the chat header's apps menu beside Mei Chen's chat, with today's report, its regenerate action and the possible todos it offers to add.",
    viewports: ["desktop"],
    setup: chatWorld,
    prepare: ({ page }) => serveAppsService(page),
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: openChat,
    actions: async ({ page, expect }) => {
      await page.getByRole("button", { name: "Apps" }).click();
      await page.getByRole("menuitem", { name: "Daily report" }).click();
      const panel = page.locator(".side-panel");
      await expect(panel).toHaveAttribute("aria-label", "Daily report");
      await expect(panel.locator(".report-day")).toHaveText(TODAY);
      await expect(panel.getByRole("button", { name: "Regenerate" })).toBeEnabled();
      await expect(panel.locator(".report-meta")).toHaveText("Updated 09:15 · v1");
      await expect(panel.getByRole("heading", { name: "Summary" })).toBeVisible();
      await expect(panel.getByRole("heading", { name: "Key points" })).toBeVisible();
      await expect(panel.getByRole("heading", { name: "Possible todos" })).toBeVisible();
      await expect(panel.getByRole("button", { name: "Add to todo" }).first()).toBeEnabled();
    },
  },
];
