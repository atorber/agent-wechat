import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { NativeMessage } from "@agent-wechat/shared";
import { Check, Plus, Sparkles, X } from "lucide-react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppsClient } from "../client.ts";
import { todoStore } from "../todo/todo-store.ts";
import "./catch-up-banner.css";

const COLLECT_LIMIT = 200;

export type CatchupResult = {
  summary: string;
  mentionsAndActions: string[];
  decisions: string[];
  filesAndLinks: string[];
  suggestedTodos: string[];
};

export type CatchUpBannerProps = {
  serverId: string;
  accountId: string;
  threadId: string;
  chatName: string;
  isGroup: boolean;
  unreadCount: number;
  ownName?: string;
  client: AppsClient;
  /** The active chat's messages, newest last; the banner collects the recent ones. */
  messages: NativeMessage[];
  resolveName: (id: string) => string;
  onDismiss: () => void;
};

function catchupTodoSourceId(threadId: string, text: string): string {
  let hash = 2166136261;
  for (let index = 0; index < text.length; index++) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return `catchup:${threadId}:${(hash >>> 0).toString(36)}`;
}

function collectCatchupMessages(
  messages: NativeMessage[],
  resolveName: (id: string) => string,
): Array<{ senderName: string; isSelf: boolean; text: string; at: boolean }> {
  const out: Array<{ senderName: string; isSelf: boolean; text: string; at: boolean }> = [];
  for (const message of messages.slice(-COLLECT_LIMIT)) {
    if (message.recall) continue;
    const text = (message.body ?? "").trim();
    if (!text) continue;
    const isSelf = message.direction === "outgoing";
    out.push({
      senderName: isSelf ? "" : message.senderId ? resolveName(message.senderId).trim() || message.senderId : "",
      isSelf,
      text,
      at: message.mentions?.self === true || message.mentions?.all === true,
    });
  }
  return out;
}

/** One single-line banner above the message list plus its collapsible summary card. */
export function CatchUpBanner({
  serverId,
  accountId,
  threadId,
  chatName,
  isGroup,
  unreadCount,
  ownName,
  client,
  messages,
  resolveName,
  onDismiss,
}: CatchUpBannerProps) {
  const [result, setResult] = useState<CatchupResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [collapsed, setCollapsed] = useState(false);

  const todoScope = useMemo(() => ({ serverId, accountId, threadId }), [serverId, accountId, threadId]);
  const allTodos = useSyncExternalStore(todoStore.subscribe, todoStore.snapshot);
  const todoState = todoStore.forScope(allTodos, todoScope);
  const [adding, setAdding] = useState<string | null>(null);

  useEffect(() => {
    if (result) void todoStore.load(client, todoScope);
  }, [client, result, todoScope]);

  const addedIds = useMemo(() => new Set(todoState.items.map((item) => item.sourceMessageId).filter((id): id is string => Boolean(id))), [todoState.items]);

  const runCatchup = async () => {
    if (loading) return;
    setLoading(true);
    setError(null);
    try {
      const body = {
        serverId,
        accountId,
        threadId,
        chatName,
        isGroup,
        unreadCount,
        ...(ownName ? { ownName } : {}),
        messages: collectCatchupMessages(messages, resolveName),
      };
      const res = await client.request<CatchupResult>("POST", "/v1/apps/report/catch-up", body);
      setResult(res);
      setCollapsed(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : t("report.generateFailed"));
    } finally {
      setLoading(false);
    }
  };

  const addTodo = (text: string) => {
    const sourceId = catchupTodoSourceId(threadId, text);
    if (adding !== null || addedIds.has(sourceId)) return;
    setAdding(sourceId);
    void todoStore
      .add(client, todoScope, text, { messageId: sourceId })
      .catch((err) => setError(err instanceof Error ? err.message : t("report.todoAddFailed")))
      .finally(() => setAdding(null));
  };

  return (
    <div className="catchup-banner-wrap">
      <div className="catchup-banner" role="status">
        <span className="catchup-banner-icon" aria-hidden="true">
          <Sparkles size={13} strokeWidth={1.9} />
        </span>
        <span className="catchup-banner-text">{t("report.catchUpUnread", { count: unreadCount })}</span>
        <button type="button" className="catchup-action" disabled={loading} onClick={() => void runCatchup()}>
          {loading ? <Spinner size="xs" /> : null}
          <span>{loading ? t("report.catchUpLoading") : t("report.catchUpAction")}</span>
        </button>
        <button type="button" className="catchup-dismiss" aria-label={t("report.catchUpDismiss")} onClick={onDismiss}>
          <X size={13} strokeWidth={2} />
        </button>
      </div>

      {error && (
        <div className="catchup-error" role="alert">
          <span>{error}</span>
        </div>
      )}

      {result && collapsed && (
        <button type="button" className="catchup-expand" onClick={() => setCollapsed(false)}>
          <Sparkles size={12} strokeWidth={1.9} aria-hidden="true" />
          <span>{t("report.catchUpExpand")}</span>
        </button>
      )}

      {result && !collapsed && (
        <div className="catchup-card">
          <div className="catchup-card-head">
            <span className="catchup-card-title">{t("report.catchUpCardTitle")}</span>
            <button type="button" className="catchup-dismiss" aria-label={t("report.catchUpCollapse")} onClick={() => setCollapsed(true)}>
              <X size={12} strokeWidth={2} />
            </button>
          </div>

          {result.summary && (
            <section className="catchup-block">
              <h4>{t("report.sectionSummary")}</h4>
              <p>{result.summary}</p>
            </section>
          )}

          {result.mentionsAndActions.length > 0 && (
            <section className="catchup-block">
              <h4>{t("report.catchUpMentions")}</h4>
              <ul className="catchup-list">
                {result.mentionsAndActions.map((item) => (
                  <li key={item}>{item}</li>
                ))}
              </ul>
            </section>
          )}

          {result.decisions.length > 0 && (
            <section className="catchup-block">
              <h4>{t("report.catchUpDecisions")}</h4>
              <ul className="catchup-list">
                {result.decisions.map((item) => (
                  <li key={item}>{item}</li>
                ))}
              </ul>
            </section>
          )}

          {result.filesAndLinks.length > 0 && (
            <section className="catchup-block">
              <h4>{t("report.catchUpFiles")}</h4>
              <ul className="catchup-list">
                {result.filesAndLinks.map((item) => (
                  <li key={item}>{item}</li>
                ))}
              </ul>
            </section>
          )}

          {result.suggestedTodos.length > 0 && (
            <section className="catchup-block">
              <h4>{t("report.catchUpSuggestedTodos")}</h4>
              <ul className="catchup-todo-list">
                {result.suggestedTodos.map((todo) => {
                  const sourceId = catchupTodoSourceId(threadId, todo);
                  const added = addedIds.has(sourceId);
                  const busy = adding === sourceId;
                  return (
                    <li key={sourceId} className="catchup-todo-item">
                      <span className="catchup-todo-text">{todo}</span>
                      <button
                        type="button"
                        className={`catchup-todo-add${added ? " added" : ""}`}
                        disabled={added || adding !== null}
                        title={added ? t("report.todoAdded") : t("report.todoAdd")}
                        onClick={() => addTodo(todo)}
                      >
                        {added ? <Check size={12} strokeWidth={2.1} aria-hidden="true" /> : <Plus size={12} strokeWidth={2.1} aria-hidden="true" />}
                        <span>{added ? t("report.todoAdded") : busy ? t("report.todoAdding") : t("report.todoAdd")}</span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </section>
          )}
        </div>
      )}
    </div>
  );
}
