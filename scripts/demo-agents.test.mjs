import { test } from "node:test";
import assert from "node:assert/strict";
import { demoAgents, fetchOverride } from "./demo-agents.mjs";
import { usageMeters, pacingLine, usageNotice } from "../static/js/usage.js";
import { chartModel } from "../static/js/usage-chart.js";

const now = new Date(2026, 11, 10, 15, 0, 0);
const H = 3600 * 1000;

test("the windows reset on the hour, the 5-hour one 1 to 2 h after now", () => {
  for (const at of [now, new Date(2026, 11, 10, 15, 7, 31), new Date(2026, 11, 10, 15, 59, 59)]) {
    const u = demoAgents(at).usage;
    const left = Date.parse(u.five_hour.resets_at) - at.getTime();
    assert.ok(left > H && left <= 2 * H, `${left} ms left`);
    assert.equal(Date.parse(u.five_hour.resets_at) % H, 0);
    assert.equal(Date.parse(u.week.resets_at) % H, 0);
    assert.equal(u.forecast.five_hour.resets_at, u.five_hour.resets_at);
  }
});

test("readings every 5 min from the window's start to now, rising to the used percent", () => {
  const at = new Date(2026, 11, 10, 15, 7, 31);
  const u = demoAgents(at).usage;
  const rs = u.forecast.readings;
  const start = Date.parse(u.five_hour.resets_at) - 5 * H;
  assert.ok(rs.length >= 30);
  assert.equal(Date.parse(rs[0].at), start);
  assert.equal(Date.parse(rs.at(-1).at), new Date(2026, 11, 10, 15, 5, 0).getTime());
  for (let i = 1; i < rs.length; i++) {
    assert.equal(Date.parse(rs[i].at) - Date.parse(rs[i - 1].at), 5 * 60 * 1000);
    assert.ok(rs[i].pct >= rs[i - 1].pct, `reading ${i} goes down`);
  }
  assert.equal(rs.at(-1).pct, u.five_hour.pct);
});

test("the forecast at the reset is the used percent plus the burn for the time left", () => {
  const u = demoAgents(now).usage;
  for (const [win, f] of [[u.five_hour, u.forecast.five_hour], [u.week, u.forecast.week]]) {
    const hours = (Date.parse(win.resets_at) - now.getTime()) / H;
    assert.ok(Math.abs(f.at_reset - (win.pct + f.burn * hours)) < 0.1);
    assert.ok(f.at_reset < f.hold, "stays under the hold");
    assert.equal(f.hold_at, null);
  }
});

test("the drawer shows both meters, the chart and the pacing line, no hold notice", () => {
  const u = demoAgents(now).usage;
  const html = usageMeters(u, now);
  assert.match(html, /5-hour window/);
  assert.match(html, /Week/);
  assert.match(html, /stays under the hold/);
  assert.match(html, /class="usage-chart"/);
  assert.ok(chartModel(u).points.length >= 30);
  assert.equal(pacingLine(u), "Pacing: 3 of 4 agents may run · 5-hour burn 14%/h");
  assert.equal(usageNotice(u), "");
});

test("workers and jobs name the seeded demo cards, and the counts match them", () => {
  const d = demoAgents(now);
  assert.deepEqual(d.workers.map((w) => w.task_id), ["T-008", "T-007", "T-016"]);
  assert.equal(d.workers[0].agent.state, "question");
  assert.deepEqual(d.jobs.map((j) => [j.task_id, j.rule, j.status]), [["T-009", "review", "queued"]]);
  assert.deepEqual(d.counts, {
    workers: 3, workers_by_project: { webshop: 2, "mobile-app": 1 },
    jobs_running: 0, jobs_queued: 1, needs_me: 1,
  });
  for (const w of d.workers) assert.ok(Date.parse(w.started) < now.getTime());
});

test("the fetch override replaces only the GET /api/agents answer's demo fields", async () => {
  const demo = { workers: [{ task_id: "T-1" }], usage: { five_hour: null } };
  const answers = {
    "/api/agents": { workers: [], jobs: [], hold: null, usage: { error: "no Claude login" } },
    "/api/board": { tasks: [] },
  };
  const window = {
    location: { href: "http://127.0.0.1:7790/p/webshop" },
    fetch: async (path) => new Response(JSON.stringify(answers[new URL(path, "http://x").pathname])),
  };
  new Function("window", fetchOverride(demo))(window);
  assert.deepEqual(await (await window.fetch("/api/agents")).json(),
    { workers: [{ task_id: "T-1" }], jobs: [], hold: null, usage: { five_hour: null } });
  assert.deepEqual(await (await window.fetch("/api/board?project=webshop")).json(), { tasks: [] });
});
