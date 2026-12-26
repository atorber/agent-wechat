//! Client state for the Files app: items, filters, pagination, stats, star and
//! archive status, plus the thin IPC wrappers for local archiving on desktop.

import { invoke, isTauri } from "@tauri-apps/api/core";
import type { AppsClient } from "../client.ts";
import type { FileCategory } from "./files-indexer.ts";

export type FileItem = {
  id: string;
  serverId: string;
  accountId: string;
  threadId: string;
  messageId: string;
  serverMsgId?: string;
  fileName: string;
  fileExt: string;
  category: FileCategory;
  fileSize?: number | null;
  senderId?: string | null;
  senderName?: string | null;
  direction: string;
  messageAt: number;
  isStarred: boolean;
  isArchived: boolean;
  archiveRelPath?: string | null;
  isRecalled: boolean;
  createdAt: number;
  updatedAt: number;
};

export type FilesFilters = {
  threadId?: string;
  category?: FileCategory | null;
  q?: string;
  starred?: boolean;
  archived?: boolean;
};

export type FilesStats = {
  total: number;
  archived: number;
  starred: number;
  byCategory: Record<FileCategory, number>;
};

export type FilesPage = {
  items: FileItem[];
  nextCursor: string | null;
};

export type FilesState = {
  status: "idle" | "loading" | "ready" | "error";
  error: string | null;
  items: FileItem[];
  nextCursor: string | null;
  stats: FilesStats | null;
};

export type ArchiveResult = {
  archiveRelPath: string;
  absolutePath: string;
  sizeBytes: number;
};

const IDLE_STATE: FilesState = {
  status: "idle",
  error: null,
  items: [],
  nextCursor: null,
  stats: null,
};

/** Deterministic cache key for a files scope, thread-scoped when a thread is set. */
export function filesScopeKey(serverId: string, accountId: string, threadId?: string): string {
  return threadId ? `${serverId}:${accountId}:${threadId}` : `${serverId}:${accountId}`;
}

/** Whether a file row matches the active filters. */
export function filterFileItems(items: FileItem[], filters: FilesFilters): FileItem[] {
  const query = filters.q?.trim().toLowerCase();
  return items.filter((item) => {
    if (filters.threadId && item.threadId !== filters.threadId) return false;
    if (filters.category && item.category !== filters.category) return false;
    if (filters.starred != null && item.isStarred !== filters.starred) return false;
    if (filters.archived != null && item.isArchived !== filters.archived) return false;
    if (query && !item.fileName.toLowerCase().includes(query)) return false;
    return true;
  });
}

/** Merge server pages without duplicating rows; newest first, by message then id. */
export function mergeFileItems(existing: FileItem[], incoming: FileItem[]): FileItem[] {
  const byId = new Map<string, FileItem>();
  for (const item of existing) byId.set(item.id, item);
  for (const item of incoming) byId.set(item.id, item);
  return [...byId.values()].sort((a, b) => b.messageAt - a.messageAt || (a.id < b.id ? 1 : -1));
}

/** Optimistically set one row's star flag, preserving order. */
export function applyStarred(items: FileItem[], id: string, starred: boolean): FileItem[] {
  return items.map((item) => (item.id === id ? { ...item, isStarred: starred } : item));
}

/** Build the `/v1/apps/files/items` query string for a scope and filters. */
export function itemsQuery(serverId: string, accountId: string, filters: FilesFilters, limit?: number, cursor?: string): string {
  const params = new URLSearchParams({ serverId, accountId });
  if (filters.threadId) params.set("threadId", filters.threadId);
  if (filters.category) params.set("category", filters.category);
  if (filters.q?.trim()) params.set("q", filters.q.trim());
  if (filters.starred != null) params.set("starred", String(filters.starred));
  if (filters.archived != null) params.set("archived", String(filters.archived));
  if (limit != null) params.set("limit", String(limit));
  if (cursor) params.set("cursor", cursor);
  return params.toString();
}

/** Stream a hub media file into the local archive (desktop only). */
export async function archiveFileItem(connectionId: string, contentPath: string, accountId: string, fileName: string): Promise<ArchiveResult> {
  return invoke<ArchiveResult>("apps_archive_download", {
    connectionId,
    path: contentPath,
    accountId,
    fileName,
  });
}

/** Reveal an archived file in the OS file manager (desktop only). */
export async function revealArchivedFile(archiveRelPath: string): Promise<void> {
  await invoke<void>("apps_reveal_archived_file", { archiveRelPath });
}

