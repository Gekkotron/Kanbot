/* The board: columns, cards, collapse, quick-add, drag-drop and loading. */

import { $, $$, STATUS_TITLE, AGE_COLUMNS, saveCollapsed, state, api, toast, escapeHTML, localTime, ageLabel, elapsedShort, AGENT_ICON, CI_ICON, agentStale, safeUrl, emit } from "./core.js";
import { renderTaskCount, matchesFilters } from "./filters.js";
import { queuedChipHTML } from "./review.js";
import { navigateTo } from "./router.js";
import { updateNeedsMe, loadProjects } from "./sidebar.js";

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
  root.innerHTML = "";
  let total = 0;
  let visible = 0;
  for (const col of board.columns) {
    const list = board.tasks[col.id] || [];
    total += list.length;
    const colEl = document.createElement("section");
    colEl.className = "col";
    colEl.dataset.status = col.id;
    if (isColEffectivelyCollapsed(col.id, list.length > 0)) {
      colEl.classList.add("is-collapsed");
    }
    colEl.innerHTML = `
      <header class="col__head">
        <span class="col__chevron">▾</span>
        <span class="col__title">${escapeHTML(col.title)}</span>
        <span class="col__count">${list.length}</span>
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
      if (e.target.closest(".col__quickadd")) return;
      toggleColCollapse(col.id, list.length > 0);
    });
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
    if (card) {
      list.scrollTop += card.getBoundingClientRect().top
        - list.getBoundingClientRect().top - s.offset;
    } else {
      list.scrollTop = s.scrollTop;
    }
  }
}

// One lap of the working-card light. Must match --trace-duration in styles.css.
export const TRACE_MS = 2600;

// "working" when a job, a worker or a fresh agent report is on the card;
// "stale" when the only signal is an agent "working" report gone quiet.
export function cardWorkState(t) {
  if ((t.running || []).length > 0 || (t.worker && t.worker.started)) return "working";
  if (t.agent && t.agent.state === "working") return agentStale(t.agent) ? "stale" : "working";
  return null;
}

export function agentChipsHTML(a) {
  if (!a) return "";
  const stale = agentStale(a);
  const suffix = stale ? " · stale: sync not running?" : "";
  const cls = stale ? " is-stale" : "";
  let out = "";
  if (a.state !== "gone" && AGENT_ICON[a.state]) {
    const title = `${a.state} · ${a.worktree || "-"} · updated ${localTime(a.updated_at)}${suffix}`;
    out += `<span class="chip chip--agent chip--agent-${escapeHTML(a.state)}${cls}" title="${escapeHTML(title)}">${AGENT_ICON[a.state]}</span>`;
  }
  if (a.pr_number != null && CI_ICON[a.ci]) {
    const title = `PR #${a.pr_number} · CI ${a.ci}${suffix}`;
    out += `<span class="chip chip--pr chip--pr-${escapeHTML(a.ci)}${cls}" data-pr-url="${escapeHTML(safeUrl(a.pr_url))}" title="${escapeHTML(title)}">#${escapeHTML(String(a.pr_number))} ${CI_ICON[a.ci]}</span>`;
  }
  return out;
}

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

