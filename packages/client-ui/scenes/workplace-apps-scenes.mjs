// Scenes for the M1 apps (AI Models settings, Files, Links and Notes). They use
// the apps-service mocks from workplace-scenes.mjs plus fixed fixture data so
// each screen is exercised without starting the Rust apps-service.
import { ACCOUNT } from "./accounts.mjs";
import { standardWorld } from "./shared.mjs";
import { FILES_FIXTURE, LINKS_FIXTURE, LLM_FIXTURE, NOTES_FIXTURE, serveAppsService } from "./workplace-scenes.mjs";

const CURSOR_TIME = Date.parse("2023-11-14T08:00:00Z");

function completedCursors(world, prefixes) {
  return prefixes.flatMap((prefix) =>
    [world.mei, world.daniel, world.group].map((threadId) => ({
      serverId: ACCOUNT.id,
      accountId: ACCOUNT.id,
      threadId: `${prefix}:${threadId}`,
      backfillComplete: true,
      updatedAt: CURSOR_TIME,
    })),
  );
}

async function openSidePanelApp(page, expect, label) {
  await page.getByRole("button", { name: "Apps" }).click();
  await expect(page.getByRole("menu", { name: "Apps" })).toBeVisible();
  await page.getByRole("menuitem", { name: label, exact: true }).click();
  const panel = page.getByRole("complementary", { name: label });
  await expect(panel).toBeVisible();
  return panel;
}

