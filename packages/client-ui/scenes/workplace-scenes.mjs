// The Workplace hub and the apps it hosts. The apps read from the standalone
// `apps-service` over HTTP; the scenes are offline, so this file answers that
// service's routes with fixed data instead of starting a second process. Every
// other outside address stays unreachable (capture.spec.mjs blocks it).
import { ACCOUNT } from "./accounts.mjs";
import { FIXED_TIME, standardWorld } from "./shared.mjs";

/** The address the UI's apps client uses in browser mode; see src/apps/client.ts. */
const APPS_SERVICE = "http://127.0.0.1:6180";

/** `FIXED_TIME`'s day in the scenes' UTC time zone, which the report view calls today. */
const TODAY = "2023-11-14";
const YESTERDAY = "2023-11-13";

/**
 * A report in the shape the Host stores: Markdown with the three sections the
 * prompt asks for, parsed by src/apps/report/report-sections.ts.
 */
function reportContent({ summary, points, todos }) {
  return ["## 一句话总结", summary, "", "## 重点内容", ...points.map((point) => `- ${point}`), "", "## 可能待办", ...todos.map((todo) => `- [ ] ${todo}`)].join(
    "\n",
  );
}

function reportDocument({ day = TODAY, threadId = "", threadName = "", kind = "all", generation = 1, content }) {
  const updatedAt = Date.parse(`${day}T09:15:00Z`);
  return {
    serverId: "",
    accountId: ACCOUNT.id,
    threadId,
    threadName,
    kind,
    day,
    content,
    generation,
    createdAt: updatedAt,
    updatedAt,
  };
}

const OVERALL_TODAY = reportDocument({
  content: reportContent({
    summary: "Mei locked in lunch on Saturday and Daniel's draft is ready to review.",
    points: [
      "Mei Chen: booked the place near the station for lunch on Saturday at noon.",
      "Daniel Park: shared the draft and left a few comments in the doc.",
      "Weekend trip: Mei can take her car and seats four, so nobody else needs to drive.",
    ],
    todos: ["Confirm the final headcount for Saturday's lunch with Daniel.", "Work through Daniel's comments in the draft."],
  }),
  generation: 2,
});

const OVERALL_YESTERDAY = reportDocument({
  day: YESTERDAY,
  generation: 1,
  content: reportContent({
    summary: "A short day: one lunch plan and a document handed over for review.",
    points: ["Daniel Park: finished the first draft of the shared document.", "Mei Chen: proposed meeting near the station on Saturday."],
    todos: ["Read the draft before the weekend."],
  }),
});

const DIRECT_YESTERDAY = reportDocument({
  day: YESTERDAY,
  threadId: "sim_daniel",
  threadName: "Daniel Park",
  kind: "direct",
  content: reportContent({
    summary: "Daniel delivered the draft and asked for comments by Friday.",
    points: ["Daniel Park: the draft is ready for review.", "Daniel Park: comments are inline in the document."],
    todos: ["Leave comments on the draft by Friday."],
  }),
});

const GROUP_YESTERDAY = reportDocument({
  day: YESTERDAY,
  threadId: "weekend-trip",
  threadName: "Weekend trip",
  kind: "group",
  content: reportContent({
    summary: "The group settled who drives and when to leave.",
    points: ["Weekend trip: Daniel Park can take his car, which fits four.", "Weekend trip: the group agreed to leave on Saturday morning."],
    todos: ["Share the departure time in the group once the car is confirmed."],
  }),
});

const REPORTS = [OVERALL_TODAY, OVERALL_YESTERDAY, DIRECT_YESTERDAY, GROUP_YESTERDAY];

const AT_TODAY = Date.parse(`${TODAY}T08:15:00Z`);
const AT_YESTERDAY = Date.parse(`${YESTERDAY}T11:30:00Z`);

