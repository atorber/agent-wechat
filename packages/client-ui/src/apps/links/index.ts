import { Link2 } from "lucide-react";
import { t } from "../../i18n.ts";
import type { AppDefinition } from "../types.ts";
import { LinksPanel } from "./links-panel.tsx";
import { WorkplaceLinksView } from "./workplace-links-view.tsx";

export const linksApp: AppDefinition = {
  id: "links",
  icon: Link2,
  label: () => t("sidePanel.apps.links.label"),
  description: (name) => t("sidePanel.apps.links.description", { name }),
  Panel: LinksPanel,
  workplaceEnabled: true,
  WorkplaceView: WorkplaceLinksView,
};
