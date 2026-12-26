import type { AppsClient } from "../apps/client.ts";
import { t } from "../i18n.ts";
import type { LocalHit } from "./omni-search-types.ts";

/** Minimal shapes for the apps-service Workplace items the Workplace section reads. */
type WorkCircleListItem = { threadId?: string; displayName?: string; company?: string; stage?: string };
type TodoListItem = { id?: string; threadId?: string; text?: string };
type FileListItem = { id?: string; threadId?: string; messageId?: string; fileName?: string };
type LinkListItem = { id?: string; threadId?: string; messageId?: string; title?: string; url?: string };
type NoteListItem = { id?: string; threadId?: string; title?: string; contentMd?: string };

const WORKPLACE_SECTION_CAP = 12;

function encodeQuery(value: string): string {
  return encodeURIComponent(value);
}

/** Runs every Workplace query in parallel against `apps-service` and folds the
 * results into `workplace` hits. Each source fails soft, so an unavailable
 * `apps-service` yields an empty list instead of an error. */
export async function fetchWorkplaceHits(client: AppsClient, serverId: string, accountId: string, query: string): Promise<LocalHit[]> {
  if (!serverId || !accountId) return [];
  const trimmed = query.trim();
  const folded = trimmed.toLowerCase();
  const scope = `serverId=${encodeQuery(serverId)}&accountId=${encodeQuery(accountId)}`;
  const q = trimmed ? `&q=${encodeQuery(trimmed)}` : "";

  const settled = await Promise.allSettled([
    client.request<{ items?: WorkCircleListItem[] }>("GET", `/v1/apps/context/work-circle?${scope}`),
    client.request<{ items?: TodoListItem[] }>("GET", `/v1/apps/todo/items?${scope}`),
    client.request<{ items?: FileListItem[] }>("GET", `/v1/apps/files/items?${scope}${q}`),
    client.request<{ items?: LinkListItem[] }>("GET", `/v1/apps/links/items?${scope}${q}`),
    client.request<{ items?: NoteListItem[] }>("GET", `/v1/apps/notes/items?${scope}${q}`),
  ]);

  const hits: LocalHit[] = [];
  const push = (hit: LocalHit) => {
    if (hits.length < WORKPLACE_SECTION_CAP * 5) hits.push(hit);
  };

  const [workCircle, todos, files, links, notes] = settled;
  if (workCircle.status === "fulfilled") {
    for (const item of workCircle.value?.items ?? []) {
      const name = item.displayName?.trim() || item.threadId || "";
      const subtitle = item.company?.trim() || item.stage?.trim() || t("omniSearch.workplaceContext");
      if (folded && !`${name} ${item.threadId ?? ""} ${subtitle}`.toLowerCase().includes(folded)) continue;
      push({
        id: `work-circle:${item.threadId ?? ""}`,
        thread: item.threadId,
        name: name || t("omniSearch.workplaceContext"),
        subtitle,
        kind: "workplace",
        source: "workplace",
        workplace: { kind: "app", app: "context" },
      });
    }
  }
  if (todos.status === "fulfilled") {
    for (const item of todos.value?.items ?? []) {
      const name = item.text?.trim() || "";
      if (folded && !name.toLowerCase().includes(folded)) continue;
      push({
        id: `todo:${item.id ?? item.threadId ?? ""}`,
        thread: item.threadId,
        name: name || t("omniSearch.workplaceTodo"),
        subtitle: t("omniSearch.workplaceTodo"),
        kind: "workplace",
        source: "workplace",
        workplace: { kind: "app", app: "todo" },
      });
    }
  }
  if (files.status === "fulfilled") {
    for (const item of files.value?.items ?? []) {
      const name = item.fileName?.trim() || "";
      if (folded && !name.toLowerCase().includes(folded)) continue;
      push({
        id: `file:${item.id ?? item.messageId ?? item.threadId ?? ""}`,
        thread: item.threadId,
        name: name || t("omniSearch.workplaceFile"),
        subtitle: t("omniSearch.workplaceFile"),
        kind: "workplace",
        source: "workplace",
        workplace: item.threadId && item.messageId ? { kind: "message", threadId: item.threadId, messageId: item.messageId } : { kind: "app", app: "files" },
      });
    }
  }
  if (links.status === "fulfilled") {
    for (const item of links.value?.items ?? []) {
      const name = item.title?.trim() || item.url?.trim() || "";
      if (folded && !`${name} ${item.url ?? ""}`.toLowerCase().includes(folded)) continue;
      push({
        id: `link:${item.id ?? item.messageId ?? item.threadId ?? ""}`,
        thread: item.threadId,
        name: name || t("omniSearch.workplaceLink"),
        subtitle: item.url?.trim() || t("omniSearch.workplaceLink"),
        kind: "workplace",
        source: "workplace",
        workplace: item.threadId && item.messageId ? { kind: "message", threadId: item.threadId, messageId: item.messageId } : { kind: "app", app: "links" },
      });
    }
  }
  if (notes.status === "fulfilled") {
    for (const item of notes.value?.items ?? []) {
      const name = item.title?.trim() || "";
      if (folded && !`${name} ${item.contentMd ?? ""}`.toLowerCase().includes(folded)) continue;
      push({
        id: `note:${item.id ?? item.threadId ?? ""}`,
        thread: item.threadId,
        name: name || t("omniSearch.workplaceNote"),
        subtitle: item.contentMd?.trim()?.slice(0, 120) || t("omniSearch.workplaceNote"),
        kind: "workplace",
        source: "workplace",
        workplace: { kind: "app", app: "notes" },
      });
    }
  }
  return hits;
}
