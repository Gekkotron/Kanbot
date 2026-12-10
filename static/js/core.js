/* Shared pieces of the Kanbot browser: DOM shortcuts, the API helper, constants,
 * the shared `state`, time and escaping helpers and the event bus. */

export const $ = (sel, root = document) => root.querySelector(sel);
export const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));

export const STATUS_TITLE = {
  backlog: "Backlog",
  approved: "Approved",
  analyst: "Analyst",
  in_progress: "In progress",
  testing: "Testing",
  uat: "UAT",
  done: "Done",
  blocked: "Blocked",
  cancelled: "Cancelled",
};

export const LS = {
  SIDEBAR: "kb.sidebar",
  COLLAPSED_COLS: "kb.collapsedCols",
  EXPANDED_COLS: "kb.expandedCols",
  ARCHIVE_OPEN: "kb.archiveOpen",
  THEME: "kb.theme",
  PROFILE: "kb.profile",
  LAST_PROJECT: "kb.lastProject",
  STATS_PERIOD: "kb.statsPeriod",
  DICTATION_LANG: "kb.dictationLang",
};

export const PROFILES = ["standard", "cyberpunk", "horizon"];
export const PROFILE_LABELS = {
  standard: "Standard",
  cyberpunk: "Cyberpunk",
  horizon:   "Horizon",
};

export const AGE_COLUMNS = new Set(["approved", "analyst", "in_progress", "testing", "uat", "blocked"]);

function _loadJSON(key) {
  try {
    const raw = ls.getItem(key);
    return raw ? JSON.parse(raw) : {};
  } catch { return {}; }
}
export function saveCollapsed() {
  localStorage.setItem(LS.COLLAPSED_COLS, JSON.stringify(state.collapsedCols));
  localStorage.setItem(LS.EXPANDED_COLS, JSON.stringify(state.expandedCols));
}

// Shared mutable state of the board; every module reads and writes it.
// Browser globals are read through `globalThis` so the pure helpers in this
// module can be imported by `node --test`, which has no document.
const doc = globalThis.document;
const ls = doc ? globalThis.localStorage : undefined;

// A stored value, or null where there is no localStorage (node --test).
export function lsGet(key) {
  return ls ? ls.getItem(key) : null;
}

export const state = {
  projectId: null,                  // picked from URL or the first project
  project: null,                   // full metadata for the current project
  projects: [],                    // all projects (active + archived)
  board: { columns: [], tasks: {} },
  agents: null,                    // last GET /api/agents answer
  search: "",
  filters: new Set(),              // 'prio:high', 'blocked', 'assignee:claude', ...
  theme: (doc && doc.documentElement.getAttribute("data-theme")) || "dark",
  sidebarCollapsed: !!ls && ls.getItem(LS.SIDEBAR) === "collapsed",
  collapsedCols: _loadJSON(LS.COLLAPSED_COLS),
  expandedCols:  _loadJSON(LS.EXPANDED_COLS),
  isDragging: false,
  showArchived: false,             // include archived cards on the board
  automationPaused: false,
  modalTask: null,                 // task currently open in the modal
  uploading: new Map(),            // task id -> images still uploading
  pendingImages: [],               // New task dialog: [{file, name, url}] sent after create
};

// ----------------------------------------------------------- API

// A request that has not answered (headers and body) within API_TIMEOUT_MS is
// aborted, so a stalled server cannot hang a button or a poll forever. Calls
// that wait on the user (the native folder picker) or on work the server does
// before it answers (Recheck blocked, autopilot Run now: one `gh` or git call
// after another) pass `{ timeoutMs: 0 }`: aborting those would report a failure
// for work that still completes, and invite a second run.
export const API_TIMEOUT_MS = 30000;

