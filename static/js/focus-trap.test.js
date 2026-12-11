import { test, beforeEach, afterEach } from "node:test";
import assert from "node:assert/strict";
import { nextFocus, trapFocus, releaseFocus, focusables } from "./core.js";

// A small stand-in for the DOM: just what the focus-trap helper touches.
let doc;
let listeners;

function el(name, { visible = true } = {}) {
  return {
    name,
    visible,
    isConnected: true,
    getClientRects() { return this.visible ? [{}] : []; },
    focus() { doc.activeElement = this; },
  };
}

function dialog(items) {
  const panel = el("panel");
  const modal = {
    hidden: false,
    panel,
    items,
    querySelector: (sel) => (sel === ".modal__panel" ? panel : null),
    querySelectorAll: () => modal.items,
    contains: (x) => x === panel || modal.items.includes(x),
  };
  return modal;
}

function press(key, shiftKey = false) {
  const e = { key, shiftKey, defaultPrevented: false, preventDefault() { this.defaultPrevented = true; } };
  for (const fn of listeners.keydown || []) fn(e);
  return e;
}

beforeEach(() => {
  listeners = {};
  const body = { name: "body", isConnected: true, focus() { doc.activeElement = body; } };
  doc = {
    body,
    activeElement: body,
    addEventListener(type, fn) { (listeners[type] ||= []).push(fn); },
    removeEventListener(type, fn) { listeners[type] = (listeners[type] || []).filter((f) => f !== fn); },
  };
  globalThis.document = doc;
});

afterEach(() => {
  delete globalThis.document;
});

test("nextFocus wraps at both ends and leaves the middle to the browser", () => {
  const [a, b, c] = ["a", "b", "c"];
  assert.equal(nextFocus([a, b, c], c, false), a);
  assert.equal(nextFocus([a, b, c], a, true), c);
  assert.equal(nextFocus([a, b, c], a, false), null);
  assert.equal(nextFocus([a, b, c], c, true), null);
  assert.equal(nextFocus([a, b, c], "outside", false), a);
  assert.equal(nextFocus([a, b, c], "outside", true), c);
  assert.equal(nextFocus([], a, false), null);
});

test("focusables skips elements that are not rendered", () => {
  const shown = el("shown");
  const hidden = el("hidden", { visible: false });
  assert.deepEqual(focusables(dialog([shown, hidden])), [shown]);
});

test("opening focuses the dialog and Tab cycles inside it", () => {
  const opener = el("card");
  opener.focus();
  const [first, mid, last] = [el("first"), el("mid"), el("last")];
  const modal = dialog([first, mid, last]);
  trapFocus(modal);
  assert.equal(doc.activeElement, modal.panel);

  let e = press("Tab");
  assert.equal(doc.activeElement, first);
  assert.ok(e.defaultPrevented);

  last.focus();
  e = press("Tab");
  assert.equal(doc.activeElement, first);
  assert.ok(e.defaultPrevented);

  e = press("Tab", true);
  assert.equal(doc.activeElement, last);

  mid.focus();
  e = press("Tab");
  assert.equal(e.defaultPrevented, false, "inside the dialog the browser moves focus");
  assert.equal(press("Enter").defaultPrevented, false);
  releaseFocus(modal);
});

test("focus that left the dialog (an Esc blur) comes back on Tab", () => {
  const first = el("first");
  const modal = dialog([first, el("last")]);
  trapFocus(modal);
  doc.body.focus();
  press("Tab");
  assert.equal(doc.activeElement, first);
  releaseFocus(modal);
});

test("focus already inside the dialog when it opens is kept", () => {
  const field = el("field");
  const modal = dialog([field]);
  field.focus();
  trapFocus(modal);
  assert.equal(doc.activeElement, field);
  releaseFocus(modal);
});

test("a dialog with nothing to focus keeps Tab on its panel", () => {
  const modal = dialog([]);
  trapFocus(modal);
  const e = press("Tab");
  assert.ok(e.defaultPrevented);
  assert.equal(doc.activeElement, modal.panel);
  releaseFocus(modal);
});

test("closing gives focus back to the opener and stops trapping", () => {
  const opener = el("card");
  opener.focus();
  const modal = dialog([el("only")]);
  trapFocus(modal);
  releaseFocus(modal);
  assert.equal(doc.activeElement, opener);
  assert.equal(press("Tab").defaultPrevented, false);
  assert.equal((listeners.keydown || []).length, 0);
});

test("an opener removed meanwhile is not focused; releasing twice is harmless", () => {
  const opener = el("card");
  opener.focus();
  const modal = dialog([el("only")]);
  trapFocus(modal);
  opener.isConnected = false;
  releaseFocus(modal);
  assert.notEqual(doc.activeElement, opener);
  releaseFocus(modal);
  releaseFocus(dialog([]));
});

test("trapping an open dialog again keeps its first opener", () => {
  const opener = el("card");
  opener.focus();
  const modal = dialog([el("only")]);
  trapFocus(modal);
  trapFocus(modal);
  releaseFocus(modal);
  assert.equal(doc.activeElement, opener);
});

test("a dialog opened over another traps only itself, then hands focus back", () => {
  const row = el("row");
  const under = dialog([row, el("close")]);
  trapFocus(under);
  row.focus();
  const top = el("top-field");
  const over = dialog([top]);
  trapFocus(over);
  press("Tab");
  assert.equal(doc.activeElement, top);
  releaseFocus(over);
  assert.equal(doc.activeElement, row);
  row.focus();
  press("Tab", true);
  assert.equal(doc.activeElement, under.items[1]);
  releaseFocus(under);
});

test("a dialog hidden without release stops trapping", () => {
  const modal = dialog([el("only")]);
  trapFocus(modal);
  modal.hidden = true;
  assert.equal(press("Tab").defaultPrevented, false);
  releaseFocus(modal);
});
