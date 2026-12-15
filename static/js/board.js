/* The board: columns, cards, collapse, quick-add, drag-drop and loading. */

import { $, $$, STATUS_TITLE, saveCollapsed, state, api, toast, escapeHTML, emit } from "./core.js";
import { renderTaskCount, matchesFilters } from "./filters.js";
import { recheckBlocked } from "./blocked.js";
import { navigateTo } from "./router.js";
import { updateNeedsMe, loadProjects } from "./sidebar.js";
import { onActivate, focusKey, findFocusTarget } from "./board-keys.js";
import { cardEl, cardSignature } from "./board-card.js";
import { saveColumnScroll, restoreColumnScroll } from "./board-scroll.js";
import { reconcileChildren, reuseCard, columnsKey } from "./board-reconcile.js";

// Re-exported: the card and scroll helpers used to live here.
export { TRACE_MS, PRIO_CHIP, prioChipHTML, sizeChipHTML, cardClasses, cardEl } from "./board-card.js";
export { saveColumnScroll, restoreColumnScroll, restoredScrollTop } from "./board-scroll.js";

let renderedProject = null;  // project whose board is on screen

// Draw the board. A refresh of the same project with the same columns is done in
// place: the column elements and their Sortable instances stay, and so do the
// cards whose markup did not change (keeping their focus and running light), so
// a refresh does not rebuild the page. Another project, or other columns, start afresh.
export function render(board) {
  state.board = board;
  if (board.project) {
    state.project = board.project;
    $("#topbar-title").textContent = board.project.name;
    $("#proj-mark").style.background = board.project.color;
  }
  updateNeedsMe();
  const root = $("#board");
  // A refresh of the same project keeps where the reader was; another project
  // opens at the top. Compare the board being drawn, not the selected project.
  const drawn = board.project ? board.project.id : state.projectId;
  const sameProject = renderedProject === drawn;
  renderedProject = drawn;
  const key = columnsKey(board.columns);
  const inPlace = sameProject && root.dataset.columns === key && root.children.length === board.columns.length;
  const scrollLeft = sameProject ? root.scrollLeft : 0;
  const colScroll = sameProject ? saveColumnScroll() : new Map();
  const refocus = sameProject ? focusKey(document.activeElement) : null;
  if (!inPlace) {
    root.innerHTML = "";
    root.dataset.columns = key;
    for (const col of board.columns) root.appendChild(buildColumn(col));
  }
  const existing = new Map();
  for (const el of root.querySelectorAll(".card")) existing.set(el.dataset.taskId, el);
  let total = 0;
  let visible = 0;
  for (const colEl of root.children) {
    const col = board.columns.find(c => c.id === colEl.dataset.status);
    const list = board.tasks[col.id] || [];
    total += list.length;
    const cards = [];
    for (const t of list) {
      const card = reuseCard(existing, t.id, cardSignature(t), () => cardEl(t));
      const shown = matchesFilters(t);
      card.classList.toggle("is-hidden", !shown);
      if (shown) visible++;
      cards.push(card);
    }
    reconcileChildren(colEl.querySelector(".col__list"), cards);
    updateColumnHead(colEl, col, list.length);
  }
  if (root.scrollLeft !== scrollLeft) root.scrollLeft = scrollLeft;
  restoreColumnScroll(colScroll);
  const again = findFocusTarget(root, refocus);
  if (again && again !== document.activeElement) again.focus({ preventScroll: true });
  // stats
  renderTaskCount(visible, total);
}

