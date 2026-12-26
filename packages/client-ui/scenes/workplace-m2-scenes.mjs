// Scenes for the M2 track-A/B/D features whose UI components already live in
// `src/apps/context`, `src/apps/report` and `src/apps/push-rules`. They mock the
// standalone `apps-service` over HTTP (browser mode, see src/apps/client.ts) the
// same way workplace-scenes.mjs does, but only the routes these features read.
// Register `serveM2AppsService` after `serveAppsService` (from workplace-scenes.mjs)
// when a scene needs both: the latter's routes then keep working through fallback.
import { ACCOUNT } from "./accounts.mjs";
import { desktopStackBridge } from "./desktop-stack-bridge.mjs";
import { row, standardWorld } from "./shared.mjs";
import { serveAppsService } from "./workplace-scenes.mjs";

/** The address the UI's apps client uses in browser mode; see src/apps/client.ts. */
const APPS_SERVICE = "http://127.0.0.1:6180";

/** `FIXED_TIME`'s day in UTC, which is what the report scheduler calls today. */
const TODAY = "2023-11-14";
const AT = Date.parse(`${TODAY}T08:00:00Z`);

function workCircleItem({ threadId, kind, displayName, company, stage, pinnedNote, nextFollowupAt }) {
  return {
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    threadId,
    kind,
    displayName,
    company,
    stage,
    pinnedNote,
    ...(nextFollowupAt !== undefined ? { nextFollowupAt } : {}),
    createdAt: AT,
    updatedAt: AT,
  };
}

/** The account's Work Circle, in the shape `/v1/apps/context/work-circle` returns. */
export const WORK_CIRCLE_ITEMS = [
  workCircleItem({
    threadId: "sim_mei",
    kind: "direct",
    displayName: "Mei Chen",
    company: "Northwind Traders",
    stage: "delivering",
    pinnedNote: "Confirm the headcount for Saturday's lunch.",
    nextFollowupAt: Date.parse(`${TODAY}T20:00:00Z`),
  }),
  workCircleItem({
    threadId: "weekend-trip",
    kind: "group",
    displayName: "Weekend trip",
    company: "Acme Outdoors",
    stage: "quoting",
    pinnedNote: "Daniel drives; leave Saturday morning.",
  }),
];

/** `/v1/apps/context/overview`, which the side panel reads for one chat. */
const CONTEXT_OVERVIEW = {
  workCircle: WORK_CIRCLE_ITEMS[0],
  soul: { profile: null, groupMembers: [] },
  groupMembers: [],
  todos: [],
  files: [],
  links: [],
  notes: [],
};

/** The `/v1/apps/report/schedule` row; already caught up, so the scheduler stays quiet. */
const SCHEDULE = {
  serverId: ACCOUNT.id,
  accountId: ACCOUNT.id,
  autoEnabled: true,
  autoTime: "09:00",
  workCircleOnly: true,
  lastAutoDay: TODAY,
  lastCatchupDay: "2023-11-13",
  updatedAt: AT,
};

/** `/v1/apps/report/catch-up` answer, shown in the expanded catch-up card. */
const CATCHUP_RESULT = {
  summary: "Daniel's draft is ready to review and lunch is booked for Saturday near the station.",
  mentionsAndActions: ["Mei asked where to meet.", "You confirmed noon by the station."],
  decisions: ["Saturday at noon, at the place near the station."],
  filesAndLinks: ["weekend-itinerary.pdf from Mei"],
  suggestedTodos: ["Leave comments on Daniel's draft", "Confirm the headcount before Saturday"],
};

/** Saved push rules across the three built-in targets, in `push-rules` response shape. */
const PUSH_RULES = [
  {
    id: "rule-feishu",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    name: "Sales leads",
    enabled: true,
    scopeMode: "work_circle",
    threadIds: [],
    keywords: ["inquiry"],
    matchMentionMe: false,
    matchFiles: false,
    matchLinks: false,
    targetKind: "feishu",
    webhookUrlHint: "open.feishu.cn/open-apis/…",
    createdAt: AT,
    updatedAt: AT,
  },
  {
    id: "rule-dingtalk",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    name: "Ops alerts",
    enabled: false,
    scopeMode: "selected",
    threadIds: ["sim_daniel"],
    keywords: ["outage"],
    matchMentionMe: false,
    matchFiles: true,
    matchLinks: false,
    targetKind: "dingtalk",
    webhookUrlHint: "oapi.dingtalk.com/robot/…",
    createdAt: AT,
    updatedAt: AT,
  },
  {
    id: "rule-wecom",
    serverId: ACCOUNT.id,
    accountId: ACCOUNT.id,
    name: "Project updates",
    enabled: true,
    scopeMode: "all",
    threadIds: [],
    keywords: [],
    matchMentionMe: true,
    matchFiles: false,
    matchLinks: false,
    targetKind: "wecom",
    webhookUrlHint: "qyapi.weixin.qq.com/cgi-bin/…",
    createdAt: AT,
    updatedAt: AT,
  },
];

