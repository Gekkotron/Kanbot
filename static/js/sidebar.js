/* The project list: rows, badges, the collapse toggle and the project loader. */

import { $, $$, LS, state, api, toast, escapeHTML, emit } from "./core.js";
import { syncAutoMerge } from "./review.js";

export function renderSidebar() {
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
    document.title = `${total > 0 ? `(${total}) ` : ""}Kanban — ${name}`;
  }
}

// "⚠ autopilot: <problem>" for a project the autopilot cannot work; "" when
// the project has no problem (the field is absent on older servers).
export function autopilotProblemLabel(p) {
  const problem = p && typeof p.problem === "string" ? p.problem.trim() : "";
  return problem ? `\u26a0 autopilot: ${problem}` : "";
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
    <span class="proj__count">${p.total_tasks || 0}</span>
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
    const count = row.querySelector(".proj__count");
    count.parentNode.insertBefore(el, count);
  }
  const label = `${n} worker${n === 1 ? "" : "s"} running`;
  el.title = label;
  el.setAttribute("aria-label", label);
  el.innerHTML = `<span class="proj__running-dot" aria-hidden="true"></span>${n}`;
}

export function updateRunningBadges() {
  $$("#sidebar .proj[data-proj]").forEach((row) => setRunningBadge(row, runningWorkers(row.dataset.proj)));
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

export function initSidebar() {
  $("#btn-sidebar").addEventListener("click", toggleSidebar);
  $("#btn-archive-toggle").addEventListener("click", () => {
    const box = $("#proj-archive");
    const list = $("#proj-archive-list");
    const open = !box.classList.contains("is-open");
    box.classList.toggle("is-open", open);
    list.hidden = !open;
    localStorage.setItem(LS.ARCHIVE_OPEN, open ? "1" : "0");
  });
}
