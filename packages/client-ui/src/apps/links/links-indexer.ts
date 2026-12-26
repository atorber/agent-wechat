import { isEventKind, isNativeTombstone, type NativeEvent, type NativeMessage, type NativeThread, type NativeWeChatClient } from "@agent-wechat/shared";
import type { AppsClient } from "../client.ts";
import { extractLinksFromMessage, parseMessageTimestamp, type ExtractedLinkRecord } from "./extract-links.ts";

/** Namespace prefix isolating Links backfill cursors from Files (`files:`) cursors. */
export const LINKS_CURSOR_PREFIX = "links:";

const FLUSH_INTERVAL_MS = 500;
const THREAD_PAGE_LIMIT = 200;
const MESSAGE_PAGE_LIMIT = 100;
const MAX_PAGES_PER_THREAD = 20;
const MAX_BACKFILL_CONCURRENCY = 2;

export type RecalledMessageRef = {
  threadId: string;
  messageId: string;
};

export type ThreadCursorRecord = {
  serverId: string;
  accountId: string;
  threadId: string;
  oldestMessageId?: string;
  oldestAt?: number;
  newestAt?: number;
  backfillComplete: boolean;
  updatedAt: number;
};

export type IngestBatchResponse = {
  upsertedFiles: number;
  upsertedLinks: number;
  markedRecalled: number;
};

export type BackfillProgress = {
  running: boolean;
  completedThreads: number;
  totalThreads: number;
  indexedLinks: number;
  error: string | null;
};

export type LinksHistoryClient = Pick<NativeWeChatClient, "threads" | "messages">;
export type LinksLiveClient = Pick<NativeWeChatClient, "message">;

export type LiveEventSource = {
  client: LinksLiveClient;
  onEvent: (listener: (event: NativeEvent, account: string) => void) => () => void;
};

export function linksCursorKey(threadId: string): string {
  return `${LINKS_CURSOR_PREFIX}${threadId}`;
}

export function isLinksCursorKey(cursorThreadId: string): boolean {
  return cursorThreadId.startsWith(LINKS_CURSOR_PREFIX);
}

export function stripLinksCursorPrefix(cursorThreadId: string): string {
  return isLinksCursorKey(cursorThreadId) ? cursorThreadId.slice(LINKS_CURSOR_PREFIX.length) : cursorThreadId;
}

export async function postIngestBatch(
  appsClient: Pick<AppsClient, "request">,
  serverId: string,
  accountId: string,
  links: ExtractedLinkRecord[],
  recalledMessageIds: RecalledMessageRef[],
): Promise<IngestBatchResponse> {
  if (links.length === 0 && recalledMessageIds.length === 0) {
    return { upsertedFiles: 0, upsertedLinks: 0, markedRecalled: 0 };
  }
  return appsClient.request<IngestBatchResponse>("POST", "/v1/apps/indexer/ingest", {
    serverId,
    accountId,
    links,
    recalledMessageIds,
  });
}

export async function listLinksCursors(appsClient: Pick<AppsClient, "request">, serverId: string, accountId: string): Promise<Map<string, ThreadCursorRecord>> {
  const params = new URLSearchParams({ serverId, accountId });
  const res = await appsClient.request<{ cursors: ThreadCursorRecord[] }>("GET", `/v1/apps/indexer/cursors?${params.toString()}`);
  const map = new Map<string, ThreadCursorRecord>();
  for (const cursor of res.cursors) {
    if (isLinksCursorKey(cursor.threadId)) {
      map.set(stripLinksCursorPrefix(cursor.threadId), cursor);
    }
  }
  return map;
}

export async function saveLinksCursor(
  appsClient: Pick<AppsClient, "request">,
  serverId: string,
  accountId: string,
  threadId: string,
  watermark: {
    oldestMessageId?: string;
    oldestAt?: number;
    newestAt?: number;
    backfillComplete: boolean;
  },
): Promise<ThreadCursorRecord> {
  const res = await appsClient.request<{ cursor: ThreadCursorRecord }>("PUT", "/v1/apps/indexer/cursors", {
    serverId,
    accountId,
    threadId: linksCursorKey(threadId),
    ...(watermark.oldestMessageId ? { oldestMessageId: watermark.oldestMessageId } : {}),
    ...(watermark.oldestAt !== undefined ? { oldestAt: watermark.oldestAt } : {}),
    ...(watermark.newestAt !== undefined ? { newestAt: watermark.newestAt } : {}),
    backfillComplete: watermark.backfillComplete,
  });
  return res.cursor;
}

export type LinksLiveIndexerOptions = {
  appsClient: Pick<AppsClient, "request">;
  session: LiveEventSource;
  serverId: string;
  accountId: string;
  threadId?: string;
  resolveSenderName?: (senderId: string) => string | undefined;
  onIngested?: (result: IngestBatchResponse) => void;
  flushIntervalMs?: number;
};

