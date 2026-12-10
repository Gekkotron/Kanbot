import { test } from "node:test";
import assert from "node:assert/strict";
import { usageLine, usageNotice } from "./usage.js";

// Dates built in local time so the tests do not depend on the machine's time zone.
const now = new Date(2026, 11, 10, 18, 0, 0); // Thu 10 Dec 2026, 18:00 local
const in5h = new Date(2026, 11, 10, 20, 30, 0).toISOString();
const friday = new Date(2026, 11, 11, 0, 0, 0).toISOString(); // 6 h away
const nextFri = new Date(2026, 11, 18, 0, 0, 0); // 7 days away
const weekday = nextFri.toLocaleDateString("en-US", { weekday: "short" });
const pad = (n) => String(n).padStart(2, "0");

test("no usage, no line", () => {
  assert.equal(usageLine(null, now), "");
  assert.equal(usageLine(undefined, now), "");
  assert.equal(usageNotice(null), "");
});

test("both windows, reset within 24 h shows the time only", () => {
  const u = { five_hour: { pct: 8.4, resets_at: in5h }, week: { pct: 17.6, resets_at: friday } };
  assert.equal(usageLine(u, now), "Claude usage: 5-hour 8% (resets 20:30) · week 18% (resets 00:00)");
});

test("a reset more than 24 h away shows the weekday and the time", () => {
  const u = { five_hour: null, week: { pct: 18, resets_at: nextFri.toISOString() } };
  assert.equal(usageLine(u, now), `Claude usage: week 18% (resets ${weekday} 00:00)`);
});

test("a missing window is left out; a missing reset time too", () => {
  assert.equal(usageLine({ five_hour: { pct: 50, resets_at: null }, week: null }, now),
    "Claude usage: 5-hour 50%");
});

test("no window and an error says unknown", () => {
  assert.equal(usageLine({ five_hour: null, week: null, error: "token expired" }, now),
    "Claude usage unknown: token expired");
  assert.equal(usageLine({ five_hour: null, week: null, error: null }, now), "");
});

test("hours are zero padded", () => {
  const t = new Date(2026, 11, 10, 19, 5, 0);
  assert.equal(usageLine({ five_hour: { pct: 1, resets_at: t.toISOString() } }, now),
    `Claude usage: 5-hour 1% (resets ${pad(t.getHours())}:05)`);
});

test("the notice: hold first, then the cap, else nothing", () => {
  assert.equal(usageNotice({ hold: "held: 5-hour usage 92% >= 90%", cap: { text: "x" } }),
    "held: 5-hour usage 92% >= 90%. New workers and queued reviews start after the reset; running ones go on.");
  assert.equal(usageNotice({ hold: null, cap: { text: "usage: on pace" } }), "usage: on pace");
  assert.equal(usageNotice({ hold: null, cap: null }), "");
});