export const FILES_FIXTURE = [
  {
    id: "file-1",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    threadId: "sim_mei",
    messageId: "msg-file-1",
    fileName: "trip-itinerary.pdf",
    fileExt: "pdf",
    category: "pdf",
    fileSize: 4096,
    senderName: "Mei Chen",
    direction: "incoming",
    messageAt: AT_TODAY,
    isStarred: true,
    isArchived: false,
    isRecalled: false,
    createdAt: AT_TODAY,
    updatedAt: AT_TODAY,
  },
  {
    id: "file-2",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    threadId: "sim_daniel",
    messageId: "msg-file-2",
    fileName: "weekend-budget.xlsx",
    fileExt: "xlsx",
    category: "spreadsheet",
    fileSize: 8192,
    senderName: "Daniel Park",
    direction: "incoming",
    messageAt: AT_YESTERDAY,
    isStarred: false,
    isArchived: true,
    archiveRelPath: `${ACCOUNT.id}/2023-11/weekend-budget.xlsx`,
    isRecalled: false,
    createdAt: AT_YESTERDAY,
    updatedAt: AT_YESTERDAY,
  },
];

export const LINKS_FIXTURE = [
  {
    id: "link-1",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    threadId: "sim_mei",
    messageId: "msg-link-1",
    url: "http://mp.weixin.qq.com/s/simulator-article",
    normalizedUrl: "https://mp.weixin.qq.com/s/simulator-article",
    domain: "mp.weixin.qq.com",
    sourceKind: "wechat_article",
    title: "Morning light on the ridge path",
    description: "A walk along the ridge trail and what to pack.",
    accountName: "Weekend Notes",
    senderName: "Mei Chen",
    messageAt: AT_TODAY,
    isRead: false,
    isStarred: true,
    tags: ["trails"],
    aiSummary: "A short guide to the ridge walk and its viewpoints.",
    isRecalled: false,
    createdAt: AT_TODAY,
    updatedAt: AT_TODAY,
  },
  {
    id: "link-2",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    threadId: "sim_daniel",
    messageId: "msg-link-2",
    url: "https://example.com/weekend-guide",
    normalizedUrl: "https://example.com/weekend-guide",
    domain: "example.com",
    sourceKind: "web_link",
    title: "Weekend trail guide",
    description: "Trail conditions and parking notes.",
    senderName: "Daniel Park",
    messageAt: AT_YESTERDAY,
    isRead: true,
    isStarred: false,
    tags: ["trails", "weekend"],
    isRecalled: false,
    createdAt: AT_YESTERDAY,
    updatedAt: AT_YESTERDAY,
  },
];

export const NOTES_FIXTURE = [
  {
    id: "note-1",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    threadId: "sim_mei",
    title: "Lunch plans",
    contentMd: "Book the place near the station for Saturday at noon.\nConfirm the headcount with Daniel.",
    tags: ["lunch", "weekend"],
    pinned: true,
    createdAt: AT_TODAY,
    updatedAt: AT_TODAY,
  },
  {
    id: "note-2",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    threadId: "__workplace__",
    title: "Follow up",
    contentMd: "Ask Daniel about the draft comments.",
    tags: ["work"],
    pinned: false,
    sourceMessageId: "msg-note-2",
    createdAt: AT_YESTERDAY,
    updatedAt: AT_YESTERDAY,
  },
];

