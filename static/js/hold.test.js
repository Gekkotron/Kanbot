import { test } from "node:test";
import assert from "node:assert/strict";
import { holdTitle, holdNotice, holdQueuedHint } from "./hold.js";

const hold = { load: 75, max_load: 20, resume_below: 16, text: "held: load 75.0 > 20" };

test("no hold, no text", () => {
  for (const h of [null, undefined]) {
    assert.equal(holdTitle(h), "");
    assert.equal(holdNotice(h), "");
    assert.equal(holdQueuedHint(h), "");
  }
});

test("the button title says what waits and why", () => {
  assert.equal(holdTitle(hold), "New workers and reviews wait: held: load 75.0 > 20");
});

test("the panel notice says when work starts again", () => {
  assert.equal(
    holdNotice(hold),
    "held: load 75.0 > 20. New workers and queued reviews start once the load is below 16; running ones go on.",
  );
  assert.match(holdNotice({ ...hold, resume_below: 16.8 }), /below 16\.8;/);
});

test("a queued review says it waits for the load", () => {
  assert.equal(holdQueuedHint(hold), "Review queued, held: load 75.0 > 20");
});
