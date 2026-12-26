import {
  isEventKind,
  isNativeTombstone,
  type NativeContact,
  type NativeEvent,
  type NativePage,
  type NativeThread,
  type ThreadUpdatedEvent,
} from "@agent-wechat/shared";
import { linkAbortSignals, pause } from "./session-reveal.ts";

/**
 * Read every page of a cursor-paginated inventory until exhausted or stopped.
 * When `shouldStop` returns true, pagination exits early without reading further pages
 * while preserving page 1's `asOfEventCursor` once page 1 has resolved.
 */
export async function inventory<T>(read: (cursor?: string) => Promise<NativePage<T>>, shouldStop?: () => boolean): Promise<{ items: T[]; cursor: string }> {
  const items = new Map<string, T>();
  let next: string | undefined;
  let boundary = "0";
  const seen = new Set<string>();
  for (let pageNumber = 0; pageNumber < 500; pageNumber++) {
    if (shouldStop?.()) return { items: [], cursor: boundary };
    const page = await read(next);
    if (!next) boundary = page.asOfEventCursor ?? "0";
    if (shouldStop?.()) return { items: [], cursor: boundary };
    for (const item of page.items) {
      if (isNativeTombstone(item)) items.delete(item.id);
      else items.set((item as { id: string }).id, item);
    }
    if (!page.nextCursor) return { items: [...items.values()], cursor: boundary };
    if (seen.has(page.nextCursor)) throw new Error("Repeated inventory cursor");
    seen.add(page.nextCursor);
    next = page.nextCursor;
  }
  throw new Error("Inventory exceeds the supported view size");
}

/**
 * A `thread.updated` emitted purely for a manual unread mark (here or from another device).
 * It changes only `SessionTable.status` on one thread — never list order, pinning, or contacts.
 */
export function isUnreadMarkUpdate(event: NativeEvent): event is NativeEvent & { kind: "thread.updated"; data: ThreadUpdatedEvent } {
  return (
    isEventKind(event, "thread.updated") &&
    typeof event.data.threadId === "string" &&
    event.data.markedUnread === true &&
    event.data.pinned === undefined &&
    event.data.refetchRequired !== true
  );
}

type LaneWaiter = {
  targetPass: number;
  resolve: () => void;
  reject: (error: unknown) => void;
};

function addWaiter(waiters: LaneWaiter[], targetPass: number): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    waiters.push({ targetPass, resolve, reject });
  });
}

function resolveWaitersUpTo(waiters: LaneWaiter[], completedPass: number): void {
  const remaining: LaneWaiter[] = [];
  for (const waiter of waiters) {
    if (waiter.targetPass <= completedPass) waiter.resolve();
    else remaining.push(waiter);
  }
  waiters.splice(0, waiters.length, ...remaining);
}

function resolveAllWaiters(waiters: LaneWaiter[]): void {
  const pending = waiters.splice(0, waiters.length);
  for (const waiter of pending) waiter.resolve();
}

function rejectAllWaiters(waiters: LaneWaiter[], error: unknown): void {
  const pending = waiters.splice(0, waiters.length);
  for (const waiter of pending) waiter.reject(error);
}

function clampWaiters(waiters: LaneWaiter[], maxTargetPass: number): void {
  for (const waiter of waiters) {
    waiter.targetPass = Math.min(waiter.targetPass, maxTargetPass);
  }
}

type ThreadsWork = {
  account: string;
  generation: number;
  running: boolean;
  again: boolean;
  selectedGroup: boolean;
  groups: Set<string>;
  completedPass: number;
  waiters: LaneWaiter[];
};

export type CatalogMode = "background" | "debounced" | "explicit";

type CatalogWork = {
  account: string;
  generation: number;
  running: boolean;
  again: boolean;
  waitBeforeNext: boolean;
  immediateActive: boolean;
  nextImmediate: boolean;
  completedPass: number;
  debounceAbort?: AbortController;
  waiters: LaneWaiter[];
};

