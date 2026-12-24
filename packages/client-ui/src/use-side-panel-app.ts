import { useCallback, useState } from "react";
import type { AppId } from "./apps/types.ts";

/** State of the docked right-side panel in the chat workspace: which app it shows and whether it is widened. */
export function useSidePanelApp() {
  const [sidePanelApp, setSidePanelApp] = useState<AppId | null>(null);
  const [sidePanelExpanded, setSidePanelExpanded] = useState(false);
  const onSelectSidePanelApp = useCallback((appId: AppId) => setSidePanelApp(appId), []);
  const onToggleSidePanelExpand = useCallback(() => setSidePanelExpanded((expanded) => !expanded), []);
  const onCloseSidePanel = useCallback(() => setSidePanelApp(null), []);
  return { sidePanelApp, sidePanelExpanded, onSelectSidePanelApp, onToggleSidePanelExpand, onCloseSidePanel };
}
