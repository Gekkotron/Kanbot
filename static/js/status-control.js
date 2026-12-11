/* The card dialog's status select: its options, what its events do, and when a
   refresh or a second commit must leave it alone. Pure helpers; task-modal.js wires them. */

import { STATUS_TITLE, escapeHTML } from "./core.js";

export function moveErrorText(id, err) {
  return err.message.startsWith("HTTP 409") ? `${id} was moved meanwhile, not moved` : `Error: ${err.message}`;
}

// The statuses the dialog's status control offers: the board's columns, in
// order (every known status before the board has loaded), plus the card's own
// status if the board does not show it.
export function statusOptions(columns, current) {
  const opts = columns && columns.length
    ? columns.map((c) => ({ id: c.id, title: c.title }))
    : Object.entries(STATUS_TITLE).map(([id, title]) => ({ id, title }));
  if (current && !opts.some((o) => o.id === current)) {
    opts.push({ id: current, title: STATUS_TITLE[current] || current });
  }
  return opts;
}

export function statusOptionsHTML(opts, current) {
  return opts.map((o) =>
    `<option value="${escapeHTML(o.id)}"${o.id === current ? " selected" : ""}>${escapeHTML(o.title)}</option>`,
  ).join("");
}

// What an event on the status select does. A closed native select changes its
// value on arrow keys and type-ahead letters, so a keyboard change only holds
// the new status until Enter or leaving the control; Escape puts the shown
// status back. A pick with the pointer moves the card at once.
export function statusEventAction(type, { key, keyed } = {}) {
  if (type === "change") return keyed ? "hold" : "commit";
  if (type === "blur") return "commit";
  if (type === "keydown") {
    if (key === "Enter") return "commit";
    if (key === "Escape") return "revert";
  }
  return null;
}

// Whether a refresh of the open card leaves the status select as it is. While
// the server still has the status the dialog shows, the control is kept when it
// shows the choice it holds (`held`: a keyboard choice waiting for Enter, or the
// move in flight), and a focused select showing that status is kept too:
// rebuilding its options could close a dropdown the user has open. A select
// showing anything else (a pick dropped while a move ran) gets the real status,
// and so does every control when the status changed.
export function keepStatusControl(shown, next, { value, held, focused }) {
  if (next !== shown) return false;
  return held ? value === held : focused && value === shown;
}

// `fn` one call at a time: a call made while one runs is dropped and resolves
// to false. The guard holds until `fn` has settled, so a move that awaits its
// reload cannot be sent twice (Enter, then Tab before the dialog caught up).
export function oneAtATime(fn) {
  let busy = false;
  return async (...args) => {
    if (busy) return false;
    busy = true;
    try {
      await fn(...args);
      return true;
    } finally {
      busy = false;
    }
  };
}

// The status select's move, one at a time (see oneAtATime). `io` is the dialog:
// open() the card it shows, post(t, to) sends the move, paint(s) shows s in the
// control, reload(id) refreshes the open card, toast(text, kind). A move only
// paints the control while the dialog still shows its card. A commit dropped
// because a move runs is shown no longer: the card's POST in flight repaints the
// control when it answers, otherwise the control gets the card's status back.
export function statusMover(io) {
  let posting = null; // { id, to } of the move whose POST is in flight
  const run = oneAtATime(async (t, to) => {
    posting = { id: t.id, to };
    try {
      await io.post(t, to);
      io.toast(`${t.id} → ${STATUS_TITLE[to] || to}`);
      const open = io.open();
      if (open && open.id === t.id) {
        open.status = to;
        io.paint(to);
      }
    } catch (e) {
      io.toast(moveErrorText(t.id, e), "err");
      const open = io.open();
      if (open && open.id === t.id) io.paint(t.status);
    } finally {
      posting = null;
    }
    await io.reload(t.id);
  });
  return {
    async commit(t, to) {
      if (await run(t, to)) return true;
      const open = io.open();
      if (open && open.id === t.id && !(posting && posting.id === t.id) && to !== open.status) {
        io.paint(open.status);
      }
      return false;
    },
    // The status a move of card `id` is sending, while its POST is in flight.
    sending(id) {
      return posting && posting.id === id ? posting.to : null;
    },
  };
}
