import { useEffect, useState, useSyncExternalStore } from "react";
import { Bell, Check, ListTodo, Plus, RefreshCw, Trash2 } from "lucide-react";
import { emojiText } from "../../emoji-text.ts";
import { t } from "../../i18n.ts";
import { IconButton } from "../../primitives/icon-button.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppsClient } from "../client.ts";
import type { AppPanelProps, AppScope } from "../types.ts";
import { todoStore, type TodoItem, type TodoPriority } from "./todo-store.ts";
import "./todo-panel.css";

function endOfDay(ms: number): number {
  const date = new Date(ms);
  date.setHours(23, 59, 59, 999);
  return date.getTime();
}

function plusDays(ms: number, days: number): number {
  const date = new Date(ms);
  date.setDate(date.getDate() + days);
  return date.getTime();
}

function thisFriday(ms: number): number {
  const date = new Date(ms);
  const target = (5 - date.getDay() + 7) % 7;
  date.setDate(date.getDate() + target);
  return date.getTime();
}

function toLocalInputValue(ms: number): string {
  const date = new Date(ms);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function fromLocalInputValue(value: string): number {
  return new Date(value).getTime();
}

function sameDay(a: number, b: number): boolean {
  const da = new Date(a);
  const db = new Date(b);
  return da.getFullYear() === db.getFullYear() && da.getMonth() === db.getMonth() && da.getDate() === db.getDate();
}

/** Right-side panel app listing and managing todos stored in `apps-service`. */
export function TodoPanel({ scope, conversationTitle, client }: AppPanelProps) {
  const [draft, setDraft] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const allTodos = useSyncExternalStore(todoStore.subscribe, todoStore.snapshot);
  const threadState = todoStore.forScope(allTodos, scope);
  const { items, status, error } = threadState;
  const pending = items.filter((item) => !item.completed);
  const completed = items.filter((item) => item.completed);
  const contextLabel = conversationTitle.trim() || t("sidePanel.title");
  const { serverId, accountId, threadId } = scope;

  useEffect(() => {
    void todoStore.load(client, { serverId, accountId, threadId });
  }, [client, serverId, accountId, threadId]);

  const submitDraft = () => {
    const trimmed = draft.trim();
    if (!trimmed || submitting) return;
    setSubmitting(true);
    setSubmitError(null);
    void todoStore
      .add(client, scope, trimmed)
      .then(() => setDraft(""))
      .catch((err) => setSubmitError(err instanceof Error ? err.message : t("todos.saveFailed")))
      .finally(() => setSubmitting(false));
  };

  return (
    <div className="todo-panel">
      <form
        className="todo-add-form"
        onSubmit={(event) => {
          event.preventDefault();
          submitDraft();
        }}
      >
        <input
          type="text"
          className="todo-add-input"
          value={draft}
          maxLength={240}
          disabled={submitting}
          placeholder={t("todos.addPlaceholder")}
          aria-label={t("todos.addPlaceholder")}
          onChange={(event) => {
            setDraft(event.target.value);
            if (submitError) setSubmitError(null);
          }}
        />
        <IconButton size="sm" variant="surface" className="todo-add-submit" label={t("todos.addButton")} type="submit" disabled={!draft.trim() || submitting}>
          <Plus size={16} strokeWidth={2} />
        </IconButton>
      </form>

      {(submitError || (error && items.length > 0)) && (
        <div className="todo-inline-error" role="alert">
          <span>{submitError || error}</span>
        </div>
      )}

      {status === "loading" && items.length === 0 ? (
        <div className="side-panel-placeholder" role="status">
          <Spinner size="md" />
          <p>{t("todos.loading")}</p>
        </div>
      ) : status === "error" && items.length === 0 ? (
        <div className="side-panel-placeholder" role="alert">
          <span className="side-panel-placeholder-icon" aria-hidden="true">
            <ListTodo size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("todos.loadFailed")}</h3>
          <p>{error || t("todos.emptyHint", { name: contextLabel })}</p>
          <button type="button" className="todo-retry-btn" onClick={() => void todoStore.load(client, scope, true)}>
            <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("todos.retry")}</span>
          </button>
        </div>
      ) : items.length === 0 ? (
        <div className="side-panel-placeholder">
          <span className="side-panel-placeholder-icon" aria-hidden="true">
            <ListTodo size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("todos.emptyTitle")}</h3>
          <p>{t("todos.emptyHint", { name: contextLabel })}</p>
        </div>
      ) : (
        <div className="todo-sections">
          {pending.length > 0 && (
            <section className="todo-section" aria-label={t("todos.pendingSection")}>
              <div className="todo-section-header">
                <span>{t("todos.pendingCount", { count: pending.length })}</span>
              </div>
              <ul className="todo-list">
                {pending.map((item) => (
                  <TodoRow key={item.id} item={item} client={client} scope={scope} />
                ))}
              </ul>
            </section>
          )}

          {completed.length > 0 && (
            <section className="todo-section todo-section-completed" aria-label={t("todos.completedSection")}>
              <div className="todo-section-header">
                <span>{t("todos.completedCount", { count: completed.length })}</span>
                <button type="button" className="todo-clear-btn" onClick={() => void todoStore.clearCompleted(client, scope)}>
                  {t("todos.clearCompleted")}
                </button>
              </div>
              <ul className="todo-list">
                {completed.map((item) => (
                  <TodoRow key={item.id} item={item} client={client} scope={scope} />
                ))}
              </ul>
            </section>
          )}
        </div>
      )}
    </div>
  );
}

