import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowRight,
  CalendarCheck,
  CalendarClock,
  CheckCircle2,
  Clock3,
  FileText,
  FolderOpen,
  Link2,
  ListTodo,
  MessageCircleMore,
  Newspaper,
  RefreshCw,
  Send,
  Sparkles,
  Star,
  Users,
} from "lucide-react";
import { webAddress } from "../article-markdown.ts";
import { categoryLabel, formatFileTime } from "../apps/files/files-format.ts";
import { FILE_CATEGORIES, type FileCategory } from "../apps/files/files-indexer.ts";
import { APP_REGISTRY } from "../apps/registry.ts";
import { reportPreview } from "../apps/report/report-store.ts";
import { assistantStore } from "../apps/assistant/assistant-store.ts";
import type { AppDefinition, AppId, WorkplaceAppProps } from "../apps/types.ts";
import { isWorkplaceAppEnabled } from "../apps/types.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { Spinner } from "../primitives/spinner.tsx";
import "./workplace-today-view.css";

const WORKPLACE_THREAD_ID = "__workplace__";

export type TodaySummaryTodo = {
  id: string;
  serverId: string;
  accountId: string;
  threadId: string;
  text: string;
  completed: false;
  sourceMessageId?: string;
  sourceSenderName?: string;
  dueAt?: number;
  priority: string;
  updatedAt: number;
};

export type TodaySummaryFollowup = {
  serverId: string;
  accountId: string;
  threadId: string;
  kind: string;
  displayName: string;
  company: string;
  stage: string;
  pinnedNote: string;
  nextFollowupAt: number;
};

export type TodaySummaryFile = {
  id: string;
  threadId: string;
  fileName: string;
  fileExt: string;
  category: string;
  senderName?: string;
  messageAt: number;
};

export type TodaySummaryLink = {
  id: string;
  threadId: string;
  url: string;
  domain: string;
  sourceKind: string;
  title: string;
  description?: string;
  senderName?: string;
  aiSummary?: string;
  isStarred: boolean;
  messageAt: number;
};

export type SummaryReport = {
  day: string;
  threadId: string;
  threadName: string;
  kind: string;
  content: string;
  generation: number;
  createdAt: number;
  updatedAt: number;
};

export type TodaySummary = {
  serverId?: string;
  accountId?: string;
  dueTodos: TodaySummaryTodo[];
  overdueCount: number;
  dueFollowups: TodaySummaryFollowup[];
  workCircleCount: number;
  recentFiles: TodaySummaryFile[];
  unreadLinks: TodaySummaryLink[];
  todayReport: SummaryReport | null;
  yesterdayReport: SummaryReport | null;
};

export type WorkplaceTodayViewProps = WorkplaceAppProps & {
  apps?: readonly AppDefinition[];
};

