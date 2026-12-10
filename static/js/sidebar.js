/* The project list: rows, badges, the collapse toggle and the project loader. */

import { $, $$, LS, STATUS_TITLE, state, api, toast, escapeHTML, emit } from "./core.js";
import { syncAutoMerge } from "./review.js";

// A project drag in progress or its PATCHes in flight: renders wait (a live
// reload would wipe the list under the pointer or show a half-saved order).
const projDrag = { busy: false, pending: false };

export function renderSidebar() {
  if (projDrag.busy) { projDrag.pending = true; return; }
  const list = $("#proj-list");
  list.innerHTML = "";
  const active = state.projects.filter(p => !p.archived);
  for (const p of active) list.appendChild(projectEl(p));

  // archive section
  const archived = state.projects.filter(p => p.archived);
  const archiveBox = $("#proj-archive");
  if (archived.length === 0) {
    archiveBox.hidden = true;
  } else {
    archiveBox.hidden = false;
    $("#archive-count").textContent = archived.length;
    const archList = $("#proj-archive-list");
    archList.innerHTML = "";
    for (const p of archived) archList.appendChild(projectEl(p));
    const open = localStorage.getItem(LS.ARCHIVE_OPEN) === "1";
    archiveBox.classList.toggle("is-open", open);
    archList.hidden = !open;
  }

  // sidebar collapsed state
  $("#sidebar").classList.toggle("is-collapsed", state.sidebarCollapsed);
  updateNeedsMe();
}

export function updateNeedsMe() {
  syncAutoMerge();
  const cur = state.projects.find(p => p.id === state.projectId);
  const mine = cur ? (cur.needs_me || 0) : 0;
  const chip = document.querySelector('#filters .filter-chip[data-filter="needs-me"]');
  if (chip) {
    chip.innerHTML = mine > 0
      ? `Needs me <span class="filter-chip__count">❓${mine}</span>`
      : "Needs me";
  }
  const total = state.projects
    .filter(p => !p.archived)
    .reduce((n, p) => n + (p.needs_me || 0), 0);
  const name = (cur && cur.name) || (state.project && state.project.name);
  if (name) {
    document.title = `${total > 0 ? `(${total}) ` : ""}Kanbot — ${name}`;
  }
}

// "⚠ autopilot: <problem>" for a project the autopilot cannot work; "" when
// the project has no problem (the field is absent on older servers).
export function autopilotProblemLabel(p) {
  const problem = p && typeof p.problem === "string" ? p.problem.trim() : "";
  return problem ? `\u26a0 autopilot: ${problem}` : "";
}

// The columns behind the sidebar's two counts: cards waiting to be picked up, and
// cards being worked or checked. Done, blocked and cancelled cards are not counted.
const TODO_STATUSES = ["backlog", "approved"];
const WIP_STATUSES = ["analyst", "in_progress", "testing", "uat"];

function countOf(tc, statuses, label) {
  const parts = statuses.filter(s => (tc[s] || 0) > 0).map(s => [s, tc[s]]);
  const n = parts.reduce((sum, [, k]) => sum + k, 0);
  const title = `${n} ${label}: ${parts.map(([s, k]) => `${STATUS_TITLE[s]} ${k}`).join(", ")}`;
  return [n, title];
}

// The to-do and in-progress counts of a project, with a tooltip that names
// the columns they add up. A project without task_counts counts nothing.
export function projectCounts(p) {
  const tc = (p && p.task_counts) || {};
  const [todo, todoTitle] = countOf(tc, TODO_STATUSES, "to do");
  const [wip, wipTitle] = countOf(tc, WIP_STATUSES, "in progress");
  return { todo, wip, todoTitle, wipTitle };
}

function countsHTML(p) {
  const c = projectCounts(p);
  const one = (n, title, cls, icon) => n > 0
    ? `<span class="proj__count proj__count--${cls}" title="${escapeHTML(title)}" aria-label="${escapeHTML(title)}"><span aria-hidden="true">${icon}</span>${n}</span>`
    : "";
  return one(c.wip, c.wipTitle, "wip", "\u25d0") + one(c.todo, c.todoTitle, "todo", "\u25cb");
}

export function projectEl(p) {
  const a = document.createElement("a");
  a.className = "proj";
  if (p.id === state.projectId) a.classList.add("proj--active");
  a.dataset.proj = p.id;
  a.href = `/p/${p.id}`;
  const problem = autopilotProblemLabel(p);
  if (problem) a.classList.add("proj--problem");
  a.title = (p.path ? `${p.name} — ${p.path}` : p.name) + (problem ? `\n${problem}` : "");
  a.innerHTML = `
    <span class="proj__mark" style="background:${escapeHTML(p.color)}">${escapeHTML((p.icon || p.name[0] || "?").toUpperCase().slice(0,2))}</span>
    <span class="proj__name">${escapeHTML(p.name)}</span>
    <span class="proj__meta">
    ${countsHTML(p)}
    ${p.priority === "high" ? `<span class="proj__prio" title="High priority">▲</span>` : ""}
    ${p.priority === "low" ? `<span class="proj__prio proj__prio--low" title="Low priority">▼</span>` : ""}
    ${p.auto_merge ? `<span class="proj__auto" title="Auto-merge on">⚡</span>` : ""}
    ${p.needs_me > 0 ? `<span class="proj__needs" title="${p.needs_me} worker(s) waiting on you">❓${p.needs_me}</span>` : ""}
    </span>
    <button class="proj__menu" title="Edit" aria-label="Edit">⋯</button>
    ${problem ? `<span class="proj__problem">${escapeHTML(problem)}</span>` : ""}
  `;
  setRunningBadge(a, runningWorkers(p.id));
  a.addEventListener("click", (e) => {
    if (projDrag.busy) { e.preventDefault(); return; }
    if (e.target.closest(".proj__menu")) {
      e.preventDefault();
      e.stopPropagation();
      emit("project:edit", p);
      return;
    }
    e.preventDefault();
    if (p.id === state.projectId) return;
    emit("project:select", p.id);
  });
  return a;
}