/** Whether the desktop host is present (archive/reveal are available). */
export function archiveAvailable(): boolean {
  return isTauri();
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function statsQuery(serverId: string, accountId: string, threadId?: string): string {
  const params = new URLSearchParams({ serverId, accountId });
  if (threadId) params.set("threadId", threadId);
  return params.toString();
}

type StateMap = Record<string, FilesState>;
type Subscriber = () => void;

let state: StateMap = {};
const listeners = new Set<Subscriber>();
const inflight = new Map<string, Promise<void>>();

function emit(): void {
  for (const listener of listeners) listener();
}

function setState(key: string, next: FilesState): void {
  state = { ...state, [key]: next };
  emit();
}

/**
 * In-memory cache backed by the standalone `apps-service` Files API.
 * Never persists to `localStorage`.
 */
export const filesStore = {
  subscribe(listener: Subscriber): () => void {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },

  snapshot(): StateMap {
    return state;
  },

  forScope(map: StateMap, serverId: string, accountId: string, threadId?: string): FilesState {
    return map[filesScopeKey(serverId, accountId, threadId)] ?? IDLE_STATE;
  },

  async load(client: AppsClient, serverId: string, accountId: string, threadId: string | undefined, filters: FilesFilters, limit = 100): Promise<void> {
    const key = filesScopeKey(serverId, accountId, threadId);
    const pending = inflight.get(key);
    if (pending) return pending;
    setState(key, { status: "loading", error: null, items: [], nextCursor: null, stats: state[key]?.stats ?? null });
    const work = (async () => {
      try {
        const [page, stats] = await Promise.all([
          client.request<FilesPage>("GET", `/v1/apps/files/items?${itemsQuery(serverId, accountId, filters, limit)}`),
          client.request<FilesStats>("GET", `/v1/apps/files/stats?${statsQuery(serverId, accountId, threadId)}`),
        ]);
        setState(key, { status: "ready", error: null, items: page.items, nextCursor: page.nextCursor, stats });
      } catch (error) {
        setState(key, { status: "error", error: errorMessage(error), items: state[key]?.items ?? [], nextCursor: null, stats: state[key]?.stats ?? null });
      }
    })();
    void work.finally(() => inflight.delete(key));
    inflight.set(key, work);
    return work;
  },

  async loadMore(client: AppsClient, serverId: string, accountId: string, threadId: string | undefined, filters: FilesFilters, limit = 100): Promise<void> {
    const key = filesScopeKey(serverId, accountId, threadId);
    const current = state[key] ?? IDLE_STATE;
    if (!current.nextCursor) return;
    try {
      const page = await client.request<FilesPage>("GET", `/v1/apps/files/items?${itemsQuery(serverId, accountId, filters, limit, current.nextCursor)}`);
      setState(key, { ...current, status: "ready", error: null, items: mergeFileItems(current.items, page.items), nextCursor: page.nextCursor });
    } catch (error) {
      setState(key, { ...current, error: errorMessage(error) });
    }
  },

  async toggleStar(client: AppsClient, serverId: string, accountId: string, threadId: string | undefined, id: string, starred: boolean): Promise<void> {
    const key = filesScopeKey(serverId, accountId, threadId);
    const current = state[key] ?? IDLE_STATE;
    const previous = current.items;
    setState(key, { ...current, error: null, items: applyStarred(current.items, id, starred) });
    try {
      const res = await client.request<{ item: FileItem }>("PATCH", `/v1/apps/files/items/${encodeURIComponent(id)}`, {
        serverId,
        accountId,
        isStarred: starred,
      });
      const latest = state[key] ?? IDLE_STATE;
      setState(key, { ...latest, status: "ready", error: null, items: mergeFileItems(latest.items, [res.item]) });
    } catch (error) {
      setState(key, { ...(state[key] ?? IDLE_STATE), error: errorMessage(error), items: previous });
    }
  },

  async setArchived(
    client: AppsClient,
    serverId: string,
    accountId: string,
    threadId: string | undefined,
    id: string,
    archived: boolean,
    archiveRelPath?: string,
  ): Promise<void> {
    const key = filesScopeKey(serverId, accountId, threadId);
    const current = state[key] ?? IDLE_STATE;
    const previous = current.items;
    const next = current.items.map((item) =>
      item.id === id ? { ...item, isArchived: archived, archiveRelPath: archived ? (archiveRelPath ?? item.archiveRelPath) : null } : item,
    );
    setState(key, { ...current, error: null, items: next });
    try {
      const body: Record<string, unknown> = { serverId, accountId, isArchived: archived };
      if (archived) {
        if (archiveRelPath) body.archiveRelPath = archiveRelPath;
      } else {
        body.archiveRelPath = null;
      }
      const res = await client.request<{ item: FileItem }>("PATCH", `/v1/apps/files/items/${encodeURIComponent(id)}`, body);
      const latest = state[key] ?? IDLE_STATE;
      setState(key, { ...latest, status: "ready", error: null, items: mergeFileItems(latest.items, [res.item]) });
    } catch (error) {
      setState(key, { ...(state[key] ?? IDLE_STATE), error: errorMessage(error), items: previous });
    }
  },

  reset(serverId: string, accountId: string, threadId?: string): void {
    const key = filesScopeKey(serverId, accountId, threadId);
    state = { ...state, [key]: IDLE_STATE };
    emit();
  },
};
