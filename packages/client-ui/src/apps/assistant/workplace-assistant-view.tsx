import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { ArrowLeft, Plus, Send, Sparkles, Square, Trash2 } from "lucide-react";
import { t } from "../../i18n.ts";
import { IconButton } from "../../primitives/icon-button.tsx";
import type { WorkplaceAppProps } from "../types.ts";
import { assistantStore } from "./assistant-store.ts";
import { AssistantTimeline } from "./assistant-timeline.tsx";
import "./assistant-panel.css";
import "./workplace-assistant-view.css";

const WORKPLACE_THREAD_ID = "__workplace__";
/** The server's placeholder for a session that has no generated title yet (`DEFAULT_SESSION_TITLE`). */
const DEFAULT_SESSION_TITLE = "New conversation";

/**
 * Full-page Global AI Copilot backed by the account-wide `__workplace__` scope.
 * It never receives a chat bridge: Workplace questions use indexed workplace
 * knowledge on the server instead of attaching the currently open chat.
 */
export function WorkplaceAssistantEntry({ serverId, accountId, client, onBack }: WorkplaceAppProps) {
  const scope = useMemo(() => ({ serverId, accountId, threadId: WORKPLACE_THREAD_ID }), [serverId, accountId]);
  const composingRef = useRef(false);
  const scrollRef = useRef<HTMLDivElement>(null);
  const state = useSyncExternalStore(assistantStore.subscribe, assistantStore.snapshot);
  const thread = assistantStore.forScope(state, scope);
  const activeSession = thread.sessions.find((session) => session.id === thread.activeSessionId) ?? null;
  const running = activeSession?.status === "running";
  const unconfigured = state.runtime?.availability === "unconfigured";
  const modelOptions = (state.runtime?.providers ?? []).flatMap((provider) =>
    provider.models.map((model) => ({
      value: `${provider.id}::${model}`,
      provider: provider.id,
      model,
      label: `${provider.displayName} / ${model}`,
    })),
  );
  const currentModelValue = state.runtime ? `${state.runtime.provider}::${state.runtime.model}` : "";
  const selectedModelValue = modelOptions.some((option) => option.value === currentModelValue) ? currentModelValue : (modelOptions[0]?.value ?? "");
  const { threadId } = scope;

  // Consume the one-shot prompt handed over from Today Quick Ask before the first
  // paint, then clear the store slot so later refreshes cannot overwrite user edits.
  // (The local draft is intentionally initialized only once.)
  const [draft, setDraft] = useState(() => thread.stagedPrompt ?? "");

  useEffect(() => {
    void assistantStore.loadStatus(client);
  }, [client]);

  useEffect(() => {
    const currentScope = { serverId, accountId, threadId };
    void assistantStore.loadScope(client, currentScope);
    return () => {
      assistantStore.stopPolling(currentScope);
    };
  }, [client, serverId, accountId, threadId]);

  useEffect(() => {
    assistantStore.clearPrompt(scope);
  }, [scope]);

  const eventCount = thread.events.length;
  useEffect(() => {
    const node = scrollRef.current;
    if (node && (eventCount > 0 || running)) {
      node.scrollTop = node.scrollHeight;
    }
  }, [eventCount, running]);

  const submitPrompt = (text: string) => {
    const trimmed = text.trim();
    if (!trimmed || thread.sending || running || unconfigured) return;
    void assistantStore.sendPrompt(client, scope, trimmed).then((ok) => {
      if (ok && text === draft) setDraft("");
    });
  };

  return (
    <section className="workplace-copilot" aria-label={t("assistant.workplaceTitle")}>
      <header className="workplace-copilot-head">
        <div className="workplace-copilot-title-group">
          <IconButton size="sm" label={t("workplace.back")} onClick={onBack}>
            <ArrowLeft size={17} strokeWidth={1.8} />
          </IconButton>
          <span className="workplace-copilot-badge" aria-hidden="true">
            <Sparkles size={19} strokeWidth={1.9} />
          </span>
          <div>
            <h1>{t("assistant.workplaceTitle")}</h1>
            <p>{t("assistant.workplaceSubtitle")}</p>
          </div>
        </div>
      </header>

      <div className="workplace-copilot-card">
        <div className="assistant-toolbar">
          <select
            className="assistant-session-select"
            aria-label={t("assistant.sessionSelect")}
            value={thread.activeSessionId ?? ""}
            onChange={(event) => {
              const nextId = event.target.value;
              if (nextId) void assistantStore.selectSession(client, scope, nextId);
            }}
          >
            {thread.sessions.length === 0 && <option value="">{t("assistant.newSession")}</option>}
            {thread.sessions.map((session) => (
              <option key={session.id} value={session.id}>
                {session.title === DEFAULT_SESSION_TITLE ? t("assistant.newSession") : session.title}
              </option>
            ))}
          </select>
          <IconButton size="xs" label={t("assistant.newSession")} onClick={() => void assistantStore.createSession(client, scope)}>
            <Plus size={15} strokeWidth={1.9} />
          </IconButton>
          {activeSession && (
            <IconButton size="xs" label={t("assistant.deleteSession")} onClick={() => void assistantStore.deleteSession(client, scope, activeSession.id)}>
              <Trash2 size={14} strokeWidth={1.8} />
            </IconButton>
          )}
        </div>

        {modelOptions.length > 0 && (
          <div className="assistant-model-row">
            <select
              className="assistant-model-select"
              aria-label={t("assistant.modelSelect")}
              value={selectedModelValue}
              disabled={running || unconfigured}
              onChange={(event) => {
                const [provider, model] = event.target.value.split("::");
                if (provider && model) void assistantStore.updateModel(client, provider, model);
              }}
            >
              {modelOptions.map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
            </select>
          </div>
        )}

        {thread.error && (
          <div className="workplace-copilot-alert todo-inline-error" role="alert">
            <span>{thread.error}</span>
          </div>
        )}
        {state.runtimeError && (
          <div className="workplace-copilot-alert todo-inline-error" role="alert">
            <span>{state.runtimeError}</span>
          </div>
        )}

        <div className="assistant-scroll" ref={scrollRef}>
          <AssistantTimeline
            scope={scope}
            client={client}
            conversationTitle={t("assistant.workplaceTitle")}
            events={thread.events}
            running={running}
            loading={thread.status === "loading"}
            runtime={state.runtime}
            resolvingRequestIds={thread.resolvingRequestIds}
            onQuickPrompt={submitPrompt}
            onRetryStatus={() => void assistantStore.loadStatus(client)}
            emptyTitle={t("assistant.workplaceEmptyTitle")}
            emptyHint={t("assistant.workplaceEmptyHint")}
          />
        </div>

        <section className="workplace-copilot-prompts" aria-label={t("assistant.workplacePromptsLabel")}>
          <button
            type="button"
            className="assistant-chip-btn"
            disabled={thread.sending || running || unconfigured}
            onClick={() => submitPrompt(t("assistant.promptCustomers"))}
          >
            {t("assistant.chipCustomers")}
          </button>
          <button
            type="button"
            className="assistant-chip-btn"
            disabled={thread.sending || running || unconfigured}
            onClick={() => submitPrompt(t("assistant.promptFiles"))}
          >
            {t("assistant.chipFiles")}
          </button>
          <button
            type="button"
            className="assistant-chip-btn"
            disabled={thread.sending || running || unconfigured}
            onClick={() => submitPrompt(t("assistant.promptPrioritize"))}
          >
            {t("assistant.chipPrioritize")}
          </button>
        </section>

        <div className="assistant-composer">
          <form
            className="assistant-input-row"
            onSubmit={(event) => {
              event.preventDefault();
              submitPrompt(draft);
            }}
          >
            <textarea
              className="assistant-textarea"
              rows={2}
              value={draft}
              disabled={thread.sending || unconfigured}
              placeholder={t("assistant.placeholder")}
              aria-label={t("assistant.placeholder")}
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
                  submitPrompt(draft);
                }
              }}
            />
            {running ? (
              <IconButton
                size="sm"
                variant="surface"
                className="assistant-send-btn assistant-stop-btn"
                label={t("assistant.stop")}
                disabled={thread.stopping}
                onClick={() => void assistantStore.stopTurn(client, scope)}
              >
                <Square size={13} strokeWidth={2.2} fill="currentColor" />
              </IconButton>
            ) : (
              <IconButton
                size="sm"
                variant="surface"
                className="assistant-send-btn"
                label={t("assistant.send")}
                type="submit"
                disabled={!draft.trim() || thread.sending || unconfigured}
              >
                <Send size={15} strokeWidth={1.9} />
              </IconButton>
            )}
          </form>
        </div>
      </div>
    </section>
  );
}
