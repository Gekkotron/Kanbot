/* The card dialog: opening, live refresh, saving, links, comments, approve, archive. */

import { catchUpBoard, loadBoard } from "./board.js";
import { $, $$, STATUS_TITLE, state, api, toast, httpErrorMessage, escapeHTML, trapFocus, releaseFocus } from "./core.js";
import { cancelDictation } from "./mic.js";
import { parseTaskRoute } from "./router.js";
import { loadProjects } from "./sidebar.js";
import { resetPainted, paintTaskSections, renderLinks, renderHistory } from "./task-sections.js";
import { initWorkerLog, resetWorkerLog } from "./worker-log.js";

export const HISTORY_LIMIT = 200;

// Every dialog fetch is numbered. Live updates close together start fetches
// whose answers can land out of order: an answer older than the one on screen,
// or older than a later open, is dropped instead of drawing a stale card.
let taskFetchSeq = 0;
let taskOpenSeq = 0;   // the latest openTaskModal
let taskShownSeq = 0;  // the fetch whose answer the dialog shows

// A reload answer older than the latest open, or than the answer on screen.
export function isStaleReload(seq, openSeq, shownSeq) {
  return seq < openSeq || seq < shownSeq;
}

export function taskUrl(projectId, id) {
  return `/p/${projectId}/t/${encodeURIComponent(id)}`;
}

// Title and blocker are one-line values; the field only wraps.
export function oneLine(s) {
  return s.replace(/\s*\n\s*/g, " ").trim();
}

// The PATCH body saveModal sends from the dialog's raw field values.
export function taskPatch(f) {
  return {
    title: oneLine(f.title),
    description: f.description,
    acceptance: f.acceptance,
    priority: f.priority,
    size: f.size,
    // "" clears the blocker (null would mean "leave unchanged")
    external_blocker: oneLine(f.blocker),
  };
}

// The POST …/assign body when the assignee field differs from `baseline`, else null.
export function assigneeChange(baseline, value) {
  const assignee = value.trim();
  if ((baseline || "") === assignee) return null;
  return { assignee: assignee || null };
}

export function approveErrorText(id, err) {
  return err.message.startsWith("HTTP 409") ? `${id} was moved meanwhile, not approved` : `Error: ${err.message}`;
}

export function moveErrorText(id, err) {
  return err.message.startsWith("HTTP 409") ? `${id} was moved meanwhile, not moved` : `Error: ${err.message}`;
}

// The statuses the dialog's status control offers: the board's columns, in
// order (every known status before the board has loaded), plus the card's own
// status if the board does not show it.
export function statusOptions(columns, current) {
  const opts = columns && columns.length
    ? columns.map((c) => ({ id: c.id, title: c.title }))
    : Object.entries(STATUS_TITLE).map(([id, title]) => ({ id, title }));
  if (current && !opts.some((o) => o.id === current)) {
    opts.push({ id: current, title: STATUS_TITLE[current] || current });
  }
  return opts;
}

export function statusOptionsHTML(opts, current) {
  return opts.map((o) =>
    `<option value="${escapeHTML(o.id)}"${o.id === current ? " selected" : ""}>${escapeHTML(o.title)}</option>`,
  ).join("");
}

// Show status `s` in the dialog's status control.
function paintStatus(s) {
  const sel = $("#m-status");
  sel.innerHTML = statusOptionsHTML(statusOptions(state.board && state.board.columns, s), s);
  sel.value = s;
  $("#m-status-pill").dataset.status = s;
  delete $("#m-status-pill").dataset.pending;
}

// What an event on the status select does. A closed native select changes its
// value on arrow keys and type-ahead letters, so a keyboard change only holds
// the new status until Enter or leaving the control; Escape puts the shown
// status back. A pick with the pointer moves the card at once.
export function statusEventAction(type, { key, keyed } = {}) {
  if (type === "change") return keyed ? "hold" : "commit";
  if (type === "blur") return "commit";
  if (type === "keydown") {
    if (key === "Enter") return "commit";
    if (key === "Escape") return "revert";
  }
  return null;
}

export function archiveToast(t) {
  return t.archived_at ? `${t.id} restored to the board` : `${t.id} archived`;
}

export async function openTaskModal(taskId) {
  cancelDictation();
  const seq = ++taskFetchSeq;
  taskOpenSeq = seq;
  let t;
  try {
    t = await api("GET", `/api/tasks/${encodeURIComponent(taskId)}?history_limit=${HISTORY_LIMIT}`);
  } catch (e) {
    if (seq === taskOpenSeq) toast(`Failed to load ${taskId}`, "err");
    return;
  }
  if (seq !== taskOpenSeq) return;
  taskShownSeq = seq;
  state.modalTask = t;
  $("#modal").dataset.taskId = t.id;
  $("#m-id").textContent = t.id;
  $("#m-id").title = "Copy link to this card";
  paintStatus(t.status);
  $("#m-archived").hidden = !t.archived_at;
  $("#m-title").value = t.title || "";
  $("#m-priority").value = t.priority || "normal";
  $("#m-size").value = t.size || "";
  $("#m-assignee").value = t.assignee || "";
  $("#m-description").value = t.description || "";
  $("#m-acceptance").value = t.acceptance || "";
  $("#m-blocker").value = t.external_blocker || "";
  $("#btn-archive-task").textContent = t.archived_at ? "Unarchive" : "Archive";
  resetPainted();
  resetWorkerLog();
  paintTaskSections(t);
  $("#m-comment").value = "";
  syncModalPriority();
  $("#modal").hidden = false;
  trapFocus($("#modal"));
  $(".td__body").scrollTop = 0;
  fitTitle();
  history.replaceState(history.state, "", taskUrl(t.project_id, t.id));
}

