import { Check, Copy, CornerDownLeft, ListTodo } from "lucide-react";
import { ArticleMarkdown } from "../../article-markdown-view.tsx";
import { t } from "../../i18n.ts";
import type { AppsClient } from "../client.ts";
import { todoStore } from "../todo/todo-store.ts";
import type { AppChatBridge, AppScope } from "../types.ts";
import { useActionNotice } from "./use-action-notice.ts";

/** One assistant reply: its reasoning, its text and the actions that reuse it. */
export function AssistantReplyCard({
  text,
  reasoning,
  scope,
  client,
  chatBridge,
}: {
  text: string;
  reasoning?: string;
  scope: AppScope;
  client: AppsClient;
  chatBridge?: AppChatBridge;
}) {
  const { notice, showNotice, copy } = useActionNotice(text);

  return (
    <article className="assistant-msg assistant-msg-assistant">
      {reasoning && (
        <details className="assistant-thinking">
          <summary>{t("assistant.reasoningLabel")}</summary>
          <p>{reasoning}</p>
        </details>
      )}
      {text && (
        <div className="assistant-markdown">
          <ArticleMarkdown markdown={text} />
        </div>
      )}
      {text && (
        <div className="assistant-msg-actions">
          <button type="button" className="assistant-action-btn" onClick={copy}>
            <Copy size={12} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("assistant.copy")}</span>
          </button>
          {chatBridge && (
            <button
              type="button"
              className="assistant-action-btn"
              onClick={() => {
                chatBridge.insertDraft(text);
                showNotice(t("assistant.inserted"));
              }}
            >
              <CornerDownLeft size={12} strokeWidth={1.8} aria-hidden="true" />
              <span>{t("assistant.insertDraft")}</span>
            </button>
          )}
          <button
            type="button"
            className="assistant-action-btn"
            onClick={() => {
              const snippet = text.split("\n")[0]?.trim() || text.slice(0, 200);
              void todoStore
                .add(client, scope, snippet)
                .then(() => showNotice(t("todos.added")))
                .catch(() => showNotice(t("todos.saveFailed")));
            }}
          >
            <ListTodo size={12} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("assistant.addTodo")}</span>
          </button>
          {notice && (
            <span className="assistant-action-notice" role="status">
              <Check size={11} strokeWidth={2.4} aria-hidden="true" />
              {notice}
            </span>
          )}
        </div>
      )}
    </article>
  );
}
