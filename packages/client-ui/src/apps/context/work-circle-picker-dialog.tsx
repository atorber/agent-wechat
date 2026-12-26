import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, Search, X } from "lucide-react";
import { isNativeTombstone, type NativeThread } from "@agent-wechat/shared";
import { t } from "../../i18n.ts";
import { Dialog } from "../../primitives/dialog.tsx";
import { ModalHeader } from "../../primitives/modal-header.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppsClient } from "../client.ts";
import type { Connection } from "../../connection.ts";
import { contextStore } from "./context-store.ts";
import "./work-circle-picker-dialog.css";

export type WorkCirclePickerDialogProps = {
  serverId: string;
  accountId: string;
  client: AppsClient;
  connection: Connection;
  onClose: () => void;
  onSaved: () => void;
};

type ThreadPick = {
  threadId: string;
  displayName: string;
  kind: "direct" | "group";
  inCircle: boolean;
  selected: boolean;
};

function isGroup(thread: NativeThread): boolean {
  return thread.kind === "group";
}

/** Modal batch picker for joining or leaving the Work Circle in one go. */
export function WorkCirclePickerDialog({ serverId, accountId, client, connection, onClose, onSaved }: WorkCirclePickerDialogProps) {
  const [threads, setThreads] = useState<ThreadPick[]>([]);
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");
  const [query, setQuery] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestId = useRef(0);

  const load = useCallback(async () => {
    const token = ++requestId.current;
    setStatus("loading");
    setError(null);
    try {
      const [items, page] = await Promise.all([
        contextStore.loadWorkCircle(client, serverId, accountId, true),
        connection.session.client.threads(accountId, { limit: 200 }),
      ]);
      if (token !== requestId.current) return;
      const inCircle = new Set(items.map((item) => item.threadId));
      const picks: ThreadPick[] = page.items
        .filter((thread): thread is NativeThread => !isNativeTombstone(thread))
        .map((thread) => ({
          threadId: thread.id,
          displayName: thread.displayName?.trim() || thread.id,
          kind: isGroup(thread) ? "group" : "direct",
          inCircle: inCircle.has(thread.id),
          selected: false,
        }));
      setThreads(picks);
      setStatus("ready");
    } catch (err) {
      if (token !== requestId.current) return;
      setError(err instanceof Error ? err.message : t("context.loadFailed"));
      setStatus("error");
    }
  }, [client, connection, serverId, accountId]);

  useEffect(() => {
    void load();
  }, [load]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return threads;
    return threads.filter((thread) => thread.displayName.toLowerCase().includes(q) || thread.threadId.toLowerCase().includes(q));
  }, [threads, query]);

  const toggle = (threadId: string) => {
    setThreads((current) => current.map((thread) => (thread.threadId === threadId ? { ...thread, selected: !thread.selected } : thread)));
  };

  const changed = threads.some((thread) => thread.selected);
  const addCount = threads.filter((thread) => thread.selected && !thread.inCircle).length;
  const removeCount = threads.filter((thread) => thread.selected && thread.inCircle).length;

  const save = () => {
    if (saving || !changed) return;
    setSaving(true);
    setError(null);
    const selected = threads.filter((thread) => thread.selected);
    const body = {
      serverId,
      accountId,
      add: selected.filter((thread) => !thread.inCircle).map((thread) => ({ threadId: thread.threadId, kind: thread.kind, displayName: thread.displayName })),
      remove: selected.filter((thread) => thread.inCircle).map((thread) => thread.threadId),
    };
    void client
      .request("POST", "/v1/apps/context/work-circle/batch", body)
      .then(() => {
        onSaved();
        onClose();
      })
      .catch((err) => setError(err instanceof Error ? err.message : t("context.saveFailed")))
      .finally(() => setSaving(false));
  };

  const titleId = "work-circle-picker-title";

  return (
    <Dialog labelledBy={titleId} onClose={onClose} size="md" closeDisabled={saving}>
      <ModalHeader title={t("context.pickerTitle")} titleId={titleId} onClose={onClose} closeDisabled={saving} />
      <div className="wc-picker">
        <label className="wc-picker-search">
          <Search size={14} strokeWidth={1.8} aria-hidden="true" />
          <input
            type="search"
            value={query}
            placeholder={t("context.pickerSearch")}
            aria-label={t("context.pickerSearch")}
            onChange={(event) => setQuery(event.target.value)}
          />
        </label>

        <p className="wc-picker-hint">{t("context.pickerHint")}</p>

        {status === "loading" ? (
          <div className="wc-picker-state" role="status">
            <Spinner size="md" />
          </div>
        ) : status === "error" ? (
          <div className="wc-picker-state" role="alert">
            <span>{error || t("context.loadFailed")}</span>
            <button type="button" className="context-btn context-btn-ghost" onClick={() => void load()}>
              {t("context.retry")}
            </button>
          </div>
        ) : (
          <div className="wc-picker-list">
            {filtered.map((thread) => (
              <button
                key={thread.threadId}
                type="button"
                className={`wc-picker-row${thread.selected ? " selected" : ""}${thread.inCircle ? " in-circle" : ""}`}
                aria-pressed={thread.selected}
                onClick={() => toggle(thread.threadId)}
              >
                <span className="wc-picker-checkbox" aria-hidden="true">
                  {thread.selected && <Check size={12} strokeWidth={2.6} />}
                </span>
                <span className="wc-picker-copy">
                  <span className="wc-picker-name">{thread.displayName}</span>
                  <span className="wc-picker-id">{thread.threadId}</span>
                </span>
                {thread.inCircle && !thread.selected && <span className="wc-picker-badge">{t("context.inWorkCircle")}</span>}
              </button>
            ))}
            {filtered.length === 0 && <p className="wc-picker-state">{t("context.pickerEmpty")}</p>}
          </div>
        )}

        {error && status !== "error" && (
          <div className="context-inline-error" role="alert">
            <span>{error}</span>
          </div>
        )}

        <div className="wc-picker-footer">
          <span className="wc-picker-count">{t("context.pickerCount", { add: addCount, remove: removeCount })}</span>
          <div className="wc-picker-actions">
            <button type="button" className="context-btn context-btn-ghost" disabled={saving} onClick={onClose}>
              <X size={14} strokeWidth={1.9} aria-hidden="true" />
              <span>{t("context.cancel")}</span>
            </button>
            <button type="button" className="context-btn" disabled={saving || !changed} onClick={save}>
              {t("context.pickerSave")}
            </button>
          </div>
        </div>
      </div>
    </Dialog>
  );
}
