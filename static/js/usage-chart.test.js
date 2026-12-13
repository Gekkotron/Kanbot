import { test } from "node:test";
import assert from "node:assert/strict";
import { chartModel, usageChart } from "./usage-chart.js";

// Local times, so the tests do not depend on the machine's time zone.
const at = (h, m = 0) => new Date(2026, 11, 10, h, m, 0).toISOString();
const reset = at(20, 30); // the window runs 15:30 -> 20:30
const reading = (h, m, pct) => ({ at: at(h, m), pct });

const usage = (readings, extra = {}) => ({
  five_hour: { pct: 25, resets_at: reset },
  forecast: { five_hour: { pct: 25, burn: 12, at_reset: 60, resets_at: reset, hold: 50, hold_at: null }, readings },
  limits: { hold_5h: 50, hold_week: 98, pace: true },
  ...extra,
});
const three = [reading(15, 30, 0), reading(16, 30, 10), reading(17, 30, 25)];

test("model: the readings placed on the window, from its start to the reset", () => {
  const m = chartModel(usage(three));
  assert.deepEqual(m.points.map((p) => [p.x, p.y, p.tip]), [
    [4, 98, "15:30 · 0%"],
    [65.6, 90, "16:30 · 10%"],
    [127.2, 78, "17:30 · 25%"],
  ]);
});

test("model: the even pace runs from 0% at the start to the hold at the reset", () => {
  assert.deepEqual(chartModel(usage(three)).pace, { x1: 4, y1: 98, x2: 312, y2: 58, target: 50 });
  // No 5-hour outlook: the hold setting, 100 when that hold is off.
  const noOutlook = usage(three, { forecast: { five_hour: null, readings: three } });
  assert.equal(chartModel(noOutlook).pace.target, 50);
  noOutlook.limits = { hold_5h: 0 };
  assert.equal(chartModel(noOutlook).pace.target, 100);
  assert.equal(chartModel(noOutlook).pace.y2, 18);
});

test("model: whole local hours as ticks, none too close to an edge", () => {
  assert.deepEqual(chartModel(usage(three)).ticks, [
    { x: 34.8, label: "16:00" }, { x: 96.4, label: "17:00" }, { x: 158, label: "18:00" },
    { x: 219.6, label: "19:00" }, { x: 281.2, label: "20:00" },
  ]);
});

test("model: readings outside the window are dropped, the rest sorted", () => {
  const m = chartModel(usage([reading(17, 30, 25), reading(15, 0, 90), reading(16, 30, 10), reading(21, 0, 1)]));
  assert.deepEqual(m.points.map((p) => p.pct), [10, 25]);
});

test("model: none without two readings in the window or a reset time", () => {
  assert.equal(chartModel(usage([reading(16, 30, 10)])), null);
  assert.equal(chartModel(usage([reading(14, 0, 10), reading(16, 30, 10)])), null);
  assert.equal(chartModel(usage(three, { five_hour: { pct: 25, resets_at: null } })), null);
  assert.equal(chartModel(usage(three, { five_hour: null })), null);
  assert.equal(chartModel(usage(three, { forecast: null })), null);
  assert.equal(chartModel(null), null);
});

test("chart: the line, its fill, the even pace, the latest dot and a hover band per reading", () => {
  const html = usageChart(usage(three));
  assert.match(html, /^<svg class="usage-chart" viewBox="0 0 320 118" role="img" aria-label="5-hour usage: 0% at 15:30, 25% at 17:30; an even pace reaches 50% at the 20:30 reset">/);
  assert.match(html, /<polyline class="usage-chart__line" points="4,98 65.6,90 127.2,78"><\/polyline>/);
  assert.match(html, /<path class="usage-chart__area" d="M4,98L4,98L65.6,90L127.2,78L127.2,98Z"><\/path>/);
  assert.match(html, /<line class="usage-chart__pace" x1="4" y1="98" x2="312" y2="58"><\/line>/);
  assert.match(html, /<text class="usage-chart__pace-label" x="310" y="52" text-anchor="end">Even pace<\/text>/);
  assert.match(html, /<circle class="usage-chart__now" cx="127.2" cy="78" r="3.5"><\/circle>/);
  assert.match(html, /<text class="usage-chart__tick" x="34.8" y="112" text-anchor="middle">16:00<\/text>/);
  assert.equal(html.match(/<g class="usage-chart__hit">/g).length, 3);
  // The bands meet halfway between readings; the tip of the middle one is centred on it.
  assert.match(html, /<rect x="34.8" y="0" width="61.6" height="98"><\/rect><g class="usage-chart__tip"><line x1="65.6" y1="18" x2="65.6" y2="98"><\/line><circle cx="65.6" cy="90" r="3.5"><\/circle><text x="65.6" y="11" text-anchor="middle">16:30 · 10%<\/text><\/g>/);
  // Near an edge the tip is anchored to it, so it stays in the chart.
  assert.match(html, /<text x="4" y="11" text-anchor="start">15:30 · 0%<\/text>/);
  assert.equal(usageChart(usage([])), "");
});

test("chart: a tip near the right edge is anchored to its end", () => {
  const html = usageChart(usage([reading(19, 0, 30), reading(20, 25, 48)]));
  assert.match(html, /<text x="[\d.]+" y="11" text-anchor="end">20:25 · 48%<\/text>/);
});