export type PointReadToken = {
  key: string;
  seq: number;
  request: number;
};

export type SessionRefreshDeps = {
  isCurrent: (account: string, generation: number) => boolean;
  streamSignal: () => AbortSignal;
  selectedThread: () => string | null;
  fetchThreads: (account: string, cursor?: string) => Promise<NativePage<NativeThread>>;
  publishThreads: (threads: NativeThread[]) => void;
  refreshSelectedGroup: (account: string, threadId: string, generation: number) => Promise<void>;
  fetchContacts: (account: string, cursor: string | undefined, signal: AbortSignal) => Promise<NativePage<NativeContact>>;
  fetchCapabilities: (account: string) => Promise<Record<string, unknown>>;
  fetchAccountsIfStale: () => Promise<{ items: Record<string, unknown>[] }>;
  captureCatalogPrivacy: (account: string) => (contacts: NativeContact[]) => void;
  applyCatalog: (
    account: string,
    generation: number,
    contacts: NativeContact[],
    capabilities: Record<string, unknown>,
    accounts: Record<string, unknown>[],
    applyPrivacy: (contacts: NativeContact[]) => void,
  ) => void;
};

/**
 * Coordinates single-thread point reads, full thread-list inventories, and contact catalog loads.
 *
 * Thread inventories and contact catalog loads run on independent coalesced lanes so a multi-page
 * contact catalog reload never delays single-thread read/unread updates or thread-list refreshes.
 * Callers awaiting either lane settle once one pass covering their request completes, while later
 * events coalesce into a follow-up pass without aborting or starving an active pass.
 */
export class SessionRefreshCoordinator {
  private readonly deps: SessionRefreshDeps;
  private threadStateSeq = 0;
  private publishedInventorySeq = 0;
  private threadsRequest = 0;
  private detailsRequest = 0;
  private threadRequests = new Map<string, number>();
  private threadsWork?: ThreadsWork;
  private catalogWork?: CatalogWork;
  private catalogAbort?: AbortController;

  constructor(deps: SessionRefreshDeps) {
    this.deps = deps;
  }

  /** Fence all in-flight thread inventories, point reads, and catalog loads (account switch/reset/close). */
  reset(): void {
    this.threadsRequest++;
    this.threadStateSeq++;
    this.publishedInventorySeq = this.threadStateSeq;
    this.detailsRequest++;
    this.catalogAbort?.abort();
    this.catalogWork?.debounceAbort?.abort();
  }

  /** Start a single-thread point read, returning a fence token checked before publishing. */
  beginPointRead(account: string, threadId: string): PointReadToken {
    const key = JSON.stringify([account, threadId]);
    const seq = ++this.threadStateSeq;
    const request = (this.threadRequests.get(key) ?? 0) + 1;
    this.threadRequests.set(key, request);
    return { key, seq, request };
  }

  /**
   * Whether a point read may still publish into `threads`.
   * Only a full thread inventory that started AFTER this point read and actually published supersedes it;
   * merely scheduling a refresh, reloading contacts, or restarting an older inventory does not drop it.
   */
  canPublishPointRead(token: PointReadToken): boolean {
    return token.seq >= this.publishedInventorySeq && this.threadRequests.get(token.key) === token.request;
  }

  /** Load the authoritative thread list; restarts from page 1 if a point read raced with pagination. */
  async refreshThreads(account: string, generation: number): Promise<{ cursor: string; request: number }> {
    while (true) {
      const request = ++this.threadsRequest;
      const inventorySeq = ++this.threadStateSeq;
      const revisions = new Map(this.threadRequests);
      const threads = await inventory(
        (cursor) => this.deps.fetchThreads(account, cursor),
        () => !this.deps.isCurrent(account, generation) || request !== this.threadsRequest,
      );
      if (!this.deps.isCurrent(account, generation) || request !== this.threadsRequest) {
        return { cursor: threads.cursor, request };
      }
      // A point read begun during this inventory may carry a newer setting.
      // Restart at page one instead of splicing it into an older page order.
      if (
        threads.items.some((thread) => revisions.get(JSON.stringify([account, thread.id])) !== this.threadRequests.get(JSON.stringify([account, thread.id])))
      ) {
        continue;
      }
      this.publishedInventorySeq = inventorySeq;
      this.deps.publishThreads(threads.items);
      return { cursor: threads.cursor, request };
    }
  }

