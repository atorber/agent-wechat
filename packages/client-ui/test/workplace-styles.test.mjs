import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SRC_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../src");
const TODAY_CSS = resolve(SRC_ROOT, "workplace/workplace-today-view.css");
const COPILOT_CSS = resolve(SRC_ROOT, "apps/assistant/workplace-assistant-view.css");
const STYLESHEETS = [
  ["Today", TODAY_CSS],
  ["Copilot", COPILOT_CSS],
];

/** Strip comments and return every `{ selector, body }` rule, descending into at-rules. */
function parseCssRules(cssText) {
  const source = cssText.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules = [];
  let i = 0;
  let start = 0;

  while (i < source.length) {
    const ch = source[i];
    if (ch === '"' || ch === "'") {
      const quote = ch;
      i += 1;
      while (i < source.length && source[i] !== quote) {
        if (source[i] === "\\") i += 1;
        i += 1;
      }
      i += 1;
      continue;
    }
    if (ch === ";") {
      start = i + 1;
      i += 1;
      continue;
    }
    if (ch === "{") {
      const prelude = source.slice(start, i).trim();
      let depth = 1;
      let j = i + 1;
      while (j < source.length && depth > 0) {
        const c = source[j];
        if (c === '"' || c === "'") {
          const quote = c;
          j += 1;
          while (j < source.length && source[j] !== quote) {
            if (source[j] === "\\") j += 1;
            j += 1;
          }
        } else if (c === "{") {
          depth += 1;
        } else if (c === "}") {
          depth -= 1;
          if (depth === 0) break;
        }
        j += 1;
      }
      const body = source.slice(i + 1, j);
      if (prelude.startsWith("@")) {
        if (!/^@(keyframes|font-face|property)\b/i.test(prelude)) {
          for (const child of parseCssRules(body)) {
            rules.push({ ...child, context: [...child.context, prelude] });
          }
        }
      } else if (prelude) {
        for (const selector of splitTopLevel(prelude, ",")) {
          if (selector) rules.push({ context: [], selector, body });
        }
      }
      i = j + 1;
      start = i;
      continue;
    }
    i += 1;
  }
  return rules;
}

function splitTopLevel(input, delimiter) {
  const parts = [];
  let paren = 0;
  let bracket = 0;
  let start = 0;
  for (let i = 0; i < input.length; i += 1) {
    const ch = input[i];
    if (ch === "(") paren += 1;
    else if (ch === ")") paren = Math.max(0, paren - 1);
    else if (ch === "[") bracket += 1;
    else if (ch === "]") bracket = Math.max(0, bracket - 1);
    else if (ch === delimiter && paren === 0 && bracket === 0) {
      parts.push(input.slice(start, i).trim());
      start = i + 1;
    }
  }
  parts.push(input.slice(start).trim());
  return parts.filter(Boolean);
}

function declarations(body) {
  const out = [];
  for (const part of splitTopLevel(body, ";")) {
    const colon = part.indexOf(":");
    if (colon <= 0) continue;
    const property = part.slice(0, colon).trim().toLowerCase();
    const value = part
      .slice(colon + 1)
      .replace(/!important\b/i, "")
      .trim()
      .toLowerCase();
    if (property && value) out.push([property, value]);
  }
  return out;
}

test("Today and Copilot stylesheets have no keyframes and define dark, narrow, coarse and reduced-motion treatments", () => {
  for (const [label, file] of STYLESHEETS) {
    const css = readFileSync(file, "utf8");
    assert.equal(/@keyframes\b/.test(css), false, `${label} CSS must not declare @keyframes`);
    assert.match(css, /(?:^|[\s,])\.dark(?:\s|[{,.:])/, `${label} CSS must include dark-theme rules`);
    assert.match(css, /@media\s*\(max-width:\s*720px\)/, `${label} CSS must include the narrow layout`);
    assert.match(css, /@media\s*\(pointer:\s*coarse\)/, `${label} CSS must include coarse-pointer sizing`);
    assert.match(css, /@media\s*\(prefers-reduced-motion:\s*reduce\)/, `${label} CSS must include reduced motion`);
  }
});

test("every hover selector in the Workplace stylesheets is guarded against disabled controls", () => {
  const unguarded = [];
  for (const [label, file] of STYLESHEETS) {
    for (const rule of parseCssRules(readFileSync(file, "utf8"))) {
      if (!rule.selector.includes(":hover")) continue;
      if (!rule.selector.includes(":hover:not(:disabled)")) unguarded.push(`${label}: ${rule.selector}`);
    }
  }
  assert.deepEqual(unguarded, [], "hover rules must use :hover:not(:disabled)");
});

test("Copilot send and stop buttons keep explicit desktop and coarse-pointer geometry", () => {
  const rules = parseCssRules(readFileSync(COPILOT_CSS, "utf8"));
  const send = ".workplace-copilot .icon-btn.assistant-send-btn";
  const stop = ".workplace-copilot .icon-btn.assistant-stop-btn";
  const geometry = (selector, context = []) => rules.filter((rule) => rule.selector === selector && rule.context.join("\n") === context.join("\n"));

  for (const selector of [send, stop]) {
    const base = geometry(selector);
    assert.ok(base.length >= 1, `expected a base rule for ${selector}`);
    const merged = new Map(base.flatMap((rule) => declarations(rule.body)));
    assert.equal(merged.get("width"), "36px", `${selector} width`);
    assert.equal(merged.get("height"), "36px", `${selector} height`);
    assert.equal(merged.get("padding"), "0", `${selector} padding`);
    assert.equal(merged.get("flex-shrink"), "0", `${selector} flex-shrink`);

    const coarse = geometry(selector, ["@media (pointer: coarse)"]);
    assert.ok(coarse.length >= 1, `expected a coarse-pointer rule for ${selector}`);
    const coarseMap = new Map(coarse.flatMap((rule) => declarations(rule.body)));
    assert.equal(coarseMap.get("width"), "44px", `${selector} coarse width`);
    assert.equal(coarseMap.get("height"), "44px", `${selector} coarse height`);
  }
});

test("Today stylesheet always gives danger tokens a fallback value", () => {
  const css = readFileSync(TODAY_CSS, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const missing = [...css.matchAll(/var\(\s*(--danger(?:-soft)?)\s*([,)])/g)]
    .filter((match) => match[2] === ")")
    .map((match) => `line near: ${css.slice(Math.max(0, match.index - 30), match.index + match[0].length + 10).trim()}`);
  assert.deepEqual(missing, [], "--danger and --danger-soft uses must have fallbacks");
});
