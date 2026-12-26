import { useCallback, useEffect, useState } from "react";
import { ArrowLeft, Check, ListTodo, MessageCircleMore, Plus, RefreshCw, Trash2 } from "lucide-react";
import type { AppsClient } from "../apps/client.ts";
import { classifyTodo, type TodoItem } from "../apps/todo/todo-store.ts";
import { emojiText } from "../emoji-text.ts";
import { t } from "../i18n.ts";
import { IconButton } from "../primitives/icon-button.tsx";
import { Spinner } from "../primitives/spinner.tsx";
import "./workplace-todo-view.css";

const WORKPLACE_THREAD_ID = "__workplace__";

type TodoFilter = "today" | "upcoming" | "overdue" | "pending" | "completed";

const FILTERS: TodoFilter[] = ["today", "upcoming", "overdue", "pending", "completed"];

export type WorkplaceTodoViewProps = {
  serverId: string;
  accountId: string;
  client: AppsClient;
  resolveThreadName: (threadId: string) => string;
  onBack: () => void;
  onOpenChat: (threadId: string) => void;
  onJumpToMessage: (threadId: string, messageId: string) => void;
};

function filterLabel(filter: TodoFilter): string {
  switch (filter) {
    case "today":
      return t("todos.bucketToday");
    case "upcoming":
      return t("todos.bucketUpcoming");
    case "overdue":
      return t("todos.bucketOverdue");
    case "pending":
      return t("todos.bucketPending");
    case "completed":
      return t("todos.bucketCompleted");
  }
}

function dueText(ms: number, now: number): string {
  const since = new Date(now);
  const startOfToday = new Date(since.getFullYear(), since.getMonth(), since.getDate()).getTime();
  const endOfToday = startOfToday + 86_400_000 - 1;
  if (ms < startOfToday) return t("todos.bucketOverdue");
  if (ms <= endOfToday) return t("todos.bucketToday");
  return new Date(ms).toLocaleDateString(undefined, { month: "numeric", day: "numeric" });
}

function priorityLabel(item: TodoItem): string | null {
  if (item.priority === "high") return t("todos.priorityHigh");
  if (item.priority === "low") return t("todos.priorityLow");
  return null;
}

