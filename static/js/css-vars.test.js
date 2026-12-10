// Static checks of the stylesheets' custom properties (T-463): a var() whose variable
// is never defined, with no literal fallback, resolves to nothing. For a background
// that means transparent, which is how the review menu let the Worker section show
// through it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";

const dir = new URL("../css/", import.meta.url);
const sheets = readdirSync(dir)
  .filter((f) => f.endsWith(".css"))
  .map((f) => [f, readFileSync(new URL(f, dir), "utf8").replace(/\/\*[\s\S]*?\*\//g, "")]);

// Set from JS on an element's style, not in a stylesheet.
const SET_BY_JS = new Set(["--trace-delay"]);

const defined = new Set(
  sheets.flatMap(([, css]) => [...css.matchAll(/(--[\w-]+)\s*:/g)].map((m) => m[1])),
);

// The text inside the parentheses that open at `open` (the index of "(").
function inner(css, open) {
  let depth = 0;
  for (let i = open; i < css.length; i++) {
    if (css[i] === "(") depth++;
    else if (css[i] === ")" && --depth === 0) return css.slice(open + 1, i);
  }
  return css.slice(open + 1);
}

// Whether `var(...)`'s body resolves: its variable exists, or its fallback does.
function resolves(body) {
  const comma = body.indexOf(",");
  const name = (comma < 0 ? body : body.slice(0, comma)).trim();
  if (defined.has(name) || SET_BY_JS.has(name)) return true;
  if (comma < 0) return false;
  const fallback = body.slice(comma + 1).trim();
  if (!fallback.startsWith("var(")) return fallback.length > 0;
  return resolves(inner(fallback, 3));
}

test("every var() resolves to a defined variable or a literal fallback", () => {
  const broken = [];
  for (const [file, css] of sheets) {
    let end = 0; // a var() nested in a fallback was checked with its outer one
    for (const m of css.matchAll(/var\(/g)) {
      if (m.index < end) continue;
      const body = inner(css, m.index + 3);
      end = m.index + 4 + body.length;
      if (!resolves(body)) broken.push(`${file}: var(${body})`);
    }
  }
  assert.deepEqual(broken, []);
});

test("the resolver itself tells defined, fallback and missing apart", () => {
  assert.equal(resolves("--card-bg"), true);
  assert.equal(resolves("--nope, #fff"), true);
  assert.equal(resolves("--nope, var(--card-bg)"), true);
  assert.equal(resolves("--nope"), false);
  assert.equal(resolves("--nope, var(--also-nope)"), false);
});
