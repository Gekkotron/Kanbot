/* Entry point: wires the modules together. Cross-module handlers are registered
 * here, so modules that need each other (board, task modal, live) never import
 * each other. */

import { LS, state, api, toast, on } from "./core.js";
import { parseRoute, parseTaskRoute, navigateTo, initRouter } from "./router.js";
import { initSidebar, renderSidebar, loadProjects, toggleSidebar } from "./sidebar.js";
import { loadBoard } from "./board.js";
import { initFilters, initKeyboard, initMiddleClickPan } from "./filters.js";
import { initTaskModal, openTaskModal, reloadOpenTask, closeModal } from "./task-modal.js";
import { paintImages } from "./task-sections.js";
import { initReview } from "./review.js";
import { initImages } from "./images.js";
import { initNewTask, openNewModal, closeNewModal } from "./new-task.js";
import { initProjectModal, openEditProj, closeNewProj } from "./project-modal.js";
import { initSettings, closeSettings, toggleTheme, toggleProfile } from "./settings.js";
import { initAgents, initHeaderStatus, closeAgentsPanel } from "./agents.js";
import { initStats, closeStats } from "./stats.js";
import { initLive, scheduleBoardReload } from "./live.js";
import { initDictation } from "./mic.js";

on("board:load", () => loadBoard());
on("board:schedule", scheduleBoardReload);
on("projects:load", () => loadProjects());
on("task:open", (id) => openTaskModal(id));
on("task:close", () => closeModal());
on("task:reload", (id) => reloadOpenTask(id));
on("task:images", (t) => paintImages(t));
on("project:edit", (p) => openEditProj(p));
on("project:select", async (id) => {
  navigateTo(id);
  await loadBoard();
  renderSidebar();
});
on("route:changed", () => {
  loadBoard();
  renderSidebar();
});

function closeAll() {
  closeModal();
  closeNewModal();
  closeNewProj();
  closeSettings();
  closeAgentsPanel();
  closeStats();
}

// Projects first, then the project in the address (or the last one, or the
// first active one), then its board and a linked card.
async function initialLoad() {
  await loadProjects();
  const linkedTask = parseTaskRoute();
  let linked = null;
  if (linkedTask) {
    try {
      linked = await api("GET", `/api/tasks/${encodeURIComponent(linkedTask)}?history_limit=0`);
      state.projectId = linked.project_id;
      if (linked.archived_at) state.showArchived = true;
    } catch {
      toast(`Card ${linkedTask} not found`, "err");
    }
  }
  if (!state.projectId && state.projects.length > 0) {
    // URL without /p/X: the last project opened (if it still exists and isn't
    // archived), else the first active one.
    const last = localStorage.getItem(LS.LAST_PROJECT);
    const lastP = last && state.projects.find((p) => p.id === last && !p.archived);
    const first = lastP || state.projects.find((p) => !p.archived) || state.projects[0];
    state.projectId = first.id;
    navigateTo(state.projectId, { replace: true });
  }
  if (state.projectId) {
    await loadBoard();
    renderSidebar();
  }
  if (linked) await openTaskModal(linked.id);
}

document.addEventListener("DOMContentLoaded", async () => {
  state.projectId = parseRoute();

  initTaskModal();
  initNewTask();
  initProjectModal();
  initSettings();
  initDictation();
  initAgents();
  initStats();
  initReview();
  initImages();
  initHeaderStatus();
  initSidebar();
  initFilters();
  initKeyboard({
    closeAll,
    openNew: openNewModal,
    toggleTheme,
    toggleProfile,
    toggleSidebar,
    reload: loadBoard,
  });
  // Middle-click panning: hold the wheel on the board and drag left/right.
  // Does not conflict with SortableJS drag-drop (which reacts to left-click).
  initMiddleClickPan();
  initRouter();

  await initialLoad();
  initLive();
});
