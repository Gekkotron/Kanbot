/* The Claude subscription usage gate (GET /api/usage, `usage` of GET /api/agents).
   Pure text and HTML helpers for the Agents panel (meters, pacing, hold notice) and the
   Settings modal (one line). */

import { usageChart } from "./usage-chart.js";

const DAY_MS = 24 * 3600 * 1000;
const pad = (n) => String(n).padStart(2, "0");

// "HH:MM" in local time; the short weekday first when `iso` is over 24 h after `now`.
function resetText(iso, now) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (d.getTime() - now.getTime() <= DAY_MS) return hm;
  return `${d.toLocaleDateString("en-US", { weekday: "short" })} ${hm}`;
}

function windowText(label, w, now) {
  if (!w) return "";
  const reset = w.resets_at ? resetText(w.resets_at, now) : "";
  return `${label} ${Math.round(w.pct)}%` + (reset ? ` (resets ${reset})` : "");
}

const CLI_NAMES = { claude: "Claude", codex: "Codex", gemini: "Gemini CLI" };
// The CLI's display name; a missing or unknown provider is Claude (older server answers).
export const cliName = (p) => CLI_NAMES[p] || "Claude";

export function usageLine(u, now = new Date()) {
  if (!u) return "";
  const parts = [windowText("5-hour", u.five_hour, now), windowText("week", u.week, now),
    windowText("today", u.day, now)].filter(Boolean);
  const name = cliName(u.provider);
  if (parts.length) return `${name} usage: ${parts.join(" · ")}`;
  return u.error ? `${name} usage unknown: ${u.error}` : "";
}

export function usageNotice(u) {
  if (!u) return "";
  return u.hold ? `${u.hold}. New workers and queued reviews start after the reset; running ones go on.` : "";
}

// "12" from 12.4, "0.4" from 0.43: whole numbers once the burn is 10 %/h or more.
function burnText(b) {
  return b >= 10 ? String(Math.round(b)) : String(Math.round(b * 10) / 10);
}

const n1 = (x) => Math.round(x * 10) / 10;
const clamp = (x) => Math.min(Math.max(x, 0), 100);
const esc = (s) => String(s).replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

// One usage window as a meter: `win` from `usage.five_hour|week`, `o` its forecast outlook or
// null, `hold` the hold setting (0 = off). Null without the window.
export function meterModel(label, win, o, hold, now = new Date()) {
  if (!win) return null;
  const reset = win.resets_at ? resetText(win.resets_at, now) : "";
  const usedPct = n1(clamp(win.pct));
  const on = hold > 0;
  let state = null;
  if (on && win.pct >= hold) state = "held";
  else if (on && o && o.hold_at) state = "warn";
  else if (o && on) state = "ok";
  const status = state === "held" ? `held until ${reset}`
    : state === "warn" ? `hits the hold at ${resetText(o.hold_at, now)}`
    : state === "ok" ? "stays under the hold" : "";
  return {
    label, reset, used: Math.round(win.pct), at: o ? Math.round(o.at_reset) : null,
    hold: on ? hold : null, state, status, usedPct,
    projPct: o ? n1(Math.max(clamp(o.at_reset) - usedPct, 0)) : 0, holdPct: on ? hold : null,
  };
}

// `chart`: SVG text drawn under the meter's foot, "" for none.
function meterHTML(m, chart = "") {
  const mod = m.state ? ` usage-meter--${m.state}` : "";
  const aria = `${m.label}: ${m.used}% now` + (m.at != null ? `, ${m.at}% at reset` : "") +
    (m.hold != null ? `, hold ${m.hold}%` : "");
  const proj = m.projPct > 0 ? `<span class="usage-meter__proj" style="left:${m.usedPct}%;width:${m.projPct}%"></span>` : "";
  // A label near an end of the bar is aligned to that end, so it stays within the bar.
  const edge = m.holdPct >= 88 ? " usage-meter__hold-label--end" : m.holdPct <= 12 ? " usage-meter__hold-label--start" : "";
  const hold = m.holdPct != null ? `<span class="usage-meter__hold" style="left:${m.holdPct}%"></span>` +
    `<span class="usage-meter__hold-label${edge}" style="left:${m.holdPct}%">hold ${m.hold}%</span>` : "";
  const at = m.at != null ? ` \u2192 <strong>${m.at}%</strong> at reset` : "";
  const status = m.status ? `<span class="usage-meter__status">${esc(m.status)}</span>` : "";
  return `<div class="usage-meter${mod}"><div class="usage-meter__head">` +
    `<span class="usage-meter__label">${esc(m.label)}</span>` +
    (m.reset ? `<span class="usage-meter__reset">resets ${esc(m.reset)}</span>` : "") + `</div>` +
    `<div class="usage-meter__bar" role="img" aria-label="${esc(aria)}">${proj}` +
    `<span class="usage-meter__used" style="width:${m.usedPct}%"></span>${hold}</div>` +
    `<div class="usage-meter__foot"><span><strong>${m.used}%</strong> now${at}</span>${status}</div>${chart}</div>`;
}

// The 5-hour and weekly meters of the Agents drawer; "" without either window.
export function usageMeters(u, now = new Date()) {
  if (!u) return "";
  const f = u.forecast || {};
  const l = u.limits || {};
  const five = meterModel("5-hour window", u.five_hour, f.five_hour, l.hold_5h || 0, now);
  const week = meterModel("Week", u.week, f.week, l.hold_week || 0, now);
  // A CLI with a daily window only (Gemini CLI) shows one "Today" meter, held by `hold_5h`.
  const day = !u.five_hour ? meterModel("Today", u.day, f.day, l.hold_5h || 0, now) : null;
  const html = (five ? meterHTML(five, usageChart(u)) : "") + (week ? meterHTML(week) : "") +
    (day ? meterHTML(day) : "");
  return html ? `<div class="usage-meters">${html}</div>` : "";
}

const escPacing = (p) => esc(p).replace(/5-hour burn \S+$/, (b) => `<span class="usage-pacing__burn">${b}</span>`);

// One block per CLI: `u` (the worker CLI, with its pacing line) then `u.providers[]`
// (meters or the error line only). "" without usage.
export function usageBlocks(u, now = new Date()) {
  if (!u) return "";
  return [u, ...(u.providers || [])].map((b, i) => {
    const meters = usageMeters(b, now);
    if (meters) {
      const pace = i === 0 ? pacingLine(b) : "";
      return `<section class="agents__sec agents__usage"><h3>${esc(cliName(b.provider))} usage</h3>${meters}` +
        (pace ? `<div class="usage-pacing">${escPacing(pace)}</div>` : "") + `</section>`;
    }
    const line = usageLine(b, now);
    return line ? `<div class="agents__usage">${esc(line)}</div>` : "";
  }).join("");
}

// "Pacing: 3 of 4 agents may run · 5-hour burn 14%/h"; "no estimate yet" while no agent ran;
// ", rising to 8" while the cap still climbs (one step per read) toward the estimate's target.
export function pacingLine(u) {
  const f = u && u.forecast;
  if (!f) return "";
  const parts = [];
  if (f.cap != null) {
    const label = f.auto ? "Auto" : "Pacing";
    const rising = f.target != null && f.target > f.cap ? `, rising to ${f.target}` : "";
    parts.push(f.estimated ? `${label}: ${f.cap} of ${f.of} agents may run${rising}`
      : "Pacing: no estimate yet (no board agent has run since Kanbot started)");
  }
  if (f.five_hour) parts.push(`5-hour burn ${burnText(f.five_hour.burn)}%/h`);
  return parts.join(" \u00b7 ");
}
