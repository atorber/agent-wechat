// The Workplace hub and the apps it hosts. The apps read from the standalone
// `apps-service` over HTTP; the scenes are offline, so this file answers that
// service's routes with fixed data instead of starting a second process. Every
// other outside address stays unreachable (capture.spec.mjs blocks it).
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";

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

/** Answers the apps-service routes the Workplace screens read, and nothing else. */
async function serveAppsService(page, { reports = REPORTS, todos = [] } = {}) {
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

    if (request.method() === "GET" && pathname === "/v1/apps/report/reports") {
      return json(200, { reports: reports.map((report) => ({ ...report, serverId: ACCOUNT.id })) });
    }
    if (request.method() === "GET" && pathname === "/v1/apps/report/reports/today") {
      return json(200, { report: OVERALL_TODAY });
    }
    if (request.method() === "GET" && pathname === "/v1/apps/todo/items") {
      return json(200, { items: todos });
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
    description:
      "The Workplace hub with its banner, the quick-app tiles for Daily report and Todo and the disabled apps marked as coming soon, and the featured apps tabs.",
    viewports: ["desktop", "narrow"],
    setup: world,
    prepare: ({ page }) => serveAppsService(page),
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Your Workplace" })).toBeVisible();
      const quick = page.getByRole("region", { name: "Quick apps" });
      await expect(quick.getByRole("button", { name: /Daily report/ })).toBeEnabled();
      await expect(quick.getByRole("button", { name: /Todo/ })).toBeEnabled();
      await expect(quick.getByRole("button", { name: /Links/ })).toBeDisabled();
      await expect(quick.getByText("Coming soon").first()).toBeVisible();
      await expect(page.getByRole("heading", { name: "Featured Apps" })).toBeVisible();
      await expect(page.getByRole("tab", { name: "Recommended" })).toHaveAttribute("aria-selected", "true");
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
    description:
      "The Todo app in Workplace listing todos collected from chats beside the ones added here, with the add field and the all, open and completed filters.",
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
      await expect(page.getByRole("tab", { name: "All (2)" })).toHaveAttribute("aria-selected", "true");
      await expect(page.locator(".workplace-todo-row")).toHaveCount(2);
      await expect(page.getByText("Read the draft before the weekend")).toBeVisible();
      await expect(page.getByText("From Daniel Park")).toBeVisible();
    },
  },
];
