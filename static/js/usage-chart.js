/* The chart under the 5-hour usage meter (T-636): the readings of the current window
   (`usage.forecast.readings`) from the window's start to its reset, and the even pace that
   lands on the hold at the reset. Pure SVG text; the hover is CSS only, since the Agents
   drawer is re-rendered on every update. */

const WINDOW_MS = 5 * 3600 * 1000;
const W = 320, H = 118, LEFT = 4, RIGHT = 8, TOP = 18, BASE = 98;
/** A tick label is skipped this close to an edge, and a hover tip is anchored to it. */
const TICK_EDGE = 14, TIP_EDGE = 40;

const pad = (n) => String(n).padStart(2, "0");
const r1 = (v) => Math.round(v * 10) / 10;
const clamp = (p) => Math.min(Math.max(p, 0), 100);
const hm = (t) => {
  const d = new Date(t);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
};

// The chart's geometry, or null without a reset time or two readings in the window.
export function chartModel(u) {
  const reset = u && u.five_hour && Date.parse(u.five_hour.resets_at);
  const f = u && u.forecast;
  if (!reset || !f || !Array.isArray(f.readings)) return null;
  const start = reset - WINDOW_MS;
  const x = (t) => r1(LEFT + ((t - start) / WINDOW_MS) * (W - LEFT - RIGHT));
  const y = (p) => r1(BASE - (clamp(p) / 100) * (BASE - TOP));
  const points = f.readings
    .map((r) => ({ t: Date.parse(r.at), pct: r.pct }))
    .filter((r) => r.t >= start && r.t <= reset)
    .sort((a, b) => a.t - b.t)
    .map((r) => ({ ...r, x: x(r.t), y: y(r.pct), tip: `${hm(r.t)} · ${Math.round(r.pct)}%` }));
  if (points.length < 2) return null;
  const hold = u.limits && u.limits.hold_5h > 0 ? u.limits.hold_5h : 100;
  const target = f.five_hour && f.five_hour.hold != null ? f.five_hour.hold : hold;
  const ticks = [];
  const d = new Date(start);
  d.setMinutes(0, 0, 0);
  if (d.getTime() < start) d.setHours(d.getHours() + 1);
  for (; d.getTime() <= reset; d.setHours(d.getHours() + 1)) {
    const tx = x(d.getTime());
    if (tx >= LEFT + TICK_EDGE && tx <= W - RIGHT - TICK_EDGE) ticks.push({ x: tx, label: hm(d) });
  }
  return { points, ticks, reset, pace: { x1: x(start), y1: y(0), x2: x(reset), y2: y(target), target } };
}

function band(p, left, right) {
  const anchor = p.x < TIP_EDGE ? "start" : p.x > W - TIP_EDGE ? "end" : "middle";
  return `<g class="usage-chart__hit"><rect x="${left}" y="0" width="${r1(right - left)}" height="${BASE}"></rect>` +
    `<g class="usage-chart__tip"><line x1="${p.x}" y1="${TOP}" x2="${p.x}" y2="${BASE}"></line>` +
    `<circle cx="${p.x}" cy="${p.y}" r="3.5"></circle>` +
    `<text x="${p.x}" y="11" text-anchor="${anchor}">${p.tip}</text></g></g>`;
}

// The chart as SVG text; "" when there is nothing to draw.
export function usageChart(u) {
  const m = chartModel(u);
  if (!m) return "";
  const { points: ps, pace } = m;
  const first = ps[0], last = ps[ps.length - 1];
  const aria = `5-hour usage: ${Math.round(first.pct)}% at ${hm(first.t)}, ${Math.round(last.pct)}% at ${hm(last.t)}; ` +
    `an even pace reaches ${pace.target}% at the ${hm(m.reset)} reset`;
  const grid = m.ticks.map((t) => `<line class="usage-chart__grid" x1="${t.x}" y1="${TOP}" x2="${t.x}" y2="${BASE}"></line>` +
    `<text class="usage-chart__tick" x="${t.x}" y="${H - 6}" text-anchor="middle">${t.label}</text>`).join("");
  const xy = ps.map((p) => `${p.x},${p.y}`);
  const mid = (i) => r1((ps[i].x + ps[i + 1].x) / 2);
  const bands = ps.map((p, i) => band(p, i === 0 ? 0 : mid(i - 1), i === ps.length - 1 ? W : mid(i))).join("");
  return `<svg class="usage-chart" viewBox="0 0 ${W} ${H}" role="img" aria-label="${aria}">${grid}` +
    `<line class="usage-chart__base" x1="0" y1="${BASE}" x2="${W}" y2="${BASE}"></line>` +
    `<path class="usage-chart__area" d="M${first.x},${BASE}L${xy.join("L")}L${last.x},${BASE}Z"></path>` +
    `<line class="usage-chart__pace" x1="${pace.x1}" y1="${pace.y1}" x2="${pace.x2}" y2="${pace.y2}"></line>` +
    `<text class="usage-chart__pace-label" x="${r1(pace.x2 - 2)}" y="${r1(pace.y2 - 6)}" text-anchor="end">Even pace</text>` +
    `<polyline class="usage-chart__line" points="${xy.join(" ")}"></polyline>` +
    `<circle class="usage-chart__now" cx="${last.x}" cy="${last.y}" r="3.5"></circle>${bands}</svg>`;
}