function TodoRow({ item, client, scope }: { item: TodoItem; client: AppsClient; scope: AppScope }) {
  const [customDue, setCustomDue] = useState(false);
  const now = Date.now();

  const applyDuePreset = (value: string) => {
    if (value === "today") void todoStore.update(client, scope, item.id, { dueAt: endOfDay(now) });
    else if (value === "tomorrow") void todoStore.update(client, scope, item.id, { dueAt: endOfDay(plusDays(now, 1)) });
    else if (value === "friday") void todoStore.update(client, scope, item.id, { dueAt: endOfDay(thisFriday(now)) });
    else if (value === "clear") void todoStore.update(client, scope, item.id, { dueAt: null });
    else if (value === "custom") setCustomDue(true);
  };

  const dueLabel = (ms: number) =>
    sameDay(ms, now)
      ? t("todos.dueToday")
      : sameDay(ms, plusDays(now, 1))
        ? t("todos.dueTomorrow")
        : new Date(ms).toLocaleDateString(undefined, { month: "numeric", day: "numeric" });

  const reminderOn = item.remindAt != null;

  return (
    <li className={`todo-row${item.completed ? " completed" : ""}`}>
      <label className="todo-checkbox-wrap">
        <input
          type="checkbox"
          className="todo-checkbox-input"
          checked={item.completed}
          aria-label={item.completed ? t("todos.markIncomplete") : t("todos.markComplete")}
          onChange={() => void todoStore.toggle(client, scope, item.id, !item.completed)}
        />
        <span className="todo-checkbox" aria-hidden="true">
          {item.completed && <Check size={12} strokeWidth={2.6} />}
        </span>
      </label>
      <div className="todo-row-body">
        <span className="todo-row-text">{emojiText(item.text)}</span>
        <div className="todo-row-meta-line">
          {item.sourceSenderName && <span className="todo-row-meta">{t("todos.fromSender", { name: emojiText(item.sourceSenderName) })}</span>}
          {item.dueAt != null && <span className="todo-row-due">{dueLabel(item.dueAt)}</span>}
        </div>
        {!item.completed && (
          <div className="todo-row-controls">
            <select
              className="todo-priority-select"
              value={item.priority}
              aria-label={t("todos.priorityLabel")}
              onChange={(event) => void todoStore.update(client, scope, item.id, { priority: event.target.value as TodoPriority })}
            >
              <option value="low">{t("todos.priorityLow")}</option>
              <option value="normal">{t("todos.priorityNormal")}</option>
              <option value="high">{t("todos.priorityHigh")}</option>
            </select>
            <select className="todo-due-select" value="" aria-label={t("todos.dueLabel")} onChange={(event) => applyDuePreset(event.target.value)}>
              <option value="">{item.dueAt != null ? t("todos.dueSetLabel", { date: dueLabel(item.dueAt) }) : t("todos.dueSet")}</option>
              <option value="today">{t("todos.dueToday")}</option>
              <option value="tomorrow">{t("todos.dueTomorrow")}</option>
              <option value="friday">{t("todos.dueFriday")}</option>
              <option value="custom">{t("todos.dueCustom")}</option>
              {item.dueAt != null && <option value="clear">{t("todos.dueClear")}</option>}
            </select>
            <label className={`todo-remind${reminderOn ? " on" : ""}`}>
              <input
                type="checkbox"
                checked={reminderOn}
                aria-label={t("todos.remind")}
                onChange={(event) => {
                  if (event.target.checked) {
                    void todoStore.update(client, scope, item.id, { remindAt: item.dueAt ?? now + 3_600_000 });
                  } else {
                    void todoStore.update(client, scope, item.id, { remindAt: null });
                  }
                }}
              />
              <Bell size={12} strokeWidth={1.8} aria-hidden="true" />
              <span>{t("todos.remind")}</span>
            </label>
          </div>
        )}
        {customDue && (
          <input
            type="datetime-local"
            className="todo-datetime-input"
            aria-label={t("todos.dueCustom")}
            value={item.dueAt != null ? toLocalInputValue(item.dueAt) : toLocalInputValue(plusDays(now, 1))}
            onChange={(event) => {
              if (event.target.value) {
                void todoStore.update(client, scope, item.id, { dueAt: fromLocalInputValue(event.target.value) });
              }
              setCustomDue(false);
            }}
          />
        )}
      </div>
      <IconButton size="xs" className="todo-row-delete" label={t("todos.deleteItem")} onClick={() => void todoStore.remove(client, scope, item.id)}>
        <Trash2 size={14} strokeWidth={1.7} />
      </IconButton>
    </li>
  );
}
