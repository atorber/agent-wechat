import { uid } from "./workplace-react.mjs";

export function todayStartMs() {
  const now = new Date();
  return new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
}

export function makeSummary(overrides = {}) {
  return {
    dueTodos: [],
    overdueCount: 0,
    dueFollowups: [],
    workCircleCount: 0,
    recentFiles: [],
    unreadLinks: [],
    todayReport: null,
    yesterdayReport: null,
    ...overrides,
  };
}

export function makeReport(overrides = {}) {
  return {
    day: "2026-12-26",
    threadId: "__all__",
    threadName: "All chats",
    kind: "all",
    content: "Today the team shipped the cockpit.",
    generation: 1,
    createdAt: 1,
    updatedAt: 2,
    ...overrides,
  };
}

export function makeTodo(overrides = {}) {
  const start = todayStartMs();
  return {
    id: "todo-1",
    serverId: "todo-srv",
    accountId: "todo-acc",
    threadId: "chat-alpha",
    text: "Send the proposal",
    completed: false,
    priority: "normal",
    updatedAt: 1,
    dueAt: start + 60_000,
    ...overrides,
  };
}

export function makeFile(overrides = {}) {
  return {
    id: "file-1",
    threadId: "chat-alpha",
    fileName: "Roadmap.pdf",
    fileExt: "pdf",
    category: "pdf",
    senderName: "Alice",
    messageAt: Date.now(),
    ...overrides,
  };
}

export function makeLink(overrides = {}) {
  return {
    id: "link-1",
    threadId: "chat-alpha",
    url: "https://example.com/design?q=1",
    domain: "example.com",
    sourceKind: "link",
    title: "Design doc",
    description: "Raw description",
    aiSummary: "AI summary",
    isStarred: true,
    messageAt: Date.now(),
    ...overrides,
  };
}

export function makeClient(handlers) {
  const calls = [];
  return {
    calls,
    async request(method, path, body) {
      calls.push({ method, path, body });
      return handlers(method, path, body, calls.length);
    },
  };
}

export function todayViewProps(overrides = {}) {
  return {
    serverId: uid("today-srv"),
    accountId: uid("today-acc"),
    client: makeClient(() => {
      throw new Error("unexpected Today request");
    }),
    connection: {},
    resolveThreadName: (threadId) => `Chat ${threadId}`,
    onBack: () => {},
    onOpenChat: () => {},
    onJumpToMessage: () => {},
    onOpenWorkplaceApp: () => {},
    collectReportDigest: async () => ({ messages: [] }),
    ...overrides,
  };
}
