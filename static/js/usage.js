/* The Claude subscription usage gate (GET /api/usage, `usage` of GET /api/agents).
   Pure text helpers for the Agents panel, the Agents button and the Settings modal. */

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

export function usageLine(u, now = new Date()) {
  if (!u) return "";
  const parts = [windowText("5-hour", u.five_hour, now), windowText("week", u.week, now)].filter(Boolean);
  if (parts.length) return `Claude usage: ${parts.join(" · ")}`;
  return u.error ? `Claude usage unknown: ${u.error}` : "";
}

export function usageNotice(u) {
  if (!u) return "";
  if (u.hold) return `${u.hold}. New workers and queued reviews start after the reset; running ones go on.`;
  return (u.cap && u.cap.text) || "";
}

// "12" from 12.4, "0.4" from 0.43: whole numbers once the burn is 10 %/h or more.
function burnText(b) {
  return b >= 10 ? String(Math.round(b)) : String(Math.round(b * 10) / 10);
}

function outlookText(o, now) {
  const at = o.hold_at ? `, hit at ${resetText(o.hold_at, now)}` : "";
  return `${Math.round(o.at_reset)}% at reset ${resetText(o.resets_at, now)} (hold ${o.hold}%${at})`;
}

// "forecast: 78% at reset 20:30 (hold 90%) · burn 14%/h · cap 3 of 4", plus the week when
// its budget sets the cap.
export function forecastLine(u, now = new Date()) {
  const f = u && u.forecast;
  const o = f && f.five_hour;
  if (!o) return "";
  const parts = [`forecast: ${outlookText(o, now)}`, `burn ${burnText(o.burn)}%/h`];
  if (f.cap != null) parts.push(`cap ${f.cap} of ${f.of}`);
  if (f.bound === "weekly" && f.week) parts.push(`week ${outlookText(f.week, now)}`);
  return parts.join(" · ");
}

const n1 = (x) => (Math.round(x * 10) / 10).toString();

// An SVG sparkline of the 5-hour window: the readings, the projected line to the reset and
// the hold. "" without a forecast of the 5-hour window.
export function sparkline(u, width = 240, height = 40) {
  const f = u && u.forecast;
  const o = f && f.five_hour;
  const rs = (f && f.readings) || [];
  const end = o ? Date.parse(o.resets_at) : NaN;
  if (!o || !rs.length || Number.isNaN(end)) return "";
  const start = end - 5 * 3600 * 1000;
  const top = Math.max(100, o.at_reset, ...rs.map((r) => r.pct));
  const x = (t) => n1(Math.min(Math.max((t - start) / (end - start), 0), 1) * width);
  const y = (p) => n1(height - (Math.max(p, 0) / top) * height);
  const pts = rs.map((r) => `${x(Date.parse(r.at))},${y(r.pct)}`).join(" ");
  const last = rs[rs.length - 1];
  return `<svg class="usage-spark" viewBox="0 0 ${width} ${height}" width="${width}" height="${height}" role="img" aria-label="5-hour usage: readings and forecast to the reset">` +
    `<line class="usage-spark__hold" x1="0" y1="${y(o.hold)}" x2="${width}" y2="${y(o.hold)}"/>` +
    `<line class="usage-spark__proj" x1="${x(Date.parse(last.at))}" y1="${y(last.pct)}" x2="${width}" y2="${y(o.at_reset)}"/>` +
    `<polyline class="usage-spark__used" points="${pts}"/></svg>`;
}
