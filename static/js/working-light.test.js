// The working-card light follows the theme style (T-403): a static check of the CSS,
// since the colours live there and not in JS.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const css = (name) => readFileSync(new URL(`../css/${name}`, import.meta.url), "utf8")
  .replace(/\/\*[\s\S]*?\*\//g, "");

// Declarations of every rule whose selector list contains `selector` exactly.
function decls(text, selector) {
  const out = {};
  for (const m of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const sels = m[1].split(",").map((s) => s.trim().replace(/\s+/g, " "));
    if (!sels.includes(selector)) continue;
    for (const d of m[2].split(";")) {
      const i = d.indexOf(":");
      if (i > 0) out[d.slice(0, i).trim()] = d.slice(i + 1).trim();
    }
  }
  return out;
}

// #RRGGBB whose every channel is light: it would vanish on a white card.
const nearWhite = (hex) => hex.slice(1).match(/../g).every((c) => parseInt(c, 16) >= 0xD0);

const effects = css("card-effects.css");
const DARK = ":root:not([data-theme=\"light\"])";
const TRACE = ["--trace-color", "--trace-tail", "--trace-base", "--trace-glow"];

test("the standard theme keeps its blue light, in dark and light", () => {
  const light = decls(effects, ".card");
  const dark = decls(effects, `${DARK} .card`);
  for (const v of TRACE) {
    assert.ok(light[v], `light .card sets ${v}`);
    assert.ok(dark[v], `dark .card sets ${v}`);
  }
  assert.equal(light["--trace-color"], "#2F6FE0");
});

for (const profile of ["cyberpunk", "horizon"]) {
  test(`${profile} sets its own working-light colours`, () => {
    const p = decls(effects, `[data-profile="${profile}"] .card`);
    for (const v of TRACE) assert.ok(p[v], `${profile} sets ${v}`);
    const standard = decls(effects, ".card");
    assert.notEqual(p["--trace-color"], standard["--trace-color"]);
    // The band is drawn inside the white/cream card there: a near-white head would vanish.
    const dark = decls(effects, `${DARK}[data-profile="${profile}"] .card`);
    const head = dark["--trace-color"] ?? p["--trace-color"];
    assert.ok(!nearWhite(head), `${profile} dark head must be saturated, got ${head}`);
  });

  test(`${profile} gives the Agents light its own colour`, () => {
    // The dark rule must out-rank `${DARK} .agents-btn`, so it carries the same prefix.
    for (const prefix of [`[data-profile="${profile}"]`, `${DARK}[data-profile="${profile}"]`]) {
      for (const el of [".agents-btn", ".proj__running"]) {
        const sel = `${prefix} ${el}`;
        assert.ok(decls(effects, sel)["--agents-light"], `${sel} sets --agents-light`);
      }
    }
  });
}

test("the working glow breathes with opacity only, in step with the lap", () => {
  const glow = decls(effects, ".card.is-working::after");
  assert.match(glow.animation ?? "", /card-breathe/);
  assert.match(glow.animation ?? "", /var\(--trace-duration\)/);
  const kf = effects.match(/@keyframes card-breathe\s*\{([\s\S]*?)\n\}/);
  assert.ok(kf, "card-breathe keyframes exist");
  const props = [...kf[1].matchAll(/([a-z-]+)\s*:/g)].map((m) => m[1]);
  assert.deepEqual([...new Set(props)], ["opacity"]);
});

test("reduced motion stops the glow too", () => {
  const rail = css("task-rail.css");
  const block = rail.match(/@media \(prefers-reduced-motion: reduce\)\s*\{([\s\S]*?)\n\}/g)
    .join("\n");
  assert.match(block, /\.card\.is-working::after\s*\{[^}]*animation:\s*none/);
});

test("popups stay white: modal rules never use the working-light colours", () => {
  for (const name of ["modal-forms.css", "task-detail.css"]) {
    assert.doesNotMatch(css(name), /--trace-|card-breathe/, `${name} is untouched`);
  }
});
