import { test } from "node:test";
import assert from "node:assert/strict";
import { blockedReasonLine, blockedReasonTitle, recheckSummary } from "./blocked.js";

const why = { comment: "review: claude timed out\nmore detail", actor: "agent:review", ts: "2026-12-09T10:00:00+00:00" };

test("a blocked card shows the first line of why it was blocked", () => {
  assert.equal(blockedReasonLine({ status: "blocked", blocked_reason: why }), "review: claude timed out");
  assert.match(blockedReasonTitle({ status: "blocked", blocked_reason: why }), /more detail\n— blocked by agent:review, /);
});

test("no line without a recorded reason or outside Blocked", () => {
  assert.equal(blockedReasonLine({ status: "blocked", blocked_reason: null }), "");
  assert.equal(blockedReasonLine({ status: "blocked", blocked_reason: { ...why, comment: null } }), "");
  assert.equal(blockedReasonLine({ status: "testing", blocked_reason: why }), "");
  assert.equal(blockedReasonTitle({ status: "blocked" }), "");
});

test("the recheck summary counts what happened", () => {
  assert.equal(recheckSummary({ checked: 0, items: [] }), "No blocked card to recheck");
  const items = [{ action: "done" }, { action: "retried" }, { action: "left" }, { action: "left" }];
  assert.equal(
    recheckSummary({ checked: 4, items }),
    "Rechecked 4 cards: 1 moved to Done (PR merged), 1 review restarted, 2 still blocked: the reason is on each card",
  );
  assert.equal(recheckSummary({ checked: 1, items: [{ action: "left" }] }), "Rechecked 1 card: 1 still blocked: the reason is on each card");
});