// Re-fetch the open card and refresh its live sections (status, links, worker,
// review, history) without closing the modal. Form fields the user may be
// editing (title, description, ..., the comment box) are left untouched, and the
// panel's scroll position is kept. A failed fetch (e.g. 404) leaves the modal as is.
export async function reloadOpenTask(id) {
  const seq = ++taskFetchSeq;
  let t;
  try {
    t = await api("GET", `/api/tasks/${encodeURIComponent(id)}?history_limit=${HISTORY_LIMIT}`);
  } catch {
    return;
  }
  if (isStaleReload(seq, taskOpenSeq, taskShownSeq)) return;
  if (!state.modalTask || state.modalTask.id !== id) return;
  taskShownSeq = seq;
  const body = $(".td__body");
  const top = body.scrollTop;
  const active = document.activeElement;
  const sel = active && "selectionStart" in active ? [active.selectionStart, active.selectionEnd] : null;
  // Keep the editable-field baseline (assignee) so saveModal's diff stays correct.
  state.modalTask = { ...t, assignee: state.modalTask.assignee };
  paintStatus(t.status);
  $("#m-archived").hidden = !t.archived_at;
  $("#btn-archive-task").textContent = t.archived_at ? "Unarchive" : "Archive";
  paintTaskSections(t);
  body.scrollTop = top;
  if (active && active !== document.activeElement && document.contains(active)) {
    active.focus({ preventScroll: true });
    if (sel) { try { active.setSelectionRange(sel[0], sel[1]); } catch {} }
  }
}

export async function copyTaskLink() {
  const t = state.modalTask;
  if (!t) return;
  const url = `${location.origin}${taskUrl(t.project_id, t.id)}`;
  try {
    await navigator.clipboard.writeText(url);
    toast("Link copied");
  } catch {
    toast(url);
  }
}

export async function toggleArchiveTask() {
  const t = state.modalTask;
  if (!t) return;
  try {
    await api("POST", `/api/tasks/${encodeURIComponent(t.id)}/archive`, { archived: !t.archived_at });
    toast(archiveToast(t));
    closeModal();
    await loadBoard();
    await loadProjects();
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
  }
}

// Grow the title and prose fields to fit their text, so the sheet scrolls, not each field.
export const FIT_FIELDS = ["#m-title", "#m-description", "#m-acceptance", "#m-blocker"];
export function fitField(el) {
  const border = el.offsetHeight - el.clientHeight;
  el.style.height = "auto";
  el.style.height = `${el.scrollHeight + border}px`;
}
export function fitTitle() {
  FIT_FIELDS.forEach((sel) => fitField($(sel)));
}

export function syncModalPriority() {
  $("#m-panel").dataset.priority = $("#m-priority").value;
}

// The human's own Backlog → Approved, sent without an actor header so it is
// recorded as the user, like a drag. The dialog stays open with unsaved edits kept.
export async function approveTask() {
  const t = state.modalTask;
  if (!t) return;
  $("#btn-approve").disabled = true;
  try {
    await api("POST", `/api/tasks/${encodeURIComponent(t.id)}/move`, {
      to_status: "approved",
      expected_from: "backlog",
    });
    toast(`${t.id} → ${STATUS_TITLE.approved}`);
  } catch (e) {
    toast(approveErrorText(t.id, e), "err");
  }
  await reloadOpenTask(t.id);
  await loadBoard();
  await loadProjects();
}

// The status control committed a new status: the human's own move, sent without an
// actor header like a drag, guarded by the status the dialog shows. The dialog
// stays open with unsaved edits kept; the board catches up when it closes.
let moving = false;
export async function moveFromModal() {
  const t = state.modalTask;
  const to = $("#m-status").value;
  if (!t || moving || to === t.status) return;
  moving = true;
  try {
    await api("POST", `/api/tasks/${encodeURIComponent(t.id)}/move`, { to_status: to, expected_from: t.status });
    toast(`${t.id} → ${STATUS_TITLE[to] || to}`);
  } catch (e) {
    toast(moveErrorText(t.id, e), "err");
    paintStatus(t.status);
  } finally {
    moving = false;
  }
  await reloadOpenTask(t.id);
  await loadBoard();
  await loadProjects();
}

