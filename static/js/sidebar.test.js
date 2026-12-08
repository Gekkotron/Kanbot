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