export async function api(method, path, body, { timeoutMs = API_TIMEOUT_MS } = {}) {
  const opts = { method, headers: { "Content-Type": "application/json" } };
  if (body !== undefined) opts.body = JSON.stringify(body);
  const ctrl = timeoutMs > 0 ? new AbortController() : null;
  const timer = ctrl ? setTimeout(() => ctrl.abort(), timeoutMs) : null;
  if (ctrl) opts.signal = ctrl.signal;
  try {
    const r = await fetch(path, opts);
    if (!r.ok) {
      const text = await r.text();
      throw new Error(`HTTP ${r.status}: ${text}`);
    }
    if (r.status === 204) return null;
    return await r.json();
  } catch (e) {
    if (ctrl && ctrl.signal.aborted) {
      throw new Error(`${method} ${path} timed out after ${timeoutMs / 1000} s`);
    }
    throw e;
  } finally {
    clearTimeout(timer);
  }
}

// ----------------------------------------------------------- Toast

export function toast(msg, kind = "info") {
  const el = $("#toast");
  el.textContent = msg;
  el.classList.toggle("toast--err", kind === "err");
  el.hidden = false;
  clearTimeout(toast._t);
  toast._t = setTimeout(() => { el.hidden = true; }, 2400);
}

// ----------------------------------------------------------- Helpers

