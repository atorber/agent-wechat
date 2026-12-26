import { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowLeft, CalendarClock, Pencil, Search, Users } from "lucide-react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppsClient } from "../client.ts";
import type { Connection } from "../../connection.ts";
import { contextStore, type WorkCircleItem, type WorkCircleStage, WORK_CIRCLE_STAGES } from "./context-store.ts";
import { WorkCirclePickerDialog } from "./work-circle-picker-dialog.tsx";
import "./workplace-context-view.css";

function followupDue(item: WorkCircleItem, now: number): boolean {
  return item.nextFollowupAt != null && item.nextFollowupAt <= now;
}

function dueText(item: WorkCircleItem): string {
  if (item.nextFollowupAt == null) return t("context.noFollowup");
  return new Date(item.nextFollowupAt).toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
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

export type WorkplaceContextViewProps = {
  serverId: string;
  accountId: string;
  client: AppsClient;
  connection: Connection;
  resolveThreadName: (threadId: string) => string;
  onBack: () => void;
  onOpenChat: (threadId: string) => void;
};

/** Full-page Work Circle hub: every customer and project with stage and follow-up filters. */
export function WorkplaceContextView({ serverId, accountId, client, connection, resolveThreadName, onBack, onOpenChat }: WorkplaceContextViewProps) {
  const [items, setItems] = useState<WorkCircleItem[]>([]);
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [stage, setStage] = useState<WorkCircleStage | null>(null);
  const [dueOnly, setDueOnly] = useState(false);
  const [pickerOpen, setPickerOpen] = useState(false);

  const load = useCallback(async () => {
    setStatus("loading");
    setError(null);
    try {
      const loaded = await contextStore.loadWorkCircle(client, serverId, accountId, true);
      setItems(loaded);
      setStatus("ready");
    } catch (err) {
      setError(err instanceof Error ? err.message : t("context.loadFailed"));
      setStatus("error");
    }
  }, [client, serverId, accountId]);

  useEffect(() => {
    void load();
  }, [load]);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    const now = Date.now();
    return items.filter((item) => {
      if (stage && item.stage !== stage) return false;
      if (dueOnly && !followupDue(item, now)) return false;
      if (q && !(item.displayName.toLowerCase().includes(q) || item.company.toLowerCase().includes(q))) return false;
      return true;
    });
  }, [items, query, stage, dueOnly]);

  return (
    <div className="workplace-context">
      <header className="workplace-context-header">
        <button type="button" className="workplace-context-back" aria-label={t("context.back")} onClick={onBack}>
          <ArrowLeft size={16} strokeWidth={1.9} />
        </button>
        <div className="workplace-context-title">
          <h2>{t("context.workplaceTitle")}</h2>
          <p>{t("context.workplaceSubtitle")}</p>
        </div>
        <button type="button" className="context-btn" onClick={() => setPickerOpen(true)}>
          <Pencil size={14} strokeWidth={1.9} aria-hidden="true" />
          <span>{t("context.editWorkCircle")}</span>
        </button>
      </header>

      <div className="workplace-context-filters">
        <label className="workplace-context-search">
          <Search size={14} strokeWidth={1.8} aria-hidden="true" />
          <input
            type="search"
            value={query}
            placeholder={t("context.searchPlaceholder")}
            aria-label={t("context.searchPlaceholder")}
            onChange={(event) => setQuery(event.target.value)}
          />
        </label>
        <fieldset className="context-stage-pills">
          <legend className="sr-only">{t("context.stageLabel")}</legend>
          <button type="button" className={`context-stage-pill${stage === null ? " active" : ""}`} aria-pressed={stage === null} onClick={() => setStage(null)}>
            {t("context.stageAll")}
          </button>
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
        <button type="button" className={`context-stage-pill${dueOnly ? " active" : ""}`} aria-pressed={dueOnly} onClick={() => setDueOnly((value) => !value)}>
          <CalendarClock size={12} strokeWidth={1.9} aria-hidden="true" />
          <span>{t("context.dueFilter")}</span>
        </button>
      </div>

      {status === "loading" ? (
        <div className="workplace-context-state" role="status">
          <Spinner size="md" />
          <p>{t("context.loading")}</p>
        </div>
      ) : status === "error" ? (
        <div className="workplace-context-state" role="alert">
          <Users size={22} strokeWidth={1.6} aria-hidden="true" />
          <p>{error || t("context.loadFailed")}</p>
          <button type="button" className="context-btn context-btn-ghost" onClick={() => void load()}>
            {t("context.retry")}
          </button>
        </div>
      ) : visible.length === 0 ? (
        <div className="workplace-context-state">
          <Users size={22} strokeWidth={1.6} aria-hidden="true" />
          <p>{t("context.workplaceEmpty")}</p>
        </div>
      ) : (
        <div className="workplace-context-grid">
          {visible.map((item) => (
            <button key={item.threadId} type="button" className="workplace-context-card" onClick={() => onOpenChat(item.threadId)}>
              <div className="workplace-context-card-head">
                <span className="workplace-context-name">{item.displayName || resolveThreadName(item.threadId)}</span>
                <span className={`workplace-context-stage stage-${item.stage}`}>{stageText(item.stage)}</span>
              </div>
              {item.company && <p className="workplace-context-company">{item.company}</p>}
              {item.pinnedNote && <p className="workplace-context-note">{item.pinnedNote}</p>}
              <div className="workplace-context-meta">
                <CalendarClock size={12} strokeWidth={1.8} aria-hidden="true" />
                <span className={followupDue(item, Date.now()) ? "due" : ""}>{dueText(item)}</span>
              </div>
            </button>
          ))}
        </div>
      )}

      {pickerOpen && (
        <WorkCirclePickerDialog
          serverId={serverId}
          accountId={accountId}
          client={client}
          connection={connection}
          onClose={() => setPickerOpen(false)}
          onSaved={() => void load()}
        />
      )}
    </div>
  );
}
