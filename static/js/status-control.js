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
// the server still has the status the dialog shows, a held keyboard choice
// (`pending`) is kept, and so is a focused select: rebuilding its options could
// close a dropdown the user has open. A new status always replaces both.
export function keepStatusControl(shown, next, { pending, focused }) {
  return next === shown && (pending || focused);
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
