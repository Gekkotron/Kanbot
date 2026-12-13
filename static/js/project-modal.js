/* The project dialog: create or edit, source wizard, folder picker. */

import { catchUpBoard, loadBoard } from "./board.js";
import { $, $$, api, toast, httpErrorMessage, trapFocus, releaseFocus } from "./core.js";
import { loadPlanCandidates, resetSelection, selectedFiles } from "./plan-candidates.js";
import { navigateTo } from "./router.js";
import { fetchSettings } from "./settings.js";
import { renderSidebar, loadProjects } from "./sidebar.js";

// ----------------------------------------------------------- Project modal (create + edit)

// editingProjId — null when creating a new project, otherwise id of the project being edited.
let editingProjId = null;
// activeSourceTab — which task-source tab is selected in the wizard ('new'|'local').
let activeSourceTab = "new";

export function resetSourceWizard() {
  activeSourceTab = "new";
  $$(".source-tab").forEach(t =>
    t.classList.toggle("is-active", t.dataset.source === "new")
  );
  $$(".source-pane").forEach(p =>
    p.hidden = p.dataset.pane !== "new"
  );
  resetSelection();
  $("#source-current").hidden = true;
  $("#source-current-text").textContent = "—";
}

export function selectSourceTab(name) {
  activeSourceTab = name;
  $$(".source-tab").forEach(t =>
    t.classList.toggle("is-active", t.dataset.source === name)
  );
  $$(".source-pane").forEach(p =>
    p.hidden = p.dataset.pane !== name
  );
  if (name === "local") loadPlanCandidates();
}

// The one-line description of a project's task source.
export function sourceLabel(src) {
  let label;
  if (src.type === "plan_md") {
    const files = src.config.files || (src.config.file ? [src.config.file] : []);
    label = files.length > 0
      ? `Plan files (${files.length}): ${files.join(", ")}`
      : `Plan: ${JSON.stringify(src.config)}`;
  } else {
    label = `${src.type}: ${JSON.stringify(src.config)}`;
  }
  if (src.last_sync_at) label += ` · sync: ${src.last_sync_at.slice(5,16).replace("T"," ")}`;
  return label;
}

export async function showCurrentSource(projectId) {
  // Fetch the project's current source (if any). 404 = none.
  try {
    const src = await api("GET", `/api/projects/${projectId}/source`);
    const label = sourceLabel(src);
    $("#source-current").hidden = false;
    $("#source-current-text").textContent = label;
  } catch (e) {
    $("#source-current").hidden = true;
  }
}

// The cap a project without its own max workers gets, as the server's
// Settings::project_default_cap: auto_agents_max while auto agents are on.
export function defaultWorkerCap(s) {
  return s.auto_agents ? s.auto_agents_max : s.max_workers_per_project;
}

export function setMaxWorkersField(value) {
  const el = $("#p-max-workers");
  el.value = value == null ? "" : value;
  el.placeholder = "default";
  fetchSettings().then((s) => {
    el.placeholder = `default (${defaultWorkerCap(s)})`;
  }).catch((e) => toast(`Settings: ${httpErrorMessage(e)}`, "err"));
}

// Auto-refill fields: the switch and its minimum (default 5).
export function setRefillFields(on, min) {
  $("#p-auto-refill").checked = Boolean(on);
  $("#p-refill-min").value = min == null ? 5 : min;
}

export function openNewProj() {
  editingProjId = null;
  setMaxWorkersField(null);
  setRefillFields(false, 5);
  $("#p-priority").value = "normal";
  $("#p-launcher").value = "se";
  $("#proj-modal-title").textContent = "New project";
  $("#btn-create-proj").textContent = "Create";
  $("#p-name").value = "";
  $("#p-id").value = "";
  $("#p-id").disabled = false;
  $("#p-description").value = "";
  $("#p-goal").value = "";
  $("#p-path").value = "";
  $$(".swatch").forEach(s => s.classList.toggle("is-active", s.dataset.color === "#F10D30"));
  resetSourceWizard();
  $("#p-connect").checked = true;    // new project: offer .mcp.json by default
  $("#proj-modal").hidden = false;
  trapFocus($("#proj-modal"));
  $("#p-name").focus();
}

export function openEditProj(p) {
  editingProjId = p.id;
  $("#proj-modal-title").textContent = `Project: ${p.name}`;
  $("#btn-create-proj").textContent = "Save";
  $("#p-name").value = p.name;
  $("#p-id").value = p.id;
  $("#p-id").disabled = true;     // id is immutable (FK on tasks)
  $("#p-description").value = p.description || "";
  $("#p-goal").value = p.goal || "";
  $("#p-path").value = p.path || "";
  setMaxWorkersField(p.max_workers);
  setRefillFields(p.auto_refill, p.refill_min);
  $("#p-priority").value = p.priority || "normal";
  $("#p-launcher").value = p.launcher || "se";
  $$(".swatch").forEach(s => s.classList.toggle("is-active", s.dataset.color === p.color));
  resetSourceWizard();
  showCurrentSource(p.id);
  // Editing (renaming, recolouring) must not rewrite .mcp.json behind the
  // user's back — only when they tick the box.
  $("#p-connect").checked = false;
  $("#proj-modal").hidden = false;
  trapFocus($("#proj-modal"));
  $("#p-name").focus();
}