export function escapeHTML(s) {
  return String(s ?? "").replace(/[&<>"']/g, (m) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  })[m]);
}

export function localTime(ts, withDate = true) {
  // History timestamps are UTC ISO strings; show them in the viewer's zone.
  const d = new Date(ts);
  if (isNaN(d)) return ts;
  const opts = { hour: "2-digit", minute: "2-digit" };
  if (withDate) Object.assign(opts, { day: "2-digit", month: "2-digit" });
  return d.toLocaleString(undefined, opts);
}

export function ageLabel(ts) {
  const ms = Date.now() - new Date(ts).getTime();
  if (!(ms >= 0)) return "";
  const h = ms / 3600000;
  if (h < 1) return `${Math.max(1, Math.round(ms / 60000))}m`;
  if (h < 48) return `${Math.round(h)}h`;
  return `${Math.round(h / 24)}d`;
}

export function ownerLabel(owner) {
  if (owner === "user") return "user";
  if (owner === "agent") return "agent";
  if (owner === "any") return "—";
  return "";
}

export function elapsedMin(iso) {
  const ms = Date.now() - new Date(iso).getTime();
  return isNaN(ms) ? 0 : Math.max(0, Math.floor(ms / 60000));
}

export function elapsedLong(iso) {
  const m = elapsedMin(iso);
  if (m < 1) return "just now";
  if (m < 60) return `${m} min`;
  if (m < 1440) return `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")}`;
  return `${Math.floor(m / 1440)} d ${Math.floor((m % 1440) / 60)} h`;
}

export function elapsedShort(iso) {
  const m = elapsedMin(iso);
  if (m < 60) return `${m}m`;
  if (m < 1440) return `${Math.floor(m / 60)}h${String(m % 60).padStart(2, "0")}`;
  return `${Math.floor(m / 1440)}d${Math.floor((m % 1440) / 60)}h`;
}

export const AGENT_ICON = { working: "⚙", question: "❓", approval: "✋", idle: "💤", unknown: "?", gone: "⚠" };
export const CI_ICON = { pending: "⏳", success: "✓", failure: "✗" };
export const STALE_MS = 5 * 60 * 1000;

export function agentStale(a) {
  const ts = Date.parse(a.updated_at);
  return !isNaN(ts) && Date.now() - ts > STALE_MS;
}

// "Start now" (POST /api/tasks/{id}/start) applies to an Approved card that is not
// archived and has no running worker yet (`worker` is set only while one runs).
export function canStartNow(t) {
  return !!t && t.status === "approved" && !t.archived_at && !t.worker;
}

export function safeUrl(u) {
  return /^https?:\/\//i.test(u || "") ? u : "";
}

// ----------------------------------------------------------- Errors

export function httpErrorMessage(e) {
  let msg = e.message;
  const m = msg.match(/^HTTP \d+: (.*)$/s);
  if (m) {
    try {
      const d = JSON.parse(m[1]).detail;
      if (Array.isArray(d)) msg = (d[0] && d[0].msg) || msg;
      else if (d) msg = d;
    } catch { msg = m[1]; }
  }
  return msg;
}

// Background refreshes (polls, live reloads) report a failure once per streak:
// a poll that keeps failing while the server is down does not repeat its toast
// every few seconds. `ok(what)` ends the streak after a success.
export function errorReporter(show) {
  const failing = new Set();
  return {
    fail(what, e) {
      if (failing.has(what)) return;
      failing.add(what);
      show(`${what}: ${httpErrorMessage(e)}`);
    },
    ok(what) { failing.delete(what); },
  };
}

export const refreshErrors = errorReporter((msg) => toast(msg, "err"));

// ----------------------------------------------------------- Focus trap
//
// Every dialog calls trapFocus(modal) once shown and releaseFocus(modal) when
// it closes. While open, Tab and Shift+Tab wrap inside the top open dialog
// (one opened over another traps only itself), and closing gives focus back to
// what had it when the dialog opened, such as the card that opened it.

export const FOCUSABLE = [
  "a[href]", "button:not([disabled])", "input:not([disabled]):not([type=hidden])",
  "select:not([disabled])", "textarea:not([disabled])", "[tabindex]:not([tabindex='-1'])",
].join(", ");

// The elements of `root` that Tab can reach: matching and rendered.
export function focusables(root) {
  return Array.from(root.querySelectorAll(FOCUSABLE)).filter((el) => el.getClientRects().length > 0);
}

// Where a Tab (Shift+Tab when `backward`) from `current` goes among `items`:
// the other end when it would leave them, the first (last) when focus is
// outside them, else null and the browser moves focus itself.
export function nextFocus(items, current, backward) {
  if (!items.length) return null;
  const first = items[0];
  const last = items[items.length - 1];
  const i = items.indexOf(current);
  if (i === -1) return backward ? last : first;
  if (backward && i === 0) return last;
  if (!backward && i === items.length - 1) return first;
  return null;
}

const traps = [];  // [{ modal, opener }], the last one opened on top

function onTrapKey(e) {
  if (e.key !== "Tab") return;
  const top = traps.findLast((t) => !t.modal.hidden);
  if (!top) return;
  const items = focusables(top.modal);
  const panel = top.modal.querySelector(".modal__panel") || top.modal;
  const target = items.length ? nextFocus(items, document.activeElement, e.shiftKey) : panel;
  if (!target) return;
  e.preventDefault();
  target.focus();
}

export function trapFocus(modal) {
  if (traps.some((t) => t.modal === modal)) return;
  const d = document;
  if (!traps.length) d.addEventListener("keydown", onTrapKey);
  traps.push({ modal, opener: d.activeElement });
  if (!modal.contains(d.activeElement)) {
    const panel = modal.querySelector(".modal__panel") || modal;
    panel.focus({ preventScroll: true });
  }
}

export function releaseFocus(modal) {
  const i = traps.findIndex((t) => t.modal === modal);
  if (i === -1) return;
  const [{ opener }] = traps.splice(i, 1);
  if (!traps.length) document.removeEventListener("keydown", onTrapKey);
  if (opener && opener.isConnected && typeof opener.focus === "function") {
    opener.focus({ preventScroll: true });
  }
}

// ----------------------------------------------------------- Event bus
//
// Modules that cannot import each other (board <-> task-modal <-> live) talk
// through named events; main.js registers the handlers. `emit` returns a
// promise that settles once every handler has finished.

export const handlers = new Map();

export function on(name, fn) {
  if (!handlers.has(name)) handlers.set(name, []);
  handlers.get(name).push(fn);
}

export function emit(name, ...args) {
  return Promise.all((handlers.get(name) || []).map((fn) => fn(...args)));
}
