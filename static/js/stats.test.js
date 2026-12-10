import { test } from "node:test";
import assert from "node:assert/strict";
import {
  fmtStat, barPath, statsChart, statsTable, statsPeriodFrom, statsProjectOptions, statsMetric,
} from "./stats.js";

const METRICS = [
  { key: "cards_done", label: "Cards done", unit: "cards" },
  { key: "worker_hours", label: "Worker hours", unit: "hours" },
];
const total = (value, exact = true, note = "") => ({ value, exact, note });
const project = (id, name, done, hours) => ({
  id, name, totals: { "7d": { cards_done: total(done), worker_hours: total(hours, false, "from start and end") } },
});

test("hours get one decimal and a unit, counts stay as they are", () => {
  assert.equal(fmtStat(2, "hours"), "2.0 h");
  assert.equal(fmtStat("1.26", "hours"), "1.3 h");
  assert.equal(fmtStat(7, "cards"), "7");
});

test("a bar is rounded at its top by at most 4px", () => {
  assert.equal(barPath(0, 10, 20, 50), "M0,60V14Q0,10 4,10H16Q20,10 20,14V60Z");
});

test("a short or narrow bar rounds by less", () => {
  assert.equal(barPath(0, 98, 20, 2), "M0,100V100Q0,98 2,98H18Q20,98 20,100V100Z");
  assert.equal(barPath(5, 0, 4, 50), "M5,50V2Q5,0 7,0H7Q9,0 9,2V50Z");
});

test("the chart draws one bar per day and none for a zero day", () => {
  const daily = [{ date: "2026-01-01", cards_done: 0 }, { date: "2026-01-02", cards_done: 4 }, { date: "2026-01-03", cards_done: 2 }];
  const svg = statsChart(daily, METRICS[0]);
  assert.equal(svg.match(/class="stats__bar"/g).length, 3);
  assert.equal(svg.match(/<path /g).length, 2);
  assert.match(svg, /<text class="stats__axis" x="0" y="10">4<\/text>/);
  assert.match(svg, /aria-label="Cards done per day, last 30 days"/);
  assert.match(svg, />Today<\/text>/);
});

test("an empty chart has no bars and no max label", () => {
  const svg = statsChart([{ date: "2026-01-01", worker_hours: 0 }], METRICS[1]);
  assert.doesNotMatch(svg, /<path /);
  assert.doesNotMatch(svg, /y="10"/);
});

test("no projects means no per-project table", () => {
  assert.equal(statsTable({ projects: [], metrics: METRICS }, "7d"), "");
});

test("the table lists active projects, marks estimates and escapes names", () => {
  const html = statsTable({ metrics: METRICS, projects: [project("a", "A <b>", 3, 1.5)] }, "7d");
  assert.match(html, /<th>Cards done<\/th><th>Worker hours<\/th>/);
  assert.match(html, /data-project="a" title="Show only A &lt;b&gt;"/);
  assert.match(html, /<td>3<\/td><td>1.5 h<span class="stats__est" title="from start and end">~<\/span><\/td>/);
  assert.doesNotMatch(html, /with no activity/);
});

test("quiet projects are counted, not listed", () => {
  const one = statsTable({ metrics: METRICS, projects: [project("a", "A", 1, 0), project("b", "B", 0, 0)] }, "7d");
  assert.match(one, /1 project with no activity in this period/);
  assert.doesNotMatch(one, /data-project="b"/);
  const two = statsTable({ metrics: METRICS, projects: [project("a", "A", 0, 0), project("b", "B", 0, 0)] }, "7d");
  assert.match(two, /2 projects with no activity in this period/);
  assert.doesNotMatch(two, /<table/);
});

test("a saved period is kept only when it is a known one", () => {
  assert.equal(statsPeriodFrom("30d"), "30d");
  assert.equal(statsPeriodFrom("all"), "all");
  assert.equal(statsPeriodFrom(null), "7d");
  assert.equal(statsPeriodFrom("1y"), "7d");
});

test("the project picker hides archived projects unless one is selected", () => {
  const projects = [
    { id: "a", name: "Alpha" },
    { id: "b", name: "Beta", archived: true },
    { id: "c", name: "C & D" },
  ];
  assert.equal(statsProjectOptions(projects, ""),
    `<option value="">All projects</option><option value="a">Alpha</option><option value="c">C &amp; D</option>`);
  assert.match(statsProjectOptions(projects, "b"), /<option value="b">Beta<\/option>/);
  assert.equal(statsProjectOptions(undefined, ""), `<option value="">All projects</option>`);
});

test("the chosen metric falls back to the first one", () => {
  const d = { metrics: METRICS };
  assert.equal(statsMetric(d, "worker_hours"), METRICS[1]);
  assert.equal(statsMetric(d, "gone"), METRICS[0]);
});
