import { test } from "node:test";
import assert from "node:assert/strict";
import { matchesFilters } from "./filters.js";

const fresh = () => new Date().toISOString();
const card = (over = {}) => ({ id: "T-001", title: "Fix the login bug", priority: "normal", assignee: "", ...over });

test("no search and no chips matches everything", () => {
  assert.equal(matchesFilters(card(), "", new Set()), true);
});

test("search matches the id and the title, case-insensitively", () => {
  assert.equal(matchesFilters(card(), "LOGIN", new Set()), true);
  assert.equal(matchesFilters(card(), "t-001", new Set()), true);
  assert.equal(matchesFilters(card(), "payment", new Set()), false);
});

test("prio:high keeps only high priority", () => {
  const f = new Set(["prio:high"]);
  assert.equal(matchesFilters(card({ priority: "high" }), "", f), true);
  assert.equal(matchesFilters(card({ priority: "critical" }), "", f), false);
  assert.equal(matchesFilters(card(), "", f), false);
});

test("blocked and unassigned chips", () => {
  assert.equal(matchesFilters(card({ external_blocker: "waiting" }), "", new Set(["blocked"])), true);
  assert.equal(matchesFilters(card(), "", new Set(["blocked"])), false);
  assert.equal(matchesFilters(card(), "", new Set(["unassigned"])), true);
  assert.equal(matchesFilters(card({ assignee: "bob" }), "", new Set(["unassigned"])), false);
});

test("assignee:agent matches claude and agent:* assignees", () => {
  const f = new Set(["assignee:agent"]);
  assert.equal(matchesFilters(card({ assignee: "claude" }), "", f), true);
  assert.equal(matchesFilters(card({ assignee: "agent:kanban-sync" }), "", f), true);
  assert.equal(matchesFilters(card({ assignee: "bob" }), "", f), false);
  assert.equal(matchesFilters(card(), "", f), false);
});

test("assignee:<name> matches that assignee only", () => {
  const f = new Set(["assignee:bob"]);
  assert.equal(matchesFilters(card({ assignee: "bob" }), "", f), true);
  assert.equal(matchesFilters(card({ assignee: "amy" }), "", f), false);
});

test("needs-me wants a fresh question, approval or stopped worker", () => {
  const f = new Set(["needs-me"]);
  assert.equal(matchesFilters(card({ agent: { state: "question", updated_at: fresh() } }), "", f), true);
  assert.equal(matchesFilters(card({ agent: { state: "approval", updated_at: fresh() } }), "", f), true);
  assert.equal(matchesFilters(card({ agent: { state: "working", updated_at: fresh() } }), "", f), false);
  const old = new Date(Date.now() - 3600000).toISOString();
  assert.equal(matchesFilters(card({ agent: { state: "question", updated_at: old } }), "", f), false);
  assert.equal(matchesFilters(card(), "", f), false);
  const worker = { started: "2026-12-09T00:00:00Z" };
  const stopped = { state: "idle", detail: "API Error: Your computer went to sleep mid-response.", updated_at: fresh() };
  assert.equal(matchesFilters(card({ worker, agent: stopped }), "", f), true, "a stopped worker needs me");
  assert.equal(matchesFilters(card({ agent: stopped }), "", f), false, "not once the worker is released");
  assert.equal(matchesFilters(card({ worker, agent: { state: "idle", updated_at: fresh() } }), "", f), false);
});

test("chips combine with AND", () => {
  const f = new Set(["prio:high", "blocked"]);
  assert.equal(matchesFilters(card({ priority: "high", external_blocker: "x" }), "", f), true);
  assert.equal(matchesFilters(card({ priority: "high" }), "", f), false);
});
