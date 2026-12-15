// Editing one's own comment in its first minute, before the sync hands it to a worker
// (docs/BEHAVIOR.md, B.1.5 `edit_comment`). The server decides; these helpers only show
// the Edit button where it would be accepted. `editableComments` is pure, so `node --test`
// can import this module.
import { api, toast, httpErrorMessage, escapeHTML } from "./core.js";

export const EDIT_WINDOW_MS = 60_000;
// The browser posts without an actor header, so its comments are the server's default.
export const ME = "user";
const SENT = new Set(["↪ sent to the worker", "↪ sent to the resumed worker (in its resume prompt)"]);
// Mirrors `is_machine_actor` in src/domain/actor.rs: keep the two in step.
const MACHINES = new Set(["automation", "claude", "codex", "gemini", "plan-import", "maintenance", "inbox", "autopilot"]);

function isMachine(actor) {
  const a = (actor || "").trim().toLowerCase();
  return MACHINES.has(a) || a.startsWith("agent:") || a.startsWith("claude") || a.startsWith("codex")
    || a.startsWith("gemini");
}

// Map of history id -> milliseconds left to edit it, for comments by `me` posted at most
// a minute before `now` and not followed by a machine's "sent to the worker" note.
export function editableComments(history, me = ME, now = Date.now()) {
  const left = new Map();
  for (const h of (history || [])) {
    if (h.action !== "comment") continue;
    if (SENT.has(h.comment) && isMachine(h.actor)) {
      left.clear();   // everything before it may have gone to the worker
      continue;
    }
    if (h.actor !== me || !h.comment) continue;
    const ms = Date.parse(h.ts) + EDIT_WINDOW_MS - now;
    if (ms >= 0) left.set(h.id, ms);
  }
  return left;
}

// The comment being edited survives a repaint of the history (a live update).
let draft = null;   // {taskId, id, text}
let timers = [];

// Add an Edit button to each editable comment of the rendered history `el`. `reload`
// re-fetches and repaints the history after a save.
export function wireCommentEdits(el, history, taskId, reload) {
  timers.forEach(clearTimeout);
  timers = [];
  const left = editableComments(history);
  if (draft && (draft.taskId !== taskId || !left.has(draft.id))) draft = null;
  for (const [id, ms] of left) {
    const li = el.querySelector(`li[data-hid="${id}"]`);
    if (!li) continue;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "tl__edit";
    btn.textContent = "Edit";
    btn.title = "You can edit your comment for a minute, until it is sent to the worker";
    btn.addEventListener("click", () => openEditor(li, id, taskId, null, reload));
    li.querySelector(".tl__what").after(btn);
    timers.push(setTimeout(() => btn.remove(), ms + 1000));
    if (draft && draft.id === id) openEditor(li, id, taskId, draft.text, reload);
  }
}

function openEditor(li, id, taskId, text, reload) {
  const note = li.querySelector(".tl__note");
  if (!note || li.querySelector(".tl__editor")) return;
  const original = note.textContent;
  draft = { taskId, id, text: text ?? original };
  const box = document.createElement("div");
  box.className = "tl__editor";
  box.innerHTML = `<textarea aria-label="Edit comment">${escapeHTML(draft.text)}</textarea>
    <div class="tl__editor-actions"><button type="button" class="btn btn--ghost" data-act="cancel">Cancel</button>
    <button type="button" class="btn" data-act="save">Save</button></div>`;
  note.replaceWith(box);
  const area = box.querySelector("textarea");
  area.addEventListener("input", () => { draft.text = area.value; });
  const cancel = () => { draft = null; box.replaceWith(note); };
  const save = async () => {
    const value = area.value.trim();
    if (!value || value === original) return cancel();
    try {
      await api("PATCH", `/api/tasks/${encodeURIComponent(taskId)}/comment/${id}`, { text: value });
      draft = null;
      await reload();
    } catch (e) {
      draft = null;
      toast(`Could not edit the comment: ${httpErrorMessage(e)}`, "err");
      box.replaceWith(note);
    }
  };
  box.querySelector('[data-act="cancel"]').addEventListener("click", cancel);
  box.querySelector('[data-act="save"]').addEventListener("click", save);
  area.addEventListener("keydown", (e) => {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); cancel(); }
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); save(); }
  });
  area.focus();
  area.setSelectionRange(area.value.length, area.value.length);
}
