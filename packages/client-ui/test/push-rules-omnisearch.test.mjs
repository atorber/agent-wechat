import assert from "node:assert/strict";
import test from "node:test";
import {
  classifyWechatLookupTargets,
  LOCAL_SECTION_ORDER,
  normalizeOmniScope,
  SCROLLABLE_OMNI_SCOPES,
  SECTION_SOURCES,
} from "../src/omni-search/omni-search-types.ts";
import { fetchWorkplaceHits } from "../src/omni-search/omni-workplace-fetch.ts";

/** A fake `AppsClient` that dispatches the five Workplace requests by path. */
function fakeClient(handlers) {
  return {
    async request(method, path) {
      for (const [needle, handler] of Object.entries(handlers)) {
        if (path.includes(needle)) {
          const result = handler(method, path);
          if (result instanceof Error) throw result;
          return result;
        }
      }
      throw new Error(`Unhandled ${method} ${path}`);
    },
  };
}

const FULL_HANDLERS = {
  "/v1/apps/context/work-circle": () => ({
    items: [
      { threadId: "wxid_boss", displayName: "Boss", company: "Acme", stage: "contracting" },
      { threadId: "proj", displayName: "Project", company: "", stage: "" },
    ],
  }),
  "/v1/apps/todo/items": () => ({ items: [{ id: "t1", threadId: "proj", text: "Send invoice" }] }),
  "/v1/apps/files/items": () => ({ items: [{ threadId: "proj", messageId: "m1", fileName: "contract.pdf" }] }),
  "/v1/apps/links/items": () => ({
    items: [{ threadId: "proj", messageId: "m2", title: "Design doc", url: "https://example.test/doc" }],
  }),
  "/v1/apps/notes/items": () => ({ items: [{ threadId: "proj", title: "Meeting", contentMd: "# kickoff" }] }),
};

test("workplace is a recognized scope, section, and source", () => {
  assert.equal(normalizeOmniScope("workplace"), "workplace");
  assert.ok(SCROLLABLE_OMNI_SCOPES.includes("workplace"));
  assert.ok(LOCAL_SECTION_ORDER.includes("workplace"));
  assert.deepEqual(SECTION_SOURCES.workplace, ["workplace"]);
  assert.deepEqual(classifyWechatLookupTargets("wxid_x", "workplace"), []);
});

test("fetchWorkplaceHits maps every source to workplace hits with the right target", async () => {
  const hits = await fetchWorkplaceHits(fakeClient(FULL_HANDLERS), "srv", "acc", "");
  assert.ok(hits.length >= 6);
  assert.ok(hits.every((hit) => hit.kind === "workplace" && hit.source === "workplace"));

  const workCircle = hits.find((hit) => hit.id === "work-circle:wxid_boss");
  assert.deepEqual(workCircle.workplace, { kind: "app", app: "context" });
  assert.equal(workCircle.name, "Boss");

  const todo = hits.find((hit) => hit.id === "todo:t1");
  assert.deepEqual(todo.workplace, { kind: "app", app: "todo" });

  const file = hits.find((hit) => hit.id === "file:m1");
  assert.deepEqual(file.workplace, { kind: "message", threadId: "proj", messageId: "m1" });

  const link = hits.find((hit) => hit.id === "link:m2");
  assert.deepEqual(link.workplace, { kind: "message", threadId: "proj", messageId: "m2" });

  const note = hits.find((hit) => hit.id === "note:proj");
  assert.deepEqual(note.workplace, { kind: "app", app: "notes" });
});

test("fetchWorkplaceHits filters work-circle and todo client-side", async () => {
  const hits = await fetchWorkplaceHits(fakeClient(FULL_HANDLERS), "srv", "acc", "invoice");
  assert.equal(hits.length, 1);
  assert.equal(hits[0].id, "todo:t1");
  assert.equal(hits[0].name, "Send invoice");
});

test("fetchWorkplaceHits fails soft when apps-service is unavailable", async () => {
  const hits = await fetchWorkplaceHits(fakeClient({}), "srv", "acc", "");
  assert.deepEqual(hits, []);
});

test("fetchWorkplaceHits keeps working when one source fails", async () => {
  const handlers = { ...FULL_HANDLERS, "/v1/apps/context/work-circle": () => new Error("down") };
  const hits = await fetchWorkplaceHits(fakeClient(handlers), "srv", "acc", "");
  assert.equal(hits.length, 4);
  assert.ok(hits.every((hit) => hit.id !== "work-circle:wxid_boss"));
});