  /** Coalesce thread-list (and optional selected-group) refreshes without waiting on contact catalog pages. */
  scheduleThreads(account: string, generation: number, refreshSelectedGroup: boolean, group?: string): Promise<void> {
    const previous = this.threadsWork;
    if (previous?.account === account && previous.generation === generation) {
      if (previous.running) {
        previous.again = true;
      } else {
        // Still waiting in debounce: invalidate older external inventories before the timer fires.
        this.threadsRequest++;
      }
      previous.selectedGroup ||= refreshSelectedGroup;
      if (group) previous.groups.add(group);
      const targetPass = previous.running ? previous.completedPass + 2 : previous.completedPass + 1;
      return addWaiter(previous.waiters, targetPass);
    }
    // Invalidate older external thread inventories immediately, before the debounce pause.
    this.threadsRequest++;
    const work: ThreadsWork = {
      account,
      generation,
      running: false,
      again: false,
      selectedGroup: refreshSelectedGroup,
      groups: new Set(group ? [group] : []),
      completedPass: 0,
      waiters: [],
    };
    this.threadsWork = work;
    const result = addWaiter(work.waiters, 1);
    void (async () => {
      try {
        await pause(50, this.deps.streamSignal());
        do {
          if (!this.deps.isCurrent(account, generation)) return;
          work.again = false;
          work.running = true;
          const withSelectedGroup = work.selectedGroup;
          work.selectedGroup = false;
          const groups = [...work.groups];
          work.groups.clear();
          const completed = await this.refreshThreads(account, generation);
          if (!this.deps.isCurrent(account, generation)) return;
          if (completed.request !== this.threadsRequest) {
            // An external refresh() superseded this pass before it published; retry for the same pass.
            work.again = true;
            work.selectedGroup ||= withSelectedGroup;
            for (const item of groups) work.groups.add(item);
            clampWaiters(work.waiters, work.completedPass + 1);
            work.running = false;
            continue;
          }
          const selected = this.deps.selectedThread();
          if (selected?.endsWith("@chatroom") && (withSelectedGroup || groups.includes(selected))) {
            await this.deps.refreshSelectedGroup(account, selected, generation).catch(() => {});
          }
          if (!this.deps.isCurrent(account, generation)) return;
          work.completedPass++;
          work.running = false;
          resolveWaitersUpTo(work.waiters, work.completedPass);
        } while (work.again || work.selectedGroup || work.groups.size);
      } catch (error) {
        rejectAllWaiters(work.waiters, error);
      } finally {
        if (this.threadsWork === work) this.threadsWork = undefined;
        resolveAllWaiters(work.waiters);
      }
    })();
    return result;
  }

