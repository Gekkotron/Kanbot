import { test } from "node:test";
import assert from "node:assert/strict";
import { autopilotLine, autopilotErrors, runNowMessage, limitError, runAutopilotNow, autoAgentsHidden } from "./settings.js";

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

test("limitError checks each field's range", () => {
  assert.equal(limitError("max_workers_total", 6), "");
  assert.match(limitError("max_workers_total", 0), /1 to 20/);
  assert.match(limitError("max_reviewers", 21), /1 to 20/);
  assert.equal(limitError("max_load", 0), "", "0 turns the hold off");
  assert.equal(limitError("max_load", 64), "");
  assert.match(limitError("max_load", 1001), /0 to 1000/);
  assert.match(limitError("max_load", NaN), /0 to 1000/);
  assert.match(limitError("max_load", 2.5), /0 to 1000/);
});

test("usage thresholds accept 0 to 100 whole numbers", () => {
  for (const k of ["usage_hold_5h", "usage_hold_week"]) {
    assert.equal(limitError(k, 0), "", "0 turns the hold off");
    assert.equal(limitError(k, 100), "");
    assert.match(limitError(k, 101), /0 to 100/);
    assert.match(limitError(k, -1), /0 to 100/);
    assert.match(limitError(k, 2.5), /0 to 100/);
    assert.match(limitError(k, NaN), /0 to 100/);
  }
});

// A stand-in DOM: every selector finds a hidden element, enough for toast() and the buttons.
function fakeDocument(t) {
  const el = { hidden: true, disabled: false, textContent: "", classList: { toggle() {} } };
  const prev = globalThis.document;
  globalThis.document = { querySelector: () => el, querySelectorAll: () => [] };
  t.after(() => { globalThis.document = prev; });
}

// fetch that records the options of every call and answers `body`.
function recordingFetch(calls, body) {
  return async (path, opts) => {
    calls.push({ path, opts });
    return { ok: true, status: 200, json: async () => body };
  };
}

test("Run now waits for the pass without a time limit", async (t) => {
  fakeDocument(t);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const calls = [];
  t.mock.method(globalThis, "fetch", recordingFetch(calls, {}));
  await runAutopilotNow();
  const run = calls.find((c) => c.path === "/api/autopilot/run");
  assert.ok(run);
  assert.equal(run.opts.signal, undefined);
});

test("auto agents accept a ceiling from 1 to 50", () => {
  assert.equal(limitError("auto_agents_max", 1), "");
  assert.equal(limitError("auto_agents_max", 50), "");
  assert.equal(limitError("auto_agents_max", 51), "Auto agents: a whole number from 1 to 50");
  assert.equal(limitError("auto_agents_max", 0), "Auto agents: a whole number from 1 to 50");
  assert.equal(limitError("auto_agents_max", 2.5), "Auto agents: a whole number from 1 to 50");
});

test("auto agents hide the limits they replace", () => {
  assert.deepEqual(autoAgentsHidden(true), ["#s-max-total", "#s-max-per-project", "#s-usage-pace"]);
  assert.deepEqual(autoAgentsHidden(false), []);
});
