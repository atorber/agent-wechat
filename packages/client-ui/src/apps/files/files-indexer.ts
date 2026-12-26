//! Files indexing client helpers: conversion of native file messages into
//! ingest records, throttled live batching, and per-thread history backfill.
//!
//! This module is self-contained on purpose: it never edits `core/indexer` and
//! shares no file with the Links track, so the two tracks stay decoupled.

import { isFileMessage, isNativeTombstone, NATIVE_MESSAGE_CHANGE, type NativeMessage, type NativeWeChatClient } from "@agent-wechat/shared";
import type { AppsClient } from "../client.ts";

export type FileCategory = "pdf" | "document" | "spreadsheet" | "presentation" | "archive" | "other";

export const FILE_CATEGORIES: readonly FileCategory[] = ["pdf", "document", "spreadsheet", "presentation", "archive", "other"];

/** Mirror of the `IngestFileRecord` accepted by `POST /v1/apps/indexer/ingest`. */
export type IngestFileRecord = {
  threadId: string;
  messageId: string;
  serverMsgId?: string;
  fileName: string;
  fileSize?: number;
  senderId?: string;
  senderName?: string;
  direction: string;
  messageAt: number;
  isRecalled?: boolean;
};

/** Mirror of the `RecalledMessageRef` accepted by `/v1/apps/indexer/ingest`. */
export type RecalledMessageRef = {
  threadId: string;
  messageId: string;
};

/** Progress reported while a thread's history is scanned. */
export type BackfillProgress = {
  threadId: string;
  scanned: number;
  complete: boolean;
};

const FALLBACK_FILE_NAME = "file";

/** Lowercased extension of a file name without its dot, or empty when none. */
export function fileExt(fileName: string): string {
  const dot = fileName.lastIndexOf(".");
  if (dot <= 0 || dot === fileName.length - 1) return "";
  return fileName.slice(dot + 1).toLowerCase();
}

/** The Files category an extension belongs to. */
export function categoryForExt(ext: string): FileCategory {
  switch (ext) {
    case "doc":
    case "docx":
    case "txt":
    case "md":
    case "rtf":
    case "odt":
      return "document";
    case "xls":
    case "xlsx":
    case "csv":
    case "ods":
    case "numbers":
      return "spreadsheet";
    case "ppt":
    case "pptx":
    case "key":
    case "odp":
      return "presentation";
    case "pdf":
      return "pdf";
    case "zip":
    case "rar":
    case "7z":
    case "tar":
    case "gz":
    case "bz2":
    case "xz":
      return "archive";
    default:
      return "other";
  }
}

/** The Files category of a whole file name. */
export function categoryForName(fileName: string): FileCategory {
  return categoryForExt(fileExt(fileName));
}

/** The per-thread backfill cursor key, namespaced so Track C `links:` never collides. */
export function cursorThreadId(threadId: string): string {
  return `files:${threadId}`;
}

function messageAt(message: NativeMessage): number {
  if (!message.createdAt) return 0;
  const time = Date.parse(message.createdAt);
  return Number.isNaN(time) ? 0 : time;
}

/**
 * The file name a message carries directly, when it has one.
 *
 * A completed file message (49/6 or 49/130) in the official profile replaces
 * the upload notice's row with the file XML and projects no `summary` or
 * `body`; its name and size live on the media asset. The upload-notice summary
 * and `[File]`-style bodies here are compatibility fallbacks for views that
 * still include them.
 */
function fileNameOf(message: NativeMessage): string | null {
  const summaryName = message.summary?.kind === "file_upload" ? message.summary.filename?.trim() : undefined;
  if (summaryName) return summaryName;
  const body = message.body?.trim();
  if (!body) return null;
  for (const prefix of ["[File uploading]", "[Attachment]", "[File]"]) {
    if (body.startsWith(prefix)) {
      const rest = body.slice(prefix.length).trim();
      if (rest) return rest;
    }
  }
  return null;
}

/** Convert a native file message into an ingest record, or null when it is not a file. */
export function fileRecordFromMessage(message: NativeMessage, senderName?: string): IngestFileRecord | null {
  if (message.recall || !isFileMessage(message)) return null;
  const fileName = fileNameOf(message);
  if (!fileName) return null;
  const record: IngestFileRecord = {
    threadId: message.threadId,
    messageId: message.id,
    fileName,
    direction: message.direction === "outgoing" ? "outgoing" : "incoming",
    messageAt: messageAt(message),
  };
  if (message.serverId) record.serverMsgId = message.serverId;
  if (message.senderId) record.senderId = message.senderId;
  if (senderName) record.senderName = senderName;
  const size = message.summary?.kind === "file_upload" ? message.summary.size : undefined;
  if (size != null) record.fileSize = size;
  return record;
}

