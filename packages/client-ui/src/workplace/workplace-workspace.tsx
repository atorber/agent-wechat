import { CalendarCheck, FolderOpen, LayoutGrid, Link2, ListTodo, Newspaper, NotebookPen, Settings, Sparkles, Users } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import type { AppsClient } from "../apps/client.ts";
import { APP_REGISTRY } from "../apps/registry.ts";
import type { ReportDigest } from "../apps/report/report-source.ts";
import { isWorkplaceAppEnabled, type AppDefinition, type AppId } from "../apps/types.ts";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import type { ViewRoute } from "../routes.ts";
import { WorkplaceTodayView } from "./workplace-today-view.tsx";
import "./workplace-workspace.css";

export type WorkplaceNavigationTab = {
  id: "today" | AppId;
  label: string;
  icon: LucideIcon;
};

const WORKPLACE_NAVIGATION: readonly { id: "today" | AppId; label: () => string; icon: LucideIcon }[] = [
  { id: "today", label: () => t("workplace.navToday"), icon: CalendarCheck },
  { id: "context", label: () => t("workplace.navContext"), icon: Users },
  { id: "assistant", label: () => t("workplace.navAssistant"), icon: Sparkles },
  { id: "report", label: () => t("workplace.navReport"), icon: Newspaper },
  { id: "todo", label: () => t("workplace.navTodo"), icon: ListTodo },
  { id: "files", label: () => t("workplace.navFiles"), icon: FolderOpen },
  { id: "links", label: () => t("workplace.navLinks"), icon: Link2 },
  { id: "notes", label: () => t("workplace.navNotes"), icon: NotebookPen },
];

/**
 * Workplace navigation in its stable product order. Only enabled apps supplied
 * by the caller are shown, so alternate registries and route validation agree.
 */
export function workplaceNavigationTabs(apps: readonly AppDefinition[] = APP_REGISTRY): WorkplaceNavigationTab[] {
  const tabs: WorkplaceNavigationTab[] = [];
  for (const entry of WORKPLACE_NAVIGATION) {
    if (entry.id === "today") {
      tabs.push({ id: "today", label: entry.label(), icon: entry.icon });
      continue;
    }
    const app = apps.find((candidate) => candidate.id === entry.id);
    if (app && isWorkplaceAppEnabled(app)) {
      tabs.push({ id: app.id, label: entry.label(), icon: entry.icon });
    }
  }
  return tabs;
}

/**
 * The English copy that belonged to the retired Featured/Quick Apps homepage.
 * Kept exported (not rendered) so older catalogs can still ship those entries
 * while `pnpm i18n check` sees them as referenced.
 */
export function retainedWorkplaceHomepageCopy(): string[] {
  return [
    t("workplace.bannerSubtitle"),
    t("workplace.bannerTitle"),
    t("workplace.comingSoon"),
    t("workplace.featuredTitle"),
    t("workplace.quickApps"),
    t("workplace.tabAll"),
    t("workplace.tabRecommended"),
  ];
}

export type WorkplaceWorkspaceProps = {
  here: { server: string; account: string };
  view: Extract<ViewRoute, { name: "workplace" | "workplace-app" }>;
  client: AppsClient;
  connection: Connection;
  resolveThreadName: (threadId: string) => string;
  onOpenChat: (threadId: string) => void;
  onJumpToMessage: (threadId: string, messageId: string) => void;
  /** Collects every chat of the account in `[since, until)` for the workplace report. */
  collectReportDigest: (since: number, until: number) => Promise<ReportDigest>;
  /** Registry used for navigation and route validation; defaults to the shipped apps. */
  apps?: readonly AppDefinition[];
};

/**
 * Workplace shell housing Today and every installed app that opts in via
 * `workplaceEnabled` + `WorkplaceView`. Unknown or disabled app routes fall
 * back to Today rather than leaving a blank workspace.
 */
export function WorkplaceWorkspace({
  here,
  view,
  client,
  connection,
  resolveThreadName,
  onOpenChat,
  onJumpToMessage,
  collectReportDigest,
  apps = APP_REGISTRY,
}: WorkplaceWorkspaceProps) {
  const tabs = workplaceNavigationTabs(apps);
  const candidateApp = view.name === "workplace-app" ? apps.find((app) => app.id === view.app) : undefined;
  const activeApp = candidateApp && isWorkplaceAppEnabled(candidateApp) ? candidateApp : undefined;
  const ActiveWorkplaceView = activeApp?.WorkplaceView;
  const activeTabId: "today" | AppId = activeApp ? activeApp.id : "today";

  const openTab = (id: "today" | AppId) => {
    if (id === "today") {
      if (view.name !== "workplace") router.push({ name: "workplace", ...here });
    } else {
      router.push({ name: "workplace-app", ...here, app: id });
    }
  };

  const openWorkplaceApp = (appId: AppId | null) => {
    router.push(appId ? { name: "workplace-app", ...here, app: appId } : { name: "workplace", ...here });
  };

  const workplaceProps = {
    serverId: here.server,
    accountId: here.account,
    client,
    connection,
    resolveThreadName,
    onBack: () => router.push({ name: "workplace", ...here }),
    onOpenChat,
    onJumpToMessage,
    onOpenWorkplaceApp: openWorkplaceApp,
    collectReportDigest,
  };

  return (
    <main className="workspace workplace-shell" aria-label={t("workplace.title")}>
      <header className="workplace-topbar">
        <span className="workplace-brand">
          <span className="workplace-brand-icon" aria-hidden="true">
            <LayoutGrid size={15} strokeWidth={2} />
          </span>
          <span>{t("workplace.title")}</span>
        </span>
        <nav className="workplace-nav" aria-label={t("workplace.title")}>
          {tabs.map((tab) => {
            const TabIcon = tab.icon;
            const active = tab.id === activeTabId;
            return (
              <button
                key={tab.id}
                type="button"
                className={`workplace-nav-tab${active ? " active" : ""}`}
                aria-current={active ? "page" : undefined}
                onClick={() => openTab(tab.id)}
              >
                <TabIcon size={15} strokeWidth={1.8} aria-hidden="true" />
                <span>{tab.label}</span>
              </button>
            );
          })}
        </nav>
        <div className="workplace-topbar-actions">
          <button type="button" className="workplace-top-link" onClick={() => router.push({ name: "settings", ...here })}>
            <Settings size={15} strokeWidth={1.7} aria-hidden="true" />
            <span>{t("main.settings")}</span>
          </button>
        </div>
      </header>

      <div className="workplace-scroll">
        {ActiveWorkplaceView ? <ActiveWorkplaceView {...workplaceProps} /> : <WorkplaceTodayView {...workplaceProps} apps={apps} />}
      </div>
    </main>
  );
}