export const LLM_FIXTURE = {
  catalog: {
    presets: [
      {
        id: "deepseek",
        displayName: "DeepSeek",
        kind: "openai_compat",
        baseUrl: "https://api.deepseek.com/v1",
        requiresApiKey: true,
        models: ["deepseek-chat", "deepseek-reasoner"],
      },
      {
        id: "dashscope",
        displayName: "通义千问 DashScope",
        kind: "openai_compat",
        baseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        requiresApiKey: true,
        models: ["qwen-plus", "qwen-max", "qwen-turbo"],
      },
      {
        id: "moonshot",
        displayName: "Kimi Moonshot",
        kind: "openai_compat",
        baseUrl: "https://api.moonshot.cn/v1",
        requiresApiKey: true,
        models: ["moonshot-v1-8k", "moonshot-v1-32k"],
      },
      {
        id: "ark",
        displayName: "火山方舟 / Doubao",
        kind: "openai_compat",
        baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
        requiresApiKey: true,
        models: [],
      },
      {
        id: "openai",
        displayName: "OpenAI",
        kind: "openai_compat",
        baseUrl: "https://api.openai.com/v1",
        requiresApiKey: true,
        models: [],
      },
      {
        id: "anthropic",
        displayName: "Claude / Anthropic",
        kind: "anthropic",
        baseUrl: "https://api.anthropic.com",
        requiresApiKey: true,
        models: ["claude-sonnet-4-5"],
      },
      {
        id: "ollama",
        displayName: "Ollama",
        kind: "ollama",
        baseUrl: "http://127.0.0.1:11434/v1",
        requiresApiKey: false,
        models: ["qwen2.5"],
      },
      { id: "custom", displayName: "Custom", kind: "openai_compat", baseUrl: "", requiresApiKey: true, models: [] },
    ],
  },
  providers: {
    providers: [
      {
        id: "p1",
        kind: "openai_compat",
        presetId: "deepseek",
        displayName: "DeepSeek work",
        baseUrl: "https://api.deepseek.com/v1",
        hasApiKey: true,
        apiKeyHint: "sk-…abcd",
        defaultModel: "deepseek-chat",
        models: ["deepseek-chat", "deepseek-reasoner"],
        enabled: true,
        createdAt: 1,
        updatedAt: 1,
      },
      {
        id: "p2",
        kind: "ollama",
        presetId: "ollama",
        displayName: "Local Ollama",
        baseUrl: "http://127.0.0.1:11434/v1",
        hasApiKey: false,
        apiKeyHint: "",
        defaultModel: "qwen2.5",
        models: ["qwen2.5"],
        enabled: true,
        createdAt: 1,
        updatedAt: 1,
      },
    ],
  },
  settings: {
    activeEngine: "byok",
    effectiveEngine: "byok",
    availability: "ready",
    defaultProviderId: "p1",
    defaultModel: "deepseek-chat",
    dsh: { detected: true, dshPath: "/opt/homebrew/bin/dsh" },
  },
};

export const TODAY_SUMMARY_FIXTURE = {
  serverId: ACCOUNT.id,
  accountId: ACCOUNT.id,
  dueTodos: [
    {
      id: "todo-due-1",
      serverId: ACCOUNT.id,
      accountId: ACCOUNT.id,
      threadId: "sim_daniel",
      text: "Read the draft before the weekend",
      completed: false,
      sourceSenderName: "Daniel Park",
      dueAt: AT_TODAY,
      priority: "normal",
      updatedAt: AT_TODAY,
    },
    {
      id: "todo-due-2",
      serverId: ACCOUNT.id,
      accountId: ACCOUNT.id,
      threadId: "sim_mei",
      text: "Confirm the final headcount for Saturday's lunch",
      completed: false,
      sourceSenderName: "Mei Chen",
      dueAt: AT_YESTERDAY,
      priority: "high",
      updatedAt: AT_YESTERDAY,
    },
  ],
  overdueCount: 1,
  dueFollowups: [
    {
      serverId: ACCOUNT.id,
      accountId: ACCOUNT.id,
      threadId: "sim_mei",
      kind: "direct",
      displayName: "Mei Chen",
      company: "Northwind Studio",
      stage: "Follow-up",
      pinnedNote: "Confirm Saturday lunch headcount",
      nextFollowupAt: AT_TODAY,
    },
  ],
  workCircleCount: 3,
  recentFiles: FILES_FIXTURE.map(({ id, threadId, fileName, fileExt, category, senderName, messageAt }) => ({
    id,
    threadId,
    fileName,
    fileExt,
    category,
    senderName,
    messageAt,
  })),
  unreadLinks: LINKS_FIXTURE.filter((link) => !link.isRead).map(
    ({ id, threadId, url, domain, sourceKind, title, description, senderName, aiSummary, isStarred, messageAt }) => ({
      id,
      threadId,
      url,
      domain,
      sourceKind,
      title,
      description,
      senderName,
      aiSummary,
      isStarred,
      messageAt,
    }),
  ),
  todayReport: OVERALL_TODAY,
  yesterdayReport: OVERALL_YESTERDAY,
};

