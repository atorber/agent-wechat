// The desktop stack-aware bridge for scenes that need the desktop app to actually
// connect to the scene's simulator hub, rather than stand in front of a fixed
// welcome screen. It lives apart from desktop.mjs so that file keeps its fixed-data
// `desktopBridge`; both export the same shape the scenes call.
//
// `desktopBridge` only answers a handful of commands from constants, enough to show
// the welcome and desktop settings screens. This bridge instead points
// `desktop_bootstrap` at the running hub, streams hub responses through Node with
// `desktopFetch`, and answers `apps_service_request` with a page-side fetch to the
// apps-service address so Playwright's apps-service routes stay in effect.
import { LEFTOVER_HUB_SETTINGS } from "./desktop.mjs";

/** The desktop session `desktop_bootstrap` returns, pointing at the scene's own hub. */
function plainSession(stack) {
  return { id: "scene-desktop", endpoint: stack.hub.endpoint, local: true };
}

/** Desktop settings whose local connection names the scene's hub endpoint. */
function stackSettings(stack) {
  const { endpoint } = stack.hub;
  return {
    ...LEFTOVER_HUB_SETTINGS,
    connections: LEFTOVER_HUB_SETTINGS.connections.map((connection) => (connection.local ? { ...connection, endpoint } : connection)),
    localPort: Number(new URL(endpoint).port || 80),
    active: "local",
    localHubError: null,
    leftoverHub: false,
    localHubStatus: { state: "running", reason: null, leftover: false, portInUseByOther: false },
  };
}

/**
 * Exposes Node-side transport helpers to the page. Authentication is added here
 * because the UI strips the authorization header before forwarding through Tauri
 * IPC. Responses are streamed back chunk by chunk through the page's Channel.
 */
async function exposeStackTransport(page, stack) {
  const { endpoint, token } = stack.hub;
  const uploads = new Map();
  const requests = new Map();
  const abortAll = () => {
    for (const entry of requests.values()) {
      entry.controller.abort();
      void entry.reader?.cancel().catch(() => {});
    }
    requests.clear();
    uploads.clear();
  };
  page.once("close", abortAll);

  await page.exposeFunction("__sceneDesktopUploadBegin", (id) => {
    uploads.set(id, []);
  });
  await page.exposeFunction("__sceneDesktopUploadChunk", (id, base64) => {
    const parts = uploads.get(id);
    if (!parts) throw new Error("Upload was cancelled");
    parts.push(Buffer.from(base64, "base64"));
  });
  await page.exposeFunction("__sceneDesktopUploadCancel", (id) => {
    uploads.delete(id);
  });
  await page.exposeFunction("__sceneDesktopHttpStart", async (request) => {
    const controller = new AbortController();
    const parts = uploads.get(request.id);
    uploads.delete(request.id);
    const headers = { ...request.headers, authorization: `Bearer ${token}` };
    delete headers.host;
    delete headers["content-length"];
    try {
      const response = await fetch(`${endpoint}${request.path}`, {
        method: request.method,
        headers,
        body: parts ? Buffer.concat(parts) : undefined,
        signal: controller.signal,
        redirect: "manual",
      });
      const reader = response.body?.getReader();
      requests.set(request.id, { controller, reader });
      return {
        status: response.status,
        headers: Object.fromEntries(response.headers.entries()),
      };
    } catch (error) {
      return { error: error instanceof Error ? error.message : String(error) };
    }
  });
  await page.exposeFunction("__sceneDesktopHttpNext", async (id) => {
    const entry = requests.get(id);
    if (!entry?.reader) return null;
    try {
      for (;;) {
        const { done, value } = await entry.reader.read();
        if (done) {
          entry.reader = null;
          return null;
        }
        if (value?.byteLength) return Buffer.from(value).toString("base64");
      }
    } catch {
      requests.delete(id);
      return null;
    }
  });
  await page.exposeFunction("__sceneDesktopHttpCancel", async (id) => {
    const entry = requests.get(id);
    requests.delete(id);
    entry?.controller.abort();
    await entry?.reader?.cancel().catch(() => {});
  });
}

/**
 * Makes the page look and behave like the desktop app connected to `stack`'s hub.
 * `desktop_bootstrap` returns that hub's session, `desktop_settings` returns the hub's
 * address, HTTP uploads and requests pass through Node-side fetch, and
 * `apps_service_request` fetches the apps-service address on the page so Playwright's
 * apps-service routes answer it.
 */
