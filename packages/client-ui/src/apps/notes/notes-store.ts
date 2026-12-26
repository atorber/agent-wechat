import type { AppsClient } from "../client.ts";
import type { AppScope } from "../types.ts";

export type NoteItem = {
  id: string;
  serverId: string;
  accountId: string;
  threadId: string;
  title: string;
  contentMd: string;
  tags: string[];
  pinned: boolean;
  sourceMessageId?: string;
  sourceExcerpt?: string;
  createdAt: number;
  updatedAt: number;
};

export type NotePatch = {
  title?: string;
  contentMd?: string;
  tags?: string[];
  pinned?: boolean;
};

export type NewNote = NotePatch & {
  sourceMessageId?: string;
  sourceExcerpt?: string;
};

export type NotesThreadState = {
  status: "idle" | "loading" | "ready" | "error";
  error: string | null;
  items: NoteItem[];
};

export type NotesQuery = {
  serverId: string;
  accountId: string;
  threadId?: string;
  tag?: string;
  q?: string;
};

const EMPTY_ITEMS: NoteItem[] = [];
const IDLE_STATE: NotesThreadState = {
  status: "idle",
  error: null,
  items: EMPTY_ITEMS,
};

function scopeKey(scope: AppScope): string {
  return `${scope.serverId}:${scope.accountId}:${scope.threadId}`;
}

function scopeQuery(scope: AppScope): string {
  const params = new URLSearchParams({
    serverId: scope.serverId,
    accountId: scope.accountId,
    threadId: scope.threadId,
  });
  return params.toString();
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

let state: Record<string, NotesThreadState> = {};
const listeners = new Set<() => void>();
const inFlightLoads = new Map<string, Promise<void>>();

function emit(): void {
  for (const listener of listeners) listener();
}

function setThreadState(key: string, next: NotesThreadState): void {
  state = { ...state, [key]: next };
  emit();
}

/**
 * In-memory cache backed by the standalone `apps-service` Notes API.
 * Never persists to `localStorage`.
 */
export const notesStore = {
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },

  snapshot(): Record<string, NotesThreadState> {
    return state;
  },

  forScope(map: Record<string, NotesThreadState>, scope: AppScope): NotesThreadState {
    return map[scopeKey(scope)] ?? IDLE_STATE;
  },

  async load(client: AppsClient, scope: AppScope, force = false): Promise<void> {
    const key = scopeKey(scope);
    const current = state[key];
    if (!force && current?.status === "ready") return;
    const pending = inFlightLoads.get(key);
    if (pending) return pending;

    setThreadState(key, {
      status: "loading",
      error: null,
      items: current?.items ?? EMPTY_ITEMS,
    });

    const work = client
      .request<{ items: NoteItem[] }>("GET", `/v1/apps/notes/items?${scopeQuery(scope)}`)
      .then((res) => {
        setThreadState(key, { status: "ready", error: null, items: res.items });
      })
      .catch((err) => {
        setThreadState(key, {
          status: "error",
          error: errorMessage(err),
          items: state[key]?.items ?? EMPTY_ITEMS,
        });
      })
      .finally(() => {
        inFlightLoads.delete(key);
      });

    inFlightLoads.set(key, work);
    return work;
  },

  /** Lists notes for an account, optionally narrowed by thread, tag or search text. */
  async search(client: AppsClient, query: NotesQuery): Promise<NoteItem[]> {
    const params = new URLSearchParams({ serverId: query.serverId, accountId: query.accountId });
    if (query.threadId) params.set("threadId", query.threadId);
    if (query.tag) params.set("tag", query.tag);
    if (query.q) params.set("q", query.q);
    const res = await client.request<{ items: NoteItem[] }>("GET", `/v1/apps/notes/items?${params.toString()}`);
    return res.items;
  },

  async add(client: AppsClient, scope: AppScope, input: NewNote): Promise<NoteItem> {
    const res = await client.request<{ item: NoteItem }>("POST", "/v1/apps/notes/items", {
      serverId: scope.serverId,
      accountId: scope.accountId,
      threadId: scope.threadId,
      ...input,
    });

    const key = scopeKey(scope);
    const current = state[key] ?? IDLE_STATE;
    const exists = current.items.some((item) => item.id === res.item.id);
    setThreadState(key, {
      status: "ready",
      error: null,
      items: exists ? current.items.map((item) => (item.id === res.item.id ? res.item : item)) : [res.item, ...current.items],
    });
    return res.item;
  },

  async update(client: AppsClient, scope: AppScope, id: string, patch: NotePatch): Promise<void> {
    const key = scopeKey(scope);
    const prev = state[key] ?? IDLE_STATE;
    setThreadState(key, {
      ...prev,
      error: null,
      items: prev.items.map((item) => (item.id === id ? { ...item, ...patch } : item)),
    });
    try {
      const res = await client.request<{ item: NoteItem }>("PATCH", `/v1/apps/notes/items/${encodeURIComponent(id)}`, {
        serverId: scope.serverId,
        accountId: scope.accountId,
        threadId: scope.threadId,
        ...patch,
      });
      const latest = state[key] ?? IDLE_STATE;
      setThreadState(key, {
        status: "ready",
        error: null,
        items: latest.items.map((item) => (item.id === id ? res.item : item)),
      });
    } catch (err) {
      setThreadState(key, {
        ...prev,
        error: errorMessage(err),
      });
    }
  },

  async remove(client: AppsClient, scope: AppScope, id: string): Promise<void> {
    const key = scopeKey(scope);
    const prev = state[key] ?? IDLE_STATE;
    setThreadState(key, {
      ...prev,
      error: null,
      items: prev.items.filter((item) => item.id !== id),
    });
    try {
      await client.request<void>("DELETE", `/v1/apps/notes/items/${encodeURIComponent(id)}?${scopeQuery(scope)}`);
    } catch (err) {
      setThreadState(key, {
        ...prev,
        error: errorMessage(err),
      });
    }
  },
};
