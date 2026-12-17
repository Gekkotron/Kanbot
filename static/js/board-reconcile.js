/* Keeping the board's DOM in step with a new board payload without rebuilding it.
 * Pure DOM helpers (no document access), so they run under node --test with fakes. */

// Make `parent`'s children exactly `wanted`, in order, touching as little as
// possible: a node already in its place is left alone (it keeps focus, scroll
// and its running animation), a node out of place is moved, a node that is not
// wanted is removed. An unwanted node at the cursor is removed before comparing,
// so a card leaving a column does not shift (re-insert) every card below it.
// `parent` needs firstChild, insertBefore and removeChild; each node needs
// nextSibling.
export function reconcileChildren(parent, wanted) {
  const keep = new Set(wanted);
  let cur = parent.firstChild;
  for (const node of wanted) {
    while (cur && !keep.has(cur)) {
      const next = cur.nextSibling;
      parent.removeChild(cur);
      cur = next;
    }
    if (cur === node) { cur = cur.nextSibling; continue; }
    parent.insertBefore(node, cur);
  }
  while (cur) {
    const next = cur.nextSibling;
    parent.removeChild(cur);
    cur = next;
  }
}

// The card element to show for task `id`: the one already on the board when its
// signature (classes plus markup) is unchanged, else a fresh one from `make()`.
// `existing` maps task id -> element, each carrying its signature in `.sig`.
export function reuseCard(existing, id, sig, make) {
  const old = existing.get(id);
  if (old && old.sig === sig) return old;
  const el = make();
  el.sig = sig;
  return el;
}

// "a|b|c" of the columns' ids and titles: when it changes, the columns are rebuilt.
export function columnsKey(columns) {
  return columns.map(c => `${c.id}\u0000${c.title}`).join("\u0001");
}
