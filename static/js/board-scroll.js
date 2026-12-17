/* Keeping each column's scroll position across a board refresh. */

import { $$ } from "./core.js";

// A refresh that adds or moves cards above the reader's place would push the
// list down. Note, per scrolled column, the first card in view and how far it sat from the top.
export function saveColumnScroll() {
  const saved = new Map();
  for (const list of $$("#board .col__list")) {
    // A column at the top is put back at the top: no layout read for it.
    if (list.scrollTop === 0) continue;
    const top = list.getBoundingClientRect().top;
    const card = $$(".card:not(.is-hidden)", list)
      .find(c => c.getBoundingClientRect().bottom > top);
    saved.set(list.dataset.status, {
      scrollTop: list.scrollTop,
      taskId: card ? card.dataset.taskId : null,
      offset: card ? card.getBoundingClientRect().top - top : 0,
    });
  }
  return saved;
}

// Put that card back where it was, so a card added or moved above it doesn't
// push the list down. If it has left the column, keep the old scroll offset.
// A column read from the top stays at the top, showing what arrived there.
export function restoreColumnScroll(saved) {
  for (const list of $$("#board .col__list")) {
    const s = saved.get(list.dataset.status);
    if (!s || s.scrollTop === 0) continue;
    const card = s.taskId
      && $$(".card:not(.is-hidden)", list).find(c => c.dataset.taskId === s.taskId);
    const tops = card
      ? { cardTop: card.getBoundingClientRect().top, listTop: list.getBoundingClientRect().top }
      : null;
    list.scrollTop = restoredScrollTop(s, list.scrollTop, tops);
  }
}

// The scrollTop restoreColumnScroll gives a column: `saved` as saveColumnScroll
// noted it, `tops` the saved card's and the list's tops now (null: card gone).
// null leaves the column alone.
export function restoredScrollTop(saved, scrollTop, tops) {
  if (!saved || saved.scrollTop === 0) return null;
  if (tops) return scrollTop + tops.cardTop - tops.listTop - saved.offset;
  return saved.scrollTop;
}

