import type { MessageArticle } from "@agent-wechat/shared";
import type { AppsClient } from "../client.ts";
import type { LinkSourceKind } from "./extract-links.ts";
import type { BackfillProgress } from "./links-indexer.ts";

export type LinkItem = {
  id: string;
  serverId: string;
  accountId: string;
  threadId: string;
  messageId: string;
  url: string;
  normalizedUrl: string;
  domain: string;
  sourceKind: LinkSourceKind;
  title: string;
  description?: string;
  accountName?: string;
  senderId?: string;
  senderName?: string;
  messageAt: number;
  isRead: boolean;
  isStarred: boolean;
  tags: string[];
  aiSummary?: string;
  isRecalled: boolean;
  createdAt: number;
  updatedAt: number;
};

export type LinksFilter = {
  sourceKind?: LinkSourceKind;
  unreadOnly?: boolean;
  starred?: boolean;
  tag?: string;
  q?: string;
};

export type LinksQuery = {
  serverId: string;
  accountId: string;
  threadId?: string;
  filter?: LinksFilter;
  limit?: number;
};

export type LinksListState = {
  status: "idle" | "loading" | "ready" | "error";
  loadingMore: boolean;
  error: string | null;
  items: LinkItem[];
  nextCursor: string | null;
};

export type LinksStoreSnapshot = {
  lists: Record<string, LinksListState>;
  summarizingIds: Record<string, boolean>;
  summaryErrors: Record<string, string>;
  backfill: Record<string, BackfillProgress>;
};

export type ArticleFetchClient = {
  messageArticle: (accountId: string, messageId: string, signal?: AbortSignal) => Promise<MessageArticle>;
};

const EMPTY_ITEMS: LinkItem[] = [];
const IDLE_LIST: LinksListState = {
  status: "idle",
  loadingMore: false,
  error: null,
  items: EMPTY_ITEMS,
  nextCursor: null,
};

const IDLE_BACKFILL: BackfillProgress = {
  running: false,
  completedThreads: 0,
  totalThreads: 0,
  indexedLinks: 0,
  error: null,
};

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function linksQueryKey(query: LinksQuery): string {
  const f = query.filter ?? {};
  return JSON.stringify([
    query.serverId,
    query.accountId,
    query.threadId ?? "",
    f.sourceKind ?? "",
    f.unreadOnly ? 1 : 0,
    f.starred ? 1 : 0,
    f.tag?.trim() ?? "",
    f.q?.trim() ?? "",
  ]);
}

export function backfillScopeKey(serverId: string, accountId: string, threadId?: string): string {
  return `${serverId}:${accountId}:${threadId ?? "*"}`;
}

function buildQueryParams(query: LinksQuery, cursor?: string | null): string {
  const params = new URLSearchParams({
    serverId: query.serverId,
    accountId: query.accountId,
  });
  if (query.threadId) params.set("threadId", query.threadId);
  const f = query.filter;
  if (f?.sourceKind) params.set("sourceKind", f.sourceKind);
  if (f?.unreadOnly) params.set("unreadOnly", "true");
  if (f?.starred) params.set("starred", "true");
  if (f?.tag?.trim()) params.set("tag", f.tag.trim());
  if (f?.q?.trim()) params.set("q", f.q.trim());
  if (query.limit) params.set("limit", String(query.limit));
  if (cursor) params.set("cursor", cursor);
  return params.toString();
}

export type LinksStore = ReturnType<typeof createLinksStore>;