export const ASSISTANT_FIXTURE = {
  runtime: {
    availability: "ready",
    engine: "byok",
    dshHome: "/tmp/.dsh",
    workspaceDir: "/tmp/ws",
    provider: "prov-alpha",
    model: "model-one",
    providers: [{ id: "prov-alpha", displayName: "Provider Alpha", models: ["model-one", "model-two"] }],
    runtimeActive: false,
    settings: { provider: "prov-alpha", model: "model-one" },
  },
  sessions: [],
};

/** Answers the apps-service routes the Workplace screens read, and nothing else. */
export async function serveAppsService(
  page,
  {
    reports = REPORTS,
    todos = [],
    files = [],
    links = [],
    notes = [],
    llm = null,
    cursors = [],
    todaySummary = TODAY_SUMMARY_FIXTURE,
    assistant = ASSISTANT_FIXTURE,
  } = {},
) {
  const savedCursors = new Map(cursors.map((cursor) => [`${cursor.serverId}:${cursor.accountId}:${cursor.threadId}`, cursor]));
  await page.route(`${APPS_SERVICE}/**`, async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const { pathname } = url;
    const params = url.searchParams;
    const method = request.method();
    const json = (status, body) =>
      route.fulfill({
        status,
        contentType: "application/json",
        // The page is served from another origin, so a fulfilled reply needs CORS.
        headers: { "access-control-allow-origin": "*", "cache-control": "no-store" },
        body: JSON.stringify(body),
      });

    if (method === "GET" && pathname === "/v1/apps/report/reports") {
      return json(200, { reports: reports.map((report) => ({ ...report, serverId: ACCOUNT.id })) });
    }
    if (method === "GET" && pathname === "/v1/apps/report/reports/today") {
      return json(200, { report: OVERALL_TODAY });
    }
    if (method === "GET" && pathname === "/v1/apps/assistant/today-summary") {
      return json(200, todaySummary);
    }
    if (method === "GET" && pathname === "/v1/apps/assistant/status") {
      return json(200, assistant.runtime);
    }
    if (method === "GET" && pathname === "/v1/apps/assistant/sessions") {
      return json(200, { sessions: assistant.sessions });
    }
    if (method === "GET" && pathname === "/v1/apps/todo/items") {
      return json(200, { items: todos });
    }
    if (method === "GET" && pathname === "/v1/apps/files/items") {
      const threadId = params.get("threadId");
      const category = params.get("category");
      const query = (params.get("q") ?? "").trim().toLowerCase();
      const starred = params.get("starred");
      const archived = params.get("archived");
      const items = files.filter(
        (item) =>
          (!threadId || item.threadId === threadId) &&
          (!category || item.category === category) &&
          (!query || item.fileName.toLowerCase().includes(query)) &&
          (starred == null || item.isStarred === (starred === "true")) &&
          (archived == null || item.isArchived === (archived === "true")),
      );
      return json(200, { items });
    }
    if (method === "GET" && pathname === "/v1/apps/files/stats") {
      const threadId = params.get("threadId");
      const scoped = files.filter((item) => !threadId || item.threadId === threadId);
      const byCategory = { pdf: 0, document: 0, spreadsheet: 0, presentation: 0, archive: 0, other: 0 };
      for (const item of scoped) byCategory[item.category] = (byCategory[item.category] ?? 0) + 1;
      return json(200, {
        total: scoped.length,
        archived: scoped.filter((item) => item.isArchived).length,
        starred: scoped.filter((item) => item.isStarred).length,
        byCategory,
      });
    }
    if (method === "GET" && pathname === "/v1/apps/indexer/cursors") {
      return json(200, { cursors: [...savedCursors.values()] });
    }
    if (method === "PUT" && pathname === "/v1/apps/indexer/cursors") {
      const body = request.postDataJSON();
      const cursor = { ...body, updatedAt: Date.parse(FIXED_TIME) };
      savedCursors.set(`${body.serverId}:${body.accountId}:${body.threadId}`, cursor);
      return json(200, { cursor });
    }
    if (method === "POST" && pathname === "/v1/apps/indexer/ingest") {
      return json(200, { upsertedFiles: 0, upsertedLinks: 0, markedRecalled: 0 });
    }
    if (method === "GET" && pathname === "/v1/apps/links/items") {
      const threadId = params.get("threadId");
      const sourceKind = params.get("sourceKind");
      const query = (params.get("q") ?? "").trim().toLowerCase();
      const tag = params.get("tag");
      const unreadOnly = params.get("unreadOnly") === "true";
      const starred = params.get("starred") === "true";
      const items = links.filter(
        (item) =>
          (!threadId || item.threadId === threadId) &&
          (!sourceKind || item.sourceKind === sourceKind) &&
          (!tag || item.tags.includes(tag)) &&
          (!unreadOnly || !item.isRead) &&
          (!starred || item.isStarred) &&
          (!query || `${item.title} ${item.description ?? ""} ${item.domain ?? ""}`.toLowerCase().includes(query)),
      );
      return json(200, { items });
    }
    if (method === "GET" && pathname === "/v1/apps/notes/items") {
      const threadId = params.get("threadId");
      const tag = params.get("tag");
      const query = (params.get("q") ?? "").trim().toLowerCase();
      const items = notes.filter(
        (item) =>
          (!threadId || item.threadId === threadId) &&
          (!tag || item.tags.includes(tag)) &&
          (!query || `${item.title} ${item.contentMd} ${item.tags.join(" ")}`.toLowerCase().includes(query)),
      );
      return json(200, { items });
    }
    if (llm && method === "GET" && pathname === "/v1/apps/llm/catalog") {
      return json(200, llm.catalog);
    }
    if (llm && method === "GET" && pathname === "/v1/apps/llm/providers") {
      return json(200, llm.providers);
    }
    if (llm && method === "GET" && pathname === "/v1/apps/llm/settings") {
      return json(200, llm.settings);
    }
    return json(404, { error: { code: "not_found", message: "not found" } });
  });
}

