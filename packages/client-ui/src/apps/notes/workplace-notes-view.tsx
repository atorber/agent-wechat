import { useCallback, useEffect, useMemo, useState } from "react";
import { ArrowLeft, MessageCircleMore, NotebookPen, Pin, PinOff, Plus, RefreshCw, Search, Trash2 } from "lucide-react";
import type { AppsClient } from "../client.ts";
import { notesStore, type NoteItem } from "./notes-store.ts";
import { emojiText } from "../../emoji-text.ts";
import { t } from "../../i18n.ts";
import { IconButton } from "../../primitives/icon-button.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import "./workplace-notes-view.css";

const WORKPLACE_THREAD_ID = "__workplace__";

export type WorkplaceNotesViewProps = {
  serverId: string;
  accountId: string;
  client: AppsClient;
  resolveThreadName: (threadId: string) => string;
  onBack: () => void;
  onOpenChat: (threadId: string) => void;
  onJumpToMessage: (threadId: string, messageId: string) => void;
};

function notePreview(note: NoteItem): string {
  const firstLine = note.contentMd.split("\n").find((line) => line.trim());
  return firstLine?.trim() ?? note.sourceExcerpt?.trim() ?? "";
}

function byPinThenUpdated(a: NoteItem, b: NoteItem): number {
  const pin = Number(b.pinned) - Number(a.pinned);
  if (pin !== 0) return pin;
  return b.updatedAt - a.updatedAt;
}

