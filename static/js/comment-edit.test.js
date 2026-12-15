import { test } from "node:test";
import assert from "node:assert/strict";
import { editableComments, EDIT_WINDOW_MS } from "./comment-edit.js";

const T0 = Date.parse("2026-12-09T10:00:00+00:00");
const row = (id, actor, comment, action = "comment") => ({ id, actor, action, comment, ts: "2026-12-09T10:00:00+00:00" });

test("a fresh comment of mine is editable for the rest of its minute", () => {
  const left = editableComments([row(1, "user", "hi")], "user", T0 + 20_000);
  assert.deepEqual([...left], [[1, EDIT_WINDOW_MS - 20_000]]);
});

test("the minute is inclusive, then the comment is locked", () => {
  assert.equal(editableComments([row(1, "user", "hi")], "user", T0 + EDIT_WINDOW_MS).size, 1);
  assert.equal(editableComments([row(1, "user", "hi")], "user", T0 + EDIT_WINDOW_MS + 1000).size, 0);
});

test("someone else's comments and other actions are not editable", () => {
  const h = [row(1, "claude:T-1", "x"), row(2, "user", "why", "move"), row(3, "user", null)];
  assert.equal(editableComments(h, "user", T0).size, 0);
});

test("a comment followed by a machine's sent note is locked", () => {
  for (const sent of ["↪ sent to the worker", "↪ sent to the resumed worker (in its resume prompt)"]) {
    const h = [row(1, "user", "answer"), row(2, "agent:kanban-sync", sent), row(3, "user", "later")];
    assert.deepEqual([...editableComments(h, "user", T0).keys()], [3]);
  }
  const quoted = [row(1, "user", "answer"), row(2, "bob", "↪ sent to the worker")];
  assert.deepEqual([...editableComments(quoted, "user", T0).keys()], [1]);
});

test("a Gemini worker's sent note locks earlier comments, like the server's rule", () => {
  for (const actor of ["gemini", "gemini:T-1", "Gemini:T-1"]) {
    const h = [row(1, "user", "answer"), row(2, actor, "↪ sent to the worker"), row(3, "user", "later")];
    assert.deepEqual([...editableComments(h, "user", T0).keys()], [3], actor);
  }
});

test("no history, no edits", () => {
  assert.equal(editableComments(null, "user", T0).size, 0);
});
