/* Review button, auto-merge switch and the queued chip. */

import { $, state, api, toast, escapeHTML, httpErrorMessage, emit } from "./core.js";

export function taskPrUrl(t) {
  if (t.agent && t.agent.pr_url) return t.agent.pr_url;
  const l = (t.links || []).find(x => x.type === "pr");
  return l ? l.value : null;
}

export function queuedLabel(q) {
  return q.position === 1 ? "next in line" : `${q.position - 1} ahead`;
}

export function queuedChipHTML(t) {
  const q = (t.queued || [])[0];
  if (!q || (t.running || []).length) return "";
  const what = q.rule === "review" ? "review" : "agent";
  const all = t.queued.map(x => `${x.rule}: ${queuedLabel(x)}`).join(", ");
  return `<span class="chip chip--queued" title="Waiting for a free slot (${escapeHTML(all)})">⏳ ${what} · ${escapeHTML(queuedLabel(q))}</span>`;
}

export function renderReview(t) {
  const field = $("#m-review-field");
  const hasPr = !!taskPrUrl(t);
  field.hidden = !(t.status === "testing" && hasPr);
  if (field.hidden) return;
  const card = Object.values((state.board && state.board.tasks) || {}).flat().find(x => x.id === t.id);
  paintReview(t, card);
}

// Refresh only the review section of the open card: the board is frozen while
// the modal is open, so a `jobs` message fetches fresh job state itself.
export async function refreshOpenReview(id) {
  if (!state.projectId) return;
  try {
    const qs = `project=${encodeURIComponent(state.projectId)}` +
      (state.showArchived ? "&include_archived=true" : "");
    const board = await api("GET", `/api/board?${qs}`);
    if (!state.modalTask || state.modalTask.id !== id) return;
    state.board = board;
    renderReview(state.modalTask);
  } catch {}
}

export function paintReview(t, card) {
  const btn = $("#btn-review");
  const hint = $("#m-review-hint");
  const busy = !!(card && (card.running || []).includes("review"));
  const waiting = card && (card.queued || []).find(q => q.rule === "review");
  btn.disabled = busy || !!waiting;
  btn.title = busy ? "A review is already running"
    : waiting ? "A review is already queued for this card"
    : "Review the PR with Claude, fix if needed, and merge";
  hint.textContent = busy ? "Review in progress…"
    : waiting ? `Review queued, waiting for a free reviewer slot (${queuedLabel(waiting)})`
    : "";
}

export async function reviewTask() {
  const t = state.modalTask;
  if (!t) return;
  const btn = $("#btn-review");
  btn.disabled = true;
  try {
    const r = await api("POST", `/api/tasks/${encodeURIComponent(t.id)}/review`);
    toast(r.result || "Review started");
  } catch (e) {
    toast(httpErrorMessage(e), "err");
  }
  emit("task:close");
  await emit("board:load");
}

export function syncAutoMerge() {
  const btn = $("#btn-automerge");
  if (!btn) return;
  const cur = state.projects.find(p => p.id === state.projectId);
  const on = !!(cur && cur.auto_merge);
  btn.classList.toggle("is-on", on);
  btn.setAttribute("aria-checked", on ? "true" : "false");
  btn.hidden = !cur;
}

export async function toggleAutoMerge() {
  const cur = state.projects.find(p => p.id === state.projectId);
  if (!cur) return;
  try {
    await api("PATCH", `/api/projects/${encodeURIComponent(cur.id)}`, { auto_merge: !cur.auto_merge });
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
  }
  await emit("projects:load");
}

export function initReview() {
  $("#btn-automerge").addEventListener("click", toggleAutoMerge);
  $("#btn-review").addEventListener("click", reviewTask);
}
