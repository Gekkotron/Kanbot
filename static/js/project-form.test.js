import { test } from "node:test";
import assert from "node:assert/strict";
import {
  projIdSlug, parseMaxWorkers, parseRefillMin, parseGhUser, validateProjForm, createExtraPatch, sourceLabel,
  localImportText, planNewText, defaultWorkerCap,
} from "./project-form.js";

const form = (over = {}) => ({
  name: "Kanbot", id: "kanbot", path: "/srv/kanbot", maxWorkersRaw: "", refillMinRaw: "5",
  tab: "new", selectedCount: 0, editing: false, ...over,
});
const MW_ERROR = "Max workers: a whole number from 1 to 20, or empty";
const RM_ERROR = "Auto-refill minimum: a whole number from 1 to 50";
const PATH_ERROR = 'First specify the project directory (field "Project directory")';

test("the id slug is lowercase words joined by dashes, at most 32 characters", () => {
  assert.equal(projIdSlug("My Cool Project!"), "my-cool-project");
  assert.equal(projIdSlug("  --Agent  Kanban--  "), "agent-kanban");
  assert.equal(projIdSlug("x".repeat(40)), "x".repeat(32));
});

test("no slug when the name does not start with a letter", () => {
  assert.equal(projIdSlug("2048 game"), "");
  assert.equal(projIdSlug("Élan"), "lan");
  assert.equal(projIdSlug("***"), "");
});

test("max workers is empty or a whole number from 1 to 20", () => {
  assert.deepEqual(parseMaxWorkers(""), { value: null });
  assert.deepEqual(parseMaxWorkers("  "), { value: null });
  assert.deepEqual(parseMaxWorkers(" 3 "), { value: 3 });
  assert.deepEqual(parseMaxWorkers("20"), { value: 20 });
  for (const bad of ["0", "21", "2.5", "abc", "-1"]) {
    assert.deepEqual(parseMaxWorkers(bad), { error: MW_ERROR }, bad);
  }
});

test("the auto-refill minimum is a whole number from 1 to 50, empty meaning 5", () => {
  assert.deepEqual(parseRefillMin(""), { value: 5 });
  assert.deepEqual(parseRefillMin(" 12 "), { value: 12 });
  assert.deepEqual(parseRefillMin("50"), { value: 50 });
  for (const bad of ["0", "51", "2.5", "abc"]) {
    assert.deepEqual(parseRefillMin(bad), { error: RM_ERROR }, bad);
  }
});

test("a valid new project passes with its max workers and refill minimum", () => {
  assert.deepEqual(validateProjForm(form()), { maxWorkers: null, refillMin: 5 });
  assert.deepEqual(validateProjForm(form({ maxWorkersRaw: "4", refillMinRaw: "8" })),
    { maxWorkers: 4, refillMin: 8 });
});

test("then the refill minimum, after max workers", () => {
  assert.deepEqual(validateProjForm(form({ refillMinRaw: "0" })),
    { error: RM_ERROR, focus: "#p-refill-min" });
  assert.deepEqual(validateProjForm(form({ maxWorkersRaw: "99", refillMinRaw: "0" })),
    { error: MW_ERROR, focus: "#p-max-workers" });
});

test("the name is checked first", () => {
  assert.deepEqual(validateProjForm(form({ name: "", id: "", path: "", maxWorkersRaw: "99" })),
    { error: "Name is required", focus: null });
});

test("then max workers", () => {
  assert.deepEqual(validateProjForm(form({ path: "", maxWorkersRaw: "99" })),
    { error: MW_ERROR, focus: "#p-max-workers" });
});

test("the new and local plan sources need a project directory", () => {
  assert.deepEqual(validateProjForm(form({ path: "", id: "" })), { error: PATH_ERROR, focus: "#p-path" });
  assert.deepEqual(validateProjForm(form({ path: "", tab: "local" })), { error: PATH_ERROR, focus: "#p-path" });
  assert.deepEqual(validateProjForm(form({ path: "", tab: "none" })), { maxWorkers: null, refillMin: 5 });
});

test("local plan files need at least one ticked file", () => {
  assert.deepEqual(validateProjForm(form({ tab: "local", id: "" })),
    { error: "Tick at least one plan file", focus: null });
  assert.deepEqual(validateProjForm(form({ tab: "local", selectedCount: 2 })), { maxWorkers: null, refillMin: 5 });
});

