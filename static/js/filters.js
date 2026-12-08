/* Search, filter chips, the task counter, keyboard shortcuts and middle-click pan. */

import { $, $$, state, agentStale, emit } from "./core.js";

export function renderTaskCount(visible, total) {
  const filterLabel = (state.search || state.filters.size > 0)
    ? `${visible} / ${total}` : `${total}`;
  const el = $("#stats");
  el.textContent = `${filterLabel} tasks`;
  const archived = state.board.archived_count || 0;
  if (archived || state.showArchived) {
    const a = document.createElement("button");
    a.className = "stats__archived";
    a.title = "Archived cards are hidden from the board; their status is kept";
    a.textContent = state.showArchived ? " · hide archived" : ` · ${archived} archived`;
    a.addEventListener("click", () => {
      state.showArchived = !state.showArchived;
      emit("board:load");
    });
    el.appendChild(a);
  }
}

// Whether a card passes the search text and every chip. The search and the
// chips default to the board's current ones.
export function matchesFilters(t, search = state.search, filters = state.filters) {
  // search
  if (search) {
    const q = search.toLowerCase();
    const hay = `${t.id} ${t.title}`.toLowerCase();
    if (!hay.includes(q)) return false;
  }
  // filter chips
  for (const f of filters) {
    if (f === "prio:high" && t.priority !== "high") return false;
    if (f === "blocked" && !t.external_blocker) return false;
    if (f === "unassigned" && t.assignee) return false;
    if (f === "needs-me" && !(t.agent && (t.agent.state === "question" || t.agent.state === "approval") && !agentStale(t.agent))) return false;
    if (f.startsWith("assignee:")) {
      const want = f.slice("assignee:".length);
      const have = t.assignee || "";
      if (want === "agent") {
        if (!(have === "claude" || have.startsWith("agent:"))) return false;
      } else if (have !== want) return false;
    }
  }
  return true;
}

export function applyFilters() {
  // hide/unhide cards without a full re-render (faster)
  let visible = 0; let total = 0;
  for (const col of state.board.columns) {
    const tasks = state.board.tasks[col.id] || [];
    total += tasks.length;
    for (const t of tasks) {
      const card = $(`.card[data-task-id="${t.id}"]`);
      if (!card) continue;
      if (matchesFilters(t)) {
        card.classList.remove("is-hidden");
        visible++;
      } else {
        card.classList.add("is-hidden");
      }
    }
  }
  renderTaskCount(visible, total);
}

// ----------------------------------------------------------- Search

let searchDebounce = null;
export function onSearchInput(e) {
  const v = e.target.value;
  $("#btn-search-clear").hidden = !v;
  clearTimeout(searchDebounce);
  searchDebounce = setTimeout(() => {
    state.search = v.trim();
    applyFilters();
  }, 120);
}

export function clearSearch() {
  $("#search").value = "";
  $("#btn-search-clear").hidden = true;
  state.search = "";
  applyFilters();
}

// ----------------------------------------------------------- Filter chips

export function toggleFilter(filter) {
  if (state.filters.has(filter)) state.filters.delete(filter);
  else state.filters.add(filter);
  $$(`#filters .filter-chip`).forEach(b => {
    b.classList.toggle("is-on", state.filters.has(b.dataset.filter));
  });
  applyFilters();
}

// ----------------------------------------------------------- Middle-click pan

export function initMiddleClickPan() {
  const board = $("#board");
  if (!board) return;
  let panning = false;
  let startX = 0;
  let startScrollLeft = 0;

  board.addEventListener("mousedown", (e) => {
    if (e.button !== 1) return;     // middle button only
    e.preventDefault();             // suppress the native autoscroll cursor
    panning = true;
    startX = e.clientX;
    startScrollLeft = board.scrollLeft;
    document.body.style.cursor = "grabbing";
    board.style.cursor = "grabbing";
  });

  document.addEventListener("mousemove", (e) => {
    if (!panning) return;
    e.preventDefault();
    const dx = e.clientX - startX;
    board.scrollLeft = startScrollLeft - dx;
  });

  const stop = () => {
    if (!panning) return;
    panning = false;
    document.body.style.cursor = "";
    board.style.cursor = "";
  };
  document.addEventListener("mouseup", (e) => {
    if (e.button === 1) stop();
  });
  // Release if the window loses focus
  window.addEventListener("blur", stop);
}

export function initFilters() {
  $("#search").addEventListener("input", onSearchInput);
  $("#btn-search-clear").addEventListener("click", clearSearch);
  $$("#filters .filter-chip").forEach((b) => {
    b.addEventListener("click", () => toggleFilter(b.dataset.filter));
  });
}

// Keyboard shortcuts. `actions` carries what lives in other modules:
// closeAll, openNew, toggleTheme, toggleProfile, toggleSidebar, reload.
export function initKeyboard(actions) {
  document.addEventListener("keydown", (e) => {
    // skip if typing in input/textarea
    const tag = (e.target.tagName || "").toLowerCase();
    const inField = tag === "input" || tag === "textarea" || tag === "select";
    if (e.key === "Escape") {
      // In a dialog's text field, the first Esc only leaves the field, so a
      // stray Esc while typing doesn't close the dialog and drop the edit.
      if (inField && e.target.closest(".modal")) {
        e.target.blur();
        return;
      }
      actions.closeAll();
      if (state.search) clearSearch();
      return;
    }
    if (inField) return;
    if (e.key === "/" || e.key === "?") {
      e.preventDefault();
      $("#search").focus();
    } else if (e.key === "n") {
      e.preventDefault();
      actions.openNew();
    } else if (e.key === "t") {
      actions.toggleTheme();
    } else if (e.key === "p") {
      actions.toggleProfile();
    } else if (e.key === "\\") {
      actions.toggleSidebar();
    } else if (e.key === "r") {
      actions.reload();
    }
  });
}