export function cardEl(t) {
  const div = document.createElement("article");
  div.className = "card";
  if (t.priority === "high" || t.priority === "critical") div.classList.add("is-prio-high");
  if (t.priority === "critical") div.classList.add("is-prio-critical");
  if (t.archived_at) div.classList.add("is-archived");
  const work = cardWorkState(t);
  if (work === "working") {
    div.classList.add("is-working");
    // Shared clock: a re-rendered card picks the light up where it was.
    div.style.setProperty("--trace-delay", `-${Date.now() % TRACE_MS}ms`);
  } else if (work === "stale") {
    div.classList.add("is-work-stale");
  }
  div.dataset.taskId = t.id;
  const running = (t.running || []).length > 0;
  const age = AGE_COLUMNS.has(t.status) && t.moved_at ? ageLabel(t.moved_at) : "";
  div.innerHTML = `
    <div class="card__row">
      <span class="card__id">${t.id}</span>
      ${prioChipHTML(t.priority)}
      <span class="chip chip--size-${escapeHTML(t.size)}">${escapeHTML(t.size)}</span>
      ${t.assignee ? `<span class="chip chip--assignee">${escapeHTML(t.assignee)}</span>` : ""}
      ${running ? `<span class="chip chip--running" title="Running now: ${escapeHTML(t.running.join(", "))}">${t.running.includes("review") ? "🔍 review" : "▶ agent"}</span>` : ""}
      ${queuedChipHTML(t)}
      ${age ? `<span class="chip chip--age" title="In this column since ${escapeHTML(localTime(t.moved_at))}">${age}</span>` : ""}
      ${t.attachments > 0 ? `<span class="chip chip--images" title="${t.attachments} image${t.attachments === 1 ? "" : "s"}">\u{1F5BC} ${t.attachments}</span>` : ""}
      ${t.archived_at ? `<span class="chip chip--age" title="Archived ${escapeHTML(localTime(t.archived_at))}">archived</span>` : ""}
      ${agentChipsHTML(t.agent)}
      ${t.worker && t.worker.started ? `<span class="chip chip--elapsed" title="Worker running since ${escapeHTML(localTime(t.worker.started))}">\u23F1 ${elapsedShort(t.worker.started)}</span>` : ""}
    </div>
    <div class="card__title">${escapeHTML(t.title)}</div>
    ${t.agent && t.agent.state === "question" && t.agent.detail ? `<div class="card__question" title="${escapeHTML(t.agent.detail)}">${escapeHTML(t.agent.detail.split("\n")[0])}</div>` : ""}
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

export function isColEffectivelyCollapsed(colId, hasTasks) {
  const proj = state.projectId;
  const manualC = (state.collapsedCols[proj] || []).includes(colId);
  if (manualC) return true;
  const manualE = (state.expandedCols[proj] || []).includes(colId);
  if (manualE) return false;
  return !hasTasks;
}

export function toggleColCollapse(colId, hasTasks) {
  const proj = state.projectId;
  const collapsedList = state.collapsedCols[proj] || [];
  const expandedList = state.expandedCols[proj] || [];
  const wasCollapsed = isColEffectivelyCollapsed(colId, hasTasks);

  // remove colId from both lists (for cleanliness)
  const cIdx = collapsedList.indexOf(colId);
  if (cIdx >= 0) collapsedList.splice(cIdx, 1);
  const eIdx = expandedList.indexOf(colId);
  if (eIdx >= 0) expandedList.splice(eIdx, 1);

  // add to the opposite list
  if (wasCollapsed) expandedList.push(colId);
  else              collapsedList.push(colId);

  state.collapsedCols[proj] = collapsedList;
  state.expandedCols[proj]  = expandedList;
  saveCollapsed();

  const colEl = $(`.col[data-status="${colId}"]`);
  if (colEl) colEl.classList.toggle("is-collapsed");
}

// ----------------------------------------------------------- Quick-add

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
      const title = input.value.trim();
      if (!title) return;
      try {
        await api("POST", "/api/tasks", {
          title,
          status,
          priority: "normal",
          size: "M",
          project_id: state.projectId,
        });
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

export async function handleDrop(evt) {
  setTimeout(() => { state.isDragging = false; catchUpBoard(); }, 80);
  const taskId = evt.item.dataset.taskId;
  const toStatus = evt.to.dataset.status;
  // newDraggableIndex is among non-hidden; we pass newIndex relative to all elements
  const newOrder = evt.newDraggableIndex;
  try {
    await api("POST", `/api/tasks/${taskId}/move`, {
      to_status: toStatus,
      column_order: newOrder,
    });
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
    const qs = `project=${encodeURIComponent(asked)}` +
      (state.showArchived ? "&include_archived=true" : "");
    const board = await api("GET", `/api/board?${qs}`);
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