test("a new project needs a well-formed id, checked last", () => {
  assert.deepEqual(validateProjForm(form({ id: "" })), { error: "ID is required", focus: null });
  for (const bad of ["K", "Kanbot", "1abc", "a_b", "a".repeat(33)]) {
    assert.deepEqual(validateProjForm(form({ id: bad })),
      { error: "ID: latin lowercase, 2-32 characters", focus: null }, bad);
  }
  assert.deepEqual(validateProjForm(form({ id: "a-1" })), { maxWorkers: null, refillMin: 5 });
});

test("an edited project keeps its id, so the id is not checked", () => {
  assert.deepEqual(validateProjForm(form({ id: "", editing: true })), { maxWorkers: null, refillMin: 5 });
});

test("a new project sends extra settings only when they differ from the defaults", () => {
  assert.equal(createExtraPatch(null, "normal"), null);
  assert.equal(createExtraPatch(null, "normal", { on: false, min: 5 }), null);
  assert.deepEqual(createExtraPatch(null, "high"), { priority: "high" });
  assert.deepEqual(createExtraPatch(3, "normal"), { priority: "normal", max_workers: 3 });
  assert.deepEqual(createExtraPatch(null, "normal", { on: true, min: 5 }),
    { priority: "normal", auto_refill: true, refill_min: 5 });
  assert.deepEqual(createExtraPatch(null, "normal", { on: false, min: 9 }),
    { priority: "normal", auto_refill: false, refill_min: 9 });
});

test("a new project sends its launcher only when it is not super.engineering", () => {
  const off = { on: false, min: 5 };
  assert.equal(createExtraPatch(null, "normal", off, "se"), null);
  assert.deepEqual(createExtraPatch(null, "normal", off, "orca"),
    { priority: "normal", launcher: "orca" });
  assert.deepEqual(createExtraPatch(2, "high", off, "orca"),
    { priority: "high", max_workers: 2, launcher: "orca" });
});

test("the current source names its plan files and last sync", () => {
  assert.equal(sourceLabel({ type: "plan_md", config: { files: ["PLAN.md", "TODO.md"] } }),
    "Plan files (2): PLAN.md, TODO.md");
  assert.equal(sourceLabel({ type: "plan_md", config: { file: "PLAN.md" }, last_sync_at: "2026-03-04T05:06:07Z" }),
    "Plan files (1): PLAN.md · sync: 03-04 05:06");
  assert.equal(sourceLabel({ type: "plan_md", config: {} }), "Plan: {}");
  assert.equal(sourceLabel({ type: "github", config: { repo: "o/r" } }), 'github: {"repo":"o/r"}');
});

test("the source results read well in the toast", () => {
  assert.equal(planNewText("/srv/kanbot/docs/PLAN.md"), "created PLAN.md");
  assert.equal(localImportText(2, { created: 5, skipped: 1 }), "imported from 2 file(s): 5 created, 1 skipped");
  assert.equal(localImportText(1, undefined), "imported from 1 file(s): 0 created, 0 skipped");
});

test("the worker-limit default is auto_agents_max while auto agents are on", () => {
  assert.equal(defaultWorkerCap({ max_workers_per_project: 2, auto_agents: true, auto_agents_max: 8 }), 8);
  assert.equal(defaultWorkerCap({ max_workers_per_project: 2, auto_agents: false, auto_agents_max: 8 }), 2);
  assert.equal(defaultWorkerCap({ max_workers_per_project: 3 }), 3);
});

test("the GitHub account is a login or empty for the board's default", () => {
  assert.deepEqual(parseGhUser(""), { value: "" });
  assert.deepEqual(parseGhUser("  alt-bot "), { value: "alt-bot" });
  assert.deepEqual(parseGhUser(undefined), { value: "" });
  assert.deepEqual(parseGhUser("jdoe_acme"), { value: "jdoe_acme" });
  for (const bad of ["a b", "-x", "x-", "a--b", "_x", "x_", "$(id)", "x".repeat(40)]) {
    assert.ok(parseGhUser(bad).error, bad);
  }
});

test("a new project sends its GitHub account only when one is given", () => {
  const off = { on: false, min: 5 };
  assert.equal(createExtraPatch(null, "normal", off, "se", ""), null);
  assert.deepEqual(createExtraPatch(null, "normal", off, "se", "alt"),
    { priority: "normal", gh_user: "alt" });
});
