import { useState } from "react";
import { Check, LayoutGrid, Settings } from "lucide-react";
import type { AppsClient } from "../apps/client.ts";
import { APP_REGISTRY, getApp, isAppId } from "../apps/registry.ts";
import type { ReportDigest } from "../apps/report/report-source.ts";
import { isWorkplaceAppEnabled, type AppDefinition } from "../apps/types.ts";
import type { Connection } from "../connection.ts";
import { t } from "../i18n.ts";
import { router } from "../router.ts";
import type { ViewRoute } from "../routes.ts";
import "./workplace-workspace.css";

type FeaturedTab = "recommended" | "all";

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
};

/**
 * Workplace hub housing installed apps for the active account.
 * Apps opt in via `workplaceEnabled` and `WorkplaceView` on their `AppDefinition`.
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
}: WorkplaceWorkspaceProps) {
  const [featuredTab, setFeaturedTab] = useState<FeaturedTab>("recommended");
  const candidateApp = view.name === "workplace-app" && isAppId(view.app) ? getApp(view.app) : undefined;
  const activeApp = candidateApp && isWorkplaceAppEnabled(candidateApp) ? candidateApp : undefined;
  const ActiveWorkplaceView = activeApp?.WorkplaceView;

  const openApp = (app: AppDefinition) => {
    if (!isWorkplaceAppEnabled(app)) return;
    router.push({ name: "workplace-app", ...here, app: app.id });
  };

  const featuredApps = featuredTab === "recommended" ? APP_REGISTRY.filter(isWorkplaceAppEnabled) : APP_REGISTRY;

  return (
    <main className="workspace workplace-shell" aria-label={t("workplace.title")}>
      <header className="workplace-topbar">
        <button
          type="button"
          className="workplace-tab"
          onClick={() => {
            if (view.name !== "workplace") router.push({ name: "workplace", ...here });
          }}
        >
          <span className="workplace-tab-icon" aria-hidden="true">
            <LayoutGrid size={15} strokeWidth={2} />
          </span>
          <span>{t("workplace.title")}</span>
        </button>
        <div className="workplace-topbar-actions">
          <button type="button" className="workplace-top-link" onClick={() => router.push({ name: "settings", ...here })}>
            <Settings size={15} strokeWidth={1.7} aria-hidden="true" />
            <span>{t("main.settings")}</span>
          </button>
        </div>
      </header>

      <div className="workplace-scroll">
        {ActiveWorkplaceView ? (
          <ActiveWorkplaceView
            serverId={here.server}
            accountId={here.account}
            client={client}
            connection={connection}
            resolveThreadName={resolveThreadName}
            onBack={() => router.push({ name: "workplace", ...here })}
            onOpenChat={onOpenChat}
            onJumpToMessage={onJumpToMessage}
            onOpenWorkplaceApp={(appId) => router.push(appId ? { name: "workplace-app", ...here, app: appId } : { name: "workplace", ...here })}
            collectReportDigest={collectReportDigest}
          />
        ) : (
          <div className="workplace-home">
            <section className="workplace-hero-grid" aria-label={t("workplace.quickApps")}>
              <div className="workplace-banner">
                <div className="workplace-banner-copy">
                  <h1>{t("workplace.bannerTitle")}</h1>
                  <p>{t("workplace.bannerSubtitle")}</p>
                </div>
                <div className="workplace-banner-art" aria-hidden="true">
                  <div className="workplace-art-card">
                    <span className="workplace-art-dot" />
                    <span className="workplace-art-line" />
                    <span className="workplace-art-line short" />
                    <div className="workplace-art-row">
                      <span className="workplace-art-check">
                        <Check size={10} strokeWidth={3} />
                      </span>
                      <span className="workplace-art-line" />
                    </div>
                  </div>
                </div>
              </div>

              <div className="workplace-quick-grid">
                {APP_REGISTRY.map((app) => {
                  const AppIcon = app.icon;
                  const enabled = isWorkplaceAppEnabled(app);
                  return (
                    <button
                      key={app.id}
                      type="button"
                      className={`workplace-quick-tile workplace-tone-${app.id}${enabled ? "" : " disabled"}`}
                      disabled={!enabled}
                      onClick={() => openApp(app)}
                    >
                      <span className="workplace-quick-icon" aria-hidden="true">
                        <AppIcon size={18} strokeWidth={1.9} />
                      </span>
                      <span className="workplace-quick-copy">
                        <span className="workplace-quick-label">{app.label()}</span>
                        {!enabled && <span className="workplace-soon-text">{t("workplace.comingSoon")}</span>}
                      </span>
                    </button>
                  );
                })}
              </div>
            </section>

            <section className="workplace-featured" aria-label={t("workplace.featuredTitle")}>
              <h2 className="workplace-section-title">{t("workplace.featuredTitle")}</h2>
              <div className="workplace-featured-card">
                <div className="workplace-featured-tabs" role="tablist" aria-label={t("workplace.featuredTitle")}>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={featuredTab === "recommended"}
                    className={`workplace-tab-btn${featuredTab === "recommended" ? " active" : ""}`}
                    onClick={() => setFeaturedTab("recommended")}
                  >
                    {t("workplace.tabRecommended")}
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={featuredTab === "all"}
                    className={`workplace-tab-btn${featuredTab === "all" ? " active" : ""}`}
                    onClick={() => setFeaturedTab("all")}
                  >
                    {t("workplace.tabAll")}
                  </button>
                </div>

                <div className="workplace-card-grid">
                  {featuredApps.map((app) => {
                    const AppIcon = app.icon;
                    const enabled = isWorkplaceAppEnabled(app);
                    const appLabel = app.label();
                    return (
                      <button
                        key={app.id}
                        type="button"
                        className={`workplace-app-card workplace-tone-${app.id}${enabled ? "" : " disabled"}`}
                        disabled={!enabled}
                        onClick={() => openApp(app)}
                      >
                        <div className="workplace-app-preview" aria-hidden="true">
                          <div className="workplace-preview-window">
                            <span className="workplace-preview-icon">
                              <AppIcon size={18} strokeWidth={1.8} />
                            </span>
                            <div className="workplace-preview-lines">
                              <span className="workplace-preview-bar wide" />
                              <span className="workplace-preview-bar" />
                            </div>
                          </div>
                        </div>
                        <div className="workplace-app-card-body">
                          <div className="workplace-app-card-head">
                            <h3>{appLabel}</h3>
                            {!enabled && <span className="workplace-soon-pill">{t("workplace.comingSoon")}</span>}
                          </div>
                          <p>{app.description(t("workplace.allConversations"))}</p>
                        </div>
                      </button>
                    );
                  })}
                </div>
              </div>
            </section>
          </div>
        )}
      </div>
    </main>
  );
}
