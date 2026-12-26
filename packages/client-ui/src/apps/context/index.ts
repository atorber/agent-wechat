import { createElement } from "react";
import { Users } from "lucide-react";
import { t } from "../../i18n.ts";
import type { AppDefinition, WorkplaceAppProps } from "../types.ts";
import { ContextPanel } from "./context-panel.tsx";
import { WorkplaceContextView } from "./workplace-context-view.tsx";

function ContextWorkplaceEntry({ serverId, accountId, client, connection, resolveThreadName, onBack, onOpenChat }: WorkplaceAppProps) {
  return createElement(WorkplaceContextView, {
    serverId,
    accountId,
    client,
    connection,
    resolveThreadName,
    onBack,
    onOpenChat,
  });
}

export const contextApp: AppDefinition = {
  id: "context",
  icon: Users,
  label: () => t("sidePanel.apps.context.label"),
  description: (name) => t("sidePanel.apps.context.description", { name }),
  Panel: ContextPanel,
  workplaceEnabled: true,
  WorkplaceView: ContextWorkplaceEntry,
};
