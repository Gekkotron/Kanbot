import { test } from "node:test";
import assert from "node:assert/strict";
import { autopilotLine, autopilotErrors, runNowMessage } from "./settings.js";

test("autopilotLine says never until a pass has run", () => {
  assert.equal(autopilotLine(null), "never");
  assert.equal(autopilotLine({ last_at: null }), "never");
});

test("autopilotLine shows the time and the result", () => {
  const line = autopilotLine({ last_at: "2026-01-10T12:00:00Z", last_result: "ok: 2 started" });
  assert.match(line, / — ok: 2 started$/);
  assert.match(autopilotLine({ last_at: "2026-01-10T12:00:00Z" }), / — $/);
});

test("autopilotErrors joins the last errors of sync and dispatch", () => {
  assert.equal(autopilotErrors({ sync: { last_error: "a" }, dispatch: { last_error: "b" } }), "a · b");
  assert.equal(autopilotErrors({ sync: { last_error: null }, dispatch: {} }), "");
  assert.equal(autopilotErrors({}), "");
});

test("runNowMessage reads a result or an error", () => {
  assert.deepEqual(runNowMessage({ result: "ok" }), { text: "Run: ok", kind: "info" });
  assert.deepEqual(
    runNowMessage(null, new Error("HTTP 501: not implemented")),
    { text: "Run now is not available yet", kind: "err" },
  );
  assert.deepEqual(
    runNowMessage(null, new Error('HTTP 409: {"detail":"a pass is already running"}')),
    { text: "a pass is already running", kind: "err" },
  );
});