const PUSH_DELIVERIES = [
  { id: "delivery-1", ruleId: "rule-feishu", messageId: "m-1", status: "sent", createdAt: AT },
  { id: "delivery-2", ruleId: "rule-dingtalk", messageId: "m-2", status: "failed", httpStatus: 500, errorMessage: "bad gateway", createdAt: AT },
];

/** Minimal Workplace rows the OmniSearch Workplace section folds into hits. */
const OMNI_WORK_CIRCLE = [{ threadId: "sim_mei", displayName: "Mei Chen" }];
const OMNI_TODOS = [{ id: "todo-1", threadId: "sim_mei", text: "Book the restaurant for Saturday" }];
const OMNI_FILES = [{ threadId: "sim_mei", messageId: "msg-file-1", fileName: "trip-itinerary.pdf" }];
const OMNI_LINKS = [{ threadId: "sim_mei", title: "Morning light on the ridge path" }];
const OMNI_NOTES = [{ threadId: "sim_mei", title: "Lunch plans" }];

/**
 * Answers the apps-service routes the M2 features read, and nothing else (other
 * requests `fallback()` to the previously registered route, which is how the F1
 * `serveAppsService` routes keep working when both are used in one scene).
 */
export async function serveM2AppsService(
  page,
  {
    workCircle = WORK_CIRCLE_ITEMS,
    overview = CONTEXT_OVERVIEW,
    schedule = SCHEDULE,
    catchup = CATCHUP_RESULT,
    pushRules = PUSH_RULES,
    deliveries = PUSH_DELIVERIES,
    todos = OMNI_TODOS,
    files = OMNI_FILES,
    links = OMNI_LINKS,
    notes = OMNI_NOTES,
  } = {},
) {
  await page.route(`${APPS_SERVICE}/**`, async (route) => {
    const request = route.request();
    const { pathname } = new URL(request.url());
    const method = request.method();
    const json = (status, body) =>
      route.fulfill({
        status,
        contentType: "application/json",
        // The page is served from another origin, so a fulfilled reply needs CORS.
        headers: { "access-control-allow-origin": "*", "cache-control": "no-store" },
        body: JSON.stringify(body),
      });

    if (method === "GET" && pathname === "/v1/apps/context/work-circle") return json(200, { items: workCircle });
    if (method === "GET" && pathname === "/v1/apps/context/overview") return json(200, overview);
    if (method === "GET" && pathname === "/v1/apps/report/schedule") return json(200, { schedule });
    if (method === "GET" && /^\/v1\/apps\/report\/reports\/\d{4}-\d{2}-\d{2}$/.test(pathname)) {
      // The report scheduler checks whether a day already has an account-wide report.
      return json(200, { report: null });
    }
    if (method === "PATCH" && pathname === "/v1/apps/report/schedule") {
      return json(200, { schedule: { ...schedule, ...request.postDataJSON() } });
    }
    if (method === "POST" && pathname === "/v1/apps/report/catch-up") return json(200, catchup);
    if (method === "GET" && pathname === "/v1/apps/push-rules/rules") return json(200, { rules: pushRules });
    if (method === "GET" && pathname === "/v1/apps/push-rules/deliveries") return json(200, { deliveries });
    if (method === "GET" && pathname === "/v1/apps/todo/items") return json(200, { items: todos });
    if (method === "GET" && pathname === "/v1/apps/files/items") return json(200, { items: files });
    if (method === "GET" && pathname === "/v1/apps/links/items") return json(200, { items: links });
    if (method === "GET" && pathname === "/v1/apps/notes/items") return json(200, { items: notes });
    return route.fallback();
  });
}