/** Full-page Workplace Notes view searching all chats plus standalone notes. */
export function WorkplaceNotesView({ serverId, accountId, client, resolveThreadName, onBack, onOpenChat, onJumpToMessage }: WorkplaceNotesViewProps) {
  const [items, setItems] = useState<NoteItem[]>([]);
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [tag, setTag] = useState<string | null>(null);
  const [allTags, setAllTags] = useState<string[]>([]);
  const [draft, setDraft] = useState("");
  const [submitting, setSubmitting] = useState(false);

  const load = useCallback(async () => {
    setError(null);
    try {
      const fetched = await notesStore.search(client, {
        serverId,
        accountId,
        q: query.trim() || undefined,
        tag: tag ?? undefined,
      });
      setItems(fetched);
      setStatus("ready");
    } catch (err) {
      setError(err instanceof Error ? err.message : t("notes.loadFailed"));
      setStatus("error");
    }
  }, [client, serverId, accountId, query, tag]);

  // Debounced search + tag filter; the first run loads the unfiltered list.
  useEffect(() => {
    setStatus((prev) => (prev === "ready" ? prev : "loading"));
    const timer = setTimeout(() => void load(), 300);
    return () => clearTimeout(timer);
  }, [load]);

  // Distinct tags across every note, for the filter chips.
  useEffect(() => {
    let cancelled = false;
    notesStore
      .search(client, { serverId, accountId })
      .then((all) => {
        if (cancelled) return;
        setAllTags([...new Set(all.flatMap((note) => note.tags))].sort());
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [client, serverId, accountId]);

  const sorted = useMemo(() => [...items].sort(byPinThenUpdated), [items]);

  const patchNote = (note: NoteItem, patch: { title?: string; contentMd?: string; tags?: string[]; pinned?: boolean }) => {
    const prev = items;
    setActionError(null);
    setItems((current) => current.map((row) => (row.id === note.id ? { ...row, ...patch } : row)));
    void client
      .request<{ item: NoteItem }>("PATCH", `/v1/apps/notes/items/${encodeURIComponent(note.id)}`, {
        serverId: note.serverId,
        accountId: note.accountId,
        threadId: note.threadId,
        ...patch,
      })
      .then((res) => {
        setItems((current) => current.map((row) => (row.id === note.id ? res.item : row)));
      })
      .catch((err) => {
        setItems(prev);
        setActionError(err instanceof Error ? err.message : t("notes.saveFailed"));
      });
  };

  const removeNote = (note: NoteItem) => {
    const prev = items;
    setActionError(null);
    setItems((current) => current.filter((row) => row.id !== note.id));
    const params = new URLSearchParams({
      serverId: note.serverId,
      accountId: note.accountId,
      threadId: note.threadId,
    });
    void client.request<void>("DELETE", `/v1/apps/notes/items/${encodeURIComponent(note.id)}?${params.toString()}`).catch((err) => {
      setItems(prev);
      setActionError(err instanceof Error ? err.message : t("notes.saveFailed"));
    });
  };

  const submitDraft = () => {
    const title = draft.trim();
    if (!title || submitting) return;
    setSubmitting(true);
    setActionError(null);
    void client
      .request<{ item: NoteItem }>("POST", "/v1/apps/notes/items", {
        serverId,
        accountId,
        threadId: WORKPLACE_THREAD_ID,
        title,
        contentMd: "",
        tags: [],
      })
      .then((res) => {
        setItems((current) => [res.item, ...current.filter((row) => row.id !== res.item.id)]);
        setDraft("");
        setStatus("ready");
      })
      .catch((err) => setActionError(err instanceof Error ? err.message : t("notes.saveFailed")))
      .finally(() => setSubmitting(false));
  };

  return (
    <section className="workplace-notes" aria-label={t("sidePanel.apps.notes.label")}>
      <div className="workplace-notes-header">
        <div className="workplace-notes-title-group">
          <IconButton size="sm" label={t("workplace.back")} onClick={onBack}>
            <ArrowLeft size={17} strokeWidth={1.8} />
          </IconButton>
          <span className="workplace-notes-badge" aria-hidden="true">
            <NotebookPen size={18} strokeWidth={1.9} />
          </span>
          <div>
            <h2>{t("sidePanel.apps.notes.label")}</h2>
            <p>{t("notes.workplaceSubtitle")}</p>
          </div>
        </div>
        <IconButton size="sm" label={t("workplace.refresh")} onClick={() => void load()}>
          <RefreshCw size={16} strokeWidth={1.75} />
        </IconButton>
      </div>

      <div className="workplace-notes-controls">
        <label className="workplace-notes-search">
          <Search size={14} strokeWidth={1.8} aria-hidden="true" />
          <input
            type="text"
            value={query}
            placeholder={t("notes.searchPlaceholder")}
            aria-label={t("notes.searchPlaceholder")}
            onChange={(event) => {
              setQuery(event.target.value);
              if (actionError) setActionError(null);
            }}
          />
        </label>
        <form
          className="workplace-notes-add"
          onSubmit={(event) => {
            event.preventDefault();
            submitDraft();
          }}
        >
          <input
            type="text"
            className="workplace-notes-input"
            value={draft}
            maxLength={200}
            disabled={submitting}
            placeholder={t("notes.addPlaceholder")}
            aria-label={t("notes.addPlaceholder")}
            onChange={(event) => {
              setDraft(event.target.value);
              if (actionError) setActionError(null);
            }}
          />
          <button type="submit" className="workplace-notes-submit" disabled={!draft.trim() || submitting}>
            <Plus size={15} strokeWidth={2.2} aria-hidden="true" />
            <span>{t("notes.newNote")}</span>
          </button>
        </form>
      </div>

      {allTags.length > 0 && (
        <fieldset className="workplace-notes-tags" aria-label={t("notes.tagsLabel")}>
          {allTags.map((candidate) => (
            <button
              key={candidate}
              type="button"
              className={`workplace-notes-tag${tag === candidate ? " active" : ""}`}
              onClick={() => setTag((current) => (current === candidate ? null : candidate))}
            >
              {emojiText(candidate)}
            </button>
          ))}
          {tag && (
            <button type="button" className="workplace-notes-tag-clear" onClick={() => setTag(null)}>
              {t("notes.clearTag")}
            </button>
          )}
        </fieldset>
      )}

      {actionError && (
        <div className="notes-inline-error" role="alert">
          <span>{actionError}</span>
        </div>
      )}

      {status === "loading" && items.length === 0 ? (
        <div className="workplace-empty" role="status">
          <Spinner size="md" />
          <p>{t("notes.loading")}</p>
        </div>
      ) : status === "error" && items.length === 0 ? (
        <div className="workplace-empty" role="alert">
          <span className="workplace-empty-icon" aria-hidden="true">
            <NotebookPen size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("notes.loadFailed")}</h3>
          <p>{error || t("notes.emptyHint", { name: t("workplace.title") })}</p>
          <button type="button" className="workplace-retry-btn" onClick={() => void load()}>
            <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("notes.retry")}</span>
          </button>
        </div>
      ) : sorted.length === 0 ? (
        <div className="workplace-empty">
          <span className="workplace-empty-icon" aria-hidden="true">
            <NotebookPen size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("notes.noResultsTitle")}</h3>
          <p>{t("notes.emptyHint", { name: t("workplace.title") })}</p>
        </div>
      ) : (
        <ul className="workplace-notes-list">
          {sorted.map((note) => {
            const isStandalone = note.threadId === WORKPLACE_THREAD_ID;
            const threadLabel = isStandalone ? t("workplace.title") : resolveThreadName(note.threadId);
            const preview = notePreview(note);
            return (
              <li key={note.id} className={`workplace-notes-row${note.pinned ? " pinned" : ""}`}>
                <div className="workplace-notes-row-body">
                  <div className="workplace-notes-row-head">
                    <span className="workplace-notes-row-title">{emojiText(note.title.trim() || t("notes.untitled"))}</span>
                    {note.pinned && <Pin className="workplace-notes-pin-flag" size={12} strokeWidth={2.2} aria-label={t("notes.pinned")} />}
                  </div>
                  {preview && <p className="workplace-notes-row-preview">{emojiText(preview)}</p>}
                  <div className="workplace-notes-meta">
                    {isStandalone ? (
                      <span className="workplace-notes-origin-tag">{threadLabel}</span>
                    ) : (
                      <button type="button" className="workplace-notes-origin-link" onClick={() => onOpenChat(note.threadId)}>
                        <MessageCircleMore size={12} strokeWidth={1.8} aria-hidden="true" />
                        <span>{emojiText(threadLabel)}</span>
                      </button>
                    )}
                    {note.tags.map((itemTag) => (
                      <button key={itemTag} type="button" className="workplace-notes-tag" onClick={() => setTag(itemTag)}>
                        {emojiText(itemTag)}
                      </button>
                    ))}
                    {note.sourceMessageId && (
                      <button
                        type="button"
                        className="workplace-notes-jump"
                        onClick={() => {
                          if (note.sourceMessageId) onJumpToMessage(note.threadId, note.sourceMessageId);
                        }}
                      >
                        <MessageCircleMore size={12} strokeWidth={1.8} aria-hidden="true" />
                        <span>{t("notes.jumpToMessage")}</span>
                      </button>
                    )}
                  </div>
                </div>
                <div className="workplace-notes-row-actions">
                  <IconButton size="xs" label={note.pinned ? t("notes.unpin") : t("notes.pin")} onClick={() => patchNote(note, { pinned: !note.pinned })}>
                    {note.pinned ? <PinOff size={14} strokeWidth={1.8} /> : <Pin size={14} strokeWidth={1.8} />}
                  </IconButton>
                  <IconButton size="xs" label={t("notes.deleteNote")} onClick={() => removeNote(note)}>
                    <Trash2 size={14} strokeWidth={1.8} />
                  </IconButton>
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
