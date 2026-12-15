import { test } from "node:test";
import assert from "node:assert/strict";
import { usageLine, usageNotice, meterModel, usageMeters, pacingLine, usageBlocks } from "./usage.js";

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

test("the notice: the hold only (the pacing line says the cap)", () => {
  assert.equal(usageNotice({ hold: "held: 5-hour usage 92% >= 90%", cap: { text: "x" } }),
    "held: 5-hour usage 92% >= 90%. New workers and queued reviews start after the reset; running ones go on.");
  assert.equal(usageNotice({ hold: null, cap: { text: "usage: on pace" } }), "");
  assert.equal(usageNotice({ hold: null, cap: null }), "");
});

const hm = (h, m) => new Date(2026, 11, 10, h, m, 0).toISOString();
const five = { pct: 31.5, resets_at: in5h };
const o5 = { pct: 31.5, burn: 10.24, at_reset: 38.6, resets_at: in5h, hold: 50, hold_at: null };

test("meter: used now, forecast at the reset, hold, and a status under the hold", () => {
  assert.deepEqual(meterModel("5-hour window", five, o5, 50, now), {
    label: "5-hour window", reset: "20:30", used: 32, at: 39, hold: 50,
    state: "ok", status: "stays under the hold", usedPct: 31.5, projPct: 7.1, holdPct: 50,
  });
});

test("meter: the time the hold is hit", () => {
  const m = meterModel("Week", { pct: 45.3, resets_at: friday },
    { pct: 45.3, burn: 1.48, at_reset: 64.5, resets_at: friday, hold: 48, hold_at: hm(19, 48) }, 48, now);
  assert.equal(m.state, "warn");
  assert.equal(m.status, "hits the hold at 19:48");
  assert.equal(m.reset, "00:00");
});

test("meter: held at or past the hold until the reset", () => {
  const m = meterModel("5-hour window", { pct: 91, resets_at: in5h }, { ...o5, pct: 91, at_reset: 98, hold: 90 }, 90, now);
  assert.equal(m.state, "held");
  assert.equal(m.status, "held until 20:30");
});

test("meter: a forecast over 100 % stops the bar at 100 % and keeps the number", () => {
  const m = meterModel("5-hour window", { pct: 62, resets_at: in5h }, { ...o5, pct: 62, at_reset: 114.2, hold: 90, hold_at: hm(19, 10) }, 90, now);
  assert.equal(m.at, 114);
  assert.equal(m.projPct, 38);
});

test("meter: a hold that is off has no tick and no status", () => {
  const m = meterModel("5-hour window", five, { ...o5, hold: 100 }, 0, now);
  assert.equal(m.hold, null);
  assert.equal(m.holdPct, null);
  assert.equal(m.state, null);
  assert.equal(m.status, "");
});

test("meter: a hold that is off never warns, even when the forecast reaches 100 % first", () => {
  const m = meterModel("5-hour window", { pct: 62, resets_at: in5h },
    { ...o5, pct: 62, at_reset: 114.2, hold: 100, hold_at: hm(19, 10) }, 0, now);
  assert.equal(m.hold, null);
  assert.equal(m.holdPct, null);
  assert.equal(m.state, null);
  assert.equal(m.status, "");
  assert.equal(m.at, 114);
});

test("meter: no forecast shows the used part only; no window, no meter", () => {
  const m = meterModel("Week", { pct: 18, resets_at: nextFri.toISOString() }, null, 98, now);
  assert.equal(m.at, null);
  assert.equal(m.projPct, 0);
  assert.equal(m.state, null);
  assert.equal(m.reset, `${weekday} 00:00`);
  assert.equal(m.holdPct, 98);
  assert.equal(meterModel("Week", null, null, 98, now), null);
});

const usage = (fextra = {}, extra = {}) => ({
  five_hour: five, week: { pct: 45.3, resets_at: friday },
  forecast: { five_hour: o5, week: null, cap: 3, of: 3, bound: null, estimated: true, readings: [], ...fextra },
  limits: { hold_5h: 50, hold_week: 48, pace: true },
  ...extra,
});

test("meters: both windows, escaped, positions in percent", () => {
  const html = usageMeters(usage(), now);
  assert.match(html, /^<div class="usage-meters">/);
  assert.match(html, /<div class="usage-meter usage-meter--ok">/);
  assert.match(html, /<span class="usage-meter__label">5-hour window<\/span><span class="usage-meter__reset">resets 20:30<\/span>/);
  assert.match(html, /<span class="usage-meter__proj" style="left:31.5%;width:7.1%"><\/span>/);
  assert.match(html, /<span class="usage-meter__used" style="width:31.5%"><\/span>/);
  assert.match(html, /<span class="usage-meter__hold" style="left:50%"><\/span><span class="usage-meter__hold-label" style="left:50%">hold 50%<\/span>/);
  assert.match(html, /<strong>32%<\/strong> now \u2192 <strong>39%<\/strong> at reset/);
  assert.match(html, /<span class="usage-meter__status">stays under the hold<\/span>/);
  // The week has no forecast: its used part, its hold, no projection or status.
  assert.match(html, /<div class="usage-meter"><div class="usage-meter__head"><span class="usage-meter__label">Week/);
  assert.match(html, /<strong>45%<\/strong> now<\/span>/);
});

