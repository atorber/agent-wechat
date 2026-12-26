import { useEffect, useState } from "react";
import { t } from "../../i18n.ts";
import { Switch } from "../../primitives/switch.tsx";
import type { AppsClient } from "../client.ts";
import { extractWorkCircleThreadIds, type ReportSchedule } from "./report-scheduler.ts";
import "./report-schedule-settings.css";

export type ReportScheduleSettingsProps = {
  client: AppsClient;
  serverId: string;
  accountId: string;
};

const TIME_RE = /^\d{2}:\d{2}$/;

/** Compact account-level auto-report schedule settings. */
export function ReportScheduleSettings({ client, serverId, accountId }: ReportScheduleSettingsProps) {
  const [schedule, setSchedule] = useState<ReportSchedule | null>(null);
  const [workCircleEmpty, setWorkCircleEmpty] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let cancelled = false;
    const query = new URLSearchParams({ serverId, accountId }).toString();
    void client
      .request<{ schedule: ReportSchedule }>("GET", `/v1/apps/report/schedule?${query}`)
      .then((res) => {
        if (!cancelled) setSchedule(res.schedule);
      })
      .catch(() => {});
    void client
      .request("GET", `/v1/apps/context/work-circle?${query}`)
      .then((res) => {
        if (!cancelled) setWorkCircleEmpty(extractWorkCircleThreadIds(res).length === 0);
      })
      .catch(() => {
        if (!cancelled) setWorkCircleEmpty(true);
      });
    return () => {
      cancelled = true;
    };
  }, [client, serverId, accountId]);

  if (!schedule) return null;

  const patch = async (next: Partial<ReportSchedule>) => {
    setSaving(true);
    setSchedule((current) => (current ? { ...current, ...next } : current));
    try {
      const res = await client.request<{ schedule: ReportSchedule }>("PATCH", "/v1/apps/report/schedule", { serverId, accountId, ...next });
      setSchedule(res.schedule);
    } catch {
      await client
        .request<{ schedule: ReportSchedule }>("GET", `/v1/apps/report/schedule?${new URLSearchParams({ serverId, accountId }).toString()}`)
        .then((res) => setSchedule(res.schedule))
        .catch(() => {});
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="report-schedule">
      <div className="report-schedule-title">{t("report.autoReportTitle")}</div>
      <Switch checked={schedule.autoEnabled} label={t("report.autoReportToggle")} loading={saving} onChange={(autoEnabled) => void patch({ autoEnabled })}>
        <span>{t("report.autoReportToggle")}</span>
      </Switch>
      <label className={`report-schedule-time${schedule.autoEnabled ? "" : " disabled"}`}>
        <span>{t("report.autoReportTime")}</span>
        <input
          type="time"
          value={schedule.autoTime}
          disabled={!schedule.autoEnabled || saving}
          onChange={(event) => {
            if (TIME_RE.test(event.target.value)) void patch({ autoTime: event.target.value });
          }}
        />
      </label>
      <Switch
        checked={schedule.workCircleOnly}
        label={t("report.workCircleOnly")}
        loading={saving}
        onChange={(workCircleOnly) => void patch({ workCircleOnly })}
      >
        <span>{t("report.workCircleOnly")}</span>
      </Switch>
      {schedule.workCircleOnly && workCircleEmpty && <p className="report-schedule-hint">{t("report.workCircleEmptyHint")}</p>}
    </div>
  );
}
