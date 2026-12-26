import { AlertCircle, RefreshCw, Sparkles, Wrench } from "lucide-react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import { router } from "../../router.ts";
import type { AppsClient } from "../client.ts";
import type { AppChatBridge, AppScope } from "../types.ts";
import { assistantStore } from "./assistant-store.ts";
import { ApprovalCard, AssistantReplyCard, QuestionCard } from "./assistant-cards.tsx";
import type { ApprovalOutcome, AssistantRuntimeStatus, AssistantTimelineEvent } from "./assistant-types.ts";

export type AssistantTimelineProps = {
  scope: AppScope;
  client: AppsClient;
  chatBridge?: AppChatBridge;
  conversationTitle: string;
  events: AssistantTimelineEvent[];
  running: boolean;
  loading: boolean;
  runtime: AssistantRuntimeStatus | null;
  resolvingRequestIds: string[];
  onQuickPrompt: (prompt: string) => void;
  onRetryStatus: () => void;
  /** Optional Workplace-specific heading for the empty timeline. */
  emptyTitle?: string;
  /** Optional Workplace-specific hint for the empty timeline. */
  emptyHint?: string;
};

/** Renders the AI Assistant conversation timeline, tool activity, and inline approval cards. */
export function AssistantTimeline({
  scope,
  client,
  chatBridge,
  conversationTitle,
  events,
  running,
  loading,
  runtime,
  resolvingRequestIds,
  onQuickPrompt,
  onRetryStatus,
  emptyTitle,
  emptyHint,
}: AssistantTimelineProps) {
  const resolvedApprovals = new Map<string, ApprovalOutcome>();
  const resolvedQuestions = new Set<string>();
  const toolResults = new Map<string, string>();

  for (const event of events) {
    if (event.kind === "approval_resolved") resolvedApprovals.set(event.payload.requestId, event.payload.outcome);
    if (event.kind === "question_resolved") resolvedQuestions.add(event.payload.requestId);
    if (event.kind === "tool_result" && event.payload.callId) toolResults.set(event.payload.callId, event.payload.preview ?? "");
  }

  const unconfigured = runtime?.availability === "unconfigured";
  const unavailable = runtime && runtime.availability !== "ready";
  const openSettings = () => {
    void router.push({ name: "settings", server: scope.serverId, account: scope.accountId });
  };

  if (loading && events.length === 0) {
    return (
      <div className="side-panel-placeholder" role="status">
        <Spinner size="md" />
        <p>{t("assistant.loading")}</p>
      </div>
    );
  }

  if (unconfigured && events.length === 0) {
    return (
      <div className="side-panel-placeholder assistant-setup-empty" role="status">
        <span className="side-panel-placeholder-icon assistant-setup-icon" aria-hidden="true">
          <Sparkles size={22} strokeWidth={1.6} />
        </span>
        <h3>{t("llm.assistantUnconfiguredTitle")}</h3>
        <p>{t("llm.assistantUnconfiguredHint")}</p>
        <button type="button" className="assistant-primary-btn" onClick={openSettings}>
          <span>{t("llm.openSettings")}</span>
        </button>
      </div>
    );
  }

  if (unavailable && events.length === 0) {
    return (
      <div className="side-panel-placeholder" role="alert">
        <span className="side-panel-placeholder-icon assistant-unavailable-icon" aria-hidden="true">
          <AlertCircle size={22} strokeWidth={1.6} />
        </span>
        <h3>{t("assistant.unavailableTitle")}</h3>
        <p>{t("assistant.unavailableHint")}</p>
        <button type="button" className="assistant-secondary-btn" onClick={onRetryStatus}>
          <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
          <span>{t("assistant.retry")}</span>
        </button>
      </div>
    );
  }

  if (events.length === 0) {
    return (
      <div className="assistant-empty">
        <span className="side-panel-placeholder-icon" aria-hidden="true">
          <Sparkles size={22} strokeWidth={1.6} />
        </span>
        <h3>{emptyTitle ?? t("assistant.emptyTitle")}</h3>
        <p>{emptyHint ?? t("assistant.emptyHint", { name: conversationTitle })}</p>
        {chatBridge && (
          <div className="assistant-quick-prompts">
            <button type="button" className="assistant-chip-btn" onClick={() => onQuickPrompt(t("assistant.promptSummarize"))}>
              {t("assistant.chipSummarize")}
            </button>
            <button type="button" className="assistant-chip-btn" onClick={() => onQuickPrompt(t("assistant.promptDraftReply"))}>
              {t("assistant.chipDraftReply")}
            </button>
            <button type="button" className="assistant-chip-btn" onClick={() => onQuickPrompt(t("assistant.promptExtractTodos"))}>
              {t("assistant.chipExtractTodos")}
            </button>
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="assistant-timeline">
      {unconfigured ? (
        <div className="assistant-setup-banner" role="status">
          <AlertCircle size={14} strokeWidth={1.9} aria-hidden="true" />
          <span>{t("llm.assistantUnconfiguredHint")}</span>
          <button type="button" className="assistant-secondary-btn" onClick={openSettings}>
            {t("llm.openSettings")}
          </button>
        </div>
      ) : (
        unavailable && (
          <div className="assistant-banner-warn" role="alert">
            <AlertCircle size={14} strokeWidth={1.9} aria-hidden="true" />
            <span>{t("assistant.unavailableHint")}</span>
          </div>
        )
      )}
      {events.map((event) => {
        switch (event.kind) {
          case "user_message":
            return (
              <div key={event.seq} className="assistant-msg assistant-msg-user">
                {event.payload.quotedMessage && (
                  <div className="assistant-msg-quote">
                    <span className="assistant-msg-quote-sender">{event.payload.quotedMessage.senderName || t("assistant.quotedFallback")}</span>
                    <span className="assistant-msg-quote-text">{event.payload.quotedMessage.text}</span>
                  </div>
                )}
                <p className="assistant-msg-user-text">{event.payload.text}</p>
                {typeof event.payload.contextCount === "number" && event.payload.contextCount > 0 && (
                  <span className="assistant-msg-meta">{t("assistant.contextCount", { count: event.payload.contextCount })}</span>
                )}
              </div>
            );
          case "assistant_message":
            return (
              <AssistantReplyCard
                key={event.seq}
                text={event.payload.text}
                reasoning={event.payload.reasoning}
                scope={scope}
                client={client}
                chatBridge={chatBridge}
              />
            );
          case "tool_call":
            return (
              <details key={event.seq} className="assistant-tool-card">
                <summary className="assistant-tool-summary">
                  <Wrench size={13} strokeWidth={1.8} aria-hidden="true" />
                  <span>{event.payload.name}</span>
                </summary>
                <div className="assistant-tool-body">
                  {event.payload.argumentsPreview && <pre>{event.payload.argumentsPreview}</pre>}
                  {event.payload.callId && toolResults.has(event.payload.callId) && <pre>{toolResults.get(event.payload.callId)}</pre>}
                </div>
              </details>
            );
          case "approval_request":
            return (
              <ApprovalCard
                key={event.seq}
                payload={event.payload}
                resolved={resolvedApprovals.get(event.payload.requestId)}
                busy={resolvingRequestIds.includes(event.payload.requestId)}
                onDecide={(outcome) => void assistantStore.respondApproval(client, scope, event.payload.requestId, outcome)}
              />
            );
          case "question_request":
            return (
              <QuestionCard
                key={event.seq}
                payload={event.payload}
                resolved={resolvedQuestions.has(event.payload.requestId)}
                busy={resolvingRequestIds.includes(event.payload.requestId)}
                onSubmit={(answers) => void assistantStore.respondQuestion(client, scope, event.payload.requestId, { cancelled: false, answers })}
                onCancel={() => void assistantStore.respondQuestion(client, scope, event.payload.requestId, { cancelled: true })}
              />
            );
          case "turn_error":
            return (
              <div key={event.seq} className="assistant-error-card" role="alert">
                <AlertCircle size={14} strokeWidth={1.9} aria-hidden="true" />
                <span>{event.payload.message}</span>
              </div>
            );
          case "status":
            if (event.payload.stopped) {
              return (
                <div key={event.seq} className="assistant-status-note">
                  {t("assistant.stoppedNotice")}
                </div>
              );
            }
            return null;
          default:
            return null;
        }
      })}
      {running && (
        <div className="assistant-running-indicator" role="status">
          <Spinner size="xs" tone="accent" />
          <span>{t("assistant.thinking")}</span>
        </div>
      )}
    </div>
  );
}