// One empty column: head, list and their handlers. What changes between
// refreshes (title, count, collapse, Recheck) is set by updateColumnHead.
function buildColumn(col) {
  const colEl = document.createElement("section");
  colEl.className = "col";
  colEl.dataset.status = col.id;
  colEl.innerHTML = `
    <header class="col__head">
      <span class="col__chevron" aria-hidden="true">▾</span>
      <span class="col__title" data-col="${escapeHTML(col.id)}" role="button" tabindex="0"></span>
      <span class="col__count"></span>
      <button class="col__quickadd" title="Quick add (n)" aria-label="Add">+</button>
    </header>
    <div class="col__list" data-status="${escapeHTML(col.id)}"></div>
  `;
  Sortable.create(colEl.querySelector(".col__list"), {
    group: "tasks",
    animation: 140,
    ghostClass: "sortable-ghost",
    chosenClass: "sortable-chosen",
    dragClass: "sortable-drag",
    onStart: () => { state.isDragging = true; },
    onEnd: handleDrop,
  });
  // colEl.hasTasks is set on every refresh, so the handlers never act on a stale count.
  const toggle = () => toggleColCollapse(col.id, colEl.hasTasks);
  colEl.querySelector(".col__head").addEventListener("click", (e) => {
    if (e.target.closest(".col__quickadd, .col__recheck")) return;
    toggle();  // col head click toggles collapse
  });
  onActivate(colEl.querySelector(".col__title"), toggle);
  colEl.querySelector(".col__quickadd").addEventListener("click", (e) => {
    e.stopPropagation();
    // If the column is collapsed — expand first, then open quickadd
    if (colEl.classList.contains("is-collapsed")) {
      toggle();
      setTimeout(() => openQuickAdd(col.id, colEl), 220);
    } else {
      openQuickAdd(col.id, colEl);
    }
  });
  return colEl;
}

// Title, count, collapse state and the Blocked column's Recheck button.
function updateColumnHead(colEl, col, count) {
  colEl.hasTasks = count > 0;
  const collapsed = isColEffectivelyCollapsed(col.id, count > 0);
  colEl.classList.toggle("is-collapsed", collapsed);
  const title = colEl.querySelector(".col__title");
  title.textContent = col.title;
  title.setAttribute("aria-expanded", String(!collapsed));
  colEl.querySelector(".col__count").textContent = count;
  let recheck = colEl.querySelector(".col__recheck");
  if (col.id === "blocked" && count > 0) {
    if (!recheck) {
      recheck = document.createElement("button");
      recheck.className = "col__recheck";
      recheck.title = "Recheck the blocked cards: a merged PR moves its card to Done, a review stopped by a transient failure restarts now";
      recheck.textContent = "↻ Recheck";
      recheck.addEventListener("click", (e) => {
        e.stopPropagation();
        recheckBlocked(renderedProject, recheck);
      });
      colEl.querySelector(".col__quickadd").before(recheck);
    }
  } else if (recheck) {
    recheck.remove();
  }
}

// After a drop Sortable has already moved the card: show the new counts at once.
export function syncColumnCounts() {
  for (const colEl of $$("#board .col")) {
    const n = colEl.querySelector(".col__list").children.length;
    colEl.querySelector(".col__count").textContent = n;
    colEl.hasTasks = n > 0;
  }
}

// ----------------------------------------------------------- Collapsed columns
//
// "Effectively collapsed" logic:
//   - manually collapsed (in collapsedCols) → ALWAYS collapsed
//   - manually expanded (in expandedCols)   → ALWAYS expanded
//   - default: empty column → collapsed, non-empty → expanded
//
// This auto-collapses empty columns but still respects an explicit user choice
// (click on the header).

// `collapsed` and `expanded` are one project's manual lists (may be undefined).
export function columnCollapsed(colId, hasTasks, collapsed, expanded) {
  if ((collapsed || []).includes(colId)) return true;
  if ((expanded || []).includes(colId)) return false;
  return !hasTasks;
}

// New lists after a header click: colId leaves both lists (for cleanliness)
// and joins the one opposite to its current state. The inputs are not changed.
export function toggledCollapse(colId, hasTasks, collapsed, expanded) {
  const wasCollapsed = columnCollapsed(colId, hasTasks, collapsed, expanded);
  const c = (collapsed || []).filter(id => id !== colId);
  const e = (expanded || []).filter(id => id !== colId);
  if (wasCollapsed) e.push(colId);
  else              c.push(colId);
  return { collapsed: c, expanded: e };
}

export function isColEffectivelyCollapsed(colId, hasTasks) {
  const proj = state.projectId;
  return columnCollapsed(colId, hasTasks, state.collapsedCols[proj], state.expandedCols[proj]);
}

export function toggleColCollapse(colId, hasTasks) {
  const proj = state.projectId;
  const next = toggledCollapse(colId, hasTasks, state.collapsedCols[proj], state.expandedCols[proj]);
  state.collapsedCols[proj] = next.collapsed;
  state.expandedCols[proj]  = next.expanded;
  saveCollapsed();

  const colEl = $(`.col[data-status="${colId}"]`);
  if (colEl) {
    const collapsed = colEl.classList.toggle("is-collapsed");
    const title = colEl.querySelector(".col__title");
    if (title) title.setAttribute("aria-expanded", String(!collapsed));
  }
}

