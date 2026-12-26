//! Background auto-report scheduler: the scheduled daily report and the
//! offline next-day catch-up.
//!
//! The scheduling decisions are pure and exported so `report-proactive.test.mjs`
//! can drive them without a live hub. [`useReportScheduler`] wires them to one
//! account every 60 seconds and once after it connects.

import { useEffect, useRef } from "react";
import type { AppsClient } from "../client.ts";
import { collectReportDigest, type ReportDigest } from "./report-source.ts";
import { reportStore } from "./report-store.ts";
import type { Connection } from "../../connection.ts";

/** The `/v1/apps/report/schedule` row, as the backend returns it. */
export type ReportSchedule = {
  serverId: string;
  accountId: string;
  autoEnabled: boolean;
  autoTime: string;
  workCircleOnly: boolean;
  lastAutoDay: string | null;
  lastCatchupDay: string | null;
  updatedAt: number;
};

/** The `YYYY-MM-DD` of a date in the local time zone. */
export function localDayString(date: Date): string {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

/** Shift a `YYYY-MM-DD` day by a whole number of days. */
export function shiftDay(day: string, by: number): string {
  const [year, month, date] = day.split("-").map(Number);
  const shifted = new Date(year, month - 1, date + by);
  return localDayString(shifted);
}

/** The `[start, end)` epoch-millisecond range of one local calendar day. */
export function dayRangeMs(day: string): [number, number] {
  const [year, month, date] = day.split("-").map(Number);
  return [new Date(year, month - 1, date).getTime(), new Date(year, month - 1, date + 1).getTime()];
}

/** Minutes since local midnight for a `HH:MM` clock time. */
export function clockToMinutes(time: string): number {
  const [hour, minute] = time.split(":").map(Number);
  return (Number.isFinite(hour) ? hour : 0) * 60 + (Number.isFinite(minute) ? minute : 0);
}

/** Minutes since local midnight for the current date. */
export function minutesOfDay(date: Date): number {
  return date.getHours() * 60 + date.getMinutes();
}

/** Whether today's scheduled auto-report is due right now. */
export function shouldAutoReport(schedule: ReportSchedule, now: Date): boolean {
  if (!schedule.autoEnabled) return false;
  if (schedule.lastAutoDay === localDayString(now)) return false;
  return minutesOfDay(now) >= clockToMinutes(schedule.autoTime);
}

/** Whether the offline catch-up for yesterday is still owed. */
export function shouldOfflineCatchup(schedule: ReportSchedule, now: Date, hasReportForYesterday: boolean): boolean {
  if (!schedule.autoEnabled) return false;
  if (schedule.lastCatchupDay === shiftDay(localDayString(now), -1)) return false;
  return !hasReportForYesterday;
}

/** Everything the scheduler cycle reads and writes; injected for tests. */
export type SchedulerEnvironment = {
  now: () => Date;
  /** Reads the account's schedule row (the backend returns defaults). */
  loadSchedule(): Promise<ReportSchedule>;
  /** Persists only the fields the cycle changed. */
  saveSchedule(patch: Partial<ReportSchedule>): Promise<void>;
  /** The Mode 2 Work Circle whitelist (thread ids), or `[]` when none. */
  fetchWorkCircleThreadIds(): Promise<string[]>;
  /** Whether an account-wide report already exists for a day. */
  hasReportForDay(day: string): Promise<boolean>;
  /**
   * Collects one day's digest for the given scope and posts its report.
   * Returns `true` only when a report was actually generated (non-empty day).
   */
  collectAndGenerate(day: string, since: number, until: number, threadIds: string[] | null): Promise<boolean>;
};

/**
 * One scheduler pass: run the scheduled daily auto-report and the offline
 * next-day catch-up, exactly once each, and persist the day markers that fire.
 *
 * The whitelist rule: in `workCircleOnly` mode (the default) an empty Work
 * Circle is skipped and no private, non-work-circle chat is ever swept.
 */
export async function runSchedulerCycle(env: SchedulerEnvironment): Promise<void> {
  const schedule = await env.loadSchedule();
  if (!schedule.autoEnabled) return;

  const threadIds = schedule.workCircleOnly ? await env.fetchWorkCircleThreadIds() : null;
  if (schedule.workCircleOnly && (threadIds === null || threadIds.length === 0)) return;

  const now = env.now();
  const today = localDayString(now);

  if (shouldAutoReport(schedule, now)) {
    const [since, until] = dayRangeMs(today);
    if (await env.collectAndGenerate(today, since, until, threadIds)) {
      await env.saveSchedule({ lastAutoDay: today });
    }
  }

  const yesterday = shiftDay(today, -1);
  const hasYesterdayReport = await env.hasReportForDay(yesterday);
  if (shouldOfflineCatchup(schedule, now, hasYesterdayReport)) {
    const [since, until] = dayRangeMs(yesterday);
    if (await env.collectAndGenerate(yesterday, since, until, threadIds)) {
      await env.saveSchedule({ lastCatchupDay: yesterday });
    }
  }
}

type WorkCircleItem = { threadId?: unknown; thread_id?: unknown };

/** Extracts the whitelist thread ids from a `/v1/apps/context/work-circle` reply. */
export function extractWorkCircleThreadIds(payload: unknown): string[] {
  let rawItems: unknown = null;
  if (Array.isArray(payload)) {
    rawItems = payload;
  } else if (payload && typeof payload === "object") {
    const object = payload as { items?: unknown; workCircle?: unknown };
    rawItems = object.items ?? object.workCircle ?? [];
  }
  if (!Array.isArray(rawItems)) return [];
  const ids: string[] = [];
  for (const raw of rawItems) {
    const item = raw as WorkCircleItem | null | undefined;
    const id = item?.threadId ?? item?.thread_id;
    if (typeof id === "string" && id.length > 0) ids.push(id);
  }
  return ids;
}

export type ReportSchedulerDeps = {
  client: AppsClient;
  serverId: string;
  accountId: string;
  connection: Connection;
  account: string | null;
  resolveName: (id: string) => string;
};

/**
 * Mounts the scheduler for one account: one check now and every 60 seconds.
 * The hook is a no-op until the account is connected.
 */
export function useReportScheduler({ client, serverId, accountId, connection, account, resolveName }: ReportSchedulerDeps): void {
  const resolveNameRef = useRef(resolveName);
  resolveNameRef.current = resolveName;

  useEffect(() => {
    if (!account) return;

    const query = new URLSearchParams({ serverId, accountId }).toString();
    const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone;
    const scope = { serverId, accountId };

    const env: SchedulerEnvironment = {
      now: () => new Date(),
      async loadSchedule() {
        const res = await client.request<{ schedule: ReportSchedule }>("GET", `/v1/apps/report/schedule?${query}`);
        return res.schedule;
      },
      async saveSchedule(patch) {
        await client.request("PATCH", "/v1/apps/report/schedule", { serverId, accountId, ...patch });
      },
      async fetchWorkCircleThreadIds() {
        try {
          const res = await client.request<unknown>("GET", `/v1/apps/context/work-circle?${query}`);
          return extractWorkCircleThreadIds(res);
        } catch {
          return [];
        }
      },
      async hasReportForDay(day) {
        if (emptyYesterdayChecked.has(day)) return true;
        const res = await client.request<{ report: { threadId?: string } | null }>("GET", `/v1/apps/report/reports/${day}?${query}`);
        return res.report != null && (res.report.threadId ?? "") === "";
      },
      async collectAndGenerate(day, since, until, threadIds) {
        const resolve = (id: string) => resolveNameRef.current(id);
        const digest: ReportDigest = await collectReportDigest(
          connection.session.client,
          account,
          since,
          until,
          threadIds ? { threadIds, resolveName: resolve } : { kind: "all", resolveName: resolve },
        );
        if (digest.messages.length === 0) {
          if (day < localDayString(new Date())) emptyYesterdayChecked.add(day);
          return false;
        }
        await reportStore.generate(client, { ...scope, threadId: "" }, day, digest, timezone);
        return true;
      },
    };

    const emptyYesterdayChecked = new Set<string>();
    let cancelled = false;
    let running = false;
    let timer: number | undefined;
    const check = async () => {
      if (cancelled || running) return;
      running = true;
      try {
        await runSchedulerCycle(env);
      } catch {
        // Silently skip transient failures; the next tick retries.
      } finally {
        running = false;
      }
    };

    void check();
    timer = window.setInterval(check, 60_000);
    return () => {
      cancelled = true;
      if (timer !== undefined) window.clearInterval(timer);
    };
  }, [client, serverId, accountId, connection, account]);
}
