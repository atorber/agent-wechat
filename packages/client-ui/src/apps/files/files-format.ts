import { t } from "../../i18n.ts";
import type { FileCategory } from "./files-indexer.ts";

/** Localized label for a Files category pill or stat. */
export function categoryLabel(category: FileCategory): string {
  switch (category) {
    case "pdf":
      return t("files.categoryPdf");
    case "document":
      return t("files.categoryDocument");
    case "spreadsheet":
      return t("files.categorySpreadsheet");
    case "presentation":
      return t("files.categoryPresentation");
    case "archive":
      return t("files.categoryArchive");
    default:
      return t("files.categoryOther");
  }
}

/** A compact local date for a file's message time. */
export function formatFileTime(at: number): string {
  const date = new Date(at);
  return Number.isNaN(date.getTime()) ? "" : date.toLocaleDateString();
}
