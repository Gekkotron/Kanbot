import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { reviewActions, reviewBody, prefillBrief } from "./review-menu.js";

const PR = "https://github.com/bot/r/pull/7";
const card = (status, extra = {}) => ({ id: "T-1", status, links: [{ type: "pr", value: PR }], ...extra });
const idle = { running: [], queued: [] };
const running = { running: ["review"], queued: [] };
const queued = { running: [], queued: [{ rule: "review", position: 1 }] };

test("the section shows for any open card with a PR", () => {
  for (const s of ["testing", "in_progress", "blocked", "uat"]) {
    assert.equal(reviewActions(card(s), idle, false).show, true, s);
  }
  assert.equal(reviewActions({ ...card("testing"), links: [] }, idle, false).show, false);
  assert.equal(reviewActions(card("testing", { agent: { pr_url: PR }, links: [] }), idle, false).show, true);
  assert.equal(reviewActions(card("testing", { archived_at: "2026-12-01" }), idle, false).show, false);
  assert.equal(reviewActions(card("done"), idle, false).show, false);
});

test("a Testing card with no job can do everything", () => {
  const a = reviewActions(card("testing"), idle, false);
  assert.deepEqual([a.merge.enabled, a.review.enabled, a.fix.enabled], [true, true, true]);
});

test("outside Testing only Force unlocks review and fix, and merging stays off", () => {
  const off = reviewActions(card("in_progress"), idle, false);
  assert.deepEqual([off.merge.enabled, off.review.enabled, off.fix.enabled], [false, false, false]);
  assert.match(off.review.why, /tick Force/);
  const on = reviewActions(card("in_progress"), idle, true);
  assert.deepEqual([on.merge.enabled, on.review.enabled, on.fix.enabled], [false, true, true]);
  assert.equal(on.merge.why, "Merging needs the card in Testing");
});

test("a queued or running review blocks everything until Force replaces it", () => {
  for (const [job, word] of [[running, "running"], [queued, "queued"]]) {
    const a = reviewActions(card("testing"), job, false);
    assert.deepEqual([a.merge.enabled, a.review.enabled, a.fix.enabled], [false, false, false]);
    assert.match(a.merge.why, new RegExp(word));
    const f = reviewActions(card("testing"), job, true);
    assert.deepEqual([f.merge.enabled, f.review.enabled, f.fix.enabled], [true, true, true]);
  }
  assert.equal(reviewActions(card("testing"), running, false).busy, true);
  assert.equal(reviewActions(card("testing"), queued, false).waiting, true);
  assert.equal(reviewActions(card("testing"), undefined, false).merge.enabled, true);
});

test("a plain Review & merge sends no body; the rest say what they want", () => {
  assert.equal(reviewBody("merge", false), undefined);
  assert.deepEqual(reviewBody("merge", true), { mode: "merge", force: true });
  assert.deepEqual(reviewBody("review", false), { mode: "review", force: false });
  assert.deepEqual(reviewBody("fix", true, "  do it \n"), { mode: "fix", force: true, brief: "do it" });
});

test("Fix now starts from the last review's important findings", () => {
  const history = [
    { action: "comment", comment: "🔍 review round 1:\n[important] a.rs:3 — old" },
    { action: "move", comment: "🔧 fix round 1:\nfix" },
    { action: "comment", comment: "🔍 review round 2:\n[important] b.rs:9 — boom\n[nit] c.rs — style" },
    { action: "comment", comment: "looks fine to me" },
  ];
  assert.equal(
    prefillBrief(card("testing", { history })),
    "Fix these blocking review findings on this PR:\n[important] b.rs:9 — boom",
  );
});

test("a clean last review falls back to the failing CI, then to nothing", () => {
  const history = [
    { action: "comment", comment: "🔍 review round 1:\n[important] a.rs:3 — old" },
    { action: "comment", comment: "🔍 review round 2: clean" },
  ];
  assert.equal(prefillBrief(card("testing", { history })), "");
  assert.match(prefillBrief(card("testing", { history, agent: { ci: "failure" } })), /^CI is failing on this PR/);
  assert.equal(prefillBrief(card("testing")), "");
});

// The menu opens over the card detail's white surface, so it takes the card's colours,
// not the sidebar's panel ones (T-463: it was transparent, and its text near-white in dark).
test("the review menu is drawn opaque, in the card's colours", () => {
  const css = readFileSync(new URL("../css/card-effects.css", import.meta.url), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "");
  const decls = (selector) => {
    const out = {};
    for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      if (!m[1].split(",").map((s) => s.trim()).includes(selector)) continue;
      for (const d of m[2].split(";")) {
        const i = d.indexOf(":");
        if (i > 0) out[d.slice(0, i).trim()] = d.slice(i + 1).trim();
      }
    }
    return out;
  };
  const menu = decls(".split__menu");
  assert.equal(menu.background, "var(--card-bg)");
  assert.equal(menu.border, "1px solid var(--card-line)");
  assert.equal(decls(".split__item").color, "var(--text)");
  assert.equal(decls(".split__item small").color, "var(--muted)");
  assert.equal(decls(".split__item:hover:not(:disabled)").background, "var(--card-bg-2)");
});

test("a reviewer makes even a plain merge carry a body", () => {
  assert.equal(reviewBody("merge", false, "", ""), undefined);
  assert.equal(reviewBody("merge", false, "", undefined), undefined);
  assert.deepEqual(reviewBody("merge", false, "", "codex"), { mode: "merge", force: false, reviewer: "codex" });
  assert.deepEqual(reviewBody("review", true, "", "groq"), { mode: "review", force: true, reviewer: "groq" });
  assert.deepEqual(reviewBody("fix", false, " x ", "gemini"),
    { mode: "fix", force: false, reviewer: "gemini", brief: "x" });
  assert.deepEqual(reviewBody("review", false, "", ""), { mode: "review", force: false });
});
