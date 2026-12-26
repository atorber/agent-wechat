import { useEffect, useState, useSyncExternalStore } from "react";
import { Briefcase, Building, CalendarClock, FileText, Link2, ListTodo, NotebookPen, RefreshCw, Sparkles, UserCheck, Users } from "lucide-react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppPanelProps } from "../types.ts";
import { contextStore, type WorkCircleStage, WORK_CIRCLE_STAGES } from "./context-store.ts";
import { SoulEditor } from "./soul-editor.tsx";
import "./context-panel.css";

function toLocalInputValue(ms: number | undefined): string {
  if (!ms) return "";
  const date = new Date(ms);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function fromLocalInputValue(value: string): number | undefined {
  const parsed = new Date(value).getTime();
  return Number.isFinite(parsed) ? parsed : undefined;
}

function stageText(value: string): string {
  switch (value) {
    case "quoting":
      return t("context.stage.quoting");
    case "contracting":
      return t("context.stage.contracting");
    case "delivering":
      return t("context.stage.delivering");
    case "followup":
      return t("context.stage.followup");
    default:
      return t("context.stage.contacting");
  }
}

/** Right-side panel app showing Work Circle membership, Soul, and the top rows of the chat. */
export function ContextPanel({ scope, conversationTitle, client, chatBridge }: AppPanelProps) {
  const { serverId, accountId, threadId } = scope;
  const isGroup = Boolean(chatBridge?.isGroup);
  const map = useSyncExternalStore(contextStore.subscribe, contextStore.snapshot);
  const thread = contextStore.forThread(map, scope);
  const { workCircle, soul, overview, status, error } = thread;
  const [company, setCompany] = useState(workCircle?.company ?? "");
  const [stage, setStage] = useState<WorkCircleStage>((workCircle?.stage as WorkCircleStage) ?? "contacting");
  const [pinnedNote, setPinnedNote] = useState(workCircle?.pinnedNote ?? "");
  const [followup, setFollowup] = useState(toLocalInputValue(workCircle?.nextFollowupAt));
  const [saving, setSaving] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const contextLabel = conversationTitle.trim() || t("sidePanel.title");

  useEffect(() => {
    void contextStore.loadThread(client, { serverId, accountId, threadId });
  }, [client, serverId, accountId, threadId]);

  useEffect(() => {
    setCompany(workCircle?.company ?? "");
    setStage((workCircle?.stage as WorkCircleStage) ?? "contacting");
    setPinnedNote(workCircle?.pinnedNote ?? "");
    setFollowup(toLocalInputValue(workCircle?.nextFollowupAt));
  }, [workCircle]);

  const join = () => {
    if (saving) return;
    setSaving(true);
    setActionError(null);
    void contextStore
      .saveWorkCircle(client, scope, {
        kind: isGroup ? "group" : "direct",
        displayName: contextLabel,
        company: company.trim(),
        stage,
        pinnedNote: pinnedNote.trim(),
        nextFollowupAt: fromLocalInputValue(followup),
      })
      .catch((err) => setActionError(err instanceof Error ? err.message : t("context.saveFailed")))
      .finally(() => setSaving(false));
  };

  const saveEdits = () => {
    if (saving || !workCircle) return;
    setSaving(true);
    setActionError(null);
    void contextStore
      .saveWorkCircle(client, scope, {
        kind: workCircle.kind,
        displayName: workCircle.displayName || contextLabel,
        company: company.trim(),
        stage,
        pinnedNote: pinnedNote.trim(),
        nextFollowupAt: fromLocalInputValue(followup),
      })
      .catch((err) => setActionError(err instanceof Error ? err.message : t("context.saveFailed")))
      .finally(() => setSaving(false));
  };

  const openApp = (appId: "todo" | "files" | "links" | "notes") => {
    chatBridge?.selectSidePanelApp?.(appId);
  };

  const draftFollowup = () => {
    chatBridge?.insertDraft(t("context.followupDraft"));
    chatBridge?.selectSidePanelApp?.("assistant");
  };

  return (
    <div className="context-panel">
      {(actionError || (status === "error" && error)) && (
        <div className="context-inline-error" role="alert">
          <span>{actionError || error}</span>
          <button type="button" className="context-retry" onClick={() => void contextStore.loadThread(client, scope, true)}>
            <RefreshCw size={12} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("context.retry")}</span>
          </button>
        </div>
      )}

      {status === "loading" && !overview && (
        <div className="side-panel-placeholder" role="status">
          <Spinner size="md" />
          <p>{t("context.loading")}</p>
        </div>
      )}

      <section className="context-card" aria-label={t("context.workCircleTitle")}>
        <div className="context-card-head">
          {workCircle ? <UserCheck size={15} strokeWidth={1.9} aria-hidden="true" /> : <Users size={15} strokeWidth={1.9} aria-hidden="true" />}
          <span>{t("context.workCircleTitle")}</span>
          {workCircle && <span className="context-membership-badge">{t("context.inWorkCircle")}</span>}
        </div>

        {!workCircle ? (
          <div className="context-join-row">
            <p>{t("context.joinHint", { name: contextLabel })}</p>
            <button type="button" className="context-btn" disabled={saving} onClick={join}>
              {t("context.joinWorkCircle")}
            </button>
          </div>
        ) : (
          <div className="context-work-circle">
            <fieldset className="context-stage-pills">
              <legend className="sr-only">{t("context.stageLabel")}</legend>
              {WORK_CIRCLE_STAGES.map((value) => (
                <button
                  key={value}
                  type="button"
                  className={`context-stage-pill${stage === value ? " active" : ""}`}
                  aria-pressed={stage === value}
                  onClick={() => setStage(value)}
                >
                  {stageText(value)}
                </button>
              ))}
            </fieldset>

            <label className="context-field-row">
              <Building size={13} strokeWidth={1.8} aria-hidden="true" />
              <input
                type="text"
                value={company}
                placeholder={t("context.companyPlaceholder")}
                aria-label={t("context.companyPlaceholder")}
                onChange={(event) => setCompany(event.target.value)}
              />
            </label>

            <label className="context-field-row">
              <CalendarClock size={13} strokeWidth={1.8} aria-hidden="true" />
              <input type="datetime-local" value={followup} aria-label={t("context.followupLabel")} onChange={(event) => setFollowup(event.target.value)} />
            </label>

            <label className="context-field-row context-field-note">
              <Briefcase size={13} strokeWidth={1.8} aria-hidden="true" />
              <textarea
                value={pinnedNote}
                placeholder={isGroup ? t("context.projectNotePlaceholder") : t("context.pinnedNotePlaceholder")}
                aria-label={isGroup ? t("context.projectNotePlaceholder") : t("context.pinnedNotePlaceholder")}
                onChange={(event) => setPinnedNote(event.target.value)}
              />
            </label>

            <div className="context-card-actions">
              <button type="button" className="context-btn" disabled={saving} onClick={saveEdits}>
                {t("context.save")}
              </button>
              <button type="button" className="context-btn context-btn-ghost" onClick={() => void contextStore.removeWorkCircle(client, scope).catch(() => {})}>
                {t("context.leaveWorkCircle")}
              </button>
            </div>
          </div>
        )}
      </section>

      <section className="context-card" aria-label={isGroup ? t("context.groupSoulTitle") : t("context.contactSoulTitle")}>
        <div className="context-card-head">
          <Sparkles size={15} strokeWidth={1.9} aria-hidden="true" />
          <span>{isGroup ? t("context.groupSoulTitle") : t("context.contactSoulTitle")}</span>
        </div>
        <SoulEditor
          scope={scope}
          client={client}
          chatBridge={chatBridge}
          isGroup={isGroup}
          kind={isGroup ? "group" : "direct"}
          profile={soul.profile}
          groupMembers={soul.groupMembers}
          onSaved={() => void contextStore.loadThread(client, scope, true)}
        />
      </section>

      <AggregatedCards overview={overview} openApp={openApp} />
      <button type="button" className="context-draft-followup" onClick={draftFollowup}>
        <Sparkles size={14} strokeWidth={1.9} aria-hidden="true" />
        <span>{t("context.draftFollowup")}</span>
      </button>
    </div>
  );
}

