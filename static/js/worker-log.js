/* The worker's log in the card dialog: the timestamped messages and tool calls of its
 * Claude Code sessions (GET /api/tasks/{id}/worker/log). */

import { $, api, escapeHTML, httpErrorMessage } from "./core.js";

export const LOG_LIMIT = 200;

// Each load is numbered: an answer for a card that is no longer open, or older than a
// later load, is dropped.
let loadSeq = 0;

// Log lines are seconds apart: the time keeps its seconds, in the viewer's zone.
export function logTime(ts) {
  const d = new Date(ts);
  if (isNaN(d)) return ts;
  return d.toLocaleString(undefined, {
    day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit",
  });
}

export function entryBadge(e) {
  if (e.kind === "tool_use") return e.tool || "tool";
  if (e.kind === "tool_result") return "result";
  return e.role === "user" ? "prompt" : "claude";
}

export function logEntryHTML(e) {
  return `<li class="wlog__entry wlog__entry--${escapeHTML(e.kind)} wlog__entry--${escapeHTML(e.role)}">`
    + `<div class="wlog__meta"><time datetime="${escapeHTML(e.at)}">${escapeHTML(logTime(e.at))}</time>`
    + `<span class="wlog__badge">${escapeHTML(entryBadge(e))}</span></div>`
    + `<pre class="wlog__text">${escapeHTML(e.text)}</pre></li>`;
}

export function logSummary(body) {
  const n = (body.entries || []).length;
  if (!n) return "No transcript found for this worker yet.";
  const s = (body.sessions || []).length;
  const shown = body.partial ? `last ${n} entr${n === 1 ? "y" : "ies"} shown, older ones not counted`
    : body.truncated ? `${body.total} entries, last ${n} shown` : `${n} entr${n === 1 ? "y" : "ies"}`;
  return `${shown} · ${s} session${s === 1 ? "" : "s"}`;
}

// Hide and empty the log: a newly opened card starts without one.
export function resetWorkerLog() {
  loadSeq++;
  $("#m-worker-log").hidden = true;
  $("#m-wlog-list").innerHTML = "";
  $("#m-wlog-summary").textContent = "";
}

export async function loadWorkerLog() {
  const taskId = $("#modal").dataset.taskId;
  if (!taskId) return;
  const seq = ++loadSeq;
  const section = $("#m-worker-log");
  const opening = section.hidden;
  section.hidden = false;
  $("#m-wlog-summary").textContent = "Loading…";
  let body;
  try {
    body = await api("GET", `/api/tasks/${encodeURIComponent(taskId)}/worker/log?limit=${LOG_LIMIT}`);
  } catch (e) {
    if (seq !== loadSeq) return;
    $("#m-wlog-summary").textContent = `Cannot load the log: ${httpErrorMessage(e)}`;
    $("#m-wlog-list").innerHTML = "";
    return;
  }
  if (seq !== loadSeq || $("#modal").dataset.taskId !== taskId) return;
  $("#m-wlog-summary").textContent = logSummary(body);
  const list = $("#m-wlog-list");
  list.innerHTML = (body.entries || []).map(logEntryHTML).join("");
  list.scrollTop = list.scrollHeight;   // newest at the bottom, in view
  if (opening) section.scrollIntoView({ block: "nearest", behavior: "smooth" });
}

export function initWorkerLog() {
  $("#btn-worker-log").addEventListener("click", loadWorkerLog);
  $("#btn-wlog-refresh").addEventListener("click", loadWorkerLog);
  $("#btn-wlog-hide").addEventListener("click", resetWorkerLog);
}
