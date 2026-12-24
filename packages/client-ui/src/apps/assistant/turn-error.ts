import { t } from "../../i18n.ts";
import type { TurnErrorPayload } from "./assistant-types.ts";

/**
 * The sentence a turn error shows, chosen by its code rather than by wording the
 * service wrote. A row written before the service sent a code, and a code this
 * build does not know, read as a failed turn.
 */
export function turnErrorText(payload: TurnErrorPayload): string {
  if (payload.code === "unsupported_event") return t("assistant.unsupportedEvent");
  return t("assistant.turnFailed");
}

/**
 * The raw diagnostic text to show under the sentence: `detail` on rows the service
 * writes now, `message` on rows written before it sent a code (or when the service
 * had no detail to give). Blank text counts as none.
 */
export function turnErrorDetail(payload: TurnErrorPayload): string | null {
  const detail = (payload.detail ?? "").trim();
  if (detail) return detail;
  const message = (payload.message ?? "").trim();
  return message || null;
}