function AggregatedCards({
  overview,
  openApp,
}: {
  overview: import("./context-store.ts").Overview | null;
  openApp: (appId: "todo" | "files" | "links" | "notes") => void;
}) {
  if (!overview) return null;
  const cards: { id: "todo" | "files" | "links" | "notes"; icon: typeof ListTodo; title: string; rows: string[] }[] = [
    { id: "todo", icon: ListTodo, title: t("context.cardTodos"), rows: overview.todos.map((row) => row.text) },
    { id: "files", icon: FileText, title: t("context.cardFiles"), rows: overview.files.map((row) => row.fileName) },
    { id: "links", icon: Link2, title: t("context.cardLinks"), rows: overview.links.map((row) => row.title || row.domain) },
    { id: "notes", icon: NotebookPen, title: t("context.cardNotes"), rows: overview.notes.map((row) => row.title) },
  ];
  return (
    <section className="context-aggregated" aria-label={t("context.overviewTitle")}>
      <div className="context-card-head">
        <span>{t("context.overviewTitle")}</span>
      </div>
      {cards.map((card) => {
        const CardIcon = card.icon;
        return (
          <button key={card.id} type="button" className="context-aggregated-card" onClick={() => openApp(card.id)}>
            <span className="context-aggregated-icon" aria-hidden="true">
              <CardIcon size={14} strokeWidth={1.8} />
            </span>
            <span className="context-aggregated-body">
              <span className="context-aggregated-title">{card.title}</span>
              {card.rows.length === 0 ? (
                <span className="context-aggregated-empty">{t("context.empty")}</span>
              ) : (
                card.rows.slice(0, 3).map((row) => (
                  <span key={row} className="context-aggregated-row">
                    {row}
                  </span>
                ))
              )}
            </span>
          </button>
        );
      })}
    </section>
  );
}