/** Full-page Workplace Todo view with smart due-date buckets and source jumps. */
export function WorkplaceTodoView({ serverId, accountId, client, resolveThreadName, onBack, onOpenChat, onJumpToMessage }: WorkplaceTodoViewProps) {
  const [items, setItems] = useState<TodoItem[]>([]);
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [filter, setFilter] = useState<TodoFilter>("today");
  const [draft, setDraft] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const now = Date.now();

  const load = useCallback(async () => {
    setStatus((prev) => (prev === "ready" ? prev : "loading"));
    setError(null);
    const params = new URLSearchParams({ serverId, accountId });
    try {
      const res = await client.request<{ items: TodoItem[] }>("GET", `/v1/apps/todo/items?${params.toString()}`);
      setItems(res.items);
      setStatus("ready");
    } catch (err) {
      setError(err instanceof Error ? err.message : t("todos.loadFailed"));
      setStatus("error");
    }
  }, [client, serverId, accountId]);

  useEffect(() => {
    void load();
  }, [load]);

  const countFor = (candidate: TodoFilter): number => {
    if (candidate === "pending") return items.filter((item) => !item.completed).length;
    return items.filter((item) => classifyTodo(item, now) === candidate).length;
  };

  const visibleItems = filter === "pending" ? items.filter((item) => !item.completed) : items.filter((item) => classifyTodo(item, now) === filter);

  const submitDraft = () => {
    const trimmed = draft.trim();
    if (!trimmed || submitting) return;
    setSubmitting(true);
    setActionError(null);
    void client
      .request<{ item: TodoItem }>("POST", "/v1/apps/todo/items", {
        serverId,
        accountId,
        threadId: WORKPLACE_THREAD_ID,
        text: trimmed,
      })
      .then((res) => {
        setItems((prev) => [res.item, ...prev.filter((item) => item.id !== res.item.id)]);
        setDraft("");
        setStatus("ready");
      })
      .catch((err) => {
        setActionError(err instanceof Error ? err.message : t("todos.saveFailed"));
      })
      .finally(() => setSubmitting(false));
  };

  const toggleItem = (item: TodoItem) => {
    const nextCompleted = !item.completed;
    const prevItems = items;
    setActionError(null);
    setItems((prev) => prev.map((row) => (row.id === item.id ? { ...row, completed: nextCompleted } : row)));
    void client
      .request<{ item: TodoItem }>("PATCH", `/v1/apps/todo/items/${encodeURIComponent(item.id)}`, {
        serverId: item.serverId,
        accountId: item.accountId,
        threadId: item.threadId,
        completed: nextCompleted,
      })
      .then((res) => {
        setItems((prev) => prev.map((row) => (row.id === item.id ? res.item : row)));
      })
      .catch((err) => {
        setItems(prevItems);
        setActionError(err instanceof Error ? err.message : t("todos.saveFailed"));
      });
  };

  const deleteItem = (item: TodoItem) => {
    const prevItems = items;
    setActionError(null);
    setItems((prev) => prev.filter((row) => row.id !== item.id));
    const params = new URLSearchParams({
      serverId: item.serverId,
      accountId: item.accountId,
      threadId: item.threadId,
    });
    void client.request<void>("DELETE", `/v1/apps/todo/items/${encodeURIComponent(item.id)}?${params.toString()}`).catch((err) => {
      setItems(prevItems);
      setActionError(err instanceof Error ? err.message : t("todos.saveFailed"));
    });
  };

  const jumpToSource = (item: TodoItem) => {
    if (item.sourceMessageId) {
      onJumpToMessage(item.threadId, item.sourceMessageId);
    } else {
      onOpenChat(item.threadId);
    }
  };

  return (
    <section className="workplace-todo" aria-label={t("sidePanel.apps.todos.label")}>
      <div className="workplace-todo-header">
        <div className="workplace-todo-title-group">
          <IconButton size="sm" label={t("workplace.back")} onClick={onBack}>
            <ArrowLeft size={17} strokeWidth={1.8} />
          </IconButton>
          <span className="workplace-todo-badge" aria-hidden="true">
            <ListTodo size={18} strokeWidth={1.9} />
          </span>
          <div>
            <h2>{t("sidePanel.apps.todos.label")}</h2>
            <p>{t("workplace.todoSubtitle")}</p>
          </div>
        </div>
        <IconButton size="sm" label={t("workplace.refresh")} onClick={() => void load()}>
          <RefreshCw size={16} strokeWidth={1.75} />
        </IconButton>
      </div>

      <form
        className="workplace-todo-add"
        onSubmit={(event) => {
          event.preventDefault();
          submitDraft();
        }}
      >
        <input
          type="text"
          className="workplace-todo-input"
          value={draft}
          maxLength={240}
          disabled={submitting}
          placeholder={t("workplace.todoPlaceholder")}
          aria-label={t("workplace.todoPlaceholder")}
          onChange={(event) => {
            setDraft(event.target.value);
            if (actionError) setActionError(null);
          }}
        />
        <button type="submit" className="workplace-todo-submit" disabled={!draft.trim() || submitting}>
          <Plus size={15} strokeWidth={2.2} aria-hidden="true" />
          <span>{t("todos.addButton")}</span>
        </button>
      </form>

      <div className="workplace-todo-filters" role="tablist" aria-label={t("workplace.todoFiltersLabel")}>
        {FILTERS.map((candidate) => (
          <button
            key={candidate}
            type="button"
            role="tab"
            aria-selected={filter === candidate}
            className={`workplace-filter-pill${filter === candidate ? " active" : ""}`}
            onClick={() => setFilter(candidate)}
          >
            {filterLabel(candidate)} ({countFor(candidate)})
          </button>
        ))}
      </div>

      {actionError && (
        <div className="todo-inline-error" role="alert">
          <span>{actionError}</span>
        </div>
      )}

      {status === "loading" && items.length === 0 ? (
        <div className="workplace-empty" role="status">
          <Spinner size="md" />
          <p>{t("todos.loading")}</p>
        </div>
      ) : status === "error" && items.length === 0 ? (
        <div className="workplace-empty" role="alert">
          <span className="workplace-empty-icon" aria-hidden="true">
            <ListTodo size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("todos.loadFailed")}</h3>
          <p>{error || t("workplace.todoEmptyHint")}</p>
          <button type="button" className="workplace-retry-btn" onClick={() => void load()}>
            <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("todos.retry")}</span>
          </button>
        </div>
      ) : visibleItems.length === 0 ? (
        <div className="workplace-empty">
          <span className="workplace-empty-icon" aria-hidden="true">
            <ListTodo size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("todos.emptyTitle")}</h3>
          <p>{t("workplace.todoEmptyHint")}</p>
        </div>
      ) : (
        <ul className="workplace-todo-list">
          {visibleItems.map((item) => {
            const isStandalone = item.threadId === WORKPLACE_THREAD_ID;
            const threadLabel = isStandalone ? t("workplace.title") : resolveThreadName(item.threadId);
            const badge = priorityLabel(item);
            return (
              <li key={item.id} className={`workplace-todo-row${item.completed ? " completed" : ""}`}>
                <label className="todo-checkbox-wrap">
                  <input
                    type="checkbox"
                    className="todo-checkbox-input"
                    checked={item.completed}
                    aria-label={item.completed ? t("todos.markIncomplete") : t("todos.markComplete")}
                    onChange={() => toggleItem(item)}
                  />
                  <span className="todo-checkbox" aria-hidden="true">
                    {item.completed && <Check size={12} strokeWidth={2.6} />}
                  </span>
                </label>
                <div className="workplace-todo-row-body">
                  <span className="workplace-todo-row-text">{emojiText(item.text)}</span>
                  <div className="workplace-todo-meta">
                    {isStandalone ? (
                      <span className="workplace-origin-tag">{threadLabel}</span>
                    ) : (
                      <button type="button" className="workplace-origin-link" onClick={() => jumpToSource(item)}>
                        <MessageCircleMore size={12} strokeWidth={1.8} aria-hidden="true" />
                        <span>{emojiText(threadLabel)}</span>
                      </button>
                    )}
                    {!item.completed && item.dueAt != null && (
                      <span className={`workplace-todo-due${classifyTodo(item, now) === "overdue" ? " overdue" : ""}`}>{dueText(item.dueAt, now)}</span>
                    )}
                    {badge && <span className={`workplace-todo-priority p-${item.priority}`}>{badge}</span>}
                    {item.sourceSenderName && (
                      <span className="workplace-sender-meta">{t("todos.fromSender", { name: emojiText(item.sourceSenderName) })}</span>
                    )}
                  </div>
                </div>
                <IconButton size="xs" className="workplace-todo-delete" label={t("todos.deleteItem")} onClick={() => deleteItem(item)}>
                  <Trash2 size={14} strokeWidth={1.7} />
                </IconButton>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
