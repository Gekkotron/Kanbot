import { test } from "node:test";
import assert from "node:assert/strict";
import {
  statusOptions, statusOptionsHTML, moveErrorText, statusEventAction, keepStatusControl, oneAtATime,
} from "./status-control.js";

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

test("a refresh keeps a held keyboard choice while the server status is unchanged", () => {
  assert.equal(keepStatusControl("in_progress", "in_progress", { pending: true, focused: false }), true);
  assert.equal(keepStatusControl("in_progress", "in_progress", { pending: true, focused: true }), true);
});

test("a refresh leaves a focused select alone while the status is unchanged, so an open dropdown stays", () => {
  assert.equal(keepStatusControl("testing", "testing", { pending: false, focused: true }), true);
  assert.equal(keepStatusControl("testing", "testing", { pending: false, focused: false }), false);
});

test("a refresh that changes the status replaces a held choice", () => {
  assert.equal(keepStatusControl("in_progress", "testing", { pending: true, focused: true }), false);
  assert.equal(keepStatusControl("in_progress", "blocked", { pending: false, focused: true }), false);
});

// A promise the test settles by hand.
function deferred() {
  let resolve, reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

test("Enter then Tab sends one move: the guard holds until the reload has finished", async () => {
  const posts = [];
  const post = deferred();
  const reload = deferred();
  const card = { id: "T-1", status: "in_progress" };
  const move = oneAtATime(async (to) => {
    posts.push({ to_status: to, expected_from: card.status });
    await post.promise;
    card.status = to;
    await reload.promise;
  });
  const enter = move("testing");
  const tabDuringPost = move("testing");
  post.resolve();
  await Promise.resolve();
  const tabDuringReload = move("testing");
  reload.resolve();
  assert.deepEqual(await Promise.all([enter, tabDuringPost, tabDuringReload]), [true, false, false]);
  assert.deepEqual(posts, [{ to_status: "testing", expected_from: "in_progress" }]);
});

test("the move guard is released after a failure, so a later move is sent", async () => {
  let calls = 0;
  const move = oneAtATime(async () => { calls += 1; if (calls === 1) throw new Error("HTTP 500"); });
  await assert.rejects(move("testing"));
  assert.equal(await move("testing"), true);
  assert.equal(calls, 2);
});
