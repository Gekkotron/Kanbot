import { test } from "node:test";
import assert from "node:assert/strict";

// mic.js reads the browser at import: a fake engine, document and window come first.
const engines = [];
class FakeEngine {
  constructor() { engines.push(this); }
  start() {}
  stop() {}       // never sends `end`, like an engine that is slow to wind down
  abort() {}
  say(...results) {
    this.onresult({ results: results.map(([text, isFinal]) => Object.assign([{ transcript: text }], { isFinal })) });
  }
}

// Like a real field, setting the value moves the caret to the end.
function field(initial = "") {
  let text = initial;
  return {
    get value() { return text; },
    set value(v) { text = v; this.selectionEnd = v.length; },
    readOnly: false, selectionEnd: initial.length, offsetParent: {},
    dispatchEvent() {}, focus() {}, setSelectionRange() {},
  };
}

function button(micFor, micRest) {
  const btn = {
    dataset: { micFor }, hidden: true,
    classList: { add() {}, remove() {} },
    getAttribute: () => "Dictate", setAttribute() {},
    addEventListener(_type, fn) { btn.click = fn; },
  };
  if (micRest) btn.dataset.micRest = micRest;
  return btn;
}

const fields = { title: field(), description: field() };
const titleMic = button("title", "description");
const descriptionMic = button("description");
const keyHandlers = new Set();

globalThis.SpeechRecognition = FakeEngine;
globalThis.isSecureContext = true;
globalThis.localStorage = { getItem: () => "en-US", setItem() {} };
globalThis.document = {
  documentElement: { getAttribute: () => null },
  getElementById: (id) => fields[id] ?? null,
  querySelector: () => null,
  querySelectorAll: (sel) => (sel === "[data-mic-for]" ? [titleMic, descriptionMic] : []),
};
globalThis.window = {
  addEventListener: (_type, fn) => keyHandlers.add(fn),
  removeEventListener: (_type, fn) => keyHandlers.delete(fn),
};

const { initDictation, cancelDictation } = await import("./mic.js");
initDictation();

function reset(title = "", description = "") {
  cancelDictation();
  Object.assign(fields.title, { value: title, readOnly: false });
  Object.assign(fields.description, { value: description, readOnly: false });
  engines.length = 0;
}

const pressEsc = () => [...keyHandlers].forEach((fn) => fn({ key: "Escape", preventDefault() {}, stopPropagation() {} }));

test("clicking another mic keeps what the first one dictated", () => {
  reset();
  titleMic.click();
  engines[0].say(["Fix the login timeout.", true], [" It fails on Safari.", true]);
  descriptionMic.click();
  assert.equal(fields.title.value, "Fix the login timeout");
  assert.equal(fields.description.value, "It fails on Safari.");
  assert.equal(engines.length, 2, "the second mic is listening");
  assert.equal(fields.title.readOnly, false);
  assert.equal(fields.description.readOnly, true);

  engines[1].say(["Seen twice today.", true]);
  descriptionMic.click();
  assert.equal(fields.title.value, "Fix the login timeout");
  assert.match(fields.description.value, /^It fails on Safari\.\s+Seen twice today\.$/);
});

test("switching mics keeps the interim text that was on screen", () => {
  reset();
  titleMic.click();
  engines[0].say(["Fix the login", false]);
  descriptionMic.click();
  assert.equal(fields.title.value, "Fix the login");
});

test("clicking another mic after a stop, before the engine ends, keeps the text", () => {
  reset();
  titleMic.click();
  engines[0].say(["Fix the login timeout.", true]);
  titleMic.click();          // stop: the engine has not sent `end` yet
  descriptionMic.click();
  assert.equal(fields.title.value, "Fix the login timeout");
  assert.equal(engines.length, 2);
});

test("Esc and a closing dialog still put the fields back", () => {
  reset("Old title", "Old description");
  titleMic.click();
  engines[0].say(["New words.", true], [" And more.", true]);
  pressEsc();
  assert.equal(fields.title.value, "Old title");
  assert.equal(fields.description.value, "Old description");

  descriptionMic.click();
  engines[1].say(["New words.", true]);
  cancelDictation();
  assert.equal(fields.description.value, "Old description");
  assert.equal(fields.description.readOnly, false);
});