  /**
   * Coalesce contact catalog reloads so at most one multi-page contact inventory runs at a time.
   * Each caller's promise settles as soon as one pass covering its request completes, while events
   * arriving during that pass coalesce into one background follow-up pass without aborting it.
   */
  scheduleCatalog(account: string, generation: number, mode: CatalogMode): Promise<void> {
    const previous = this.catalogWork;
    if (previous?.account === account && previous.generation === generation) {
      const passInProgress = previous.running && !this.catalogAbort?.signal.aborted;
      if (passInProgress) {
        if (mode === "explicit" && !previous.immediateActive) {
          // Explicit refresh() or recover() over a stale background/debounced pass:
          // abort the stale pass once and start a fresh pass right away.
          this.detailsRequest++;
          this.catalogAbort?.abort();
          previous.again = true;
          previous.waitBeforeNext = false;
          previous.nextImmediate = true;
          const nextPass = previous.completedPass + 1;
          clampWaiters(previous.waiters, nextPass);
          return addWaiter(previous.waiters, nextPass);
        }
        previous.again = true;
        if (mode === "explicit") {
          previous.waitBeforeNext = false;
          previous.nextImmediate = true;
        } else if (!previous.nextImmediate) {
          previous.waitBeforeNext = true;
        }
        return addWaiter(previous.waiters, previous.completedPass + 2);
      }
      if (mode === "explicit") {
        previous.waitBeforeNext = false;
        previous.nextImmediate = true;
        previous.debounceAbort?.abort();
      }
      return addWaiter(previous.waiters, previous.completedPass + 1);
    }

    const work: CatalogWork = {
      account,
      generation,
      running: false,
      again: false,
      waitBeforeNext: mode === "debounced",
      immediateActive: false,
      nextImmediate: mode === "explicit",
      completedPass: 0,
      waiters: [],
    };
    this.catalogWork = work;
    const result = addWaiter(work.waiters, 1);
    void (async () => {
      try {
        if (work.waitBeforeNext) {
          await this.pauseCatalogDebounce(work);
        }
        do {
          if (!this.deps.isCurrent(account, generation)) return;
          work.again = false;
          work.waitBeforeNext = false;
          work.immediateActive = work.nextImmediate;
          work.nextImmediate = false;
          work.running = true;
          const completed = await this.runCatalogOnce(account, generation);
          work.running = false;
          work.immediateActive = false;
          if (!this.deps.isCurrent(account, generation)) return;
          if (completed) {
            work.completedPass++;
            resolveWaitersUpTo(work.waiters, work.completedPass);
          }
          if (work.again && work.waitBeforeNext) {
            await this.pauseCatalogDebounce(work);
          }
        } while (work.again);
      } catch (error) {
        rejectAllWaiters(work.waiters, error);
      } finally {
        work.debounceAbort = undefined;
        if (this.catalogWork === work) this.catalogWork = undefined;
        resolveAllWaiters(work.waiters);
      }
    })();
    return result;
  }

  private async pauseCatalogDebounce(work: CatalogWork): Promise<void> {
    const controller = new AbortController();
    work.debounceAbort = controller;
    const linked = linkAbortSignals(this.deps.streamSignal(), controller.signal);
    try {
      await pause(50, linked.signal);
    } finally {
      linked.cleanup();
      if (work.debounceAbort === controller) work.debounceAbort = undefined;
    }
  }

  private async runCatalogOnce(account: string, generation: number): Promise<boolean> {
    const request = ++this.detailsRequest;
    const controller = new AbortController();
    this.catalogAbort = controller;
    const { signal } = controller;
    const applyPrivacy = this.deps.captureCatalogPrivacy(account);
    const aborted = new Promise<never>((_resolve, reject) => {
      const rejectAbort = () => reject(new DOMException("Aborted", "AbortError"));
      if (signal.aborted) rejectAbort();
      else signal.addEventListener("abort", rejectAbort, { once: true });
    });
    aborted.catch(() => {});
    try {
      const load = Promise.all([
        inventory(
          (cursor) => this.deps.fetchContacts(account, cursor, signal),
          () => signal.aborted || !this.deps.isCurrent(account, generation) || request !== this.detailsRequest,
        ),
        this.deps.fetchCapabilities(account),
        this.deps.fetchAccountsIfStale(),
      ]);
      load.catch(() => {});
      const [contacts, capabilities, accounts] = await Promise.race([load, aborted]);
      if (signal.aborted || !this.deps.isCurrent(account, generation) || request !== this.detailsRequest) return false;
      this.deps.applyCatalog(account, generation, contacts.items, capabilities, accounts.items, applyPrivacy);
      return true;
    } catch (error) {
      if (signal.aborted || !this.deps.isCurrent(account, generation)) return false;
      controller.abort();
      throw error;
    } finally {
      if (this.catalogAbort === controller) this.catalogAbort = undefined;
    }
  }
}
