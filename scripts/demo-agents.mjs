/* Made-up Agents drawer data for the documentation screenshots (scripts/screenshots.sh).
   The demo board has no Claude login and no running worker, and the usage forecast needs
   hours of readings, so the drawer shot replaces those fields of GET /api/agents in the
   page. The cards named here are the ones the script seeds; the shapes follow
   docs/BEHAVIOR.md (A.1.6, A.3.1). */

const MIN = 60 * 1000;
const H = 60 * MIN;
const HOLD_5H = 90;
const HOLD_WEEK = 98;

const iso = (t) => new Date(t).toISOString().replace(/\.\d{3}Z$/, "Z");
const r1 = (x) => Math.round(x * 10) / 10;

// The 5-hour readings, one every 5 min from the window's start to `now`: a slow first hour,
// a busy second one, then a steady 14 %/h.
function readings(start, now) {
  const out = [];
  let pct = 0;
  for (let t = start; t <= now - (now % (5 * MIN)); t += 5 * MIN) {
    const hour = Math.floor((t - start) / H);
    const rate = [7, 19, 14][Math.min(hour, 2)] + (hour < 2 ? 3 * Math.sin(t / (17 * MIN)) : 0);
    if (t > start) pct += (rate * 5) / 60;
    out.push({ at: iso(t), pct: r1(pct) });
  }
  return out;
}

function outlook(pct, burn, resets, now, hold) {
  return {
    pct, burn, at_reset: r1(pct + (burn * (resets - now)) / H),
    resets_at: iso(resets), hold, hold_at: null,
  };
}

function worker(project, name, id, title, started, agent) {
  const slug = id.toLowerCase();
  return {
    project_id: project, project_name: name, task_id: id, title, label: `kb-${slug}`,
    branch: `kb-${slug}`, worktree: `kb-${slug}`, started: iso(started), stale: false,
    agent: { task_id: id, worktree: `kb-${slug}`, detail: null, pr_number: null, pr_url: null,
      updated_at: iso(started + 10 * MIN), ...agent },
  };
}

// The demo fields of GET /api/agents at `now`: workers, jobs, counts, hold and usage.
export function demoAgents(now = new Date()) {
  const t = now.getTime();
  // Resets on the hour, as Claude's windows do: the 5-hour one 1 to 2 h from now.
  const reset5 = t - (t % H) + 2 * H;
  const resetWeek = reset5 + 3 * 24 * H + 3 * H;
  const rs = readings(reset5 - 5 * H, t);
  const used = rs.at(-1).pct;
  const five = outlook(used, 14, reset5, t, HOLD_5H);
  const week = outlook(38.5, 0.6, resetWeek, t, HOLD_WEEK);
  const pr = (n) => `https://github.com/example/webshop/pull/${n}`;
  return {
    workers: [
      worker("webshop", "Webshop", "T-008", "Paginate the admin order list", t - 25 * MIN,
        { state: "question", ci: "none", detail: "Should a page show 25 or 50 orders?" }),
      worker("webshop", "Webshop", "T-007", "Fix double charge on retried payments", t - 100 * MIN,
        { state: "working", ci: "pending", pr_number: 128, pr_url: pr(128) }),
      worker("mobile-app", "Mobile app", "T-016", "Push notification when an order ships", t - 50 * MIN,
        { state: "working", ci: "pending", pr_number: 42, pr_url: pr(42) }),
    ],
    jobs: [{ project_id: "webshop", task_id: "T-009", title: "Shareable wishlist links",
      rule: "review", status: "queued", started_at: null, position: 1 }],
    counts: { workers: 3, workers_by_project: { webshop: 2, "mobile-app": 1 },
      jobs_running: 0, jobs_queued: 1, needs_me: 1 },
    hold: null,
    usage: {
      five_hour: { pct: used, resets_at: iso(reset5) },
      week: { pct: week.pct, resets_at: iso(resetWeek) },
      hold: null,
      cap: { cap: 3, of: 4, projected: 3.4, text: `usage: 5-hour usage on course for ` +
        `${Math.round(five.at_reset)}% at the reset (hold ${HOLD_5H}%, burn 14.0%/h): at most 3 of 4 agents` },
      forecast: { five_hour: five, week, cap: 3, of: 4, bound: "5-hour", estimated: true,
        auto: false, readings: rs },
      error: null,
      checked_at: iso(t),
      limits: { hold_5h: HOLD_5H, hold_week: HOLD_WEEK, pace: true, auto: false },
    },
  };
}

// Page script (run before the board's own scripts) that puts `demo` over the fields of every
// GET /api/agents answer; other requests pass through untouched.
export function fetchOverride(demo) {
  return `(() => {
  const demo = ${JSON.stringify(demo)};
  const real = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const res = await real(input, init);
    const url = new URL(typeof input === "string" ? input : input.url, window.location.href);
    if (url.pathname !== "/api/agents" || !res.ok) return res;
    const body = Object.assign(await res.json(), demo);
    return new Response(JSON.stringify(body),
      { status: res.status, headers: { "Content-Type": "application/json" } });
  };
})();`;
}