export const workplaceM2Scenes = [
  {
    name: "workplace-context",
    route: "workplace-app",
    description: "The Customers & Projects app listing every Work Circle chat with its company, stage and pinned note.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    prepare: ({ page }) => serveM2AppsService(page, { workCircle: WORK_CIRCLE_ITEMS }),
    target: () => ({ account: ACCOUNT.id, app: "context" }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Customers & Projects" })).toBeVisible();
      await expect(page.getByText("Mei Chen", { exact: true })).toBeVisible();
      await expect(page.getByText("Northwind Traders")).toBeVisible();
      await expect(page.getByText("Weekend trip", { exact: true })).toBeVisible();
      await expect(page.getByText("Acme Outdoors")).toBeVisible();
    },
  },
  {
    name: "chat-catchup-banner",
    route: "chat",
    description: "The catch-up banner above a group conversation with its AI Catch-up action and dismiss control.",
    viewports: ["desktop"],
    setup: standardWorld,
    prepare: ({ page }) => serveM2AppsService(page, { catchup: CATCHUP_RESULT, todos: [] }),
    target: (world) => ({ account: ACCOUNT.id, thread: world.group }),
    ready: async ({ page, expect }) => {
      const banner = page.locator(".catchup-banner");
      await expect(banner).toBeVisible();
      await expect(banner).toContainText(/unread messages/);
      await expect(banner.getByRole("button", { name: "AI Catch-up" })).toBeEnabled();
      await expect(banner.getByRole("button", { name: "Dismiss" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const banner = page.locator(".catchup-banner");
      // Dismiss hides the whole banner; the choice is per-conversation, so it returns on reload.
      await banner.getByRole("button", { name: "Dismiss" }).click();
      await expect(banner).toHaveCount(0);
      await page.reload();
      await expect(banner).toBeVisible();
      // Expand the catch-up: the action posts to the apps-service and shows the summary card.
      await banner.getByRole("button", { name: "AI Catch-up" }).click();
      const card = page.locator(".catchup-card");
      await expect(card).toBeVisible();
      await expect(card.getByRole("heading", { name: "Summary" })).toBeVisible();
      await expect(card.getByText("Leave comments on Daniel's draft")).toBeVisible();
    },
  },
  {
    name: "report-auto-schedule",
    route: "workplace-app",
    description: "The Daily report app's auto-report schedule: the enabled toggle, time and Work Circle-only option.",
    viewports: ["desktop"],
    setup: standardWorld,
    prepare: async ({ page }) => {
      await serveAppsService(page);
      await serveM2AppsService(page, { schedule: SCHEDULE, workCircle: WORK_CIRCLE_ITEMS });
    },
    target: () => ({ account: ACCOUNT.id, app: "report" }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Daily report" })).toBeVisible();
      await expect(page.getByText("Auto-report schedule")).toBeVisible();
      await expect(page.getByRole("switch", { name: "Auto daily report" })).toHaveAttribute("aria-checked", "true");
      await expect(page.getByLabel("Time")).toHaveValue("09:00");
      await expect(page.getByRole("switch", { name: "Work Circle chats only" })).toHaveAttribute("aria-checked", "true");
    },
  },
  {
    name: "settings-push-rules",
    route: "settings",
    description: "Settings Message push tab with the saved Feishu, DingTalk and WeCom routing rules and their delivery log.",
    viewports: ["desktop"],
    setup: standardWorld,
    prepare: async ({ page, stack }) => {
      await desktopStackBridge(page, stack);
      await serveM2AppsService(page, { pushRules: PUSH_RULES, deliveries: PUSH_DELIVERIES });
    },
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: "Message push" }).click();
      await expect(page.getByRole("heading", { name: "Message routing rules" })).toBeVisible();
      // Each saved rule is a card whose enable switch is named after it.
      await expect(page.getByRole("switch", { name: "Enable Sales leads" })).toHaveAttribute("aria-checked", "true");
      await expect(page.getByRole("switch", { name: "Enable Ops alerts" })).toHaveAttribute("aria-checked", "false");
      await expect(page.getByRole("switch", { name: "Enable Project updates" })).toHaveAttribute("aria-checked", "true");
      await expect(page.locator(".push-rule-card").filter({ hasText: "Sales leads" })).toContainText("Feishu");
      await expect(page.locator(".push-rule-card").filter({ hasText: "Ops alerts" })).toContainText("DingTalk");
      await expect(page.locator(".push-rule-card").filter({ hasText: "Project updates" })).toContainText("WeCom");
      await expect(page.getByRole("heading", { name: "Recent deliveries" })).toBeVisible();
      await expect(page.locator(".push-delivery-sent").first()).toHaveText("Sent");
      await expect(page.locator(".push-delivery-failed").first()).toContainText("Failed");
    },
    mask: (page) => [page.getByText(/^http:\/\/127\.0\.0\.1:\d+$/)],
  },
  {
    name: "omni-search-workplace",
    route: "chats",
    description: "OmniSearch Workplace scope folding Work Circle, Todo, Files, Links and Notes results without contacting WeChat.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    prepare: ({ page }) =>
      serveM2AppsService(page, {
        workCircle: OMNI_WORK_CIRCLE,
        todos: OMNI_TODOS,
        files: OMNI_FILES,
        links: OMNI_LINKS,
        notes: OMNI_NOTES,
      }),
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(row(page, "Mei Chen")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      let wechatLookups = 0;
      page.on("request", (request) => {
        const path = new URL(request.url()).pathname;
        if (path.endsWith("/search/contacts") || path.endsWith("/official-accounts/search")) wechatLookups += 1;
      });
      await page.locator(".search-trigger").click();
      const search = page.getByRole("dialog", { name: "Search everything" });
      await expect(search).toBeVisible();
      await search.getByRole("button", { name: "Workplace", exact: true }).click();
      const workplace = search.getByRole("group", { name: "Workplace", exact: true });
      await expect(workplace).toContainText("Mei Chen");
      await expect(workplace).toContainText("Work Circle");
      await expect(workplace).toContainText("Book the restaurant for Saturday");
      await expect(workplace).toContainText("Todo");
      await expect(workplace).toContainText("trip-itinerary.pdf");
      await expect(workplace).toContainText("File");
      await expect(workplace).toContainText("Morning light on the ridge path");
      await expect(workplace).toContainText("Link");
      await expect(workplace).toContainText("Lunch plans");
      await expect(workplace).toContainText("Note");
      expect(wechatLookups).toBe(0);
    },
  },
];