// ----------------------------------------------------------- Quick-add

// The POST /api/tasks body for a quick-added title, or null when it is blank.
export function quickAddPayload(title, status, projectId) {
  const t = title.trim();
  if (!t) return null;
  // No size: the worker sizes the card during analysis.
  return { title: t, status, priority: "normal", size: "", project_id: projectId };
}

export function openQuickAdd(status, colEl) {
  // If a quickadd-form already exists — focus it
  let form = colEl.querySelector(".col__quickadd-form");
  if (form) { form.querySelector("input").focus(); return; }
  form = document.createElement("div");
  form.className = "col__quickadd-form";
  form.innerHTML = `<input type="text" placeholder="Title (Enter — create, Esc — cancel)" />`;
  const list = colEl.querySelector(".col__list");
  colEl.insertBefore(form, list);
  const input = form.querySelector("input");
  input.focus();
  input.addEventListener("keydown", async (e) => {
    if (e.key === "Enter") {
      const payload = quickAddPayload(input.value, status, state.projectId);
      if (!payload) return;
      try {
        await api("POST", "/api/tasks", payload);
        toast("Created");
        form.remove();
        await loadBoard();
        await loadProjects();
      } catch (err) {
        toast(`Error: ${err.message}`, "err");
      }
    } else if (e.key === "Escape") {
      form.remove();
      catchUpBoard();
    }
  });
  input.addEventListener("blur", () => {
    if (!input.value.trim()) { form.remove(); catchUpBoard(); }
  });
}

// ----------------------------------------------------------- Drag-drop

// The card and move body of a Sortable drop.
export function dropMove(evt) {
  return {
    taskId: evt.item.dataset.taskId,
    // newDraggableIndex is among non-hidden; we pass newIndex relative to all elements
    body: { to_status: evt.to.dataset.status, column_order: evt.newDraggableIndex },
  };
}

export async function handleDrop(evt) {
  setTimeout(() => { state.isDragging = false; catchUpBoard(); }, 80);
  const { taskId, body } = dropMove(evt);
  const toStatus = body.to_status;
  try {
    await api("POST", `/api/tasks/${taskId}/move`, body);
    toast(`${taskId} → ${STATUS_TITLE[toStatus] || toStatus}`);
    // Sortable already moved the card: no reload now, it would rebuild the board
    // while the 140 ms drop animation runs. Show the counts, then let one
    // debounced reload (shared with the move's own /ws event) reconcile.
    syncColumnCounts();
    emit("board:schedule");
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
    await loadBoard();
  }
}

// A board reload skipped because a modal was open or a drag was running is
// remembered here and replayed by catchUpBoard() once the blocker is gone.
let boardDirty = false;

export function boardQuery(projectId, showArchived) {
  return `project=${encodeURIComponent(projectId)}` + (showArchived ? "&include_archived=true" : "");
}

export function catchUpBoard() {
  if (boardDirty) emit("board:schedule");
}

export async function loadBoard() {
  if (!state.projectId) return;
  if (state.isDragging
    || $("#modal").hidden === false
    || $("#new-modal").hidden === false
    || $("#proj-modal").hidden === false
    || $("#settings-modal").hidden === false
    || $("#agents-modal").hidden === false
    || document.querySelector(".col__quickadd-form")) {
    boardDirty = true;
    return;
  }
  boardDirty = false;
  // The user may switch project while this request is in flight: an answer
  // for a project that is no longer selected is dropped, not drawn.
  const asked = state.projectId;
  try {
    const board = await api("GET", `/api/board?${boardQuery(asked, state.showArchived)}`);
    if (asked !== state.projectId) return;
    render(board);
  } catch (e) {
    if (asked !== state.projectId) return;
    if (String(e.message).includes("HTTP 404")) {
      // Project not found — fall back to the first available
      const fallback = state.projects.find(p => !p.archived);
      if (fallback && fallback.id !== state.projectId) {
        navigateTo(fallback.id, { replace: true });
        await loadBoard();
      } else {
        toast("No projects available", "err");
      }
    } else {
      toast(`Network: ${e.message}`, "err");
    }
  }
}
