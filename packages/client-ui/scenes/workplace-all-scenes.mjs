import { workplaceAppsScenes } from "./workplace-apps-scenes.mjs";
import { workplaceM2Scenes } from "./workplace-m2-scenes.mjs";
import { workplaceScenes } from "./workplace-scenes.mjs";

/** Every Workplace scene in one list, so `scenes.mjs` stays under the file-size limit. */
export const workplaceAllScenes = [...workplaceAppsScenes, ...workplaceScenes, ...workplaceM2Scenes];
