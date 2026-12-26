import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import ts from "typescript";
import { ensureFakeDom } from "./react-dom-harness.mjs";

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

let uidCounter = 0;
export function uid(prefix) {
  uidCounter += 1;
  return `${prefix}-${uidCounter}`;
}

/** Install the minimal browser globals that `router.ts` snapshots at import time. */
export function installBrowserGlobals(doc) {
  // React reads HTMLSelectElement.options when reconciling <select value>.
  const fakeNodeProto = Object.getPrototypeOf(doc.createElement("div"));
  if (!Object.getOwnPropertyDescriptor(fakeNodeProto, "options")) {
    Object.defineProperty(fakeNodeProto, "options", {
      get() {
        return this.childNodes.filter((child) => child.tagName === "OPTION");
      },
      configurable: true,
    });
  }
  if (!doc.head) {
    doc.head = doc.createElement("head");
    doc.documentElement.appendChild(doc.head);
  }
  const location = { hash: "#/srv/acc/workplace" };
  const history = {
    state: null,
    entries: [],
    pushState(state, _title, url) {
      this.state = state;
      location.hash = String(url);
      this.entries.push(String(url));
    },
    replaceState(state, _title, url) {
      this.state = state;
      location.hash = String(url);
    },
    back() {},
  };
  globalThis.location = location;
  globalThis.history = history;
  globalThis.window = globalThis;
  globalThis.addEventListener = () => {};
  globalThis.removeEventListener = () => {};
  if (typeof globalThis.IntersectionObserver !== "function") {
    globalThis.IntersectionObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof globalThis.ResizeObserver !== "function") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  return { doc, location, history };
}

const bootstrap = installBrowserGlobals(ensureFakeDom());
export const doc = bootstrap.doc;
export const location = bootstrap.location;
export const history = bootstrap.history;

/** Minimal DOM walkers over the React fake DOM, sufficient for structural UI assertions. */
export function walkNodes(node, out = []) {
  if (!node) return out;
  out.push(node);
  for (const child of node.childNodes ?? []) walkNodes(child, out);
  return out;
}

export function collectText(node) {
  if (!node) return "";
  if (node.nodeType === 3) return String(node.nodeValue ?? node._text ?? "");
  if (node.childNodes?.length) return node.childNodes.map((child) => collectText(child)).join("");
  return typeof node._text === "string" ? node._text : "";
}

export function classNames(node) {
  return (node.getAttribute?.("class") ?? node.className ?? "").split(/\s+/).filter(Boolean);
}

export function findByClass(root, className) {
  return walkNodes(root).filter((node) => classNames(node).includes(className));
}

export function findOneByClass(root, className) {
  const found = findByClass(root, className);
  assert.equal(found.length, 1, `expected one .${className}, found ${found.length}`);
  return found[0];
}

export function findByTag(root, tag) {
  const upper = tag.toUpperCase();
  return walkNodes(root).filter((node) => String(node.tagName ?? "").toUpperCase() === upper);
}

export function findButtonByText(root, text) {
  const found = findByTag(root, "button").filter((node) => collectText(node).trim() === text);
  assert.equal(found.length, 1, `expected one button labelled ${text}, found ${found.length}`);
  return found[0];
}

export function reactProps(node) {
  const key = Object.keys(node).find((name) => name.startsWith("__reactProps$"));
  assert.ok(key, `expected React props on <${node.tagName}>`);
  return node[key];
}

export function clickNode(node) {
  const onClick = reactProps(node).onClick;
  assert.equal(typeof onClick, "function", `expected onClick on <${node.tagName}>`);
  onClick({ type: "click", target: node, currentTarget: node, preventDefault() {}, stopPropagation() {} });
}

export function changeNode(node, value) {
  const onChange = reactProps(node).onChange;
  assert.equal(typeof onChange, "function", `expected onChange on <${node.tagName}>`);
  onChange({ type: "change", target: { value, checked: Boolean(value) }, currentTarget: node, preventDefault() {}, stopPropagation() {} });
}

export function submitForm(node) {
  const onSubmit = reactProps(node).onSubmit;
  assert.equal(typeof onSubmit, "function", `expected onSubmit on <${node.tagName}>`);
  onSubmit({ type: "submit", target: node, currentTarget: node, preventDefault() {}, stopPropagation() {} });
}

export async function mountElement(element) {
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    root,
    async rerender(next) {
      await act(async () => {
        root.render(next);
      });
    },
    async flush(fn = async () => {}) {
      await act(async () => {
        await fn();
      });
    },
    async settle(ms = 15) {
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, ms));
      });
    },
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      container.parentNode?.removeChild(container);
    },
  };
}

export async function withMounted(element, run) {
  const mounted = await mountElement(element);
  try {
    await run(mounted);
  } finally {
    await mounted.unmount();
  }
}

/** Render `createElement(Component, props)` with shared settle/unmount helpers. */
export async function mountWith(elementOrTuple, run) {
  if (Array.isArray(elementOrTuple)) {
    const [Component, props] = elementOrTuple;
    return withMounted(createElement(Component, props), run);
  }
  return withMounted(elementOrTuple, run);
}
