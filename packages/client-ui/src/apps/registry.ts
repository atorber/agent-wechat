import { assistantApp } from "./assistant/index.ts";
import { contextApp } from "./context/index.ts";
import { filesApp } from "./files/index.ts";
import { linksApp } from "./links/index.ts";
import { notesApp } from "./notes/index.ts";
import { reportApp } from "./report/index.ts";
import { todoApp } from "./todo/index.ts";
import type { AppDefinition, AppId } from "./types.ts";

/**
 * Central registry for all right-side panel apps.
 * Add future apps here after creating `src/apps/<id>/index.ts`.
 */
export const APP_REGISTRY: readonly AppDefinition[] = [contextApp, assistantApp, reportApp, todoApp, filesApp, linksApp, notesApp];

export function isAppId(value: string | null): value is AppId {
  return APP_REGISTRY.some((app) => app.id === value);
}

export function getApp(id: AppId | null): AppDefinition | undefined {
  return APP_REGISTRY.find((app) => app.id === id);
}