export function closeNewProj() {
  $("#proj-modal").hidden = true;
  releaseFocus($("#proj-modal"));
  editingProjId = null;
  catchUpBoard();
}

// Max workers field: empty means the default, else a whole number from 1 to 20.
export function parseMaxWorkers(raw) {
  const t = raw.trim();
  const value = t === "" ? null : Number(t);
  if (value !== null && (!Number.isInteger(value) || value < 1 || value > 20)) {
    return { error: "Max workers: a whole number from 1 to 20, or empty" };
  }
  return { value };
}

// Auto-refill minimum: a whole number from 1 to 50; empty means the default, 5.
export function parseRefillMin(raw) {
  const t = String(raw ?? "").trim();
  const value = t === "" ? 5 : Number(t);
  if (!Number.isInteger(value) || value < 1 || value > 50) {
    return { error: "Auto-refill minimum: a whole number from 1 to 50" };
  }
  return { value };
}

// Check the dialog before any request, in this order. Returns { maxWorkers, refillMin }
// when the form can be saved, else { error, focus } (focus: a selector or null).
export function validateProjForm({ name, id, path, maxWorkersRaw, refillMinRaw, tab, selectedCount, editing }) {
  if (!name) return { error: "Name is required", focus: null };
  const mw = parseMaxWorkers(maxWorkersRaw);
  if (mw.error) return { error: mw.error, focus: "#p-max-workers" };
  const rm = parseRefillMin(refillMinRaw);
  if (rm.error) return { error: rm.error, focus: "#p-refill-min" };
  // Types new/local require a path. Otherwise the wizard does nothing and the
  // user ends up with an empty board.
  if ((tab === "new" || tab === "local") && !path) {
    return { error: "First specify the project directory (field \"Project directory\")", focus: "#p-path" };
  }
  if (tab === "local" && selectedCount === 0) return { error: "Tick at least one plan file", focus: null };
  // The id is immutable once created, so only a new project's is checked.
  if (!editing) {
    if (!id) return { error: "ID is required", focus: null };
    if (!/^[a-z][a-z0-9-]{1,31}$/.test(id)) return { error: "ID: latin lowercase, 2-32 characters", focus: null };
  }
  return { maxWorkers: mw.value, refillMin: rm.value };
}

// Settings a new project gets in a second request, or null when they are the defaults.
// `refill`: { on, min } from the auto-refill fields (default off, 5).
// `launcher`: "se" (the default) or "orca".
export function createExtraPatch(maxWorkers, priority, refill = { on: false, min: 5 }, launcher = "se") {
  const refillDefault = !refill.on && refill.min === 5;
  if (maxWorkers === null && priority === "normal" && refillDefault && launcher === "se") return null;
  const extra = { priority };
  if (maxWorkers !== null) extra.max_workers = maxWorkers;
  if (!refillDefault) {
    extra.auto_refill = refill.on;
    extra.refill_min = refill.min;
  }
  if (launcher !== "se") extra.launcher = launcher;
  return extra;
}

export async function saveProj() {
  const name = $("#p-name").value.trim();
  const id = $("#p-id").value.trim();
  const path = $("#p-path").value.trim();
  const description = $("#p-description").value.trim();
  const goal = $("#p-goal").value.trim();
  const colorEl = $(".swatch.is-active");
  const color = colorEl ? colorEl.dataset.color : "#F10D30";
  // The icon is auto-generated from the first letter of the name; the
  // backend does the same when icon is empty (see Store.create_project).
  const icon = "";
  const check = validateProjForm({
    name, id, path,
    maxWorkersRaw: $("#p-max-workers").value,
    refillMinRaw: $("#p-refill-min").value,
    tab: activeSourceTab,
    selectedCount: activeSourceTab === "local" ? selectedFiles().length : 0,
    editing: Boolean(editingProjId),
  });
  if (check.error) {
    toast(check.error, "err");
    if (check.focus) $(check.focus).focus();
    if (check.focus === "#p-path") {
      $("#p-path").classList.add("field--error");
      setTimeout(() => $("#p-path").classList.remove("field--error"), 2000);
    }
    return;
  }
  const maxWorkers = check.maxWorkers;
  const priority = $("#p-priority").value;
  const refill = { on: $("#p-auto-refill").checked, min: check.refillMin };
  const launcher = $("#p-launcher").value;

  // Save base project (create or edit)
  let savedId = editingProjId;
  if (editingProjId) {
    try {
      await api("PATCH", `/api/projects/${editingProjId}`, {
        name, color, icon, path, max_workers: maxWorkers, priority,
        description, goal, auto_refill: refill.on, refill_min: refill.min,
        launcher,
      });
    } catch (e) {
      toast(`Error: ${e.message}`, "err");
      return;
    }
  } else {
    try {
      await api("POST", "/api/projects", { id, name, color, icon, path, description, goal });
      savedId = id;
    } catch (e) {
      toast(`Error: ${e.message}`, "err");
      return;
    }
    const extra = createExtraPatch(maxWorkers, priority, refill, launcher);
    if (extra) {
      try {
        await api("PATCH", `/api/projects/${id}`, extra);
      } catch (e) {
        toast(`Project settings: ${httpErrorMessage(e)}`, "err");
      }
    }
  }

  // Setup source
  const results = [];
  const sourceResult = await applySourceWizard(savedId, path);
  if (sourceResult) results.push(sourceResult);
  // Give agents in that directory the kanban tools (.mcp.json + CLAUDE.md).
  if (path && $("#p-connect").checked) {
    try {
      const c = await api("POST", `/api/projects/${savedId}/connect`, {});
      results.push(`.mcp.json → server "${c.alias}"`);
    } catch (e) {
      toast(`Connect Claude Code: ${e.message}`, "err");
    }
  }
  const suffix = results.length ? " · " + results.join(" · ") : "";

  toast(editingProjId ? `Project ${name} saved${suffix}` : `Project ${name} created${suffix}`);
  closeNewProj();
  await loadProjects();
  if (!editingProjId) navigateTo(savedId);
  await loadBoard();
  renderSidebar();
}