/** Convert a non-recalled file message missing a name by reading its media asset. */
export async function fileRecordFromMedia(
  client: { mediaAssets?: NativeWeChatClient["mediaAssets"] },
  accountId: string,
  message: NativeMessage,
  senderName?: string,
): Promise<IngestFileRecord | null> {
  const direct = fileRecordFromMessage(message, senderName);
  if (direct) return direct;
  if (message.recall || !isFileMessage(message) || !client.mediaAssets) return null;
  try {
    const assets = await client.mediaAssets(accountId, message.id);
    const asset = assets.items.find((item) => item.kind === "file");
    const record: IngestFileRecord = {
      threadId: message.threadId,
      messageId: message.id,
      fileName: asset?.filename || FALLBACK_FILE_NAME,
      direction: message.direction === "outgoing" ? "outgoing" : "incoming",
      messageAt: messageAt(message),
    };
    if (message.serverId) record.serverMsgId = message.serverId;
    if (message.senderId) record.senderId = message.senderId;
    if (senderName) record.senderName = senderName;
    if (asset?.advertisedByteLength != null) record.fileSize = asset.advertisedByteLength;
    return record;
  } catch {
    return null;
  }
}

/** Convert a recalled native message into a recall reference, or null. */
export function recalledRefFromMessage(message: NativeMessage): RecalledMessageRef | null {
  if (!message.recall) return null;
  return { threadId: message.threadId, messageId: message.id };
}

/** The `message.updated` change kinds the Files indexer acts on. */
export type FileChangeKind = "file" | "recalled" | null;

/** Map a `message.updated` change to the Files action it implies. */
export function fileChangeKind(change?: string): FileChangeKind {
  if (change === NATIVE_MESSAGE_CHANGE.FILE_UPLOAD_COMPLETED) return "file";
  if (change === NATIVE_MESSAGE_CHANGE.FILE_UPLOAD_REMOVED) return "recalled";
  return null;
}

/** Shape of the batch body sent to `POST /v1/apps/indexer/ingest`. */
export type IngestBatchBody = {
  serverId: string;
  accountId: string;
  files: IngestFileRecord[];
  recalledMessageIds: RecalledMessageRef[];
};

/** Build an idempotent ingest batch payload for the Files app. */
export function buildIngestBody(serverId: string, accountId: string, files: IngestFileRecord[], recalled: RecalledMessageRef[] = []): IngestBatchBody {
  return { serverId, accountId, files, recalledMessageIds: recalled };
}

const INGEST_PATH = "/v1/apps/indexer/ingest";
const CURSORS_PATH = "/v1/apps/indexer/cursors";

type ThreadCursor = {
  serverId: string;
  accountId: string;
  threadId: string;
  oldestMessageId?: string;
  oldestAt?: number;
  newestAt?: number;
  backfillComplete?: boolean;
};

type ListCursorsResponse = { cursors: ThreadCursor[] };

/** The subset of the native client the backfill scanner needs. */
export type NativeMessageReader = Pick<NativeWeChatClient, "messages"> & { mediaAssets?: NativeWeChatClient["mediaAssets"] };

/** Options for the throttled live ingest and backfill controller. */
export type FilesIndexerOptions = {
  client: AppsClient;
  serverId: string;
  accountId: string;
  /** Message reader used for history backfill; live ingest works without it. */
  native?: NativeMessageReader;
  /** Batch flush delay in milliseconds. Defaults to 500. */
  throttleMs?: number;
  /** Called after a batch posts successfully, so callers can refresh their views. */
  onFlush?: () => void;
};

/** Throttled live ingest plus per-thread history backfill for the Files app. */
export class FilesIndexer {
  private readonly client: AppsClient;
  private readonly serverId: string;
  private readonly accountId: string;
  private readonly native?: NativeMessageReader;
  private readonly throttleMs: number;
  private readonly onFlush?: () => void;
  private files: IngestFileRecord[] = [];
  private recalled: RecalledMessageRef[] = [];
  private timer: ReturnType<typeof setTimeout> | null = null;
  private inflight: Promise<void> | null = null;
  private paused = false;

  constructor({ client, serverId, accountId, native, throttleMs = 500, onFlush }: FilesIndexerOptions) {
    this.client = client;
    this.serverId = serverId;
    this.accountId = accountId;
    this.native = native;
    this.throttleMs = throttleMs;
    this.onFlush = onFlush;
  }

  /** Stage a native message as a file or a recall, then schedule a batch flush. */
  enqueueMessage(message: NativeMessage, senderName?: string): void {
    const recall = recalledRefFromMessage(message);
    if (recall) {
      this.recalled.push(recall);
      this.schedule();
      return;
    }
    const record = fileRecordFromMessage(message, senderName);
    if (record) {
      this.files.push(record);
      this.schedule();
      return;
    }
    // A completed file message has no direct name or size; resolve them from
    // its media asset just as history backfill does.
    if (isFileMessage(message) && this.native?.mediaAssets) {
      const native = this.native;
      void fileRecordFromMedia(native, this.accountId, message, senderName)
        .then((resolved) => {
          if (resolved) {
            this.files.push(resolved);
            this.schedule();
          }
        })
        .catch(() => {});
    }
  }

  /** Stage a file record directly. */
  enqueueFile(record: IngestFileRecord): void {
    this.files.push(record);
    this.schedule();
  }