/**
 * Subscribes to live hub message events and batches extracted links / recalls into
 * `POST /v1/apps/indexer/ingest` with a 500ms throttle window.
 */
export class LinksLiveIndexer {
  private readonly opts: LinksLiveIndexerOptions;
  private readonly flushIntervalMs: number;
  private pendingLinks: ExtractedLinkRecord[] = [];
  private pendingRecalled: RecalledMessageRef[] = [];
  private timer: ReturnType<typeof setTimeout> | null = null;
  private unsubscribe: (() => void) | null = null;
  private stopped = false;

  constructor(opts: LinksLiveIndexerOptions) {
    this.opts = opts;
    this.flushIntervalMs = opts.flushIntervalMs ?? FLUSH_INTERVAL_MS;
  }

  start(): void {
    if (this.unsubscribe || this.stopped) return;
    this.unsubscribe = this.opts.session.onEvent((event, account) => {
      if (this.stopped || account !== this.opts.accountId) return;
      if (isEventKind(event, "message.recalled")) {
        if (this.opts.threadId && event.data.threadId !== this.opts.threadId) return;
        if (event.data.messageId) {
          this.enqueueRecalled({
            threadId: event.data.threadId,
            messageId: event.data.messageId,
          });
        }
        return;
      }
      if (isEventKind(event, "message.committed") || isEventKind(event, "message.updated")) {
        if (this.opts.threadId && event.data.threadId !== this.opts.threadId) return;
        const messageId = event.data.messageId;
        void this.opts.session.client
          .message(this.opts.accountId, messageId)
          .then((message) => {
            if (this.stopped) return;
            if (message.recall) {
              this.enqueueRecalled({ threadId: message.threadId, messageId: message.id });
              return;
            }
            const senderName = message.senderId ? this.opts.resolveSenderName?.(message.senderId) : undefined;
            const extracted = extractLinksFromMessage(message, { senderName });
            if (extracted.length > 0) {
              this.enqueueLinks(extracted);
            }
          })
          .catch(() => {
            /* Ignore transient message fetch failures; backfill reconciles later. */
          });
      }
    });
  }

  enqueueLinks(records: ExtractedLinkRecord[]): void {
    if (this.stopped || records.length === 0) return;
    this.pendingLinks.push(...records);
    this.scheduleFlush();
  }

  enqueueRecalled(ref: RecalledMessageRef): void {
    if (this.stopped) return;
    this.pendingRecalled.push(ref);
    this.scheduleFlush();
  }

  private scheduleFlush(): void {
    if (this.timer !== null || this.stopped) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.flushNow();
    }, this.flushIntervalMs);
  }

  async flushNow(): Promise<IngestBatchResponse> {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    const links = this.pendingLinks;
    const recalled = this.pendingRecalled;
    this.pendingLinks = [];
    this.pendingRecalled = [];
    if (links.length === 0 && recalled.length === 0) {
      return { upsertedFiles: 0, upsertedLinks: 0, markedRecalled: 0 };
    }
    try {
      const result = await postIngestBatch(this.opts.appsClient, this.opts.serverId, this.opts.accountId, links, recalled);
      if (result.upsertedLinks > 0 || result.markedRecalled > 0) {
        this.opts.onIngested?.(result);
      }
      return result;
    } catch {
      return { upsertedFiles: 0, upsertedLinks: 0, markedRecalled: 0 };
    }
  }

  stop(): void {
    this.stopped = true;
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    this.unsubscribe?.();
    this.unsubscribe = null;
  }
}

export type BackfillOptions = {
  appsClient: Pick<AppsClient, "request">;
  hubClient: LinksHistoryClient;
  serverId: string;
  accountId: string;
  force?: boolean;
  signal?: AbortSignal;
  resolveSenderName?: (senderId: string) => string | undefined;
  onProgress?: (progress: BackfillProgress) => void;
};

