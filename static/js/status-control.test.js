import { test } from "node:test";
import assert from "node:assert/strict";
import {
  statusOptions, statusOptionsHTML, moveErrorText, statusEventAction, keepStatusControl, oneAtATime, statusMover,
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
  assert.equal(keepStatusControl("in_progress", "in_progress", { value: "testing", held: "testing", focused: false }), true);
  assert.equal(keepStatusControl("in_progress", "in_progress", { value: "testing", held: "testing", focused: true }), true);
});

test("a refresh leaves a focused select alone while the status is unchanged, so an open dropdown stays", () => {
  assert.equal(keepStatusControl("testing", "testing", { value: "testing", held: null, focused: true }), true);
  assert.equal(keepStatusControl("testing", "testing", { value: "testing", held: null, focused: false }), false);
});

test("a refresh keeps the move in flight shown while its POST runs", () => {
  assert.equal(keepStatusControl("in_progress", "in_progress", { value: "testing", held: "testing", focused: true }), true);
});

test("a refresh repaints a focused select showing a status it does not hold", () => {
  // A pointer pick dropped while another move runs: shown, but never sent.
  assert.equal(keepStatusControl("testing", "testing", { value: "blocked", held: null, focused: true }), false);
  assert.equal(keepStatusControl("in_progress", "in_progress", { value: "blocked", held: "testing", focused: true }), false);
});

test("a refresh that changes the status replaces a held choice", () => {
  assert.equal(keepStatusControl("in_progress", "testing", { value: "testing", held: "testing", focused: true }), false);
  assert.equal(keepStatusControl("in_progress", "blocked", { value: "in_progress", held: null, focused: true }), false);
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

// The dialog as statusMover sees it: the open card, the painted control, posts,
// toasts and reloads, each POST and reload settled by the test.
function fakeDialog(card) {
  const d = { open: card, painted: [], posts: [], toasts: [], reloads: [], pending: [] };
  d.io = {
    open: () => d.open,
    paint: (s) => d.painted.push(s),
    toast: (text, kind) => d.toasts.push(kind ? `${kind}: ${text}` : text),
    post: (t, to) => {
      d.posts.push({ id: t.id, to_status: to, expected_from: t.status });
      const p = deferred();
      d.pending.push(p);
      return p.promise;
    },
    reload: (id) => {
      d.reloads.push(id);
      const p = deferred();
      d.pending.push(p);
      return p.promise;
    },
  };
  // Settle the oldest unsettled POST or reload, then let its awaits run.
  d.settle = async (err) => {
    const p = d.pending.shift();
    if (err) p.reject(err); else p.resolve();
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  };
  return d;
}

test("a second pointer pick while the first move is posted is dropped, and the first move's answer repaints", async () => {
  const d = fakeDialog({ id: "T-1", status: "in_progress" });
  const mover = statusMover(d.io);
  const first = mover.commit(d.open, "testing");
  assert.equal(mover.sending("T-1"), "testing");
  assert.equal(await mover.commit(d.open, "blocked"), false);
  assert.deepEqual(d.painted, [], "the POST in flight repaints the control when it answers");
  await d.settle();
  assert.deepEqual(d.painted, ["testing"]);
  assert.equal(d.open.status, "testing");
  assert.equal(mover.sending("T-1"), null);
  await d.settle();
  assert.equal(await first, true);
  assert.deepEqual(d.posts, [{ id: "T-1", to_status: "testing", expected_from: "in_progress" }]);
});

test("a second pointer pick while the first move reloads is dropped and repainted to the real status", async () => {
  const d = fakeDialog({ id: "T-1", status: "in_progress" });
  const mover = statusMover(d.io);
  const first = mover.commit(d.open, "testing");
  await d.settle();
  assert.equal(await mover.commit(d.open, "blocked"), false);
  assert.deepEqual(d.painted, ["testing", "testing"]);
  await d.settle();
  assert.equal(await first, true);
  assert.equal(d.posts.length, 1);
});

test("a blur after Enter is dropped without repainting the control", async () => {
  const d = fakeDialog({ id: "T-1", status: "in_progress" });
  const mover = statusMover(d.io);
  const enter = mover.commit(d.open, "testing");
  await d.settle();
  assert.equal(await mover.commit(d.open, "testing"), false);
  assert.deepEqual(d.painted, ["testing"]);
  await d.settle();
  await enter;
});

test("a failed move repaints the card's status while the dialog shows it", async () => {
  const d = fakeDialog({ id: "T-1", status: "in_progress" });
  const mover = statusMover(d.io);
  const move = mover.commit(d.open, "testing");
  await d.settle(new Error("HTTP 409: moved"));
  assert.deepEqual(d.painted, ["in_progress"]);
  assert.deepEqual(d.toasts, ["err: T-1 was moved meanwhile, not moved"]);
  await d.settle();
  await move;
});

test("a failed move after the dialog switched cards leaves the other card's control alone", async () => {
  const d = fakeDialog({ id: "T-1", status: "in_progress" });
  const mover = statusMover(d.io);
  const move = mover.commit(d.open, "testing");
  d.open = { id: "T-2", status: "backlog" };
  await d.settle(new Error("HTTP 409: moved"));
  assert.deepEqual(d.painted, []);
  assert.deepEqual(d.toasts, ["err: T-1 was moved meanwhile, not moved"]);
  assert.equal(d.open.status, "backlog");
  await d.settle();
  await move;
  assert.deepEqual(d.reloads, ["T-1"]);
});

test("a move that succeeds after the dialog switched cards leaves the other card alone", async () => {
  const d = fakeDialog({ id: "T-1", status: "in_progress" });
  const mover = statusMover(d.io);
  const move = mover.commit(d.open, "testing");
  d.open = { id: "T-2", status: "backlog" };
  await d.settle();
  assert.deepEqual(d.painted, []);
  assert.equal(d.open.status, "backlog");
  await d.settle();
  await move;
});

test("a pick on another card while a move runs is dropped and that card's control repainted", async () => {
  const d = fakeDialog({ id: "T-1", status: "in_progress" });
  const mover = statusMover(d.io);
  const move = mover.commit(d.open, "testing");
  d.open = { id: "T-2", status: "backlog" };
  assert.equal(mover.sending("T-2"), null);
  assert.equal(await mover.commit(d.open, "done"), false);
  assert.deepEqual(d.painted, ["backlog"]);
  await d.settle();
  await d.settle();
  await move;
});
