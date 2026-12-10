/* Review split button (Review & merge ▾), auto-merge switch and the queued chip. */

import { $, state, api, toast, refreshErrors, escapeHTML, httpErrorMessage, emit } from "./core.js";
import { reviewActions, reviewBody, prefillBrief } from "./review-menu.js";
import { holdQueuedHint } from "./hold.js";
import { reviewUsageText } from "./review-tokens.js";

const REVIEWERS = [["claude", "Claude"], ["codex", "Codex"], ["gemini", "Gemini"], ["groq", "Groq"], ["nvidia", "NVIDIA"]];

// Fill the Reviewer select: "Default (<name>)" first, then the providers. Best effort: a
// failed load keeps the plain "Default".
async function loadReviewerChoices() {
  const sel = $("#review-reviewer");
  let cfg = null;
  try { cfg = await api("GET", "/api/settings/review"); } catch {}
  const list = cfg && cfg.providers ? cfg.providers.map(p => [p.id, p.name]) : REVIEWERS;
  const def = cfg ? (list.find(([id]) => id === cfg.reviewer) || [])[1] || cfg.reviewer : "";
  const keep = sel.value;
  sel.innerHTML = `<option value="">${escapeHTML(def ? `Default (${def})` : "Default")}</option>` +
    list.map(([id, name]) => `<option value="${escapeHTML(id)}">${escapeHTML(name)}</option>`).join("");
  sel.value = list.some(([id]) => id === keep) ? keep : "";
}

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
  const hold = state.agents && state.agents.hold;
  const why = hold ? `Waiting, ${hold.text}` : "Waiting for a free slot";
  return `<span class="chip chip--queued" title="${escapeHTML(why)} (${escapeHTML(all)})">⏳ ${what} · ${escapeHTML(queuedLabel(q))}</span>`;
}

function boardCard(id) {
  return Object.values((state.board && state.board.tasks) || {}).flat().find(x => x.id === id);
}

export function renderReview(t) {
  const field = $("#m-review-field");
  const shown = reviewActions(t, null, false).show;
  if (field.dataset.task !== t.id) {
    // Another card: the menu, Force and the fix box start closed.
    field.dataset.task = t.id;
    $("#review-force").checked = false;
    $("#review-reviewer").value = "";
    loadReviewerChoices();
    closeReviewMenu();
    $("#review-fix").hidden = true;
  }
  field.hidden = !shown;
  if (field.hidden) return;
  paintReview(t, boardCard(t.id));
}

// Refresh only the review section of the open card: the board is frozen while
// the modal is open, so a `jobs` message fetches fresh job state itself.
export async function refreshOpenReview(id) {
  if (!state.projectId) return;
  try {
    const qs = `project=${encodeURIComponent(state.projectId)}` +
      (state.showArchived ? "&include_archived=true" : "");
    const board = await api("GET", `/api/board?${qs}`);
    refreshErrors.ok("Review");
    if (!state.modalTask || state.modalTask.id !== id) return;
    state.board = board;
    renderReview(state.modalTask);
  } catch (e) {
    refreshErrors.fail("Review", e);
  }
}

export function paintReview(t, card) {
  const force = $("#review-force").checked;
  const a = reviewActions(t, card, force);
  const waiting = card && (card.queued || []).find(q => q.rule === "review");
  const paint = (el, act, title) => {
    el.disabled = !act.enabled;
    el.title = act.enabled ? title : act.why;
  };
  paint($("#btn-review"), a.merge, force
    ? "Start over: review the PR with Claude, fix if needed, and merge"
    : "Review the PR with Claude, fix if needed, and merge");
  paint($("#btn-review-only"), a.review, "Review the PR and post the findings; no fix, no merge");
  paint($("#btn-fix-now"), a.fix, "Run one fix round on the PR branch with your brief; no merge");
  $("#btn-fix-run").disabled = !a.fix.enabled;
  const held = holdQueuedHint(state.agents && state.agents.hold);
  $("#m-review-hint").textContent = a.busy ? "Review in progress…"
    : waiting && held ? `${held} (${queuedLabel(waiting)})`
    : waiting ? `Review queued, waiting for a free reviewer slot (${queuedLabel(waiting)})`
    : "";
  const usage = reviewUsageText(t.review_usage);
  $("#m-review-usage").textContent = usage;
  $("#m-review-usage").hidden = !usage;
}

function openReviewMenu() {
  $("#review-menu").hidden = false;
  $("#btn-review-menu").setAttribute("aria-expanded", "true");
}

export function closeReviewMenu() {
  $("#review-menu").hidden = true;
  $("#btn-review-menu").setAttribute("aria-expanded", "false");
}

// `mode`: merge, review or fix. A plain Review & merge sends no body (A.2.1).
export async function reviewTask(mode = "merge") {
  const t = state.modalTask;
  if (!t) return;
  const force = $("#review-force").checked;
  const body = reviewBody(mode, force, $("#review-brief").value, $("#review-reviewer").value);
  if (mode === "fix" && !body.brief) {
    toast("Write what the fix round should change", "err");
    return;
  }
  closeReviewMenu();
  $("#btn-review").disabled = true;
  try {
    const r = await api("POST", `/api/tasks/${encodeURIComponent(t.id)}/review`, body);
    toast(r.result || "Review started");
  } catch (e) {
    toast(httpErrorMessage(e), "err");
    // A refused fix keeps its brief: the dialog stays open to edit or cancel it.
    if (mode === "fix") {
      paintReview(t, boardCard(t.id));
      return;
    }
  }
  emit("task:close");
  await emit("board:load");
}

function openFixBox() {
  const t = state.modalTask;
  if (!t) return;
  closeReviewMenu();
  const box = $("#review-fix");
  const brief = $("#review-brief");
  if (box.hidden || !brief.value.trim()) brief.value = prefillBrief(t);
  box.hidden = false;
  brief.focus();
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
  $("#btn-review").addEventListener("click", () => reviewTask("merge"));
  $("#btn-review-menu").addEventListener("click", e => {
    e.stopPropagation();
    if ($("#review-menu").hidden) openReviewMenu(); else closeReviewMenu();
  });
  $("#btn-review-only").addEventListener("click", () => reviewTask("review"));
  $("#btn-fix-now").addEventListener("click", openFixBox);
  $("#btn-fix-run").addEventListener("click", () => reviewTask("fix"));
  $("#btn-fix-cancel").addEventListener("click", () => { $("#review-fix").hidden = true; });
  $("#review-force").addEventListener("change", () => {
    const t = state.modalTask;
    if (t) paintReview(t, boardCard(t.id));
  });
  // Clicks inside the menu (the Force box) keep it open; anywhere else closes it.
  $("#review-menu").addEventListener("click", e => e.stopPropagation());
  document.addEventListener("click", () => {
    if (!$("#review-menu").hidden) closeReviewMenu();
  });
  document.addEventListener("keydown", e => {
    if (e.key === "Escape" && !$("#review-menu").hidden) closeReviewMenu();
  });
}
