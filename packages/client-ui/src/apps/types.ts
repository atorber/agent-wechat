import type { ComponentType } from "react";
import type { LucideIcon } from "lucide-react";
import type { NativeMessage } from "@agent-wechat/shared";
import type { Connection } from "../connection.ts";
import type { AppsClient } from "./client.ts";
import type { ReportDigest } from "./report/report-source.ts";

export type AppId = "context" | "assistant" | "report" | "todo" | "links" | "files" | "notes";

/** Conversation scope shared across all apps so data stays isolated per hub, account, and thread. */
export type AppScope = {
  serverId: string;
  accountId: string;
  threadId: string;
};

/** Lightweight chat message snapshot attached on demand when prompting an app. */
export type ChatContextMessage = {
  senderName: string;
  isSelf: boolean;
  text: string;
  timestamp?: string;
};

/** Lightweight speaker summary from recent chat messages and thread metadata. */
export type ThreadParticipantSummary = {
  id: string;
  name: string;
  messageCount: number;
};

/** Optional bridge giving a right-side panel app controlled access to the open chat. */
export type AppChatBridge = {
  isGroup: boolean;
  connection?: Connection;
  getRecentMessages: (limit: number) => ChatContextMessage[];
  insertDraft: (text: string) => void;
  jumpToMessage?: (threadId: string, messageId: string) => void;
  selectSidePanelApp?: (appId: AppId) => void;
  getThreadParticipants?: () => ThreadParticipantSummary[];
  getUnreadCount?: () => number;
  /** Collects an account's chat messages of one day for the daily report app. */
  collectReportDigest?: (since: number, until: number, scope?: { threadId?: string; kind?: "all" | "direct" | "group" }) => Promise<ReportDigest>;
};

/** Props passed by `SidePanel` to any app that provides a panel component. */
export type AppPanelProps = {
  scope: AppScope;
  conversationTitle: string;
  client: AppsClient;
  chatBridge?: AppChatBridge;
};

/** Props passed by `WorkplaceWorkspace` to any app that provides a Workplace view. */
export type WorkplaceAppProps = {
  serverId: string;
  accountId: string;
  client: AppsClient;
  connection: Connection;
  resolveThreadName: (threadId: string) => string;
  onBack: () => void;
  onOpenChat: (threadId: string) => void;
  onJumpToMessage: (threadId: string, messageId: string) => void;
  onOpenWorkplaceApp?: (appId: AppId | null) => void;
  collectReportDigest: (since: number, until: number) => Promise<ReportDigest>;
};

/** Context passed to an app's message-menu action when invoked from a chat message. */
export type AppMessageActionContext = {
  scope: AppScope;
  message: NativeMessage;
  senderName?: string;
  client: AppsClient;
  /** Opens this app inside the docked right-side panel. */
  openApp: () => void;
};

/** Optional extension point allowing an app to contribute an entry to the message "more" menu. */
export type AppMessageAction = {
  id: string;
  label: () => string;
  canApply: (message: NativeMessage) => boolean;
  /** Executes the action and optionally returns a short status message to show on the message row. */
  execute: (ctx: AppMessageActionContext) => Promise<string | null>;
};

/** Unified registration contract implemented by every right-side panel and Workplace app. */
export type AppDefinition = {
  id: AppId;
  icon: LucideIcon;
  label: () => string;
  description: (name: string) => string;
  Panel?: ComponentType<AppPanelProps>;
  workplaceEnabled?: boolean;
  WorkplaceView?: ComponentType<WorkplaceAppProps>;
  messageAction?: AppMessageAction;
  messageActions?: AppMessageAction[];
};

/** Returns all message-menu actions declared by an app definition. */
export function getAppMessageActions(app: AppDefinition): AppMessageAction[] {
  const actions: AppMessageAction[] = [];
  if (app.messageAction) actions.push(app.messageAction);
  if (app.messageActions) actions.push(...app.messageActions);
  return actions;
}

/** Whether an app is enabled for full-page Workplace navigation. */
export function isWorkplaceAppEnabled(app: AppDefinition): boolean {
  return Boolean(app.workplaceEnabled && app.WorkplaceView);
}
