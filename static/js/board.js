/* The board: columns, cards, collapse, quick-add, drag-drop and loading. */

import { $, $$, STATUS_TITLE, AGE_COLUMNS, saveCollapsed, state, api, toast, escapeHTML, localTime, ageLabel, elapsedShort, emit } from "./core.js";
import { renderTaskCount, matchesFilters } from "./filters.js";
import { cardWorkState, agentChipsHTML, agentDetailLine } from "./agent-status.js";
import { queuedChipHTML } from "./review.js";
import { nextStepHTML } from "./next-step.js";
import { blockedReasonLine, blockedReasonTitle, recheckBlocked } from "./blocked.js";
import { workerCliChip } from "./worker-settings.js";
import { navigateTo } from "./router.js";
import { updateNeedsMe, loadProjects } from "./sidebar.js";
import { onActivate, focusKey, findFocusTarget } from "./board-keys.js";

let renderedProject = null;  // project whose board is on screen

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
  const scrollLeft = sameProject ? root.scrollLeft : 0;
  const colScroll = sameProject ? saveColumnScroll() : new Map();
  const refocus = sameProject ? focusKey(document.activeElement) : null;
  root.innerHTML = "";
  let total = 0;
  let visible = 0;
  for (const col of board.columns) {
    const list = board.tasks[col.id] || [];
    total += list.length;
    const colEl = document.createElement("section");
    colEl.className = "col";
    colEl.dataset.status = col.id;
    const collapsed = isColEffectivelyCollapsed(col.id, list.length > 0);
    if (collapsed) colEl.classList.add("is-collapsed");
    colEl.innerHTML = `
      <header class="col__head">
        <span class="col__chevron" aria-hidden="true">▾</span>
        <span class="col__title" data-col="${col.id}" role="button" tabindex="0" aria-expanded="${!collapsed}">${escapeHTML(col.title)}</span>
        <span class="col__count">${list.length}</span>
        ${col.id === "blocked" && list.length > 0 ? `<button class="col__recheck" title="Recheck the blocked cards: a merged PR moves its card to Done, a review stopped by a transient failure restarts now">↻ Recheck</button>` : ""}
        <button class="col__quickadd" title="Quick add (n)" aria-label="Add">+</button>
      </header>
      <div class="col__list" data-status="${col.id}"></div>
    `;
    root.appendChild(colEl);
    const listEl = colEl.querySelector(".col__list");
    for (const t of list) {
      const card = cardEl(t);
      if (!matchesFilters(t)) card.classList.add("is-hidden");
      else visible++;
      listEl.appendChild(card);
    }
    Sortable.create(listEl, {
      group: "tasks",
      animation: 140,
      ghostClass: "sortable-ghost",
      chosenClass: "sortable-chosen",
      dragClass: "sortable-drag",
      onStart: () => { state.isDragging = true; },
      onEnd: handleDrop,
    });
    // col head click toggles collapse
    colEl.querySelector(".col__head").addEventListener("click", (e) => {
      if (e.target.closest(".col__quickadd, .col__recheck")) return;
      toggleColCollapse(col.id, list.length > 0);
    });
    onActivate(colEl.querySelector(".col__title"), () => toggleColCollapse(col.id, list.length > 0));
    const recheck = colEl.querySelector(".col__recheck");
    if (recheck) {
      recheck.addEventListener("click", (e) => {
        e.stopPropagation();
        recheckBlocked(drawn, recheck);
      });
    }
    colEl.querySelector(".col__quickadd").addEventListener("click", (e) => {
      e.stopPropagation();
      // If the column is collapsed — expand first, then open quickadd
      if (colEl.classList.contains("is-collapsed")) {
        toggleColCollapse(col.id, list.length > 0);
        setTimeout(() => openQuickAdd(col.id, colEl), 220);
      } else {
        openQuickAdd(col.id, colEl);
      }
    });
  }
  root.scrollLeft = scrollLeft;
  restoreColumnScroll(colScroll);
  const again = findFocusTarget(root, refocus);
  if (again) again.focus({ preventScroll: true });
  // stats
  renderTaskCount(visible, total);
}

// render() rebuilds every column, so each new list would start at the top.
// Note, per column, the first card in view and how far it sat from the top.
export function saveColumnScroll() {
  const saved = new Map();
  for (const list of $$("#board .col__list")) {
    const top = list.getBoundingClientRect().top;
    const card = $$(".card:not(.is-hidden)", list)
      .find(c => c.getBoundingClientRect().bottom > top);
    saved.set(list.dataset.status, {
      scrollTop: list.scrollTop,
      taskId: card ? card.dataset.taskId : null,
      offset: card ? card.getBoundingClientRect().top - top : 0,
    });
  }
  return saved;
}

// Put that card back where it was, so a card added or moved above it doesn't
// push the list down. If it has left the column, keep the old scroll offset.
// A column read from the top stays at the top, showing what arrived there.
export function restoreColumnScroll(saved) {
  for (const list of $$("#board .col__list")) {
    const s = saved.get(list.dataset.status);
    if (!s || s.scrollTop === 0) continue;
    const card = s.taskId
      && $$(".card:not(.is-hidden)", list).find(c => c.dataset.taskId === s.taskId);
    const tops = card
      ? { cardTop: card.getBoundingClientRect().top, listTop: list.getBoundingClientRect().top }
      : null;
    list.scrollTop = restoredScrollTop(s, list.scrollTop, tops);
  }
}