export function runningWorkers(projectId) {
  const by = state.agents && state.agents.counts && state.agents.counts.workers_by_project;
  return (by && by[projectId]) || 0;
}

// The "● n" pill of workers running for a project; also shown, as a corner
// badge on the mark, when the sidebar is collapsed.
export function setRunningBadge(row, n) {
  let el = row.querySelector(".proj__running");
  if (n <= 0) { if (el) el.remove(); return; }
  if (!el) {
    el = document.createElement("span");
    el.className = "proj__running";
    row.querySelector(".proj__meta").prepend(el);
  }
  const label = `${n} worker${n === 1 ? "" : "s"} running`;
  el.title = label;
  el.setAttribute("aria-label", label);
  el.innerHTML = `<span class="proj__running-dot" aria-hidden="true"></span>${n}`;
}

export function updateRunningBadges() {
  $$("#sidebar .proj[data-proj]").forEach((row) => setRunningBadge(row, runningWorkers(row.dataset.proj)));
  const mark = $("#brand-mark");
  if (mark) mark.classList.toggle("is-working", logoWorking(state.agents));
}

// Whether the logo's red card lifts: a worker or a review job runs in any project.
export function logoWorking(agents) {
  const c = agents && agents.counts;
  return !!c && ((c.workers || 0) > 0 || (c.jobs_running || 0) > 0);
}

export function toggleSidebar() {
  state.sidebarCollapsed = !state.sidebarCollapsed;
  localStorage.setItem(LS.SIDEBAR, state.sidebarCollapsed ? "collapsed" : "open");
  $("#sidebar").classList.toggle("is-collapsed", state.sidebarCollapsed);
}

export async function loadProjects() {
  try {
    const r = await api("GET", "/api/projects?include_archived=true");
    state.projects = r.projects;
    renderSidebar();
  } catch (e) {
    toast(`Failed to load projects: ${e.message}`, "err");
  }
}

// The PATCHes that move `movedId` to `newIndex` among the active projects:
// the active list is renumbered 0..n-1 and only changed rows are sent.
// Archived projects keep their sort_order and do not count in the index.
export function reorderPatches(projects, movedId, newIndex) {
  const active = projects.filter(p => !p.archived);
  const from = active.findIndex(p => p.id === movedId);
  if (from < 0) return [];
  const [moved] = active.splice(from, 1);
  active.splice(Math.max(0, Math.min(newIndex, active.length)), 0, moved);
  return active
    .map((p, i) => ({ p, i }))
    .filter(({ p, i }) => p.sort_order !== i)
    .map(({ p, i }) => ({ id: p.id, sort_order: i }));
}

async function handleProjectDrop(evt) {
  const patches = reorderPatches(state.projects, evt.item.dataset.proj, evt.newDraggableIndex);
  if (patches.length === 0) {
    projDrag.busy = false;
    if (projDrag.pending) { projDrag.pending = false; renderSidebar(); }
    return;
  }
  // Show the new order now; the server's answer replaces it below.
  for (const { id, sort_order } of patches) {
    const p = state.projects.find(x => x.id === id);
    if (p) p.sort_order = sort_order;
  }
  state.projects.sort((a, b) => a.sort_order - b.sort_order || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  try {
    await Promise.all(patches.map(({ id, sort_order }) =>
      api("PATCH", `/api/projects/${encodeURIComponent(id)}`, { sort_order })));
  } catch (e) {
    toast(`Failed to reorder projects: ${e.message}`, "err");
  } finally {
    projDrag.busy = false;
    projDrag.pending = false;
    await loadProjects();
  }
}

export function initSidebar() {
  $("#btn-sidebar").addEventListener("click", toggleSidebar);
  // Drag a project row to reorder the active list (the archive is not sortable).
  if (window.Sortable) {
    window.Sortable.create($("#proj-list"), {
      draggable: ".proj",
      filter: ".proj__menu",
      preventOnFilter: false,
      animation: 140,
      onStart: () => { projDrag.busy = true; },
      onEnd: handleProjectDrop,
    });
  }
  $("#btn-archive-toggle").addEventListener("click", () => {
    const box = $("#proj-archive");
    const list = $("#proj-archive-list");
    const open = !box.classList.contains("is-open");
    box.classList.toggle("is-open", open);
    list.hidden = !open;
    localStorage.setItem(LS.ARCHIVE_OPEN, open ? "1" : "0");
  });
}
