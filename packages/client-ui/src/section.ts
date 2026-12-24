import type { ViewRoute } from "./routes.ts";

/** A top-level section of an account: what the sidebar lists and the cached view remembers. */
export type Section = "chats" | "contacts" | "favorites" | "moments" | "workplace" | "me";

/** The section that owns `view`. Views that belong to no other section are chats. */
export function sectionOfView(view: ViewRoute): Section {
  switch (view.name) {
    case "me":
      return "me";
    case "workplace":
    case "workplace-app":
      return "workplace";
    case "moments":
    case "moment-album":
    case "moment-notices":
    case "moment-detail":
      return "moments";
    case "contacts":
    case "friend-requests":
    case "contact-labels":
      return "contacts";
    case "favorites":
    case "favorite":
    case "favorite-new":
      return "favorites";
    default:
      return "chats";
  }
}
