// The Kanbot logo (T-409): a K made of three cards (backlog stem, red card in progress,
// green card done). The sidebar copy assembles once on load and its red card lifts while
// agents work. A static check of the markup and CSS, since the logo lives there.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const css = read("css/sidebar.css").replace(/\/\*[\s\S]*?\*\//g, "");
// The reduced-motion block, and the stylesheet without it: the rules everyone else gets.
const reduced = css.match(/@media\s*\(prefers-reduced-motion:\s*reduce\)\s*\{([\s\S]*?\})\s*\}/);
const base = reduced ? css.replace(reduced[0], "") : css;
const html = read("index.html");
const svg = read("img/logo.svg");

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

const keyframes = (name) => new RegExp(`@keyframes\\s+${name}\\s*\\{`).test(css);
// The animations of an `animation` value: split on commas outside cubic-bezier(...).
const layers = (animation) => (animation || "").split(/,(?![^(]*\))/).map((a) => a.trim());
const names = (animation) => layers(animation).map((a) => a.split(/\s+/)[0]);

test("the logo file is the K of three cards, with no robot left", () => {
  for (const fill of ["#F4F7FB", "#F10D30", "#1FA171"]) assert.match(svg, new RegExp(`fill="${fill}"`));
  assert.equal((svg.match(/<rect /g) || []).length, 4, "tile + three cards");
  assert.doesNotMatch(svg, /<circle|antenna|smile/i);
  assert.doesNotMatch(svg, /animation|@keyframes/, "tab icons stay still");
});

test("the sidebar logo has the stem, the card done and the card in progress, in that order", () => {
  const mark = html.match(/<svg class="brand__mark"[\s\S]*?<\/svg>/);
  assert.ok(mark, "index.html has the inline sidebar logo");
  const order = [...mark[0].matchAll(/<g class="(brand__[a-z]+)"/g)].map((m) => m[1]);
  assert.deepEqual(order, ["brand__stem", "brand__done", "brand__doing"]);
  assert.match(mark[0], /id="brand-mark"/);
});

test("the red card follows the profile accent", () => {
  assert.equal(decls(css, ".brand__doing").fill, "var(--red)");
  assert.equal(decls(css, ".brand__done").fill, "var(--green)");
});

test("the three cards assemble once on load", () => {
  for (const part of ["stem", "done", "doing"]) {
    const a = decls(base, `.brand__${part}`).animation;
    assert.ok(a, `.brand__${part} has an animation`);
    assert.match(a, /\bboth\b/, `.brand__${part} holds its first frame until it starts`);
    assert.doesNotMatch(a, /infinite/, `.brand__${part} plays once`);
    const name = names(a)[0];
    assert.ok(keyframes(name), `@keyframes ${name} exists`);
  }
});

test("the red card lifts in a loop only while agents work, after its entrance", () => {
  const a = decls(base, ".brand__mark.is-working .brand__doing").animation;
  assert.ok(a, "a working rule exists");
  const [enter, work] = names(a);
  assert.equal(enter, names(decls(base, ".brand__doing").animation)[0], "keeps the entrance");
  assert.ok(keyframes(work), `@keyframes ${work} exists`);
  assert.match(layers(a)[1], /infinite/);
});

test("no hover effect on the logo", () => {
  assert.doesNotMatch(css, /\.brand__mark[^{,]*:hover/);
});

test("reduced motion turns every logo animation off", () => {
  const block = reduced;
  assert.ok(block, "sidebar.css has a reduced-motion block");
  assert.equal(decls(block[1], ".brand__mark *").animation, "none");
  // A media query adds no specificity: the working rule (three classes) beats
  // `.brand__mark *`, so the block has to name it, and come after it.
  const working = ".brand__mark.is-working .brand__doing";
  assert.equal(decls(block[1], working).animation, "none", "the working loop is off too");
  assert.ok(css.indexOf(working) < block.index, "the override comes after the working rule");
});
