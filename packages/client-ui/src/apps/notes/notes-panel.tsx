import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { MessageCircleMore, NotebookPen, Pin, PinOff, Plus, RefreshCw, Trash2 } from "lucide-react";
import { emojiText } from "../../emoji-text.ts";
import { t } from "../../i18n.ts";
import { IconButton } from "../../primitives/icon-button.tsx";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppsClient } from "../client.ts";
import type { AppPanelProps, AppScope } from "../types.ts";
import { notesStore, type NoteItem, type NotePatch } from "./notes-store.ts";
import "./notes-panel.css";

const SAVE_DEBOUNCE_MS = 400;

function parseTags(input: string): string[] {
  const seen = new Set<string>();
  for (const raw of input.split(",")) {
    const tag = raw.trim();
    if (!tag || tag.length > 32 || seen.has(tag)) continue;
    seen.add(tag);
    if (seen.size >= 20) break;
  }
  return [...seen];
}

function noteTitle(note: NoteItem): string {
  const title = note.title.trim();
  if (title) return title;
  const excerpt = note.sourceExcerpt?.trim();
  if (excerpt) return excerpt;
  const firstLine = note.contentMd.split("\n").find((line) => line.trim());
  return firstLine?.trim() ?? "";
}

function byPinThenUpdated(a: NoteItem, b: NoteItem): number {
  const pin = Number(b.pinned) - Number(a.pinned);
  if (pin !== 0) return pin;
  return b.updatedAt - a.updatedAt;
}

/** Right-side panel for per-chat notes with pinning, tags and inline editing. */
export function NotesPanel({ scope, conversationTitle, client, chatBridge }: AppPanelProps) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const allNotes = useSyncExternalStore(notesStore.subscribe, notesStore.snapshot);
  const threadState = notesStore.forScope(allNotes, scope);
  const { items, status, error } = threadState;
  const contextLabel = conversationTitle.trim() || t("sidePanel.title");
  const { serverId, accountId, threadId } = scope;

  useEffect(() => {
    void notesStore.load(client, { serverId, accountId, threadId });
  }, [client, serverId, accountId, threadId]);

  const sorted = useMemo(() => [...items].sort(byPinThenUpdated), [items]);
  const selected = items.find((item) => item.id === selectedId) ?? null;

  const quickCreate = () => {
    if (creating) return;
    setCreating(true);
    setActionError(null);
    void notesStore
      .add(client, scope, { title: "", contentMd: "", tags: [] })
      .then((item) => setSelectedId(item.id))
      .catch((err) => setActionError(err instanceof Error ? err.message : t("notes.saveFailed")))
      .finally(() => setCreating(false));
  };

  return (
    <div className="notes-panel">
      <div className="notes-toolbar">
        <button type="button" className="notes-new-btn" onClick={quickCreate} disabled={creating}>
          <Plus size={14} strokeWidth={2.2} aria-hidden="true" />
          <span>{t("notes.newNote")}</span>
        </button>
      </div>

      {(actionError || (error && items.length > 0)) && (
        <div className="notes-inline-error" role="alert">
          <span>{actionError || error}</span>
        </div>
      )}

      {status === "loading" && items.length === 0 ? (
        <div className="side-panel-placeholder" role="status">
          <Spinner size="md" />
          <p>{t("notes.loading")}</p>
        </div>
      ) : status === "error" && items.length === 0 ? (
        <div className="side-panel-placeholder" role="alert">
          <span className="side-panel-placeholder-icon" aria-hidden="true">
            <NotebookPen size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("notes.loadFailed")}</h3>
          <p>{error || t("notes.emptyHint", { name: contextLabel })}</p>
          <button type="button" className="notes-retry-btn" onClick={() => void notesStore.load(client, scope, true)}>
            <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("notes.retry")}</span>
          </button>
        </div>
      ) : items.length === 0 ? (
        <div className="side-panel-placeholder">
          <span className="side-panel-placeholder-icon" aria-hidden="true">
            <NotebookPen size={22} strokeWidth={1.6} />
          </span>
          <h3>{t("notes.emptyTitle")}</h3>
          <p>{t("notes.emptyHint", { name: contextLabel })}</p>
        </div>
      ) : (
        <>
          {selected && <NoteEditor note={selected} client={client} scope={scope} chatBridge={chatBridge} />}
          <ul className="notes-list">
            {sorted.map((note) => {
              const title = noteTitle(note);
              return (
                <li key={note.id}>
                  <button type="button" className={`notes-list-item${note.id === selectedId ? " active" : ""}`} onClick={() => setSelectedId(note.id)}>
                    <span className="notes-list-pin" aria-hidden="true">
                      {note.pinned && <Pin size={12} strokeWidth={2.2} />}
                    </span>
                    <span className="notes-list-title">{emojiText(title || t("notes.untitled"))}</span>
                    {note.sourceMessageId && <MessageCircleMore size={12} strokeWidth={1.8} className="notes-list-source" aria-hidden="true" />}
                  </button>
                </li>
              );
            })}
          </ul>
        </>
      )}
    </div>
  );
}

