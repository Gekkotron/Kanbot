/* The project dialog's pure helpers: form checks, the create-time settings patch, the
   id slug and the texts it shows. No DOM access, so node tests import them directly. */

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

// The cap a project without its own max workers gets, as the server's
// Settings::project_default_cap: auto_agents_max while auto agents are on.
export function defaultWorkerCap(s) {
  return s.auto_agents ? s.auto_agents_max : s.max_workers_per_project;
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

// The project's GitHub account: a GitHub login (letters, digits, single inner dashes and
// inner underscores, as in Enterprise Managed User logins, at most 39), or empty for the
// board's default (KANBAN_GH_USER), as the server checks it.
export function parseGhUser(raw) {
  const value = String(raw ?? "").trim();
  const login = /^[A-Za-z0-9]([A-Za-z0-9_-]*[A-Za-z0-9])?$/.test(value) && !value.includes("--");
  if (value === "" || (value.length <= 39 && login)) {
    return { value };
  }
  return { error: "GitHub account: a GitHub login (letters, digits, single dashes and underscores), or empty" };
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
// `launcher`: "se" (the default) or "orca". `ghUser`: a login, or "" for the board's.
export function createExtraPatch(maxWorkers, priority, refill = { on: false, min: 5 }, launcher = "se", ghUser = "") {
  const refillDefault = !refill.on && refill.min === 5;
  if (maxWorkers === null && priority === "normal" && refillDefault && launcher === "se" && !ghUser) {
    return null;
  }
  const extra = { priority };
  if (maxWorkers !== null) extra.max_workers = maxWorkers;
  if (!refillDefault) {
    extra.auto_refill = refill.on;
    extra.refill_min = refill.min;
  }
  if (launcher !== "se") extra.launcher = launcher;
  if (ghUser) extra.gh_user = ghUser;
  return extra;
}

export function planNewText(planMdPath) {
  return `created ${planMdPath.split("/").pop()}`;
}

export function localImportText(fileCount, imported) {
  const c = imported || {};
  return `imported from ${fileCount} file(s): ${c.created || 0} created, ${c.skipped || 0} skipped`;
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
