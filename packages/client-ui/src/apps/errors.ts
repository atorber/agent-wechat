import { t } from "../i18n.ts";
import { AppsServiceError } from "./client.ts";

/**
 * What to show the user when an `apps-service` request fails, chosen by the error's
 * code rather than its wording. A `unavailable` error with status 0 means the service
 * could not be reached at all, which the user fixes by starting it.
 */
export function appsErrorMessage(error: unknown): string {
  if (!(error instanceof AppsServiceError)) return t("appsErrors.unknown");
  if (error.code === "unavailable" && error.status === 0) return t("appsErrors.unreachable");
  switch (error.code) {
    case "bad_request":
      return t("appsErrors.badRequest");
    case "unauthorized":
      return t("appsErrors.unauthorized");
    case "not_found":
      return t("appsErrors.notFound");
    case "conflict":
      return t("appsErrors.conflict");
    case "unavailable":
      return t("appsErrors.unavailable");
    case "internal_error":
      return t("appsErrors.internalError");
    case "unknown":
      return t("appsErrors.unknown");
  }
}

/** The service's own message, kept as secondary detail; `null` when there is none. */
export function appsErrorDetail(error: unknown): string | null {
  const message = error instanceof Error ? error.message.trim() : "";
  return message || null;
}

/** What a failing request leaves behind: the message to show, and the service's own message. */
export type AppsErrorState = {
  error: string;
  errorDetail: string | null;
};

/** Both strings a store or panel keeps for one failure. */
export function appsErrorState(error: unknown): AppsErrorState {
  return { error: appsErrorMessage(error), errorDetail: appsErrorDetail(error) };
}