export const workplaceAppsScenes = [
  {
    name: "settings-ai-models",
    route: "settings",
    description: "Settings dialog on the AI Models tab with provider presets, saved BYOK providers and default model selectors.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    prepare: ({ page }) => serveAppsService(page, { llm: LLM_FIXTURE }),
    target: () => ({ account: ACCOUNT.id }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      await page.getByRole("tab", { name: /^AI Models/ }).click();
      await expect(page.getByRole("heading", { name: "AI Models" })).toBeVisible();
      await expect(page.getByText("DeepSeek work").first()).toBeVisible();
      await expect(page.getByText("Configured (sk-…abcd)")).toBeVisible();
      await expect(page.getByText("Local Ollama").first()).toBeVisible();
      await expect(page.getByText("Default model")).toBeVisible();
      await expect(page.getByRole("button", { name: "Test connection" }).first()).toBeVisible();
      await expect(page.getByText("sk-secret-plaintext")).toHaveCount(0);
    },
    mask: (page) => [page.getByText(/^http:\/\/127\.0\.0\.1:\d+$/)],
  },
  {
    name: "workplace-files",
    route: "workplace-app",
    description: "The Files app in Workplace listing indexed files from chats with search, category, chat and archived filters.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    prepare: ({ page, world }) => serveAppsService(page, { files: FILES_FIXTURE, cursors: completedCursors(world, ["files"]) }),
    target: () => ({ account: ACCOUNT.id, app: "files" }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Files" })).toBeVisible();
      await expect(page.getByText("2 files")).toBeVisible();
      await expect(page.getByText("trip-itinerary.pdf")).toBeVisible();
      await expect(page.getByText("weekend-budget.xlsx")).toBeVisible();
      await expect(page.getByRole("tab", { name: "Archived" })).toBeVisible();
      await expect(page.getByRole("tab", { name: "All chats" })).toBeVisible();
      await expect(page.locator(".files-sync")).toHaveCount(0);
    },
  },
  {
    name: "workplace-links",
    route: "workplace-app",
    description: "The Links app in Workplace showing collected articles and web links with source filters, tags, stars and saved AI summaries.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    prepare: ({ page, world }) => serveAppsService(page, { links: LINKS_FIXTURE, cursors: completedCursors(world, ["links"]) }),
    target: () => ({ account: ACCOUNT.id, app: "links" }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Links" })).toBeVisible();
      await expect(page.getByText("Morning light on the ridge path")).toBeVisible();
      await expect(page.getByText("Weekend trail guide")).toBeVisible();
      await expect(page.getByText("A short guide to the ridge walk and its viewpoints.")).toBeVisible();
      await expect(page.getByRole("button", { name: "Sync all chats" })).toBeEnabled();
      await expect(page.locator(".links-progress-card")).toHaveCount(0);
    },
  },
  {
    name: "workplace-notes",
    route: "workplace-app",
    description: "The Notes app in Workplace searching notes from chats and Workplace with tag chips and an add field.",
    viewports: ["desktop", "narrow"],
    setup: standardWorld,
    prepare: ({ page }) => serveAppsService(page, { notes: NOTES_FIXTURE }),
    target: () => ({ account: ACCOUNT.id, app: "notes" }),
    ready: async ({ page, expect }) => {
      await expect(page.getByRole("heading", { name: "Notes" })).toBeVisible();
      await expect(page.getByRole("textbox", { name: "Search notes…" })).toBeVisible();
      await expect(page.getByRole("textbox", { name: "Add a Workplace note…" })).toBeVisible();
      await expect(page.getByText("Lunch plans")).toBeVisible();
      await expect(page.getByText("Follow up")).toBeVisible();
      await expect(page.getByRole("button", { name: "lunch" }).first()).toBeVisible();
    },
  },
  {
    name: "chat-files-panel",
    route: "chat",
    description: "The Files side panel in a direct chat listing that chat's indexed files with search, filters, star and message jump.",
    viewports: ["desktop"],
    setup: standardWorld,
    prepare: ({ page, world }) => serveAppsService(page, { files: FILES_FIXTURE, cursors: completedCursors(world, ["files"]) }),
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const panel = await openSidePanelApp(page, expect, "Files");
      await expect(panel.getByText("trip-itinerary.pdf")).toBeVisible();
      await expect(panel.getByRole("button", { name: "Jump to message" })).toBeVisible();
      await expect(panel.getByRole("button", { name: "Unstar" })).toBeVisible();
      await expect(panel.locator(".files-sync")).toHaveCount(0);
    },
  },
  {
    name: "chat-links-panel",
    route: "chat",
    description: "The Links side panel in a direct chat listing that chat's articles and links with filters, star, article reader and AI summary.",
    viewports: ["desktop"],
    setup: standardWorld,
    prepare: ({ page, world }) => serveAppsService(page, { links: LINKS_FIXTURE, cursors: completedCursors(world, ["links"]) }),
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const panel = await openSidePanelApp(page, expect, "Links");
      await expect(panel.getByText("Morning light on the ridge path")).toBeVisible();
      await expect(panel.getByText("A short guide to the ridge walk and its viewpoints.")).toBeVisible();
      await expect(panel.getByRole("button", { name: "Articles" })).toBeVisible();
      await expect(panel.getByRole("button", { name: "Regenerate" })).toBeVisible();
    },
  },
  {
    name: "chat-notes-panel",
    route: "chat",
    description: "The Notes side panel in a direct chat with that chat's notes and the selected note's editor.",
    viewports: ["desktop"],
    setup: standardWorld,
    prepare: ({ page }) => serveAppsService(page, { notes: NOTES_FIXTURE }),
    target: (world) => ({ account: ACCOUNT.id, thread: world.mei }),
    ready: async ({ page, expect }) => {
      await expect(page.getByText("I booked the place near the station")).toBeVisible();
    },
    actions: async ({ page, expect }) => {
      const panel = await openSidePanelApp(page, expect, "Notes");
      await expect(panel.getByRole("button", { name: "New note" })).toBeVisible();
      await panel.getByRole("button", { name: /Lunch plans/ }).click();
      await expect(panel.getByRole("textbox", { name: "Title" })).toHaveValue("Lunch plans");
      await expect(panel.getByRole("textbox", { name: "Write in Markdown…" })).toBeVisible();
    },
  },
];