export function planNewText(planMdPath) {
  return `created ${planMdPath.split("/").pop()}`;
}

export function localImportText(fileCount, imported) {
  const c = imported || {};
  return `imported from ${fileCount} file(s): ${c.created || 0} created, ${c.skipped || 0} skipped`;
}

// Apply the source-wizard outcome for `projectId`. Returns a short
// description for the toast, or null if nothing was done.
export async function applySourceWizard(projectId, path) {
  const tab = activeSourceTab;
  // Both source types need a path.
  if ((tab === "new" || tab === "local") && !path) {
    return null;          // user did not specify a directory — skip setup
  }
  try {
    if (tab === "new") {
      const r = await api("POST", `/api/projects/${projectId}/source/plan-new`);
      return planNewText(r.plan_md);
    }
    if (tab === "local") {
      const files = selectedFiles();
      if (files.length === 0) return null;
      const r = await api("POST", `/api/projects/${projectId}/source/plan-local`, { files });
      return localImportText(files.length, r.imported);
    }
  } catch (e) {
    toast(`Task source: ${e.message}`, "err");
  }
  return null;
}

// Open the native folder picker (macOS Finder / Linux zenity / Windows FBD).
export async function pickFolder() {
  const btn = $("#btn-pick-folder");
  if (btn) {
    btn.disabled = true;
    btn.dataset.oldText = btn.textContent;
    btn.textContent = "Opening…";
  }
  try {
    const r = await api("POST", "/api/system/pick-folder", undefined, { timeoutMs: 0 });
    if (r.cancelled) return;
    if (r.path) {
      $("#p-path").value = r.path;
      $("#p-path").classList.remove("field--error");
      // If local is active — reload candidates with the new path.
      if (activeSourceTab === "local") loadPlanCandidates();
    }
  } catch (e) {
    if (String(e.message).includes("HTTP 501")) {
      toast("Native picker not available — enter the path manually", "err");
    } else {
      toast(`Picker: ${e.message}`, "err");
    }
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.textContent = btn.dataset.oldText || "Choose…";
    }
  }
}

// Auto-fill id from name (only in create mode)
export function autoFillProjId() {
  if (editingProjId) return;
  const idInput = $("#p-id");
  if (idInput.value) return;
  const slug = projIdSlug($("#p-name").value);
  if (slug) idInput.value = slug;
}

// The id suggested for a project name, or "" when it would not start with a letter.
export function projIdSlug(name) {
  const slug = name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 32);
  return slug && /^[a-z]/.test(slug) ? slug : "";
}

export function initProjectModal() {
  $$("[data-close-proj]").forEach((el) => el.addEventListener("click", closeNewProj));
  $("#btn-new-proj").addEventListener("click", openNewProj);
  $("#btn-create-proj").addEventListener("click", saveProj);
  // Source-wizard tabs
  $$(".source-tab").forEach((t) =>
    t.addEventListener("click", () => selectSourceTab(t.dataset.source))
  );
  // On path change, refetch the candidates (if local mode is active)
  $("#p-path").addEventListener("change", () => {
    if (activeSourceTab === "local") loadPlanCandidates();
  });
  // Delegated click handler for [data-action="..."]: works for dynamically
  // inserted buttons (inline in src-candidates__empty) and across pane re-renders.
  document.body.addEventListener("click", (e) => {
    const target = e.target.closest("[data-action]");
    if (!target) return;
    const action = target.dataset.action;
    if (action === "pick-folder") {
      e.preventDefault();
      pickFolder();
    } else if (action === "refresh-candidates") {
      e.preventDefault();
      loadPlanCandidates();
    }
  });
  // Project name -> auto-slug
  $("#p-name").addEventListener("input", autoFillProjId);
  // Color palette
  $$(".swatch").forEach((s) => s.addEventListener("click", () => {
    $$(".swatch").forEach((x) => x.classList.remove("is-active"));
    s.classList.add("is-active");
  }));
}
