import type { AppsClient } from "../client.ts";
import type { AppScope } from "../types.ts";

export type WorkCircleKind = "direct" | "group";

export type WorkCircleItem = {
  serverId: string;
  accountId: string;
  threadId: string;
  kind: WorkCircleKind;
  displayName: string;
  company: string;
  stage: string;
  pinnedNote: string;
  nextFollowupAt?: number;
  followupRemindedAt?: number;
  createdAt: number;
  updatedAt: number;
};

export type PersonaProfile = {
  serverId: string;
  accountId: string;
  threadId: string;
  kind: WorkCircleKind;
  relationship: string;
  attitudeAndStyle: string;
  myRole: string;
  aiGuidance: string;
  updatedAt: number;
};

export type ResolvedMemberPersona = {
  memberId: string;
  displayName: string;
  roleTag: string;
  personaNote: string;
  inheritedRelationship?: string;
  inheritedAttitudeAndStyle?: string;
  updatedAt: number;
};

export type SuggestedMember = {
  memberId?: string;
  displayName: string;
  roleTag: string;
  personaNote: string;
};

export type SoulDraft = {
  relationship: string;
  attitudeAndStyle: string;
  myRole: string;
  aiGuidance: string;
  suggestedMembers: SuggestedMember[];
};

export type Soul = {
  profile: PersonaProfile | null;
  groupMembers: ResolvedMemberPersona[];
};

export type OverviewTodo = {
  id: string;
  text: string;
  completed: boolean;
  priority: string;
  createdAt: number;
  updatedAt: number;
  dueAt?: number;
  sourceMessageId?: string;
};

export type OverviewFile = {
  id: string;
  messageId: string;
  fileName: string;
  fileExt: string;
  category: string;
  messageAt: number;
  isStarred: boolean;
  fileSize?: number;
  senderName?: string;
};

export type OverviewLink = {
  id: string;
  messageId: string;
  url: string;
  domain: string;
  sourceKind: string;
  title: string;
  messageAt: number;
  isRead: boolean;
  senderName?: string;
};

export type OverviewNote = {
  id: string;
  title: string;
  contentMd: string;
  pinned: boolean;
  updatedAt: number;
  sourceMessageId?: string;
};

export type Overview = {
  workCircle: WorkCircleItem | null;
  soul: Soul;
  groupMembers: ResolvedMemberPersona[];
  todos: OverviewTodo[];
  files: OverviewFile[];
  links: OverviewLink[];
  notes: OverviewNote[];
};

export type WorkCircleInput = {
  kind: WorkCircleKind;
  displayName: string;
  company: string;
  stage: string;
  pinnedNote: string;
  nextFollowupAt?: number;
};

export type SoulInput = {
  kind: WorkCircleKind;
  relationship: string;
  attitudeAndStyle: string;
  myRole: string;
  aiGuidance: string;
};

export type ThreadContextState = {
  status: "idle" | "loading" | "ready" | "error";
  error: string | null;
  workCircle: WorkCircleItem | null;
  soul: Soul;
  overview: Overview | null;
};

export type AccountContextState = {
  status: "idle" | "loading" | "ready" | "error";
  error: string | null;
  items: WorkCircleItem[];
};

export type ContextSnapshot = {
  threads: Record<string, ThreadContextState>;
  accounts: Record<string, AccountContextState>;
};

const EMPTY_SOUL: Soul = { profile: null, groupMembers: [] };
const IDLE_THREAD: ThreadContextState = {
  status: "idle",
  error: null,
  workCircle: null,
  soul: EMPTY_SOUL,
  overview: null,
};
const IDLE_ACCOUNT: AccountContextState = {
  status: "idle",
  error: null,
  items: [],
};

export function threadKey(serverId: string, accountId: string, threadId: string): string {
  return `${serverId}:${accountId}:${threadId}`;
}

export function accountKey(serverId: string, accountId: string): string {
  return `${serverId}:${accountId}`;
}

