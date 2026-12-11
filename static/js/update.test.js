import { test } from "node:test";
import assert from "node:assert/strict";
import { updateSourceLine, updateOutcome, lastLogLine, behindLine, behindButton, holdLine, UPDATE_ARM_MS } from "./update.js";

test("updateSourceLine names the version and where the update comes from", () => {
  assert.equal(
    updateSourceLine({ version: "0.1.0", method: "checkout", source: "/src/kanbot" }),
    "Running v0.1.0. Update builds main from the checkout at /src/kanbot.",
  );
  assert.equal(
    updateSourceLine({ version: "0.1.0", method: "release", source: "GitHub Releases" }),
    "Running v0.1.0. Update installs the latest release from GitHub.",
  );
  assert.equal(updateSourceLine(null), "");
});

test("lastLogLine skips blank lines", () => {
  assert.equal(lastLogLine(["a", "b", "  ", ""]), "b");
  assert.equal(lastLogLine([]), "");
  assert.equal(lastLogLine(undefined), "");
});

const base = "2026-12-10T08:00:00+00:00";
const st = (over) => ({ version: "0.1.0", started_at: base, state: "running", exit_code: null, log_tail: [], ...over });

test("updateOutcome waits while the update runs or the board is restarting", () => {
  assert.deepEqual(updateOutcome(base, st({})), { phase: "waiting", detail: "" });
  assert.deepEqual(updateOutcome(base, st({ log_tail: ["update: building abc"] })), {
    phase: "waiting",
    detail: "update: building abc",
  });
  // No answer: the server is restarting.
  assert.deepEqual(updateOutcome(base, null), { phase: "waiting", detail: "restarting…" });
});

test("updateOutcome sees a restarted server", () => {
  assert.deepEqual(updateOutcome(base, st({ started_at: "2026-12-10T08:05:00+00:00", version: "0.2.0", state: "idle" })), {
    phase: "restarted",
    text: "Kanbot updated (v0.2.0). Reloading…",
  });
});

test("updateOutcome reports a failure with the last log line", () => {
  assert.deepEqual(updateOutcome(base, st({ state: "failed", exit_code: 1, log_tail: ["update: x", "error: build failed", ""] })), {
    phase: "failed",
    text: "Update failed: error: build failed",
  });
  assert.deepEqual(updateOutcome(base, st({ state: "failed", exit_code: null })), {
    phase: "failed",
    text: "Update failed: it was stopped",
  });
});

test("updateOutcome reports an install that needs a manual restart", () => {
  assert.deepEqual(updateOutcome(base, st({ state: "done", exit_code: 0 })), {
    phase: "installed",
    text: "Update installed. Restart kanbot to use it (no background service to restart).",
  });
});

test("the arm window is a few seconds", () => {
  assert.ok(UPDATE_ARM_MS >= 3000 && UPDATE_ARM_MS <= 10000);
});

test("behindLine counts the merged changes not running", () => {
  assert.equal(behindLine({ behind: 30 }), "30 merged changes not running");
  assert.equal(behindLine({ behind: 1 }), "1 merged change not running");
  assert.equal(behindLine({ behind: 0 }), "");
  assert.equal(behindLine({ behind: null, behind_error: "git fetch failed" }), "");
  assert.equal(behindLine(null), "");
});

test("behindButton offers the update only when main is ahead", () => {
  assert.equal(behindButton({ behind: 3 }), "3 merged changes not running \u2014 Update");
  assert.equal(behindButton({ behind: 0 }), "");
  assert.equal(behindButton(undefined), "");
});

test("holdLine says why the automatic update waits for a click", () => {
  assert.equal(
    holdLine({ held: true, held_reason: "the last update failed and the checkout has not changed since" }),
    "Automatic updates are held: the last update failed and the checkout has not changed since. Click Update to try again.",
  );
  assert.equal(holdLine({ held: false, held_reason: null }), "");
  assert.equal(holdLine(null), "");
});