  /** Stage a recall reference directly. */
  enqueueRecalled(threadId: string, messageId: string): void {
    this.recalled.push({ threadId, messageId });
    this.schedule();
  }

  private schedule(): void {
    if (this.timer) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.flush();
    }, this.throttleMs);
  }

  /** Post the pending batch immediately. */
  flush(): Promise<void> {
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    if (this.inflight) return this.inflight;
    const files = this.files;
    const recalled = this.recalled;
    this.files = [];
    this.recalled = [];
    if (files.length === 0 && recalled.length === 0) return Promise.resolve();
    this.inflight = this.client
      .request("POST", INGEST_PATH, buildIngestBody(this.serverId, this.accountId, files, recalled))
      .then(() => {
        this.onFlush?.();
      })
      .catch(() => {
        // Re-queue a failed batch once so a transient outage is not lost.
        this.files.push(...files);
        this.recalled.push(...recalled);
      })
      .finally(() => {
        this.inflight = null;
      });
    return this.inflight;
  }

  /** Pause background scans until `resume` is called. */
  pause(): void {
    this.paused = true;
  }

  /** Resume a paused background scan. */
  resume(): void {
    this.paused = false;
  }

  private async cursorFor(threadId: string): Promise<ThreadCursor | null> {
    const encoded = new URLSearchParams({ serverId: this.serverId, accountId: this.accountId });
    const response = await this.client.request<ListCursorsResponse>("GET", `${CURSORS_PATH}?${encoded.toString()}`);
    const wanted = cursorThreadId(threadId);
    return response.cursors.find((cursor) => cursor.threadId === wanted) ?? null;
  }

  private async saveCursor(
    threadId: string,
    oldestMessageId: string | null,
    oldestAt: number | null,
    newestAt: number | null,
    backfillComplete: boolean,
  ): Promise<void> {
    await this.client.request("PUT", CURSORS_PATH, {
      serverId: this.serverId,
      accountId: this.accountId,
      threadId: cursorThreadId(threadId),
      ...(oldestMessageId != null ? { oldestMessageId } : {}),
      ...(oldestAt != null ? { oldestAt } : {}),
      ...(newestAt != null ? { newestAt } : {}),
      backfillComplete,
    });
  }

  /** Scan one thread's full history, ingesting files, updating its cursor. */
  async backfillThread(threadId: string, onProgress?: (progress: BackfillProgress) => void): Promise<boolean> {
    const native = this.native;
    if (!native) return true;
    const saved = await this.cursorFor(threadId);
    if (saved?.backfillComplete) return true;

    let oldestMessageId: string | null = saved?.oldestMessageId ?? null;
    let oldestAt = saved?.oldestAt ?? null;
    let newestAt = saved?.newestAt ?? null;
    const stopAt = saved?.oldestAt ?? null;
    let next: string | undefined;
    let scanned = 0;
    let complete = false;

    do {
      if (this.paused) {
        // Stop scanning; resuming re-invokes `backfillThread` and continues
        // from the watermark saved below.
        await this.saveCursor(threadId, oldestMessageId, oldestAt, newestAt, false);
        onProgress?.({ threadId, scanned, complete: false });
        return false;
      }
      const page = await native.messages(this.accountId, threadId, { limit: 200, ...(next ? { cursor: next } : {}) });
      const records: IngestFileRecord[] = [];
      for (const item of page.items) {
        if (isNativeTombstone(item)) continue;
        const message = item as NativeMessage;
        const at = messageAt(message);
        if (at > 0 && stopAt != null && at < stopAt) {
          complete = true;
          break;
        }
        if (at > 0) {
          if (newestAt == null || at > newestAt) newestAt = at;
          if (oldestAt == null || at < oldestAt) {
            oldestAt = at;
            oldestMessageId = message.id;
          }
        }
        const record = await fileRecordFromMedia(native, this.accountId, message);
        if (record) records.push(record);
        scanned += 1;
        onProgress?.({ threadId, scanned, complete: false });
      }
      if (records.length > 0) {
        await this.client.request("POST", INGEST_PATH, buildIngestBody(this.serverId, this.accountId, records));
      }
      if (complete) break;
      next = page.nextCursor ?? undefined;
      if (!next) complete = true;
    } while (!complete);

    await this.saveCursor(threadId, oldestMessageId, oldestAt, newestAt, complete);
    onProgress?.({ threadId, scanned, complete: true });
    return complete;
  }

  /** Backfill every chat of the account at low (<= 2) concurrency. */
  async backfillAccount(threadIds: string[], onProgress?: (progress: BackfillProgress) => void): Promise<void> {
    if (!this.native || threadIds.length === 0) return;
    let cursor = 0;
    const workers = Array.from({ length: Math.min(2, threadIds.length) }, () => async () => {
      for (;;) {
        if (this.paused) return;
        const index = cursor;
        cursor += 1;
        if (index >= threadIds.length) return;
        await this.backfillThread(threadIds[index], onProgress);
      }
    });
    await Promise.all(workers.map((worker) => worker()));
  }

  /** Stop pending timers; outstanding posts still settle on their own. */
  dispose(): void {
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
  }
}
