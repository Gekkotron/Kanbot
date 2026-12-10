/* The Statistics dialog: tiles, daily chart, per-project table and review tokens by card. */

import { $, $$, LS, lsGet, state, api, escapeHTML, trapFocus, releaseFocus } from "./core.js";
import { reviewTokensTable } from "./review-tokens.js";

// ----------------------------------------------------------- Statistics (T-335)

export const STATS_TZ = (() => {
  try { return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"; } catch { return "UTC"; }
})();
export const STATS_PERIODS = ["today", "7d", "30d", "all"];
// The saved period if it is still a known one, else the last 7 days.
export function statsPeriodFrom(stored) {
  return STATS_PERIODS.includes(stored) ? stored : "7d";
}
export const statsView = {
  period: statsPeriodFrom(lsGet(LS.STATS_PERIOD)),
  metric: "cards_done",
  project: "",
  data: null,
  failed: false,   // the last load failed: show the error, not "Loading…"
  seq: 0,          // numbers each load; only the latest one's answer is drawn
  options: null,   // the project list and body last drawn, to skip a redraw
  html: null,      // that changes nothing (an open dropdown and focus are kept)
  timer: null,
};

export async function loadStats() {
  const seq = ++statsView.seq;
  const q = new URLSearchParams({ tz: STATS_TZ });
  if (statsView.project) q.set("project", statsView.project);
  let data = null;
  try {
    data = await api("GET", `/api/stats?${q}`);
  } catch {
    if (seq !== statsView.seq) return;
    statsView.data = null;
    statsView.failed = true;
    if (!$("#stats-modal").hidden) renderStats();
    return;
  }
  if (seq !== statsView.seq) return;
  statsView.data = data;
  statsView.failed = false;
  if (!$("#stats-modal").hidden) renderStats();
}

export function scheduleStatsReload() {
  if ($("#stats-modal").hidden) return;
  clearTimeout(statsView.timer);
  statsView.timer = setTimeout(() => { statsView.timer = null; loadStats(); }, 1000);
}

export function fmtStat(value, unit) {
  return unit === "hours" ? `${Number(value).toFixed(1)} h` : String(value);
}

export function barPath(x, y, w, h) {
  // a bar with 4px rounded data end, anchored square on the baseline
  const r = Math.min(4, h, w / 2);
  return `M${x},${y + h}V${y + r}Q${x},${y} ${x + r},${y}H${x + w - r}Q${x + w},${y} ${x + w},${y + r}V${y + h}Z`;
}

export function statsChart(daily, metric) {
  const W = 600, H = 120, top = 14, base = 100, gap = 2;
  const n = daily.length;
  const bw = (W - gap * (n - 1)) / n;
  const values = daily.map((d) => Number(d[metric.key]) || 0);
  const max = Math.max(...values, 0);
  const scale = max > 0 ? (base - top) / max : 0;
  const fmtDay = (iso) => new Date(`${iso}T12:00:00`).toLocaleDateString(undefined, { month: "short", day: "numeric" });
  const bars = daily.map((d, i) => {
    const v = values[i];
    const x = i * (bw + gap);
    const h = v * scale;
    const tip = `${fmtDay(d.date)}: ${fmtStat(v, metric.unit)}`;
    return `<g class="stats__bar"><title>${escapeHTML(tip)}</title>`
      + `<rect class="stats__hit" x="${x.toFixed(2)}" y="0" width="${bw.toFixed(2)}" height="${base}"></rect>`
      + (h > 0 ? `<path d="${barPath(+x.toFixed(2), +(base - h).toFixed(2), +bw.toFixed(2), +h.toFixed(2))}"></path>` : "")
      + `</g>`;
  }).join("");
  const label = max > 0 ? `<text class="stats__axis" x="0" y="10">${escapeHTML(fmtStat(max, metric.unit))}</text>` : "";
  return `<svg class="stats__chart" viewBox="0 0 ${W} ${H}" role="img" aria-label="${escapeHTML(metric.label)} per day, last 30 days">
    ${label}<line class="stats__baseline" x1="0" x2="${W}" y1="${base}" y2="${base}"></line>${bars}
    <text class="stats__axis" x="0" y="${H - 4}">${escapeHTML(fmtDay(daily[0].date))}</text>
    <text class="stats__axis" x="${W}" y="${H - 4}" text-anchor="end">Today</text></svg>`;
}

export function statsTable(d, period = statsView.period) {
  if (!d.projects.length) return "";
  const rows = d.projects.filter((p) => d.metrics.some((m) => p.totals[period][m.key].value));
  const quiet = d.projects.length - rows.length;
  const head = `<tr><th>Project</th>${d.metrics.map((m) => `<th>${escapeHTML(m.label)}</th>`).join("")}</tr>`;
  const body = rows.map((p) => `<tr class="is-link" tabindex="0" data-project="${escapeHTML(p.id)}" title="Show only ${escapeHTML(p.name)}">
    <td>${escapeHTML(p.name)}</td>${d.metrics.map((m) => {
      const v = p.totals[period][m.key];
      return `<td>${escapeHTML(fmtStat(v.value, m.unit))}${v.exact ? "" : `<span class="stats__est" title="${escapeHTML(v.note)}">~</span>`}</td>`;
    }).join("")}</tr>`).join("");
  return `<section class="stats__sec"><h3>Per project</h3>
    ${rows.length ? `<div class="stats__table-wrap"><table class="stats__table"><thead>${head}</thead><tbody>${body}</tbody></table></div>` : ""}
    ${quiet ? `<div class="agents__muted">${quiet} project${quiet > 1 ? "s" : ""} with no activity in this period</div>` : ""}</section>`;
}

// The project picker: every active project, plus the selected one if archived.
export function statsProjectOptions(projects, selected) {
  const shown = (projects || []).filter((p) => !p.archived || p.id === selected);
  return `<option value="">All projects</option>`
    + shown.map((p) => `<option value="${escapeHTML(p.id)}">${escapeHTML(p.name)}</option>`).join("");
}

export function statsMetric(d, key) {
  return d.metrics.find((m) => m.key === key) || d.metrics[0];
}

export function renderStats() {
  $$("#stats-periods .stats__period").forEach((b) => {
    const on = b.dataset.period === statsView.period;
    b.classList.toggle("is-active", on);
    b.setAttribute("aria-selected", String(on));
  });
  const sel = $("#stats-project");
  const options = statsProjectOptions(state.projects, statsView.project);
  if (statsView.options !== options) {
    statsView.options = options;
    sel.innerHTML = options;
  }
  if (sel.value !== statsView.project) sel.value = statsView.project;
  const d = statsView.data;
  if (!d) {
    paintStatsBody(statsView.failed
      ? `<div class="agents__empty">Couldn't load statistics. Retrying…</div>`
      : `<div class="agents__empty">Loading…</div>`);
    return;
  }
  const totals = d.totals[statsView.period];
  const metric = statsMetric(d, statsView.metric);
  const tiles = d.metrics.map((m) => {
    const v = totals[m.key];
    const on = m.key === metric.key;
    return `<button class="stats__tile${on ? " is-active" : ""}" data-metric="${m.key}" aria-pressed="${on}" title="${escapeHTML(v.note)}">
      <span class="stats__value">${escapeHTML(fmtStat(v.value, m.unit))}${v.exact ? "" : `<span class="stats__est" aria-label="estimate">~</span>`}</span>
      <span class="stats__label">${escapeHTML(m.label)}</span></button>`;
  }).join("");
  const selNote = totals[metric.key];
  paintStatsBody(`<div class="stats__tiles">${tiles}</div>
    <p class="stats__note">${selNote.exact ? "Exact. " : "~ Estimate. "}${escapeHTML(selNote.note)}</p>
    <section class="stats__sec"><h3>${escapeHTML(metric.label)} per day, last 30 days</h3>${statsChart(d.daily, metric)}</section>
    ${statsTable(d)}
    ${reviewTokensTable(d.review_tokens)}
    <p class="agents__muted stats__foot">Times in ${escapeHTML(d.tz)} · ${d.running} worker${d.running === 1 ? "" : "s"} running now</p>`);
}

// Live events redraw the dialog about once a second: skip a redraw that
// changes nothing, and keep focus on the same tile or row across one that does.
export function paintStatsBody(html) {
  if (statsView.html === html) return;
  statsView.html = html;
  const body = $("#stats-body");
  const a = document.activeElement;
  const focus = a && body.contains(a)
    ? (a.dataset.metric ? `[data-metric="${a.dataset.metric}"]`
      : a.dataset.project ? `tr[data-project="${CSS.escape(a.dataset.project)}"]` : null)
    : null;
  body.innerHTML = html;
  const again = focus && body.querySelector(focus);
  if (again) again.focus({ preventScroll: true });
}

export async function openStats() {
  $("#stats-modal").hidden = false;
  trapFocus($("#stats-modal"));
  renderStats();
  await loadStats();
}

export function closeStats() {
  if ($("#stats-modal").hidden) return;
  clearTimeout(statsView.timer);
  statsView.timer = null;
  $("#stats-modal").hidden = true;
  releaseFocus($("#stats-modal"));
}

export function setStatsProject(id) {
  statsView.project = id || "";
  renderStats();
  loadStats();
}

export function initStats() {
  $("#btn-stats").addEventListener("click", openStats);
  $$("[data-close-stats]").forEach((el) => el.addEventListener("click", closeStats));
  $("#stats-periods").addEventListener("click", (e) => {
    const b = e.target.closest(".stats__period");
    if (!b) return;
    statsView.period = b.dataset.period;
    localStorage.setItem(LS.STATS_PERIOD, statsView.period);
    renderStats();
  });
  $("#stats-project").addEventListener("change", (e) => setStatsProject(e.target.value));
  const body = $("#stats-body");
  body.addEventListener("click", (e) => {
    const tile = e.target.closest(".stats__tile");
    if (tile) {
      statsView.metric = tile.dataset.metric;
      renderStats();
      return;
    }
    const row = e.target.closest("tr.is-link");
    if (row) setStatsProject(row.dataset.project);
  });
  body.addEventListener("keydown", (e) => {
    if (e.key !== "Enter" && e.key !== " ") return;
    const row = e.target.closest("tr.is-link");
    if (!row) return;
    e.preventDefault();
    setStatsProject(row.dataset.project);
  });
}