/** Creates an isolated in-memory store backed by `/v1/apps/links`. */
export function createLinksStore() {
  let state: LinksStoreSnapshot = {
    lists: {},
    summarizingIds: {},
    summaryErrors: {},
    backfill: {},
  };
  const listeners = new Set<() => void>();

  const emit = () => {
    for (const listener of listeners) listener();
  };

  const replaceItemEverywhere = (updated: LinkItem) => {
    let changed = false;
    const nextLists: Record<string, LinksListState> = {};
    for (const [key, list] of Object.entries(state.lists)) {
      if (list.items.some((row) => row.id === updated.id)) {
        changed = true;
        nextLists[key] = {
          ...list,
          items: list.items.map((row) => (row.id === updated.id ? updated : row)),
        };
      } else {
        nextLists[key] = list;
      }
    }
    if (changed) {
      state = { ...state, lists: nextLists };
      emit();
    }
  };

  return {
    subscribe(listener: () => void): () => void {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },

    snapshot(): LinksStoreSnapshot {
      return state;
    },

    forQuery(snapshot: LinksStoreSnapshot, query: LinksQuery): LinksListState {
      return snapshot.lists[linksQueryKey(query)] ?? IDLE_LIST;
    },

    backfillFor(snapshot: LinksStoreSnapshot, serverId: string, accountId: string, threadId?: string): BackfillProgress {
      return snapshot.backfill[backfillScopeKey(serverId, accountId, threadId)] ?? IDLE_BACKFILL;
    },

    setBackfillProgress(serverId: string, accountId: string, progress: BackfillProgress, threadId?: string): void {
      const key = backfillScopeKey(serverId, accountId, threadId);
      state = {
        ...state,
        backfill: {
          ...state.backfill,
          [key]: progress,
        },
      };
      emit();
    },

    async load(client: Pick<AppsClient, "request">, query: LinksQuery, options: { append?: boolean } = {}): Promise<void> {
      const key = linksQueryKey(query);
      const current = state.lists[key] ?? IDLE_LIST;
      const append = Boolean(options.append);
      if (append && (!current.nextCursor || current.loadingMore)) return;

      state = {
        ...state,
        lists: {
          ...state.lists,
          [key]: {
            ...current,
            status: append ? current.status : current.items.length > 0 ? "ready" : "loading",
            loadingMore: append,
            error: null,
          },
        },
      };
      emit();

      try {
        const qs = buildQueryParams(query, append ? current.nextCursor : undefined);
        const res = await client.request<{ items: LinkItem[]; nextCursor?: string }>("GET", `/v1/apps/links/items?${qs}`);
        const latest = state.lists[key] ?? IDLE_LIST;
        const mergedItems = append ? [...latest.items, ...res.items.filter((row) => !latest.items.some((prev) => prev.id === row.id))] : res.items;
        state = {
          ...state,
          lists: {
            ...state.lists,
            [key]: {
              status: "ready",
              loadingMore: false,
              error: null,
              items: mergedItems,
              nextCursor: res.nextCursor ?? null,
            },
          },
        };
        emit();
      } catch (err) {
        const latest = state.lists[key] ?? IDLE_LIST;
        state = {
          ...state,
          lists: {
            ...state.lists,
            [key]: {
              ...latest,
              status: latest.items.length > 0 ? "ready" : "error",
              loadingMore: false,
              error: errorMessage(err),
            },
          },
        };
        emit();
      }
    },

    async patchItem(
      client: Pick<AppsClient, "request">,
      item: LinkItem,
      patch: { isRead?: boolean; isStarred?: boolean; tags?: string[]; title?: string },
    ): Promise<LinkItem> {
      const optimistic: LinkItem = {
        ...item,
        ...(patch.isRead !== undefined ? { isRead: patch.isRead } : {}),
        ...(patch.isStarred !== undefined ? { isStarred: patch.isStarred } : {}),
        ...(patch.tags !== undefined ? { tags: patch.tags } : {}),
        ...(patch.title !== undefined ? { title: patch.title } : {}),
      };
      replaceItemEverywhere(optimistic);
      try {
        const res = await client.request<{ item: LinkItem }>("PATCH", `/v1/apps/links/items/${encodeURIComponent(item.id)}`, {
          serverId: item.serverId,
          accountId: item.accountId,
          ...patch,
        });
        replaceItemEverywhere(res.item);
        return res.item;
      } catch (err) {
        replaceItemEverywhere(item);
        throw err;
      }
    },

    async summarize(client: Pick<AppsClient, "request">, item: LinkItem, articleClient?: ArticleFetchClient): Promise<LinkItem | null> {
      if (state.summarizingIds[item.id]) return null;

      const nextErrors = { ...state.summaryErrors };
      delete nextErrors[item.id];
      state = {
        ...state,
        summarizingIds: { ...state.summarizingIds, [item.id]: true },
        summaryErrors: nextErrors,
      };
      emit();

      let contentMarkdown: string | undefined;
      if (item.sourceKind === "wechat_article" && articleClient) {
        try {
          const article = await articleClient.messageArticle(item.accountId, item.messageId);
          const md = article.markdown?.trim();
          if (md) contentMarkdown = md;
        } catch {
          /* Fall back cleanly to metadata-based summary when article body cannot be fetched. */
        }
      }

      try {
        const res = await client.request<{ item: LinkItem }>("POST", `/v1/apps/links/items/${encodeURIComponent(item.id)}/summarize`, {
          serverId: item.serverId,
          accountId: item.accountId,
          ...(contentMarkdown ? { contentMarkdown } : {}),
        });
        const rest = { ...state.summarizingIds };
        delete rest[item.id];
        state = { ...state, summarizingIds: rest };
        replaceItemEverywhere(res.item);
        emit();
        return res.item;
      } catch (err) {
        const rest = { ...state.summarizingIds };
        delete rest[item.id];
        state = {
          ...state,
          summarizingIds: rest,
          summaryErrors: {
            ...state.summaryErrors,
            [item.id]: errorMessage(err),
          },
        };
        emit();
        return null;
      }
    },

    clearSummaryError(id: string): void {
      if (!(id in state.summaryErrors)) return;
      const next = { ...state.summaryErrors };
      delete next[id];
      state = { ...state, summaryErrors: next };
      emit();
    },
  };
}

export const linksStore = createLinksStore();
