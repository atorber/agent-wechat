import { useState } from "react";
import { Check, Copy, CornerDownLeft, ListTodo, ShieldAlert, Sparkles } from "lucide-react";
import { ArticleMarkdown } from "../../article-markdown-view.tsx";
import { t } from "../../i18n.ts";
import type { AppsClient } from "../client.ts";
import { todoStore } from "../todo/todo-store.ts";
import type { AppChatBridge, AppScope } from "../types.ts";
import type { ApprovalOutcome, ApprovalRequestPayload, AskUserQuestionAnswerItem, AskUserQuestionItem, QuestionRequestPayload } from "./assistant-types.ts";

/** Assistant markdown reply with copy / insert-draft / add-todo actions. */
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
  const [notice, setNotice] = useState<string | null>(null);
  const flash = (msg: string) => {
    setNotice(msg);
    setTimeout(() => setNotice((cur) => (cur === msg ? null : cur)), 2000);
  };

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
          <button
            type="button"
            className="assistant-action-btn"
            onClick={() => {
              void navigator.clipboard
                ?.writeText(text)
                .then(() => flash(t("assistant.copied")))
                .catch(() => {});
            }}
          >
            <Copy size={12} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("assistant.copy")}</span>
          </button>
          {chatBridge && (
            <button
              type="button"
              className="assistant-action-btn"
              onClick={() => {
                chatBridge.insertDraft(text);
                flash(t("assistant.inserted"));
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
                .then(() => flash(t("todos.added")))
                .catch(() => flash(t("todos.saveFailed")));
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

/** Inline card that asks the user to allow or deny one DSH tool call. */
export function ApprovalCard({
  payload,
  resolved,
  busy,
  onDecide,
}: {
  payload: ApprovalRequestPayload;
  resolved?: ApprovalOutcome;
  busy: boolean;
  onDecide: (outcome: ApprovalOutcome) => void;
}) {
  return (
    <section className="assistant-approval-card" aria-label={t("assistant.approvalTitle")}>
      <div className="assistant-approval-head">
        <ShieldAlert size={15} strokeWidth={1.9} aria-hidden="true" />
        <span>{t("assistant.approvalTitle")}</span>
        <code className="assistant-approval-tool">{payload.toolName}</code>
      </div>
      {payload.reason && <p className="assistant-approval-reason">{payload.reason}</p>}
      {resolved ? (
        <span className="assistant-approval-resolved">{resolved === "allowed-once" ? t("assistant.approvalAllowed") : t("assistant.approvalDenied")}</span>
      ) : (
        <div className="assistant-approval-actions">
          <button type="button" className="assistant-primary-btn" disabled={busy} onClick={() => onDecide("allowed-once")}>
            {t("assistant.allowOnce")}
          </button>
          <button type="button" className="assistant-secondary-btn" disabled={busy} onClick={() => onDecide("rejected")}>
            {t("assistant.deny")}
          </button>
        </div>
      )}
    </section>
  );
}

/** Inline card that asks the user one or more structured assistant questions. */
export function QuestionCard({
  payload,
  resolved,
  busy,
  onSubmit,
  onCancel,
}: {
  payload: QuestionRequestPayload;
  resolved: boolean;
  busy: boolean;
  onSubmit: (answers: AskUserQuestionAnswerItem[]) => void;
  onCancel: () => void;
}) {
  const [selected, setSelected] = useState<Record<string, string[]>>({});
  const toggle = (item: AskUserQuestionItem, label: string) => {
    setSelected((prev) => {
      const current = prev[item.id] ?? [];
      if (item.multiSelect) {
        return {
          ...prev,
          [item.id]: current.includes(label) ? current.filter((v) => v !== label) : [...current, label],
        };
      }
      return { ...prev, [item.id]: [label] };
    });
  };

  return (
    <section className="assistant-approval-card" aria-label={t("assistant.questionTitle")}>
      <div className="assistant-approval-head">
        <Sparkles size={14} strokeWidth={1.9} aria-hidden="true" />
        <span>{t("assistant.questionTitle")}</span>
      </div>
      {payload.questions.map((item) => (
        <div key={item.id} className="assistant-question-block">
          <p className="assistant-approval-reason">{item.question}</p>
          {item.options && item.options.length > 0 && !resolved && (
            <div className="assistant-question-options">
              {item.options.map((opt) => {
                const active = (selected[item.id] ?? []).includes(opt.label);
                return (
                  <button
                    key={opt.label}
                    type="button"
                    className={`assistant-chip-btn${active ? " active" : ""}`}
                    aria-pressed={active}
                    onClick={() => toggle(item, opt.label)}
                  >
                    {opt.label}
                  </button>
                );
              })}
            </div>
          )}
        </div>
      ))}
      {resolved ? (
        <span className="assistant-approval-resolved">{t("assistant.questionAnswered")}</span>
      ) : (
        <div className="assistant-approval-actions">
          <button
            type="button"
            className="assistant-primary-btn"
            disabled={busy}
            onClick={() =>
              onSubmit(
                payload.questions.map((q) => ({
                  id: q.id,
                  selected: selected[q.id] ?? [],
                })),
              )
            }
          >
            {t("assistant.submitAnswer")}
          </button>
          <button type="button" className="assistant-secondary-btn" disabled={busy} onClick={onCancel}>
            {t("assistant.dismiss")}
          </button>
        </div>
      )}
    </section>
  );
}