test("meters: the 5-hour meter carries the chart of its readings, the week none", () => {
  const start = new Date(2026, 11, 10, 15, 30, 0).getTime(); // 5 h before the reset
  const readings = [0, 3600e3].map((d, i) => ({ at: new Date(start + d).toISOString(), pct: i * 10 }));
  const html = usageMeters(usage({ readings }), now);
  assert.match(html, /^<div class="usage-meters"><div class="usage-meter usage-meter--ok">.*<\/div><svg class="usage-chart" [^]*<\/svg><\/div><div class="usage-meter">/);
  assert.equal(html.match(/<svg/g).length, 1);
  assert.doesNotMatch(usageMeters(usage(), now), /<svg/);
});

test("meters: nothing without a window", () => {
  assert.equal(usageMeters(null, now), "");
  assert.equal(usageMeters({ five_hour: null, week: null, error: "x" }, now), "");
});

test("pacing: an estimated cap, no estimate yet, the pace off, no forecast", () => {
  assert.equal(pacingLine(usage()), "Pacing: 3 of 3 agents may run \u00b7 5-hour burn 10%/h");
  assert.equal(pacingLine(usage({ estimated: false })),
    "Pacing: no estimate yet (no board agent has run since Kanbot started) \u00b7 5-hour burn 10%/h");
  assert.equal(pacingLine(usage({ cap: null, five_hour: { ...o5, burn: 4.26 } })), "5-hour burn 4.3%/h");
  assert.equal(pacingLine(usage({ five_hour: null })), "Pacing: 3 of 3 agents may run");
  assert.equal(pacingLine(usage({ five_hour: null, cap: null })), "");
  assert.equal(pacingLine({ forecast: null }), "");
  assert.equal(pacingLine(null), "");
});

test("meters: a hold label near an end of the bar is aligned to that end", () => {
  const u = usage({}, { limits: { hold_5h: 98, hold_week: 10, pace: true } });
  const html = usageMeters(u, now);
  assert.match(html, /<span class="usage-meter__hold-label usage-meter__hold-label--end" style="left:98%">hold 98%<\/span>/);
  assert.match(html, /<span class="usage-meter__hold-label usage-meter__hold-label--start" style="left:10%">hold 10%<\/span>/);
});

test("pacingLine says Auto when auto agents are on", () => {
  const u = { forecast: { cap: 6, of: 8, estimated: true, auto: true, five_hour: null } };
  assert.equal(pacingLine(u), "Auto: 6 of 8 agents may run");
});

const claudeU = () => ({ provider: "claude", providers: [], five_hour: five, week: { pct: 10, resets_at: friday },
  day: null, limits: { hold_5h: 50, hold_week: 0 }, forecast: { five_hour: o5, week: null, cap: 2, of: 4, estimated: true, auto: false } });

test("claude-only blocks: one 'Claude usage' section, as before (missing provider too)", () => {
  const html = usageBlocks(claudeU(), now);
  assert.equal((html.match(/<section/g) || []).length, 1);
  assert.match(html, /<h3>Claude usage<\/h3><div class="usage-meters">/);
  assert.match(html, /usage-pacing/);
  const old = claudeU();
  delete old.provider; delete old.providers; delete old.day;
  assert.equal(usageBlocks(old, now), html);
  assert.equal(usageBlocks(null, now), "");
});

test("renders one block per provider", () => {
  const u = { ...claudeU(), provider: "codex",
    providers: [{ ...claudeU(), provider: "claude" }, { provider: "gemini", five_hour: null, week: null, day: null, error: "no login" }] };
  const html = usageBlocks(u, now);
  const heads = [...html.matchAll(/<h3>([^<]*)<\/h3>/g)].map((m) => m[1]);
  assert.deepEqual(heads, ["Codex usage", "Claude usage"]);
  assert.match(html, /Gemini CLI usage unknown: no login/);
  assert.equal((html.match(/class="usage-pacing"/g) || []).length, 1);
});

test("gemini block has one Today meter", () => {
  const g = { provider: "gemini", five_hour: null, week: null, day: { pct: 40, resets_at: in5h },
    limits: { hold_5h: 50 }, forecast: { day: { pct: 40, burn: 5, at_reset: 60, resets_at: in5h, hold: 50, hold_at: in5h } }, providers: [] };
  const html = usageBlocks(g, now);
  assert.match(html, /<h3>Gemini CLI usage<\/h3>/);
  assert.equal((html.match(/class="usage-meter /g) || []).length, 1);
  assert.match(html, /usage-meter__label">Today</);
  assert.match(html, /hits the hold at 20:30/);
  assert.match(html, /usage-meter--warn/);
});

test("server strings are escaped", () => {
  const html = usageBlocks({ provider: "codex", five_hour: null, week: null, error: "<b>x</b>", providers: [] }, now);
  assert.doesNotMatch(html, /<b>/);
  assert.match(html, /&lt;b&gt;/);
});

test("pacingLine says the cap is still rising toward the estimate", () => {
  const u = { forecast: { cap: 4, of: 8, target: 8, estimated: true, auto: true, five_hour: null } };
  assert.equal(pacingLine(u), "Auto: 4 of 8 agents may run, rising to 8");
  // At the target, above it (falling), or without one: the plain line.
  for (const target of [4, 2, null, undefined]) {
    assert.equal(pacingLine({ forecast: { ...u.forecast, target } }), "Auto: 4 of 8 agents may run");
  }
  // Manual pacing climbs one step per read too.
  assert.equal(pacingLine({ forecast: { ...u.forecast, auto: false } }), "Pacing: 4 of 8 agents may run, rising to 8");
});
