import { createElement } from "react";
import { FileText } from "lucide-react";
import { t } from "../../i18n.ts";
import type { AppDefinition, WorkplaceAppProps } from "../types.ts";
import { FilesPanel } from "./files-panel.tsx";
import { WorkplaceFilesView } from "./workplace-files-view.tsx";

function FilesWorkplaceEntry({ serverId, accountId, client, connection, resolveThreadName, onBack, onJumpToMessage }: WorkplaceAppProps) {
  return createElement(WorkplaceFilesView, { serverId, accountId, client, connection, resolveThreadName, onBack, onJumpToMessage });
}

export const filesApp: AppDefinition = {
  id: "files",
  icon: FileText,
  label: () => t("sidePanel.apps.files.label"),
  description: (name) => t("sidePanel.apps.files.description", { name }),
  Panel: FilesPanel,
  workplaceEnabled: true,
  WorkplaceView: FilesWorkplaceEntry,
};