export function scopeQuery(scope: AppScope): string {
  return new URLSearchParams({
    serverId: scope.serverId,
    accountId: scope.accountId,
    threadId: scope.threadId,
  }).toString();
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

let snapshot: ContextSnapshot = { threads: {}, accounts: {} };
const listeners = new Set<() => void>();
const inFlight = new Set<string>();

function emit(): void {
  for (const listener of listeners) listener();
}

function patchThread(key: string, patch: Partial<ThreadContextState>): void {
  snapshot = {
    ...snapshot,
    threads: {
      ...snapshot.threads,
      [key]: { ...(snapshot.threads[key] ?? IDLE_THREAD), ...patch },
    },
  };
  emit();
}

function patchAccount(key: string, patch: Partial<AccountContextState>): void {
  snapshot = {
    ...snapshot,
    accounts: {
      ...snapshot.accounts,
      [key]: { ...(snapshot.accounts[key] ?? IDLE_ACCOUNT), ...patch },
    },
  };
  emit();
}

async function once(key: string, work: () => Promise<void>): Promise<void> {
  if (inFlight.has(key)) return;
  inFlight.add(key);
  try {
    await work();
  } finally {
    inFlight.delete(key);
  }
}

/** In-memory cache backed by `/v1/apps/context`. Never persists locally. */
export const contextStore = {
  subscribe(listener: () => void): () => void {
    listeners.add(listener);
    return () => listeners.delete(listener);
  },

  snapshot(): ContextSnapshot {
    return snapshot;
  },

  forThread(map: ContextSnapshot, scope: AppScope): ThreadContextState {
    return map.threads[threadKey(scope.serverId, scope.accountId, scope.threadId)] ?? IDLE_THREAD;
  },

  forAccount(map: ContextSnapshot, serverId: string, accountId: string): AccountContextState {
    return map.accounts[accountKey(serverId, accountId)] ?? IDLE_ACCOUNT;
  },

  /** Loads the Work Circle list of one account. */
  async loadWorkCircle(client: AppsClient, serverId: string, accountId: string, force = false): Promise<WorkCircleItem[]> {
    const key = accountKey(serverId, accountId);
    const current = snapshot.accounts[key];
    if (!force && current?.status === "ready") return current.items;
    const items = await client.request<{ items: WorkCircleItem[] }>(
      "GET",
      `/v1/apps/context/work-circle?${new URLSearchParams({ serverId, accountId }).toString()}`,
    );
    patchAccount(key, { status: "ready", error: null, items: items.items });
    return items.items;
  },

  /** Loads the Work Circle, Soul and aggregated rows of one chat in one read. */
  async loadThread(client: AppsClient, scope: AppScope, force = false): Promise<void> {
    const key = threadKey(scope.serverId, scope.accountId, scope.threadId);
    const current = snapshot.threads[key];
    if (!force && current?.status === "ready") return;
    patchThread(key, { status: "loading", error: null });
    await once(key, async () => {
      try {
        const overview = await client.request<Overview>("GET", `/v1/apps/context/overview?${scopeQuery(scope)}`);
        patchThread(key, {
          status: "ready",
          error: null,
          workCircle: overview.workCircle,
          soul: {
            profile: overview.soul.profile,
            groupMembers: overview.groupMembers,
          },
          overview,
        });
      } catch (err) {
        patchThread(key, { status: "error", error: errorMessage(err) });
      }
    });
  },

  /** Joins the active chat to the Work Circle (or updates its row). */
  async saveWorkCircle(client: AppsClient, scope: AppScope, input: WorkCircleInput): Promise<WorkCircleItem> {
    const res = await client.request<{ item: WorkCircleItem }>("PUT", `/v1/apps/context/work-circle/${encodeURIComponent(scope.threadId)}`, {
      serverId: scope.serverId,
      accountId: scope.accountId,
      threadId: scope.threadId,
      ...input,
    });
    const key = threadKey(scope.serverId, scope.accountId, scope.threadId);
    patchThread(key, { workCircle: res.item, error: null });
    const account = accountKey(scope.serverId, scope.accountId);
    const current = snapshot.accounts[account];
    if (current?.status === "ready") {
      const exists = current.items.some((item) => item.threadId === res.item.threadId);
      patchAccount(account, {
        items: exists ? current.items.map((item) => (item.threadId === res.item.threadId ? res.item : item)) : [res.item, ...current.items],
      });
    }
    return res.item;
  },

  /** Removes the active chat from the Work Circle, keeping its Soul. */
  async removeWorkCircle(client: AppsClient, scope: AppScope): Promise<void> {
    await client.request<void>("DELETE", `/v1/apps/context/work-circle/${encodeURIComponent(scope.threadId)}?${scopeQuery(scope)}`);
    const key = threadKey(scope.serverId, scope.accountId, scope.threadId);
    patchThread(key, { workCircle: null });
    const account = accountKey(scope.serverId, scope.accountId);
    const current = snapshot.accounts[account];
    if (current?.status === "ready") {
      patchAccount(account, {
        items: current.items.filter((item) => item.threadId !== scope.threadId),
      });
    }
  },

  /** Saves the Soul profile of the active chat. */
  async saveSoul(client: AppsClient, scope: AppScope, input: SoulInput): Promise<PersonaProfile> {
    const res = await client.request<{ profile: PersonaProfile }>("PUT", "/v1/apps/context/soul", {
      serverId: scope.serverId,
      accountId: scope.accountId,
      threadId: scope.threadId,
      ...input,
    });
    const key = threadKey(scope.serverId, scope.accountId, scope.threadId);
    const current = snapshot.threads[key] ?? IDLE_THREAD;
    patchThread(key, {
      soul: { profile: res.profile, groupMembers: current.soul.groupMembers },
      error: null,
    });
    return res.profile;
  },

  /** Tags (or updates) one group member's role and persona note. */
  async saveMember(client: AppsClient, scope: AppScope, memberId: string, input: { displayName: string; roleTag: string; personaNote: string }): Promise<void> {
    await client.request("PUT", `/v1/apps/context/soul/members/${encodeURIComponent(memberId)}`, {
      serverId: scope.serverId,
      accountId: scope.accountId,
      threadId: scope.threadId,
      ...input,
    });
    await contextStore.loadThread(client, scope, true);
  },

  /** Removes one group member's role tag; the member's own 1v1 Soul stays. */
  async removeMember(client: AppsClient, scope: AppScope, memberId: string): Promise<void> {
    await client.request<void>("DELETE", `/v1/apps/context/soul/members/${encodeURIComponent(memberId)}?${scopeQuery(scope)}`);
    const key = threadKey(scope.serverId, scope.accountId, scope.threadId);
    const current = snapshot.threads[key] ?? IDLE_THREAD;
    patchThread(key, {
      soul: {
        profile: current.soul.profile,
        groupMembers: current.soul.groupMembers.filter((member) => member.memberId !== memberId),
      },
    });
  },

  /** Asks the configured provider for a Soul draft; the caller reviews it. */
  async draftSoul(
    client: AppsClient,
    scope: AppScope,
    input: {
      kind: WorkCircleKind;
      chatName: string;
      messages: { senderName: string; isSelf: boolean; text: string }[];
      currentSoul?: SoulInput;
    },
  ): Promise<SoulDraft> {
    const res = await client.request<{ draft: SoulDraft }>("POST", "/v1/apps/context/soul/draft", {
      serverId: scope.serverId,
      accountId: scope.accountId,
      threadId: scope.threadId,
      ...input,
    });
    return res.draft;
  },
};

/** Human labels for the five Work Circle stages, in pipeline order. */
export const WORK_CIRCLE_STAGES = ["contacting", "quoting", "contracting", "delivering", "followup"] as const;

export type WorkCircleStage = (typeof WORK_CIRCLE_STAGES)[number];

export type StageI18nKey = `context.stage.${WorkCircleStage}`;

/** The i18n key of a stage, falling back to the first stage for unknown values. */
export function stageLabel(stage: string): StageI18nKey {
  return (WORK_CIRCLE_STAGES.includes(stage as WorkCircleStage) ? `context.stage.${stage}` : "context.stage.contacting") as StageI18nKey;
}