/** Formats a local calendar date without converting through UTC. */
export function localDateString(date: Date): string {
  const year = String(date.getFullYear());
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

/** Query parameters for the Today summary endpoint, using the browser's local calendar. */
export function todaySummaryQuery(now: Date): URLSearchParams {
  const y = now.getFullYear();
  const m = now.getMonth();
  const d = now.getDate();
  return new URLSearchParams({
    today: localDateString(new Date(y, m, d)),
    yesterday: localDateString(new Date(y, m, d - 1)),
    tzOffsetMinutes: String(now.getTimezoneOffset()),
  });
}

function emptySummary(): TodaySummary {
  return {
    dueTodos: [],
    overdueCount: 0,
    dueFollowups: [],
    workCircleCount: 0,
    recentFiles: [],
    unreadLinks: [],
    todayReport: null,
    yesterdayReport: null,
  };
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function priorityLabel(priority: string): string {
  if (priority === "high") return t("todos.priorityHigh");
  if (priority === "low") return t("todos.priorityLow");
  return t("todos.priorityNormal");
}

function isOverdue(dueAt: number | undefined, todayStart: number): boolean {
  return dueAt != null && dueAt < todayStart;
}

function dueLabel(dueAt: number, todayStart: number, todayEnd: number): string {
  if (dueAt < todayStart) return t("todos.bucketOverdue");
  if (dueAt < todayEnd) return t("todos.bucketToday");
  return new Date(dueAt).toLocaleDateString(undefined, { month: "numeric", day: "numeric" });
}

function fileCategory(category: string): FileCategory {
  return (FILE_CATEGORIES as readonly string[]).includes(category) ? (category as FileCategory) : "other";
}

function TodayHeader() {
  return (
    <header className="today-head">
      <div className="today-title-group">
        <span className="today-title-badge" aria-hidden="true">
          <CalendarCheck size={20} strokeWidth={1.9} />
        </span>
        <div>
          <h1>{t("workplace.todayTitle")}</h1>
          <p>{t("workplace.todaySubtitle")}</p>
        </div>
      </div>
    </header>
  );
}

function SectionEmpty({ icon, title, hint }: { icon: ReactNode; title: string; hint: string }) {
  return (
    <div className="today-section-empty">
      <span className="today-section-empty-icon" aria-hidden="true">
        {icon}
      </span>
      <div>
        <h4>{title}</h4>
        <p>{hint}</p>
      </div>
    </div>
  );
}

function SectionLink({ label, onClick }: { label: string; onClick?: () => void }) {
  if (!onClick) return null;
  return (
    <button type="button" className="today-section-link" onClick={onClick}>
      <span>{label}</span>
      <ArrowRight size={13} strokeWidth={1.9} aria-hidden="true" />
    </button>
  );
}

type QuickAskProps = {
  serverId: string;
  accountId: string;
  onOpenWorkplaceApp?: (appId: AppId | null) => void;
};

function QuickAsk({ serverId, accountId, onOpenWorkplaceApp }: QuickAskProps) {
  const [draft, setDraft] = useState("");
  const composingRef = useRef(false);

  const submit = () => {
    const trimmed = draft.trim();
    if (!trimmed) return;
    assistantStore.stagePrompt({ serverId, accountId, threadId: WORKPLACE_THREAD_ID }, trimmed);
    onOpenWorkplaceApp?.("assistant");
    setDraft("");
  };

  return (
    <section className="today-quick-ask" aria-label={t("workplace.quickAskLabel")}>
      <div className="today-quick-ask-head">
        <span className="today-quick-ask-icon" aria-hidden="true">
          <Sparkles size={17} strokeWidth={1.9} />
        </span>
        <div>
          <h2>{t("workplace.quickAskTitle")}</h2>
          <p>{t("workplace.quickAskHint")}</p>
        </div>
      </div>
      <form
        className="today-quick-ask-form"
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
      >
        <textarea
          className="today-quick-ask-input"
          rows={2}
          value={draft}
          placeholder={t("workplace.quickAskPlaceholder")}
          aria-label={t("workplace.quickAskPlaceholder")}
          onChange={(event) => setDraft(event.target.value)}
          onCompositionStart={() => {
            composingRef.current = true;
          }}
          onCompositionEnd={() => {
            composingRef.current = false;
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey && !composingRef.current) {
              event.preventDefault();
              submit();
            }
          }}
        />
        <button type="submit" className="today-quick-ask-submit" disabled={!draft.trim()}>
          <Send size={14} strokeWidth={1.9} aria-hidden="true" />
          <span>{t("workplace.quickAskAction")}</span>
        </button>
      </form>
    </section>
  );
}

type ActionsProps = {
  summary: TodaySummary;
  resolveThreadName: (threadId: string) => string;
  onOpenChat: (threadId: string) => void;
  onJumpToMessage: (threadId: string, messageId: string) => void;
  onOpenWorkplaceApp?: (appId: AppId | null) => void;
  onComplete: (todo: TodaySummaryTodo) => void;
  pendingTodoIds: Set<string>;
  todayStart: number;
  todayEnd: number;
};

function TodayActions({
  summary,
  resolveThreadName,
  onOpenChat,
  onJumpToMessage,
  onOpenWorkplaceApp,
  onComplete,
  pendingTodoIds,
  todayStart,
  todayEnd,
}: ActionsProps) {
  const todos = summary.dueTodos;

  return (
    <section className="today-card today-actions" aria-label={t("workplace.actionsTitle")}>
      <div className="today-card-head">
        <div>
          <h2>{t("workplace.actionsTitle")}</h2>
          <div className="today-metrics">
            <span className={`today-metric${summary.overdueCount > 0 ? " danger" : ""}`}>{t("workplace.overdueMetric", { count: summary.overdueCount })}</span>
            <span className="today-metric">{t("workplace.workCircleMetric", { count: summary.workCircleCount })}</span>
          </div>
        </div>
        <SectionLink label={t("workplace.viewAllTodos")} onClick={onOpenWorkplaceApp ? () => onOpenWorkplaceApp("todo") : undefined} />
      </div>

      {todos.length === 0 && summary.dueFollowups.length === 0 ? (
        <SectionEmpty icon={<CheckCircle2 size={19} strokeWidth={1.7} />} title={t("workplace.actionsEmptyTitle")} hint={t("workplace.actionsEmptyHint")} />
      ) : (
        <div className="today-action-groups">
          {todos.length > 0 && (
            <div className="today-action-group">
              <div className="today-group-head">
                <span>
                  <ListTodo size={14} strokeWidth={1.9} aria-hidden="true" />
                  <span>{t("workplace.todoSectionTitle")}</span>
                </span>
                <span className="today-group-count">{t("workplace.itemCount", { count: todos.length })}</span>
              </div>
              <ul className="today-todo-list">
                {todos.map((todo) => {
                  const overdue = isOverdue(todo.dueAt, todayStart);
                  const isWorkplaceOrigin = todo.threadId === WORKPLACE_THREAD_ID;
                  const sourceLabel = isWorkplaceOrigin ? t("workplace.title") : emojiText(resolveThreadName(todo.threadId));
                  const pending = pendingTodoIds.has(todo.id);
                  return (
                    <li key={todo.id} className={`today-todo-row${overdue ? " overdue" : ""}${pending ? " pending" : ""}`}>
                      <label className="today-checkbox-wrap">
                        <input
                          type="checkbox"
                          className="today-checkbox-input"
                          checked={false}
                          disabled={pending}
                          aria-label={t("todos.markComplete")}
                          onChange={() => onComplete(todo)}
                        />
                        <span className="today-checkbox" aria-hidden="true" />
                      </label>
                      <div className="today-todo-body">
                        <span className="today-todo-text">{emojiText(todo.text)}</span>
                        <div className="today-todo-meta">
                          {todo.dueAt != null && (
                            <span className={`today-due-badge${overdue ? " overdue" : ""}`}>
                              <Clock3 size={11} strokeWidth={1.9} aria-hidden="true" />
                              {dueLabel(todo.dueAt, todayStart, todayEnd)}
                            </span>
                          )}
                          {isWorkplaceOrigin ? (
                            <span className="workplace-origin-tag">{sourceLabel}</span>
                          ) : (
                            <button
                              type="button"
                              className="workplace-origin-link"
                              onClick={() => {
                                if (todo.sourceMessageId) onJumpToMessage(todo.threadId, todo.sourceMessageId);
                                else onOpenChat(todo.threadId);
                              }}
                            >
                              <MessageCircleMore size={12} strokeWidth={1.8} aria-hidden="true" />
                              <span>{sourceLabel}</span>
                            </button>
                          )}
                          {todo.sourceSenderName && (
                            <span className="workplace-sender-meta">{t("todos.fromSender", { name: emojiText(todo.sourceSenderName) })}</span>
                          )}
                          <span className={`today-priority p-${todo.priority}`}>{priorityLabel(todo.priority)}</span>
                        </div>
                      </div>
                    </li>
                  );
                })}
              </ul>
            </div>
          )}

          {summary.dueFollowups.length > 0 && (
            <div className="today-action-group">
              <div className="today-group-head">
                <span>
                  <Users size={14} strokeWidth={1.9} aria-hidden="true" />
                  <span>{t("workplace.followupsTitle")}</span>
                </span>
                <span className="today-group-count">{t("workplace.itemCount", { count: summary.dueFollowups.length })}</span>
              </div>
              <ul className="today-followup-list">
                {summary.dueFollowups.map((followup) => {
                  const overdue = followup.nextFollowupAt < todayStart;
                  return (
                    <li key={`${followup.serverId}:${followup.accountId}:${followup.threadId}`}>
                      <button type="button" className="today-followup-row" onClick={() => onOpenChat(followup.threadId)}>
                        <span className="today-followup-avatar" aria-hidden="true">
                          {followup.displayName.trim().slice(0, 1).toUpperCase() || "?"}
                        </span>
                        <span className="today-followup-body">
                          <span className="today-followup-name">
                            <span>{emojiText(followup.displayName || t("workplace.unnamedCustomer"))}</span>
                            {followup.company && <span className="today-followup-company">{emojiText(followup.company)}</span>}
                            {followup.stage && <span className="today-followup-stage">{emojiText(followup.stage)}</span>}
                          </span>
                          {followup.pinnedNote && <span className="today-followup-note">{emojiText(followup.pinnedNote)}</span>}
                        </span>
                        <span className={`today-due-badge${overdue ? " overdue" : ""}`}>
                          <Clock3 size={11} strokeWidth={1.9} aria-hidden="true" />
                          {dueLabel(followup.nextFollowupAt, todayStart, todayEnd)}
                        </span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </div>
          )}
        </div>
      )}
    </section>
  );
}

type ReportsProps = {
  summary: TodaySummary;
  onOpenWorkplaceApp?: (appId: AppId | null) => void;
};

function ReportsSection({ summary, onOpenWorkplaceApp }: ReportsProps) {
  const openReport = onOpenWorkplaceApp ? () => onOpenWorkplaceApp("report") : undefined;
  const today = summary.todayReport;
  const yesterday = summary.yesterdayReport;
  const showCatchup = today == null && yesterday != null;

  return (
    <section className="today-card today-report-card" aria-label={t("workplace.reportsTitle")}>
      <div className="today-card-head">
        <div>
          <h2>{t("workplace.reportsTitle")}</h2>
          <p className="today-card-subtitle">{t("workplace.reportsSubtitle")}</p>
        </div>
        <SectionLink label={t("workplace.openDailyReport")} onClick={openReport} />
      </div>
      {today ? (
        <button type="button" className="today-report-row" onClick={openReport} disabled={!openReport}>
          <span className="today-report-icon" aria-hidden="true">
            <Newspaper size={18} strokeWidth={1.8} />
          </span>
          <span className="today-report-body">
            <span className="today-report-kicker">{t("report.todayAllTitle")}</span>
            <span className="today-report-preview">{reportPreview(today.content) || t("workplace.reportNoPreview")}</span>
            <span className="today-report-meta">{today.day}</span>
          </span>
        </button>
      ) : (
        <SectionEmpty
          icon={<CalendarClock size={19} strokeWidth={1.7} />}
          title={t("workplace.todayReportEmptyTitle")}
          hint={t("workplace.todayReportEmptyHint")}
        />
      )}

      {showCatchup && yesterday && (
        <div className="today-catchup">
          <div className="today-catchup-head">
            <span className="today-catchup-pill">{t("workplace.yesterdayCatchup")}</span>
            <span className="today-catchup-day">{yesterday.day}</span>
          </div>
          <p className="today-catchup-preview">{reportPreview(yesterday.content) || t("workplace.reportNoPreview")}</p>
          <button type="button" className="today-catchup-btn" onClick={openReport}>
            <span>{t("workplace.readYesterdayReport")}</span>
            <ArrowRight size={13} strokeWidth={1.9} aria-hidden="true" />
          </button>
        </div>
      )}
    </section>
  );
}

type AssetsProps = {
  summary: TodaySummary;
  resolveThreadName: (threadId: string) => string;
  onOpenWorkplaceApp?: (appId: AppId | null) => void;
};

function RecentAssets({ summary, resolveThreadName, onOpenWorkplaceApp }: AssetsProps) {
  const files = summary.recentFiles.slice(0, 5);
  const links = summary.unreadLinks.slice(0, 5);

  return (
    <section className="today-card today-assets" aria-label={t("workplace.assetsTitle")}>
      <div className="today-card-head">
        <div>
          <h2>{t("workplace.assetsTitle")}</h2>
          <p className="today-card-subtitle">{t("workplace.assetsSubtitle")}</p>
        </div>
      </div>

      <div className="today-asset-columns">
        <div className="today-asset-column">
          <div className="today-group-head">
            <span>
              <FileText size={14} strokeWidth={1.9} aria-hidden="true" />
              <span>{t("workplace.recentFilesTitle")}</span>
            </span>
            <SectionLink label={t("workplace.viewAllFiles")} onClick={onOpenWorkplaceApp ? () => onOpenWorkplaceApp("files") : undefined} />
          </div>
          {files.length === 0 ? (
            <SectionEmpty icon={<FolderOpen size={18} strokeWidth={1.7} />} title={t("workplace.filesEmptyTitle")} hint={t("workplace.filesEmptyHint")} />
          ) : (
            <ul className="today-file-list">
              {files.map((file) => {
                const category = fileCategory(file.category);
                return (
                  <li key={file.id} className="today-file-row">
                    <span className="today-file-icon" aria-hidden="true">
                      <FileText size={16} strokeWidth={1.8} />
                    </span>
                    <span className="today-file-body">
                      <span className="today-file-name">{emojiText(file.fileName)}</span>
                      <span className="today-file-meta">
                        <span className="today-file-category">{categoryLabel(category)}</span>
                        <span>{formatFileTime(file.messageAt)}</span>
                        <span className="today-file-origin">{emojiText(resolveThreadName(file.threadId))}</span>
                      </span>
                    </span>
                  </li>
                );
              })}
            </ul>
          )}
        </div>

        <div className="today-asset-column">
          <div className="today-group-head">
            <span>
              <Link2 size={14} strokeWidth={1.9} aria-hidden="true" />
              <span>{t("workplace.unreadLinksTitle")}</span>
            </span>
            <SectionLink label={t("workplace.viewAllLinks")} onClick={onOpenWorkplaceApp ? () => onOpenWorkplaceApp("links") : undefined} />
          </div>
          {links.length === 0 ? (
            <SectionEmpty icon={<Link2 size={18} strokeWidth={1.7} />} title={t("workplace.linksEmptyTitle")} hint={t("workplace.linksEmptyHint")} />
          ) : (
            <ul className="today-link-list">
              {links.map((link) => {
                const href = webAddress(link.url);
                const title = emojiText(link.title.trim() || link.domain || link.url);
                const summaryText = link.aiSummary?.trim() || link.description?.trim() || "";
                const unreadLabel = t("links.unreadBadge");
                return (
                  <li key={link.id} className="today-link-row">
                    <div className="today-link-head">
                      {href ? (
                        <a className="today-link-title" href={href} target="_blank" rel="noreferrer">
                          {title}
                        </a>
                      ) : (
                        <span className="today-link-title">{title}</span>
                      )}
                      {link.isStarred && (
                        <span className="today-link-star" role="img" aria-label={t("workplace.starredLink")}>
                          <Star size={12} strokeWidth={1.9} fill="currentColor" aria-hidden="true" />
                        </span>
                      )}
                      <span className="today-link-unread">{unreadLabel}</span>
                    </div>
                    <div className="today-link-meta">
                      {link.domain && <span className="today-link-domain">{emojiText(link.domain)}</span>}
                      <span className="today-link-origin">{emojiText(resolveThreadName(link.threadId))}</span>
                      {link.messageAt > 0 && (
                        <span className="today-link-date">{new Date(link.messageAt).toLocaleDateString(undefined, { month: "numeric", day: "numeric" })}</span>
                      )}
                    </div>
                    {summaryText && <p className="today-link-summary">{emojiText(summaryText)}</p>}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </div>
    </section>
  );
}

type AppsStripProps = {
  apps: readonly AppDefinition[];
  onOpenWorkplaceApp?: (appId: AppId | null) => void;
};

function AppsStrip({ apps, onOpenWorkplaceApp }: AppsStripProps) {
  const enabled = apps.filter(isWorkplaceAppEnabled);
  if (enabled.length === 0) return null;
  return (
    <section className="today-apps" aria-label={t("workplace.appsStripTitle")}>
      <div className="today-apps-head">
        <h2>{t("workplace.appsStripTitle")}</h2>
      </div>
      <div className="today-apps-grid">
        {enabled.map((app) => {
          const AppIcon = app.icon;
          return (
            <button key={app.id} type="button" className="today-app-tile" onClick={() => onOpenWorkplaceApp?.(app.id)} disabled={!onOpenWorkplaceApp}>
              <span className={`today-app-icon tone-${app.id}`} aria-hidden="true">
                <AppIcon size={17} strokeWidth={1.9} />
              </span>
              <span className="today-app-copy">
                <span className="today-app-label">{app.label()}</span>
                <span className="today-app-description">{app.description(t("workplace.allConversations"))}</span>
              </span>
            </button>
          );
        })}
      </div>
    </section>
  );
}

/**
 * Workplace home: one fast Today cockpit across Todos, customer follow-ups,
 * Daily Reports, recent Files, unread Links, and the Global Copilot quick ask.
 */
export function WorkplaceTodayView({
  serverId,
  accountId,
  client,
  resolveThreadName,
  onOpenChat,
  onJumpToMessage,
  onOpenWorkplaceApp,
  apps = APP_REGISTRY,
}: WorkplaceTodayViewProps) {
  const [summary, setSummary] = useState<TodaySummary>(emptySummary);
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [pendingTodoIds, setPendingTodoIds] = useState<Set<string>>(() => new Set());
  const requestSeq = useRef(0);
  const pendingRef = useRef<Set<string>>(new Set());
  const now = new Date();
  const todayStart = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const todayEnd = todayStart + 86_400_000;

  const load = useCallback(async () => {
    const seq = ++requestSeq.current;
    setRefreshing(true);
    setError(null);
    const params = new URLSearchParams(todaySummaryQuery(new Date()));
    if (serverId) params.set("serverId", serverId);
    params.set("accountId", accountId);
    try {
      const res = await client.request<TodaySummary>("GET", `/v1/apps/assistant/today-summary?${params.toString()}`);
      if (seq !== requestSeq.current) return;
      setSummary(res);
      setStatus("ready");
    } catch (err) {
      if (seq !== requestSeq.current) return;
      setError(errorMessage(err));
      setStatus("error");
    } finally {
      if (seq === requestSeq.current) setRefreshing(false);
    }
  }, [client, serverId, accountId]);

  useEffect(() => {
    setSummary(emptySummary());
    setStatus("loading");
    setError(null);
    setActionError(null);
    setPendingTodoIds(new Set());
    pendingRef.current = new Set();
    void load();
    return () => {
      requestSeq.current += 1;
    };
  }, [load]);

  const completeTodo = (todo: TodaySummaryTodo) => {
    if (pendingRef.current.has(todo.id)) return;
    pendingRef.current.add(todo.id);
    setPendingTodoIds(new Set(pendingRef.current));
    setActionError(null);
    const wasOverdue = isOverdue(todo.dueAt, todayStart);
    void client
      .request("PATCH", `/v1/apps/todo/items/${encodeURIComponent(todo.id)}`, {
        serverId: todo.serverId || serverId,
        accountId: todo.accountId || accountId,
        threadId: todo.threadId,
        completed: true,
      })
      .then(() => {
        pendingRef.current.delete(todo.id);
        setPendingTodoIds(new Set(pendingRef.current));
        setSummary((prev) => ({
          ...prev,
          dueTodos: prev.dueTodos.filter((item) => item.id !== todo.id),
          overdueCount: wasOverdue ? Math.max(0, prev.overdueCount - 1) : prev.overdueCount,
        }));
      })
      .catch((err) => {
        pendingRef.current.delete(todo.id);
        setPendingTodoIds(new Set(pendingRef.current));
        setActionError(t("workplace.completeFailed", { message: errorMessage(err) }));
      });
  };

  return (
    <section className="workplace-today" aria-label={t("workplace.todayTitle")}>
      <TodayHeader />

      {status === "loading" && summary.dueTodos.length === 0 && summary.recentFiles.length === 0 && !summary.todayReport ? (
        <div className="today-loading" role="status">
          <Spinner size="md" tone="accent" />
          <p>{t("workplace.todayLoading")}</p>
        </div>
      ) : (
        <>
          <QuickAsk serverId={serverId} accountId={accountId} onOpenWorkplaceApp={onOpenWorkplaceApp} />

          {status === "error" && (
            <div className="today-error" role="alert">
              <span>
                <strong>{t("workplace.todayLoadFailed")}</strong>
                {error && <span className="today-error-detail">{error}</span>}
              </span>
              <button type="button" className="workplace-retry-btn" onClick={() => void load()}>
                <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
                <span>{t("todos.retry")}</span>
              </button>
            </div>
          )}

          <div className="today-toolbar">
            {refreshing && status === "ready" && (
              <span className="today-refreshing" role="status">
                <Spinner size="xs" />
                <span>{t("workplace.refreshing")}</span>
              </span>
            )}
            <button type="button" className="today-refresh" onClick={() => void load()} disabled={refreshing}>
              <RefreshCw size={14} strokeWidth={1.8} aria-hidden="true" />
              <span>{t("workplace.refresh")}</span>
            </button>
          </div>

          {actionError && (
            <div className="today-inline-error" role="alert">
              <span>{actionError}</span>
            </div>
          )}

          <div className="today-grid">
            <TodayActions
              summary={summary}
              resolveThreadName={resolveThreadName}
              onOpenChat={onOpenChat}
              onJumpToMessage={onJumpToMessage}
              onOpenWorkplaceApp={onOpenWorkplaceApp}
              onComplete={completeTodo}
              pendingTodoIds={pendingTodoIds}
              todayStart={todayStart}
              todayEnd={todayEnd}
            />
            <ReportsSection summary={summary} onOpenWorkplaceApp={onOpenWorkplaceApp} />
          </div>

          <RecentAssets summary={summary} resolveThreadName={resolveThreadName} onOpenWorkplaceApp={onOpenWorkplaceApp} />
          <AppsStrip apps={apps} onOpenWorkplaceApp={onOpenWorkplaceApp} />
        </>
      )}
    </section>
  );
}