// The scrollTop restoreColumnScroll gives a column: `saved` as saveColumnScroll
// noted it, `tops` the saved card's and the list's tops now (null: card gone).
// null leaves the column alone.
export function restoredScrollTop(saved, scrollTop, tops) {
  if (!saved || saved.scrollTop === 0) return null;
  if (tops) return scrollTop + tops.cardTop - tops.listTop - saved.offset;
  return saved.scrollTop;
}

// One lap of the working-card light. Must match --trace-duration in styles.css.
export const TRACE_MS = 2600;

// Same glyphs as the project markers in the sidebar: ▲ above normal, ▼ below.
export const PRIO_CHIP = {
  critical: ["▲▲ CRIT", "Critical priority"],
  high: ["▲ HIGH", "High priority"],
  low: ["▼ LOW", "Low priority"],
};
export function prioChipHTML(priority) {
  const c = PRIO_CHIP[priority];
  return c ? `<span class="chip chip--prio chip--prio-${priority}" title="${c[1]}">${c[0]}</span>` : "";
}

// The size chip; a card not sized yet ("", its worker sizes it) shows none.
export function sizeChipHTML(size) {
  return size ? `<span class="chip chip--size-${escapeHTML(size)}">${escapeHTML(size)}</span>` : "";
}

// The classes a card gets besides "card", from its priority, archive and work state.
export function cardClasses(t, work) {
  const classes = [];
  if (t.priority === "high" || t.priority === "critical") classes.push("is-prio-high");
  if (t.priority === "critical") classes.push("is-prio-critical");
  if (t.archived_at) classes.push("is-archived");
  if (work === "working") classes.push("is-working");
  else if (work === "stale") classes.push("is-work-stale");
  return classes;
}

// Whether Auto-merge is on for project `id`: then a green Testing card needs no button press.
function projectAutoMerge(id) {
  const p = (state.projects || []).find(x => x.id === id)
    || (state.board && state.board.project && state.board.project.id === id ? state.board.project : null);
  return !!(p && p.auto_merge);
}

export function cardEl(t) {
  const div = document.createElement("article");
  div.className = "card";
  const work = cardWorkState(t);
  div.classList.add(...cardClasses(t, work));
  if (work === "working") {
    // Shared clock: a re-rendered card picks the light up where it was.
    div.style.setProperty("--trace-delay", `-${Date.now() % TRACE_MS}ms`);
  }
  div.dataset.taskId = t.id;
  div.tabIndex = 0;
  div.setAttribute("role", "button");
  div.setAttribute("aria-label", `${t.id}: ${t.title}`);
  const running = (t.running || []).length > 0;
  const age = AGE_COLUMNS.has(t.status) && t.moved_at ? ageLabel(t.moved_at) : "";
  div.innerHTML = `
    <div class="card__row">
      <span class="card__id">${t.id}</span>
      ${prioChipHTML(t.priority)}
      ${sizeChipHTML(t.size)}
      ${t.assignee ? `<span class="chip chip--assignee">${escapeHTML(t.assignee)}</span>` : ""}
      ${running ? `<span class="chip chip--running" title="Running now: ${escapeHTML(t.running.join(", "))}">${t.running.includes("review") ? "🔍 review" : "▶ agent"}</span>` : ""}
      ${queuedChipHTML(t)}
      ${age ? `<span class="chip chip--age" title="In this column since ${escapeHTML(localTime(t.moved_at))}">${age}</span>` : ""}
      ${t.attachments > 0 ? `<span class="chip chip--images" title="${t.attachments} image${t.attachments === 1 ? "" : "s"}">\u{1F5BC} ${t.attachments}</span>` : ""}
      ${t.archived_at ? `<span class="chip chip--age" title="Archived ${escapeHTML(localTime(t.archived_at))}">archived</span>` : ""}
      ${agentChipsHTML(t)}
      ${workerCliChip(t.worker)}${t.worker && t.worker.started ? `<span class="chip chip--elapsed" title="Worker running since ${escapeHTML(localTime(t.worker.started))}">\u23F1 ${elapsedShort(t.worker.started)}</span>` : ""}
    </div>
    <div class="card__title">${escapeHTML(t.title)}</div>
    ${agentDetailLine(t) ? `<div class="card__question" title="${escapeHTML(t.agent.detail)}">${escapeHTML(agentDetailLine(t))}</div>` : ""}
    ${blockedReasonLine(t) ? `<div class="card__question card__blocked" title="${escapeHTML(blockedReasonTitle(t))}">⛔ ${escapeHTML(blockedReasonLine(t))}</div>` : ""}
    ${nextStepHTML(t, projectAutoMerge(t.project_id))}
    ${t.external_blocker ? `<div class="card__meta"><span class="card__blocker" title="${escapeHTML(t.external_blocker)}">${escapeHTML(t.external_blocker)}</span></div>` : ""}
  `;
  const pr = div.querySelector(".chip--pr");
  if (pr) {
    pr.addEventListener("click", (e) => {
      e.stopPropagation();
      const u = pr.dataset.prUrl;
      if (u) window.open(u, "_blank", "noopener");
    });
    if (pr.dataset.prUrl) pr.classList.add("is-link");
  }
  div.addEventListener("click", () => {
    if (state.isDragging) return;
    emit("task:open", t.id);
  });
  onActivate(div, () => emit("task:open", t.id));
  return div;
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
    await loadBoard();
    await loadProjects();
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