function NoteEditor({ note, client, scope, chatBridge }: { note: NoteItem; client: AppsClient; scope: AppScope; chatBridge?: AppPanelProps["chatBridge"] }) {
  const [title, setTitle] = useState(note.title);
  const [body, setBody] = useState(note.contentMd);
  const [tagsInput, setTagsInput] = useState(note.tags.join(", "));
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingRef = useRef<NotePatch | null>(null);

  const flush = () => {
    if (timerRef.current) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    if (pendingRef.current) {
      const patch = pendingRef.current;
      pendingRef.current = null;
      void notesStore.update(client, scope, note.id, patch);
    }
  };

  const scheduleSave = (patch: NotePatch) => {
    pendingRef.current = { ...pendingRef.current, ...patch };
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(flush, SAVE_DEBOUNCE_MS);
  };

  // Flush a pending edit when the editor is unmounted so the last keystroke
  // within the debounce window is never lost.
  useEffect(() => {
    return () => {
      if (timerRef.current) clearTimeout(timerRef.current);
      if (pendingRef.current) {
        const patch = pendingRef.current;
        pendingRef.current = null;
        void notesStore.update(client, scope, note.id, patch);
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, scope, note.id]);

  const jumpToSource = () => {
    if (note.sourceMessageId && chatBridge?.jumpToMessage) {
      chatBridge.jumpToMessage(scope.threadId, note.sourceMessageId);
    }
  };

  return (
    <div className="notes-editor">
      <div className="notes-editor-header">
        <input
          type="text"
          className="notes-title-input"
          value={title}
          maxLength={200}
          placeholder={t("notes.titlePlaceholder")}
          aria-label={t("notes.titlePlaceholder")}
          onChange={(event) => {
            setTitle(event.target.value);
            scheduleSave({ title: event.target.value });
          }}
          onBlur={flush}
        />
        <IconButton
          size="xs"
          label={note.pinned ? t("notes.unpin") : t("notes.pin")}
          onClick={() => void notesStore.update(client, scope, note.id, { pinned: !note.pinned })}
        >
          {note.pinned ? <PinOff size={14} strokeWidth={1.8} /> : <Pin size={14} strokeWidth={1.8} />}
        </IconButton>
        <IconButton size="xs" label={t("notes.deleteNote")} onClick={() => void notesStore.remove(client, scope, note.id)}>
          <Trash2 size={14} strokeWidth={1.8} />
        </IconButton>
      </div>

      <input
        type="text"
        className="notes-tags-input"
        value={tagsInput}
        placeholder={t("notes.tagsPlaceholder")}
        aria-label={t("notes.tagsPlaceholder")}
        onChange={(event) => {
          setTagsInput(event.target.value);
          scheduleSave({ tags: parseTags(event.target.value) });
        }}
        onBlur={flush}
      />

      <textarea
        className="notes-body-input"
        value={body}
        placeholder={t("notes.bodyPlaceholder")}
        aria-label={t("notes.bodyPlaceholder")}
        onChange={(event) => {
          setBody(event.target.value);
          scheduleSave({ contentMd: event.target.value });
        }}
        onBlur={flush}
      />

      {note.sourceMessageId && chatBridge?.jumpToMessage && (
        <button type="button" className="notes-jump-btn" onClick={jumpToSource}>
          <MessageCircleMore size={13} strokeWidth={1.8} aria-hidden="true" />
          <span>{t("notes.jumpToMessage")}</span>
        </button>
      )}
    </div>
  );
}
