import { test } from "node:test";
import assert from "node:assert/strict";
import { autopilotProblemLabel } from "./sidebar.js";

test("a project with a problem gets the autopilot warning", () => {
  assert.equal(autopilotProblemLabel({ problem: "set KANBAN_GH_USER" }), "⚠ autopilot: set KANBAN_GH_USER");
});

test("an absent, null or empty problem means no warning", () => {
  assert.equal(autopilotProblemLabel({}), "");
  assert.equal(autopilotProblemLabel({ problem: null }), "");
  assert.equal(autopilotProblemLabel({ problem: "" }), "");
  assert.equal(autopilotProblemLabel({ problem: "   " }), "");
});

import { reorderPatches } from "./sidebar.js";

const projs = (...rows) => rows.map(([id, sort_order, archived = false]) => ({ id, sort_order, archived }));

test("moving a project renumbers the active list and patches only what changed", () => {
  const list = projs(["a", 0], ["b", 1], ["c", 2], ["d", 3]);
  assert.deepEqual(reorderPatches(list, "d", 1), [
    { id: "d", sort_order: 1 },
    { id: "b", sort_order: 2 },
    { id: "c", sort_order: 3 },
  ]);
  assert.deepEqual(reorderPatches(list, "a", 3), [
    { id: "b", sort_order: 0 },
    { id: "c", sort_order: 1 },
    { id: "d", sort_order: 2 },
    { id: "a", sort_order: 3 },
  ]);
});

test("tied or gapped sort_order values become distinct", () => {
  const list = projs(["a", 0], ["b", 0], ["c", 7]);
  assert.deepEqual(reorderPatches(list, "c", 0), [
    { id: "c", sort_order: 0 },
    { id: "a", sort_order: 1 },
    { id: "b", sort_order: 2 },
  ]);
});

test("archived projects are left alone and do not count in the index", () => {
  const list = projs(["a", 0], ["old", 1, true], ["b", 3], ["c", 4]);
  assert.deepEqual(reorderPatches(list, "c", 0), [
    { id: "c", sort_order: 0 },
    { id: "a", sort_order: 1 },
    { id: "b", sort_order: 2 },
  ]);
});

test("a drop in place, an unknown id or an archived id patches nothing", () => {
  const list = projs(["a", 0], ["b", 1], ["old", 2, true]);
  assert.deepEqual(reorderPatches(list, "a", 0), []);
  assert.deepEqual(reorderPatches(list, "zzz", 0), []);
  assert.deepEqual(reorderPatches(list, "old", 0), []);
});

test("the index is clamped to the active list", () => {
  const list = projs(["a", 0], ["b", 1]);
  assert.deepEqual(reorderPatches(list, "a", 9), [
    { id: "b", sort_order: 0 },
    { id: "a", sort_order: 1 },
  ]);
});

import { readFileSync } from "node:fs";

// The declarations of every rule whose selector list contains `selector`.
function cssRulesFor(css, selector) {
  const plain = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules = [...plain.matchAll(/([^{}]+)\{([^{}]*)\}/g)];
  return rules
    .filter(([, sel]) => sel.split(",").map(s => s.trim()).includes(selector))
    .map(([, , body]) => body);
}

test("hovering the active project keeps its active look", () => {
  const css = readFileSync(new URL("../css/sidebar.css", import.meta.url), "utf8");
  // `.proj:hover` outranks `.proj--active`: the active row needs its own hover rule.
  const bodies = cssRulesFor(css, ".proj--active:hover").join(";");
  assert.match(bodies, /background:\s*var\(--bg-panel-2\)/);
  assert.match(bodies, /color:\s*var\(--fg-strong\)/);
});

import { logoWorking } from "./sidebar.js";

test("the logo works while any worker or review job runs, in any project", () => {
  assert.equal(logoWorking({ counts: { workers: 1, jobs_running: 0 } }), true);
  assert.equal(logoWorking({ counts: { workers: 0, jobs_running: 2 } }), true);
  assert.equal(logoWorking({ counts: { workers: 0, jobs_running: 0 } }), false);
});

test("the logo rests before /api/agents has answered", () => {
  assert.equal(logoWorking(null), false);
  assert.equal(logoWorking(undefined), false);
  assert.equal(logoWorking({}), false);
});