export async function desktopStackBridge(page, stack) {
  await exposeStackTransport(page, stack);
  await page.addInitScript(
    ({ session, settings }) => {
      const callbacks = new Map();
      let nextCallback = 0;
      let nextListener = 0;
      const decode = (value) => {
        if (typeof value === "string") return Uint8Array.from(atob(value), (character) => character.charCodeAt(0));
        if (Array.isArray(value) || value instanceof ArrayBuffer || ArrayBuffer.isView(value)) return new Uint8Array(value);
        return new Uint8Array();
      };
      const encode = (bytes) => {
        let binary = "";
        for (let offset = 0; offset < bytes.length; offset += 0x8000) {
          binary += String.fromCharCode(...bytes.subarray(offset, offset + 0x8000));
        }
        return btoa(binary);
      };
      const notify = (callbackId, payload) => {
        const callback = callbacks.get(callbackId);
        if (callback) {
          try {
            callback(payload);
          } catch {}
        }
      };
      const stream = async (id, channelId, index) => {
        try {
          for (;;) {
            const base64 = await globalThis.__sceneDesktopHttpNext(id);
            if (base64 == null) break;
            notify(channelId, { index: index++, message: [0, ...decode(base64)] });
          }
          // `desktopFetch` reads the frame's first byte: 0 data, 1 end, 2 error. Send
          // the end frame as a message so its ReadableStream closes.
          notify(channelId, { index: index++, message: [1] });
        } catch {
          notify(channelId, { index, message: [2] });
        }
      };
      const invoke = async (command, args = {}, options) => {
        if (command === "desktop_bootstrap") return session;
        if (command === "desktop_settings") return settings;
        if (command === "desktop_local" || command === "desktop_select" || command === "desktop_remote" || command === "desktop_save_local") return session;
        if (command === "desktop_restart_local" || command === "desktop_stop_leftover_hub") return session;
        if (command === "desktop_stop_local" || command === "desktop_keep_local_hub" || command === "desktop_cancel_local_start") return null;
        if (command === "desktop_save_token_file" || command === "desktop_save_file" || command === "desktop_save_download") return true;
        if (command === "desktop_copy_token" || command === "desktop_copy_key" || command === "desktop_export_key" || command === "desktop_reveal") return true;
        if (command === "notifications_take_target" || command === "notifications_take_call_action") return null;
        if (command === "plugin:opener|open_url") return null;
        if (command.startsWith("plugin:autostart|")) return false;
        if (command === "plugin:event|listen") return ++nextListener;
        if (command === "plugin:event|unlisten") return null;
        // The Settings general tab lists call devices; the mock has none to offer.
        if (command === "call_devices") {
          return { audioInputs: [], audioOutputs: [], videoInputs: [], permissionState: "unknown", supportsOutputSelection: true };
        }
        if (command === "http_body_begin") {
          await globalThis.__sceneDesktopUploadBegin(args.id);
          return null;
        }
        if (command === "http_body_chunk") {
          const id = options?.headers?.["x-upload-id"];
          if (!id) throw new Error("Invalid request identity");
          await globalThis.__sceneDesktopUploadChunk(id, encode(decode(args)));
          return null;
        }
        if (command === "http_cancel") {
          await globalThis.__sceneDesktopUploadCancel(args.id);
          await globalThis.__sceneDesktopHttpCancel(args.id);
          return null;
        }
        if (command === "http_ack") return null;
        if (command === "http_request") {
          const request = args.request;
          const channelId = args.channel?.id;
          const head = await globalThis.__sceneDesktopHttpStart(request);
          if (head?.error) throw new Error(head.error);
          const noBody = [101, 204, 205, 304].includes(head.status) || request.method === "HEAD";
          if (!noBody) void stream(request.id, channelId, 0);
          return { status: head.status, headers: head.headers };
        }
        if (command === "apps_service_request") {
          const { method, path, body } = args.request ?? {};
          const headers = body == null ? undefined : { "content-type": "application/json" };
          const response = await fetch(`http://127.0.0.1:6180${path}`, { method, headers, body: body ?? undefined });
          return { status: response.status, body: await response.text() };
        }
        return null;
      };
      globalThis.isTauri = true;
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
      window.__TAURI_INTERNALS__ = {
        metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
        transformCallback(callback) {
          const id = ++nextCallback;
          callbacks.set(id, callback);
          return id;
        },
        unregisterCallback(id) {
          callbacks.delete(id);
        },
        convertFileSrc: (path) => path,
        invoke,
      };
    },
    { session: plainSession(stack), settings: stackSettings(stack) },
  );
}
