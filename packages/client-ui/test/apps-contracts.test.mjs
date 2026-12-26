import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import test from "node:test";
import { fileURLToPath } from "node:url";
import ts from "typescript";

registerHooks({
  load(url, context, nextLoad) {
    if (url.endsWith(".css")) {
      return { format: "module", shortCircuit: true, source: "export {};" };
    }
    if (url.endsWith(".tsx")) {
      const sourceText = readFileSync(fileURLToPath(url), "utf8");
      const transpiled = ts.transpileModule(sourceText, {
        fileName: fileURLToPath(url),
        compilerOptions: {
          jsx: ts.JsxEmit.ReactJSX,
          module: ts.ModuleKind.ESNext,
          target: ts.ScriptTarget.ES2022,
        },
      });
      return { format: "module", shortCircuit: true, source: transpiled.outputText };
    }
    return nextLoad(url, context);
  },
});

const { APP_REGISTRY, getApp } = await import("../src/apps/registry.ts");
const { getAppMessageActions, isWorkplaceAppEnabled } = await import("../src/apps/types.ts");
const { AppsClient } = await import("../src/apps/client.ts");

test("getAppMessageActions merges legacy messageAction and messageActions", () => {
  const noop = async () => null;
  const actionA = { id: "a", label: () => "A", canApply: () => true, execute: noop };
  const actionB = { id: "b", label: () => "B", canApply: () => true, execute: noop };
  const actionC = { id: "c", label: () => "C", canApply: () => true, execute: noop };
  const fakeApp = {
    id: "notes",
    icon: () => null,
    label: () => "Notes",
    description: () => "Notes",
    messageAction: actionA,
    messageActions: [actionB, actionC],
  };

  assert.deepEqual(
    getAppMessageActions(fakeApp).map((action) => action.id),
    ["a", "b", "c"],
  );
  assert.deepEqual(getAppMessageActions({ ...fakeApp, messageAction: undefined, messageActions: undefined }), []);
});

test("APP_REGISTRY enables Workplace views via app definitions for every workplace app", () => {
  assert.equal(isWorkplaceAppEnabled(getApp("context")), true);
  assert.equal(isWorkplaceAppEnabled(getApp("todo")), true);
  assert.equal(isWorkplaceAppEnabled(getApp("report")), true);
  assert.equal(isWorkplaceAppEnabled(getApp("files")), true);
  assert.equal(isWorkplaceAppEnabled(getApp("links")), true);
  assert.equal(isWorkplaceAppEnabled(getApp("notes")), true);
  assert.equal(isWorkplaceAppEnabled(getApp("assistant")), false);
  assert.equal(APP_REGISTRY.filter(isWorkplaceAppEnabled).length, 6);
  assert.equal(APP_REGISTRY[0].id, "context");
});

test("AppsClient supports PUT requests over browser fetch", async () => {
  const originalFetch = globalThis.fetch;
  let captured = null;
  globalThis.fetch = async (url, init) => {
    captured = { url, method: init?.method, body: init?.body, headers: init?.headers };
    return new Response(JSON.stringify({ ok: true }), { status: 200 });
  };
  try {
    const client = new AppsClient();
    const res = await client.request("PUT", "/v1/apps/indexer/cursors", { accountId: "acc", threadId: "t1" });
    assert.deepEqual(res, { ok: true });
    assert.equal(captured.method, "PUT");
    assert.match(captured.url, /\/v1\/apps\/indexer\/cursors$/);
    assert.equal(captured.body, JSON.stringify({ accountId: "acc", threadId: "t1" }));
    assert.equal(captured.headers["Content-Type"], "application/json");
  } finally {
    globalThis.fetch = originalFetch;
  }
});
