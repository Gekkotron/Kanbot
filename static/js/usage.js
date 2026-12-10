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