async function scanSingleThread(opts: BackfillOptions, threadId: string, existingCursor: ThreadCursorRecord | undefined): Promise<number> {
  if (!opts.force && existingCursor?.backfillComplete) {
    return 0;
  }

  let cursor: string | undefined;
  let oldestMessageId = existingCursor?.oldestMessageId;
  let oldestAt = existingCursor?.oldestAt;
  let newestAt = existingCursor?.newestAt;
  let indexedCount = 0;
  let reachedEnd = false;
  const seenCursors = new Set<string>();

  for (let pageIndex = 0; pageIndex < MAX_PAGES_PER_THREAD; pageIndex++) {
    if (opts.signal?.aborted) break;
    const page = await opts.hubClient.messages(opts.accountId, threadId, {
      limit: MESSAGE_PAGE_LIMIT,
      ...(cursor ? { cursor } : {}),
    });

    const batchLinks: ExtractedLinkRecord[] = [];
    const batchRecalled: RecalledMessageRef[] = [];

    for (const raw of page.items) {
      if (isNativeTombstone(raw)) continue;
      const message = raw as NativeMessage;
      const at = parseMessageTimestamp(message.createdAt);
      if (at > 0) {
        if (newestAt === undefined || at > newestAt) newestAt = at;
        if (oldestAt === undefined || at < oldestAt) {
          oldestAt = at;
          oldestMessageId = message.id;
        }
      }
      if (message.recall) {
        batchRecalled.push({ threadId: message.threadId, messageId: message.id });
        continue;
      }
      const senderName = message.senderId ? opts.resolveSenderName?.(message.senderId) : undefined;
      batchLinks.push(...extractLinksFromMessage(message, { senderName }));
    }

    if (batchLinks.length > 0 || batchRecalled.length > 0) {
      const res = await postIngestBatch(opts.appsClient, opts.serverId, opts.accountId, batchLinks, batchRecalled);
      indexedCount += res.upsertedLinks;
    }

    if (!page.nextCursor) {
      reachedEnd = true;
      break;
    }
    if (seenCursors.has(page.nextCursor)) {
      reachedEnd = true;
      break;
    }
    seenCursors.add(page.nextCursor);
    cursor = page.nextCursor;
  }

  if (!opts.signal?.aborted) {
    await saveLinksCursor(opts.appsClient, opts.serverId, opts.accountId, threadId, {
      oldestMessageId,
      oldestAt,
      newestAt,
      backfillComplete: reachedEnd,
    });
  }
  return indexedCount;
}

/** Runs history backfill for a single thread using cursor key `links:<threadId>`. */
export async function backfillThreadLinks(opts: BackfillOptions & { threadId: string }): Promise<BackfillProgress> {
  const emit = (progress: BackfillProgress) => opts.onProgress?.(progress);
  emit({ running: true, completedThreads: 0, totalThreads: 1, indexedLinks: 0, error: null });
  try {
    const cursors = await listLinksCursors(opts.appsClient, opts.serverId, opts.accountId);
    const indexedLinks = await scanSingleThread(opts, opts.threadId, cursors.get(opts.threadId));
    const done: BackfillProgress = {
      running: false,
      completedThreads: 1,
      totalThreads: 1,
      indexedLinks,
      error: null,
    };
    emit(done);
    return done;
  } catch (err) {
    const failed: BackfillProgress = {
      running: false,
      completedThreads: 0,
      totalThreads: 1,
      indexedLinks: 0,
      error: err instanceof Error ? err.message : String(err),
    };
    emit(failed);
    return failed;
  }
}

/**
 * Runs low-concurrency (<= 2) history backfill across all direct and group chats
 * for an account, saving per-thread watermarks under `links:<threadId>`.
 */
export async function backfillAccountLinks(opts: BackfillOptions): Promise<BackfillProgress> {
  const emit = (progress: BackfillProgress) => opts.onProgress?.(progress);
  emit({ running: true, completedThreads: 0, totalThreads: 0, indexedLinks: 0, error: null });

  try {
    const cursors = await listLinksCursors(opts.appsClient, opts.serverId, opts.accountId);
    const threads: NativeThread[] = [];
    const seenCursors = new Set<string>();
    let cursor: string | null | undefined;
    do {
      if (opts.signal?.aborted) break;
      const page = await opts.hubClient.threads(opts.accountId, {
        limit: THREAD_PAGE_LIMIT,
        ...(cursor ? { cursor } : {}),
      });
      for (const item of page.items) {
        if (isNativeTombstone(item)) continue;
        const thread = item as NativeThread;
        if (thread.kind === "direct" || thread.kind === "group") {
          threads.push(thread);
        }
      }
      cursor = page.nextCursor;
      if (cursor) {
        if (seenCursors.has(cursor)) break;
        seenCursors.add(cursor);
      }
    } while (cursor);

    const totalThreads = threads.length;
    let completedThreads = 0;
    let indexedLinks = 0;
    let nextIndex = 0;

    emit({ running: true, completedThreads, totalThreads, indexedLinks, error: null });

    const worker = async () => {
      while (!opts.signal?.aborted && nextIndex < totalThreads) {
        const thread = threads[nextIndex++];
        try {
          const added = await scanSingleThread(opts, thread.id, cursors.get(thread.id));
          indexedLinks += added;
        } finally {
          completedThreads += 1;
          emit({ running: true, completedThreads, totalThreads, indexedLinks, error: null });
        }
      }
    };

    const concurrency = Math.min(MAX_BACKFILL_CONCURRENCY, totalThreads);
    if (concurrency > 0) {
      await Promise.all(Array.from({ length: concurrency }, () => worker()));
    }

    const done: BackfillProgress = {
      running: false,
      completedThreads,
      totalThreads,
      indexedLinks,
      error: null,
    };
    emit(done);
    return done;
  } catch (err) {
    const failed: BackfillProgress = {
      running: false,
      completedThreads: 0,
      totalThreads: 0,
      indexedLinks: 0,
      error: err instanceof Error ? err.message : String(err),
    };
    emit(failed);
    return failed;
  }
}
