import { test } from "node:test";
import assert from "node:assert/strict";
import { usageLine, usageNotice, forecastLine, sparkline } from "./usage.js";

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

const hm = (h, m) => new Date(2026, 11, 10, h, m, 0).toISOString();
const fc = (extra = {}) => ({
  forecast: {
    five_hour: { pct: 40, burn: 14.2, at_reset: 78.4, resets_at: in5h, hold: 90, hold_at: null },
    week: { pct: 50, burn: 0.43, at_reset: 60, resets_at: friday, hold: 98, hold_at: null },
    cap: 3, of: 4, bound: "5-hour",
    readings: [{ at: hm(15, 30), pct: 0 }, { at: hm(18, 0), pct: 40 }],
    ...extra,
  },
});

test("forecast line: forecast, burn and cap", () => {
  assert.equal(forecastLine(fc(), now), "forecast: 78% at reset 20:30 (hold 90%) \u00b7 burn 14%/h \u00b7 cap 3 of 4");
});

test("forecast line: the time the hold is hit, a slow burn, no cap with the pace off", () => {
  const u = fc({ cap: null });
  u.forecast.five_hour = { ...u.forecast.five_hour, burn: 4.26, at_reset: 112, hold_at: hm(19, 45) };
  assert.equal(forecastLine(u, now), "forecast: 112% at reset 20:30 (hold 90%, hit at 19:45) \u00b7 burn 4.3%/h");
});

test("forecast line: the week when its budget sets the cap", () => {
  assert.equal(forecastLine(fc({ bound: "weekly", cap: 1 }), now),
    "forecast: 78% at reset 20:30 (hold 90%) \u00b7 burn 14%/h \u00b7 cap 1 of 4 \u00b7 week 60% at reset 00:00 (hold 98%)");
});

test("forecast line: nothing without a 5-hour forecast", () => {
  assert.equal(forecastLine(null, now), "");
  assert.equal(forecastLine({ forecast: null }, now), "");
  assert.equal(forecastLine(fc({ five_hour: null }), now), "");
});

test("sparkline: readings, projection to the reset and the hold line", () => {
  const svg = sparkline(fc(), 250, 50);
  assert.match(svg, /^<svg class="usage-spark" viewBox="0 0 250 50"/);
  // The window opened at 15:30 and resets at 20:30: 15:30 is x 0, 18:00 is x 125.
  assert.match(svg, /<polyline class="usage-spark__used" points="0,50 125,30"\/>/);
  assert.match(svg, /<line class="usage-spark__proj" x1="125" y1="30" x2="250" y2="10.8"\/>/);
  assert.match(svg, /<line class="usage-spark__hold" x1="0" y1="5" x2="250" y2="5"\/>/);
});

test("sparkline: an overshoot widens the scale; nothing without readings", () => {
  const u = fc();
  u.forecast.five_hour = { ...u.forecast.five_hour, at_reset: 125 };
  assert.match(sparkline(u, 250, 50), /x2="250" y2="0"\/>/);
  assert.equal(sparkline(fc({ readings: [] })), "");
  assert.equal(sparkline(fc({ five_hour: null })), "");
  assert.equal(sparkline(null), "");
});
