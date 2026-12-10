import { test } from "node:test";
import assert from "node:assert/strict";
import {
  oneLine, taskPatch, assigneeChange, taskUrl, isStaleReload, approveErrorText, archiveToast,
  statusOptions, statusOptionsHTML, moveErrorText, statusEventAction,
} from "./task-modal.js";

test("oneLine joins wrapped lines with one space and trims", () => {
  assert.equal(oneLine("  Fix the\n   login bug \n"), "Fix the login bug");
  assert.equal(oneLine("a \r\n b"), "a b");
  assert.equal(oneLine("plain"), "plain");
});

test("the save payload one-lines the title and the blocker, keeps prose as typed", () => {
  const fields = {
    title: "Fix\nit ", description: "line 1\nline 2\n", acceptance: " ok ",
    priority: "high", size: "S", blocker: " waiting\non CI ",
  };
  assert.deepEqual(taskPatch(fields), {
    title: "Fix it", description: "line 1\nline 2\n", acceptance: " ok ",
    priority: "high", size: "S", external_blocker: "waiting on CI",
  });
});

test("an empty blocker is sent as an empty string, which clears it", () => {
  const p = taskPatch({ title: "t", description: "", acceptance: "", priority: "normal", size: "M", blocker: "  " });
  assert.equal(p.external_blocker, "");
});

test("the assignee is only sent when it changed", () => {
  assert.equal(assigneeChange("bob", " bob "), null);
  assert.equal(assigneeChange(null, ""), null);
  assert.equal(assigneeChange(undefined, "  "), null);
  assert.deepEqual(assigneeChange(null, " alice "), { assignee: "alice" });
});

test("clearing the assignee sends null", () => {
  assert.deepEqual(assigneeChange("bob", "  "), { assignee: null });
});

test("a card link encodes the card id", () => {
  assert.equal(taskUrl("kanbot", "T-1"), "/p/kanbot/t/T-1");
  assert.equal(taskUrl("kanbot", "T 1/x"), "/p/kanbot/t/T%201%2Fx");
});

test("a reload answer older than the last open or the card shown is dropped", () => {
  assert.equal(isStaleReload(5, 3, 4), false);
  assert.equal(isStaleReload(3, 3, 3), false);
  assert.equal(isStaleReload(2, 3, 1), true);
  assert.equal(isStaleReload(4, 3, 5), true);
});

test("an approve refused because the card moved says so", () => {
  assert.equal(approveErrorText("T-1", new Error("HTTP 409: moved")), "T-1 was moved meanwhile, not approved");
  assert.equal(approveErrorText("T-1", new Error("HTTP 500: boom")), "Error: HTTP 500: boom");
});

test("the archive toast says which way the card went", () => {
  assert.equal(archiveToast({ id: "T-1", archived_at: null }), "T-1 archived");
  assert.equal(archiveToast({ id: "T-1", archived_at: "2026-01-01T00:00:00Z" }), "T-1 restored to the board");
});

test("the status control lists the board's columns in order", () => {
  const cols = [{ id: "backlog", title: "Backlog" }, { id: "testing", title: "Testing" }];
  assert.deepEqual(statusOptions(cols, "testing"), cols);
});

test("a status the board does not show is still offered, so the control shows it", () => {
  const cols = [{ id: "backlog", title: "Backlog" }];
  assert.deepEqual(statusOptions(cols, "cancelled"), [...cols, { id: "cancelled", title: "Cancelled" }]);
  assert.deepEqual(statusOptions(cols, "odd"), [...cols, { id: "odd", title: "odd" }]);
});

test("before the board has loaded the control falls back to every known status", () => {
  const opts = statusOptions(undefined, "backlog");
  assert.equal(opts[0].id, "backlog");
  assert.ok(opts.some((o) => o.id === "done" && o.title === "Done"));
});

test("the status options mark the current one and escape titles", () => {
  const html = statusOptionsHTML([{ id: "a", title: "<A>" }, { id: "b", title: "B" }], "b");
  assert.equal(html, '<option value="a">&lt;A&gt;</option><option value="b" selected>B</option>');
});

test("a move refused because the card moved meanwhile says so", () => {
  assert.equal(moveErrorText("T-1", new Error("HTTP 409: moved")), "T-1 was moved meanwhile, not moved");
  assert.equal(moveErrorText("T-1", new Error("HTTP 500: boom")), "Error: HTTP 500: boom");
});

test("a keyboard change of the status is held, not sent as a move", () => {
  assert.equal(statusEventAction("change", { keyed: true }), "hold");
  assert.equal(statusEventAction("keydown", { key: "ArrowDown" }), null);
  assert.equal(statusEventAction("keydown", { key: "t" }), null);
});

test("a held status moves the card on Enter or blur, and Escape puts it back", () => {
  assert.equal(statusEventAction("keydown", { key: "Enter" }), "commit");
  assert.equal(statusEventAction("blur"), "commit");
  assert.equal(statusEventAction("keydown", { key: "Escape" }), "revert");
});

test("a pick with the pointer moves the card at once", () => {
  assert.equal(statusEventAction("change", { keyed: false }), "commit");
});
