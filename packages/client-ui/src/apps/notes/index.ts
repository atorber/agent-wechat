import { createElement } from "react";
import { NotebookPen } from "lucide-react";
import { t } from "../../i18n.ts";
import { messageSummary } from "../../thread-preview.ts";
import type { AppDefinition, WorkplaceAppProps } from "../types.ts";
import { NotesPanel } from "./notes-panel.tsx";
import { notesStore } from "./notes-store.ts";
import { WorkplaceNotesView } from "./workplace-notes-view.tsx";

function NotesWorkplaceEntry({ serverId, accountId, client, resolveThreadName, onBack, onOpenChat, onJumpToMessage }: WorkplaceAppProps) {
  return createElement(WorkplaceNotesView, { serverId, accountId, client, resolveThreadName, onBack, onOpenChat, onJumpToMessage });
}

export const notesApp: AppDefinition = {
  id: "notes",
  icon: NotebookPen,
  label: () => t("sidePanel.apps.notes.label"),
  description: (name) => t("sidePanel.apps.notes.description", { name }),
  Panel: NotesPanel,
  workplaceEnabled: true,
  WorkplaceView: NotesWorkplaceEntry,
  messageAction: {
    id: "save-to-notes",
    label: () => t("notes.saveAction"),
    canApply: (message) => !message.recall,
    async execute({ scope, message, client, openApp }) {
      const text = message.body?.trim() || messageSummary(message, null).text;
      const excerpt = text.length > 200 ? text.slice(0, 200) : text;
      await notesStore.add(client, scope, {
        title: "",
        contentMd: text,
        sourceMessageId: message.id,
        sourceExcerpt: excerpt,
      });
      openApp();
      return t("notes.saved");
    },
  },
};
