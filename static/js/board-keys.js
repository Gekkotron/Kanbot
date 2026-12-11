/* Keyboard access to the board: cards and column titles act as buttons
 * (Enter or Space), and a re-render gives focus back to the same card or
 * column title, so a live reload does not drop a keyboard user's place. */

// Whether keydown `e` activates the button-like `el`: Enter or Space pressed
// on `el` itself (a control inside it keeps its own keys), without modifiers.
export function isActivation(e, el) {
  if (e.target !== el || e.isComposing) return false;
  if (e.metaKey || e.ctrlKey || e.altKey) return false;
  return e.key === "Enter" || e.key === " ";
}

// Run `fn` when `el` is activated from the keyboard. Space would also scroll
// the page, so the default is prevented.
export function onActivate(el, fn) {
  el.addEventListener("keydown", (e) => {
    if (!isActivation(e, el)) return;
    e.preventDefault();
    fn(e);
  });
}

// What render() must focus again: a card by id, a column title by status, or null.
export function focusKey(el) {
  if (!el || !el.dataset || !el.classList) return null;
  if (el.classList.contains("card") && el.dataset.taskId) return { card: el.dataset.taskId };
  if (el.classList.contains("col__title") && el.dataset.col) return { col: el.dataset.col };
  return null;
}

// The element of a freshly drawn board `root` that `key` names, or null.
export function findFocusTarget(root, key) {
  if (!key) return null;
  if (key.card) {
    return Array.from(root.querySelectorAll(".card")).find((c) => c.dataset.taskId === key.card) || null;
  }
  return Array.from(root.querySelectorAll(".col__title")).find((c) => c.dataset.col === key.col) || null;
}
