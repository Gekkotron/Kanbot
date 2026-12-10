import { test } from "node:test";
import assert from "node:assert/strict";
import { nextStep, nextStepHTML } from "./next-step.js";

const now = () => new Date().toISOString();
const pr = (ci) => ({ state: "idle", pr_url: "https://github.com/o/r/pull/7", pr_number: 7, ci, updated_at: now() });
const testing = (extra = {}) => ({ id: "T-1", status: "testing", running: [], queued: [], ...extra });

test("a Testing card with a green PR asks for Review & merge", () => {
  const s = nextStep(testing({ agent: pr("success") }), false);
  assert.equal(s.kind, "merge");
  assert.equal(s.text, "Next: press Review & merge");
  assert.match(s.title, /CI is green/);
});

test("a PR with no CI to wait for also asks for Review & merge", () => {
  assert.equal(nextStep(testing({ agent: pr("none") }), false).kind, "merge");
});

test("a PR linked by hand counts as a PR", () => {
  assert.equal(nextStep(testing({ pr_url: "https://github.com/o/r/pull/8" }), false).kind, "merge", "board card");
  const t = testing({ links: [{ type: "pr", value: "https://github.com/o/r/pull/8" }] });
  assert.equal(nextStep(t, false).kind, "merge", "full card");
});

test("failing CI asks for a fix, even with Auto-merge on", () => {
  for (const auto of [false, true]) {
    const s = nextStep(testing({ agent: pr("failure") }), auto);
    assert.equal(s.kind, "fix");
    assert.equal(s.text, "Next: fix the failing CI (Fix now)");
  }
});

test("no line while the board is on it", () => {
  assert.equal(nextStep(testing({ agent: pr("pending") }), false), null, "CI still running");
  assert.equal(nextStep(testing({ agent: pr("success"), auto_review: true }), true), null, "Auto-merge will review it");
  assert.equal(nextStep(testing({ agent: pr("none"), auto_review: true }), true), null, "no CI: Auto-merge reviews it after a wait");
  assert.equal(nextStep(testing({ pr_url: "https://github.com/o/r/pull/8", auto_review: true }), true), null, "hand-linked PR, no status");
  assert.equal(nextStep(testing({ agent: pr("success"), running: ["review"] }), false), null, "review running");
  assert.equal(nextStep(testing({ agent: pr("success"), queued: [{ rule: "review", position: 1 }] }), false), null, "review queued");
  const working = { ...pr("success"), state: "working" };
  assert.equal(nextStep(testing({ agent: working, worker: { started: now() } }), false), null, "worker still working");
  assert.equal(nextStep(testing({ agent: pr("success"), archived_at: now() }), false), null, "archived");
});

test("Auto-merge on: the merge line shows when no automatic review will start", () => {
  const none = nextStep(testing({ agent: pr("none") }), true);
  assert.equal(none.kind, "merge", "a PR without CI whose automatic review already ran");
  assert.match(none.title, /already ran|paused/);
  assert.doesNotMatch(none.title, /CI is green/);
  assert.equal(nextStep(testing({ pr_url: "https://github.com/o/r/pull/8" }), true).kind, "merge", "hand-linked PR, no status");
  const spent = nextStep(testing({ agent: pr("success") }), true);
  assert.equal(spent.kind, "merge", "the automatic review already ran, or automation is paused");
  assert.equal(spent.text, "Next: press Review & merge");
  assert.match(spent.title, /already ran|paused/);
  assert.doesNotMatch(spent.title, /Auto-merge is off/);
  assert.equal(nextStep(testing({ agent: pr("pending") }), true), null, "CI still running");
});

test("Testing without a PR asks for a manual test; UAT asks for acceptance", () => {
  assert.equal(nextStep(testing(), false).text, "Next: test it, then move it to Done");
  assert.equal(nextStep({ id: "T-2", status: "uat" }, false).text, "Next: accept it and move it to Done");
});

test("other columns have no next step here", () => {
  for (const status of ["backlog", "approved", "analyst", "in_progress", "done", "blocked", "cancelled"]) {
    assert.equal(nextStep({ id: "T-3", status, agent: pr("success") }, false), null, status);
  }
});

test("the card line escapes nothing it should not and is empty without a step", () => {
  assert.equal(nextStepHTML(testing({ agent: pr("pending") }), false), "");
  const html = nextStepHTML(testing({ agent: pr("success") }), false);
  assert.match(html, /class="card__next card__next--merge"/);
  assert.match(html, /👉 Next: press Review &amp; merge/);
});