// Wire the status select: keyboard changes wait for Enter or blur, see statusEventAction.
let statusKeyed = false;
function initStatusControl() {
  const sel = $("#m-status");
  sel.addEventListener("pointerdown", () => { statusKeyed = false; });
  const handle = (e) => {
    if (e.type === "keydown" && e.key !== "Enter" && e.key !== "Escape") statusKeyed = true;
    const action = statusEventAction(e.type, { key: e.key, keyed: statusKeyed });
    const t = state.modalTask;
    if (action === "hold") {
      if (t && sel.value !== t.status) $("#m-status-pill").dataset.pending = "";
      else delete $("#m-status-pill").dataset.pending;
    } else if (action === "revert") {
      if (t && sel.value !== t.status) { e.preventDefault(); e.stopPropagation(); paintStatus(t.status); }
    } else if (action === "commit") {
      if (e.type === "keydown" && t && sel.value !== t.status) e.preventDefault();
      moveFromModal();
    }
  };
  ["change", "keydown", "blur"].forEach((type) => sel.addEventListener(type, handle));
}

// Force the card past the worker limits: the autopilot starts it on its next run.
export async function startNow() {
  const t = state.modalTask;
  if (!t) return;
  $("#btn-start-now").disabled = true;
  try {
    await api("POST", `/api/tasks/${encodeURIComponent(t.id)}/start`);
    toast(`${t.id} starts next`);
  } catch (e) {
    toast(`Cannot start ${t.id}: ${httpErrorMessage(e)}`, "err");
  }
  await reloadOpenTask(t.id);
}

export function closeModal() {
  cancelDictation();
  const wasOpen = !$("#modal").hidden;
  $("#modal").hidden = true;
  releaseFocus($("#modal"));
  delete $("#modal").dataset.taskId;
  // The Review menu, Force and the fix box start closed when a card opens again.
  delete $("#m-review-field").dataset.task;
  state.modalTask = null;
  catchUpBoard();
  if (wasOpen && state.projectId && parseTaskRoute()) {
    history.replaceState(history.state, "", `/p/${state.projectId}`);
  }
}

export async function saveModal() {
  const taskId = $("#modal").dataset.taskId;
  if (!taskId) return;
  const payload = taskPatch({
    title: $("#m-title").value,
    description: $("#m-description").value,
    acceptance: $("#m-acceptance").value,
    priority: $("#m-priority").value,
    size: $("#m-size").value,
    blocker: $("#m-blocker").value,
  });
  const assignee = $("#m-assignee").value;
  try {
    await api("PATCH", `/api/tasks/${taskId}`, payload);
    const change = state.modalTask && assigneeChange(state.modalTask.assignee, assignee);
    if (change) await api("POST", `/api/tasks/${taskId}/assign`, change);
    toast(`${taskId} saved`);
    closeModal();
    await loadBoard();
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
  }
}

export async function addLink() {
  const taskId = $("#modal").dataset.taskId;
  if (!taskId) return;
  const type = $("#m-link-type").value;
  const value = $("#m-link-value").value.trim();
  if (!value) return;
  try {
    await api("POST", `/api/tasks/${taskId}/links`, { type, value });
    $("#m-link-value").value = "";
    const t = await api("GET", `/api/tasks/${taskId}?history_limit=0`);
    renderLinks(t.links);
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
  }
}

export async function addComment() {
  const taskId = $("#modal").dataset.taskId;
  if (!taskId) return;
  const text = $("#m-comment").value.trim();
  if (!text) return;
  try {
    await api("POST", `/api/tasks/${taskId}/comment`, { text });
    $("#m-comment").value = "";
    const t = await api("GET", `/api/tasks/${taskId}?history_limit=${HISTORY_LIMIT}`);
    renderHistory(t.history, t.history_total);
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
  }
}

export function initTaskModal() {
  $$("[data-close]").forEach((el) => el.addEventListener("click", closeModal));
  $("#btn-save").addEventListener("click", saveModal);
  $("#btn-add-link").addEventListener("click", addLink);
  $("#btn-add-comment").addEventListener("click", addComment);
  $("#btn-approve").addEventListener("click", approveTask);
  $("#btn-start-now").addEventListener("click", startNow);
  initWorkerLog();
  $("#btn-archive-task").addEventListener("click", toggleArchiveTask);
  $("#m-id").addEventListener("click", copyTaskLink);
  $("#m-priority").addEventListener("change", syncModalPriority);
  initStatusControl();
  FIT_FIELDS.forEach((sel) => $(sel).addEventListener("input", (e) => fitField(e.target)));
  // Re-fit once web fonts land (glyph widths change line breaks) and on resize.
  const refit = () => { if (!$("#modal").hidden) fitTitle(); };
  if (document.fonts) document.fonts.ready.then(refit);
  window.addEventListener("resize", refit);
  ["#m-title", "#m-blocker"].forEach((sel) => $(sel).addEventListener("keydown", (e) => {
    if (e.key === "Enter") e.preventDefault();   // one-line values; the field only wraps
  }));
  $("#m-comment").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.isComposing) { e.preventDefault(); addComment(); }
  });
  $("#m-link-value").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.isComposing) { e.preventDefault(); addLink(); }
  });
}
