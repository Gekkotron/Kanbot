import { test } from "node:test";
import assert from "node:assert/strict";
import { isActivation, onActivate, focusKey, findFocusTarget } from "./board-keys.js";

const key = (k, target, extra = {}) => ({
  key: k, target, defaultPrevented: false, preventDefault() { this.defaultPrevented = true; }, ...extra,
});

function el(cls, dataset = {}) {
  const listeners = {};
  return {
    dataset,
    classList: { contains: (c) => c === cls },
    addEventListener(type, fn) { (listeners[type] ||= []).push(fn); },
    fire(type, e) { for (const fn of listeners[type] || []) fn(e); return e; },
  };
}

test("Enter and Space on the element itself activate it", () => {
  const card = el("card");
  assert.equal(isActivation(key("Enter", card), card), true);
  assert.equal(isActivation(key(" ", card), card), true);
  assert.equal(isActivation(key("a", card), card), false);
  assert.equal(isActivation(key("Enter", el("chip")), card), false, "a control inside keeps its own keys");
  assert.equal(isActivation(key("Enter", card, { metaKey: true }), card), false);
  assert.equal(isActivation(key("Enter", card, { isComposing: true }), card), false);
});

test("onActivate runs the action and stops Space from scrolling the page", () => {
  const card = el("card");
  let runs = 0;
  onActivate(card, () => runs++);
  const e = card.fire("keydown", key(" ", card));
  assert.equal(runs, 1);
  assert.ok(e.defaultPrevented);
  const other = card.fire("keydown", key("Tab", card));
  assert.equal(runs, 1);
  assert.equal(other.defaultPrevented, false);
});

test("focusKey names a focused card or column title, nothing else", () => {
  assert.deepEqual(focusKey(el("card", { taskId: "T-7" })), { card: "T-7" });
  assert.deepEqual(focusKey(el("col__title", { col: "testing" })), { col: "testing" });
  assert.equal(focusKey(el("btn", {})), null);
  assert.equal(focusKey(null), null);
  assert.equal(focusKey({}), null);
});

test("findFocusTarget finds the same card or column title after a re-render", () => {
  const cards = [el("card", { taskId: "T-1" }), el("card", { taskId: "T-2" })];
  const titles = [el("col__title", { col: "backlog" }), el("col__title", { col: "done" })];
  const root = { querySelectorAll: (sel) => (sel === ".card" ? cards : sel === ".col__title" ? titles : []) };
  assert.equal(findFocusTarget(root, { card: "T-2" }), cards[1]);
  assert.equal(findFocusTarget(root, { col: "done" }), titles[1]);
  assert.equal(findFocusTarget(root, { card: "T-9" }), null);
  assert.equal(findFocusTarget(root, null), null);
});