/** The hub's chat data, with the apps-service answered beside it. */
async function world(sim) {
  return await standardWorld(sim);
}

export const workplaceScenes = [
  {
    name: "workplace-home",
    route: "workplace",
    description: "The Today cockpit with Workplace Copilot quick ask, due actions, daily report, recent files, unread links and enabled Workplace apps.",
    viewports: ["desktop", "narrow"],
    setup: world,
    prepare: ({ page }) => serveAppsService(page),
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      const today = page.getByRole("region", { name: "Today", exact: true });
      await expect(today.getByRole("heading", { name: "Today", exact: true })).toBeVisible();
      await expect(today.getByText("What needs your attention, all in one place")).toBeVisible();

      const quickAsk = page.getByRole("region", { name: "Ask Workplace Copilot" });
      await expect(quickAsk.getByRole("heading", { name: "Ask your Workplace Copilot" })).toBeVisible();
      await expect(quickAsk.getByText("Ask across every chat, todo, report, file, link, and note.")).toBeVisible();
      await expect(quickAsk.getByRole("textbox", { name: "What needs your attention today?" })).toBeVisible();
      await expect(quickAsk.getByRole("button", { name: "Ask Copilot" })).toBeDisabled();

      const actions = page.getByRole("region", { name: "Today’s actions", exact: true });
      await expect(actions.locator(".today-metric.danger")).toHaveText("1 overdue");
      await expect(actions.getByText("3 in your work circle")).toBeVisible();
      await expect(actions.getByRole("button", { name: "All todos" })).toBeEnabled();
      await expect(actions.locator(".today-todo-row")).toHaveCount(2);
      await expect(actions.locator(".today-todo-row.overdue")).toHaveCount(1);
      await expect(actions.getByText("Read the draft before the weekend")).toBeVisible();
      await expect(actions.getByText("Confirm the final headcount for Saturday's lunch")).toBeVisible();
      await expect(actions.getByText("From Daniel Park")).toBeVisible();
      await expect(actions.getByText("From Mei Chen")).toBeVisible();
      await expect(actions.getByText("High", { exact: true })).toBeVisible();
      await expect(actions.getByText("Customer follow-ups")).toBeVisible();
      const followup = actions.locator(".today-followup-row");
      await expect(followup).toHaveCount(1);
      await expect(followup.locator(".today-followup-name")).toContainText("Mei Chen");
      await expect(followup.locator(".today-followup-company")).toHaveText("Northwind Studio");
      await expect(followup.getByText("Follow-up", { exact: true })).toBeVisible();

      const report = page.getByRole("region", { name: "Daily report" });
      await expect(report.getByRole("button", { name: "Open Daily Report" })).toBeEnabled();
      await expect(report.locator(".today-report-row")).toContainText("Today's overall report");
      await expect(report.locator(".today-report-row")).toContainText("2023-11-14");

      const assets = page.getByRole("region", { name: "Recent assets" });
      await expect(assets.getByText("Recent files", { exact: true })).toBeVisible();
      await expect(assets.getByText("Unread links", { exact: true })).toBeVisible();
      await expect(assets.getByRole("button", { name: "All files" })).toBeEnabled();
      await expect(assets.getByRole("button", { name: "All links" })).toBeEnabled();
      await expect(assets.locator(".today-file-row")).toHaveCount(2);
      await expect(assets.locator(".today-link-row")).toHaveCount(1);
      await expect(assets.getByText("trip-itinerary.pdf")).toBeVisible();
      await expect(assets.getByText("weekend-budget.xlsx")).toBeVisible();
      await expect(assets.getByText("Morning light on the ridge path")).toBeVisible();
      await expect(assets.getByText("Weekend trail guide")).toHaveCount(0);

      const apps = page.getByRole("region", { name: "Workplace apps" });
      await expect(apps.locator(".today-app-tile")).toHaveCount(7);
      await expect(page.getByText("Coming soon")).toHaveCount(0);
      await expect(page.getByRole("alert")).toHaveCount(0);
    },
  },
  {
    name: "workplace-report",
    route: "workplace-app",
    description:
      "The Daily report app in Workplace: today's overall report with its regenerate action, then the account's reports as one row per day and chat.",
    viewports: ["desktop", "narrow"],
    setup: world,
    prepare: ({ page }) => serveAppsService(page),
    target: () => ({ account: ACCOUNT.id, app: "report" }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Daily report" })).toBeVisible();
      await expect(page.getByRole("heading", { name: "Today's overall report" })).toBeVisible();
      await expect(page.getByRole("button", { name: "Regenerate today's overall report" })).toBeEnabled();
      await expect(page.getByRole("heading", { name: "All reports" })).toBeVisible();
      await expect(page.getByRole("tab", { name: "All", exact: true })).toHaveAttribute("aria-selected", "true");
      await expect(page.locator(".workplace-report-row")).toHaveCount(REPORTS.length);
    },
  },
  {
    name: "workplace-report-group-filter",
    route: "workplace-app",
    description: "The same report list narrowed to the group-chat reports, with the empty state that the filter shows when no group report exists yet.",
    viewports: ["desktop"],
    setup: world,
    prepare: ({ page }) => serveAppsService(page, { reports: REPORTS.filter((report) => report.kind !== "group") }),
    target: () => ({ account: ACCOUNT.id, app: "report" }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Daily report" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: "Group chat reports" }).click();
      await expect(page.getByRole("tab", { name: "Group chat reports" })).toHaveAttribute("aria-selected", "true");
      await expect(page.getByRole("heading", { name: "No group-chat reports yet" })).toBeVisible();
    },
  },
  {
    name: "workplace-report-detail",
    route: "workplace-app",
    description: "One open daily report: its summary, key points and the possible todos that each offer to be added to the Todo app.",
    viewports: ["desktop"],
    setup: world,
    prepare: ({ page }) => serveAppsService(page),
    target: () => ({ account: ACCOUNT.id, app: "report" }),
    ready: async ({ page, expect }) => {
      await expect(page.locator(".workplace-report-row")).toHaveCount(REPORTS.length);
    },
    actions: async ({ page, expect }) => {
      await page.locator(".workplace-report-row").first().click();
      const detail = page.locator(".workplace-report-detail");
      await expect(detail).toBeVisible();
      await expect(detail.getByRole("heading", { name: "Summary" })).toBeVisible();
      await expect(detail.getByRole("heading", { name: "Key points" })).toBeVisible();
      await expect(detail.getByRole("heading", { name: "Possible todos" })).toBeVisible();
      await expect(detail.getByRole("button", { name: "Add to todo" }).first()).toBeEnabled();
      await expect(page.getByRole("button", { name: "Back to all reports" })).toBeVisible();
    },
  },
  {
    name: "workplace-todo",
    route: "workplace-app",
    description: "The Todo app in Workplace defaulting to the Today due-date bucket with todo counts, source details and an add field.",
    viewports: ["desktop", "narrow"],
    setup: world,
    prepare: ({ page }) =>
      serveAppsService(page, {
        todos: [
          {
            id: "todo-1",
            serverId: ACCOUNT.id,
            accountId: ACCOUNT.id,
            threadId: "sim_daniel",
            text: "Read the draft before the weekend",
            completed: false,
            sourceSenderName: "Daniel Park",
            dueAt: AT_TODAY,
            priority: "normal",
            createdAt: Date.parse(`${TODAY}T08:00:00Z`),
            updatedAt: Date.parse(`${TODAY}T08:00:00Z`),
          },
          {
            id: "todo-2",
            serverId: ACCOUNT.id,
            accountId: ACCOUNT.id,
            threadId: "__workplace__",
            text: "Book the restaurant for Saturday",
            completed: true,
            createdAt: Date.parse(`${YESTERDAY}T10:00:00Z`),
            updatedAt: Date.parse(`${TODAY}T09:00:00Z`),
          },
        ],
      }),
    target: () => ({ account: ACCOUNT.id, app: "todo" }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Todo" })).toBeVisible();
      await expect(page.getByRole("textbox", { name: "Add a Workplace todo…" })).toBeVisible();
      await expect(page.getByRole("tab", { name: "Today (1)" })).toHaveAttribute("aria-selected", "true");
      await expect(page.getByRole("tab", { name: "Upcoming (0)" })).toBeVisible();
      await expect(page.getByRole("tab", { name: "Overdue (0)" })).toBeVisible();
      await expect(page.getByRole("tab", { name: "All pending (1)" })).toBeVisible();
      await expect(page.getByRole("tab", { name: "Completed (1)" })).toBeVisible();
      await expect(page.locator(".workplace-todo-row")).toHaveCount(1);
      await expect(page.getByText("Read the draft before the weekend")).toBeVisible();
      await expect(page.getByText("From Daniel Park")).toBeVisible();
      await expect(page.locator(".workplace-todo-due")).toHaveText("Today");
    },
  },
  {
    name: "workplace-copilot",
    route: "workplace-app",
    description: "The full-page Global AI Copilot with a ready assistant runtime, account-wide empty state, suggested prompts and composer.",
    viewports: ["desktop", "narrow"],
    setup: world,
    prepare: ({ page }) => serveAppsService(page),
    target: () => ({ account: ACCOUNT.id, app: "assistant" }),
    ready: async ({ page, expect }) => {
      const copilot = page.getByRole("region", { name: "Workplace Copilot", exact: true });
      await expect(copilot.getByRole("heading", { name: "Workplace Copilot", exact: true })).toBeVisible();
      await expect(copilot.getByText("Ask anything across all chats, todos, reports, files, links, and notes.")).toBeVisible();
      await expect(copilot.getByRole("button", { name: "Back to Workplace" })).toBeVisible();

      await expect(copilot.getByRole("heading", { name: "Your Workplace Copilot" })).toBeVisible();
      await expect(copilot.getByText("Ask across customers, todos, reports, files, links, and notes from all chats.")).toBeVisible();

      await expect(copilot.getByRole("combobox", { name: "Select assistant conversation" })).toBeVisible();
      await expect(copilot.getByRole("combobox", { name: "Select model" })).toBeEnabled();

      const prompts = copilot.getByRole("region", { name: "Suggested questions" });
      for (const label of ["Key customers", "Recent files", "Plan my day"]) {
        await expect(prompts.getByRole("button", { name: label })).toBeEnabled();
      }

      await expect(copilot.getByRole("textbox", { name: "Ask the assistant…" })).toBeVisible();
      await expect(copilot.getByRole("button", { name: "Send prompt" })).toBeDisabled();
      await expect(copilot.locator(".assistant-quick-prompts")).toHaveCount(0);
      await expect(copilot.getByRole("alert")).toHaveCount(0);
    },
  },
];
