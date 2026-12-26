import { createElement } from "react";
import { Newspaper } from "lucide-react";
import { t } from "../../i18n.ts";
import { WorkplaceReportView } from "../../workplace/workplace-report-view.tsx";
import type { AppDefinition, WorkplaceAppProps } from "../types.ts";
import { ReportPanel } from "./report-panel.tsx";

function ReportWorkplaceEntry({ serverId, accountId, client, resolveThreadName, onBack, onOpenChat, collectReportDigest }: WorkplaceAppProps) {
  return createElement(WorkplaceReportView, {
    serverId,
    accountId,
    client,
    resolveThreadName,
    onBack,
    onOpenChat,
    collectReportDigest,
  });
}

export const reportApp: AppDefinition = {
  id: "report",
  icon: Newspaper,
  label: () => t("sidePanel.apps.report.label"),
  description: (name) => t("sidePanel.apps.report.description", { name }),
  Panel: ReportPanel,
  workplaceEnabled: true,
  WorkplaceView: ReportWorkplaceEntry,
};
