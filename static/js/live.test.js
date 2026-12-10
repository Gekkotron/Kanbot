import { test } from "node:test";
import assert from "node:assert/strict";
import {
  liveActions, debounceWait, reconnectDelay, liveDotText,
  LIVE_DEBOUNCE_MS, LIVE_MAX_WAIT_MS,
} from "./live.js";

const ctx = (over = {}) => ({ projectId: "kanbot", modalTaskId: null, settingsOpen: () => false, ...over });

test("a task change reloads agents, stats and the board", () => {
  assert.deepEqual(liveActions({ type: "task", id: "T-1" }, ctx()), ["agents", "stats", "board"]);
  assert.deepEqual(liveActions({ type: "agent", id: "T-1" }, ctx()), ["agents", "stats", "board"]);
});

test("a change to the open card also reloads the dialog", () => {
  assert.deepEqual(liveActions({ type: "task", id: "T-1" }, ctx({ modalTaskId: "T-1" })),
    ["agents", "stats", "board", "task"]);
  assert.deepEqual(liveActions({ type: "task", id: "T-2" }, ctx({ modalTaskId: "T-1" })),
    ["agents", "stats", "board"]);
});

test("a message without an id never reloads the dialog", () => {
  assert.deepEqual(liveActions({ type: "task" }, ctx({ modalTaskId: "T-1" })), ["agents", "stats", "board"]);
});

test("a jobs change skips stats and refreshes the open card's review", () => {
  assert.deepEqual(liveActions({ type: "jobs" }, ctx()), ["agents", "board"]);
  assert.deepEqual(liveActions({ type: "jobs", id: "T-1" }, ctx({ modalTaskId: "T-1" })),
    ["agents", "board", "task", "review"]);
});

test("a change to the shown project reloads the board, another one the sidebar", () => {
  assert.deepEqual(liveActions({ type: "project", id: "kanbot" }, ctx()), ["board"]);
  assert.deepEqual(liveActions({ type: "project", id: "other" }, ctx()), ["projects"]);
});

test("an autopilot change refreshes the settings dialog only while it is open", () => {
  assert.deepEqual(liveActions({ type: "autopilot" }, ctx()), ["agents"]);
  assert.deepEqual(liveActions({ type: "autopilot" }, ctx({ settingsOpen: () => true })), ["agents", "autopilot"]);
});

test("the settings dialog is only looked at for autopilot messages", () => {
  const settingsOpen = () => { throw new Error("read"); };
  assert.doesNotThrow(() => liveActions({ type: "task", id: "T-1" }, ctx({ settingsOpen })));
});

test("unknown messages do nothing", () => {
  assert.deepEqual(liveActions({ type: "hello" }, ctx()), []);
  assert.deepEqual(liveActions({ type: "nope" }, ctx()), []);
  assert.deepEqual(liveActions({}, ctx()), []);
});

test("a reload waits the debounce delay when first asked", () => {
  assert.equal(debounceWait(1000, 1000, LIVE_DEBOUNCE_MS, LIVE_MAX_WAIT_MS), LIVE_DEBOUNCE_MS);
});

test("a stream of messages cannot postpone the reload past the max wait", () => {
  assert.equal(debounceWait(1800, 1000, 300, 1000), 200);
  assert.equal(debounceWait(2500, 1000, 300, 1000), 0);
});

test("reconnecting backs off by doubling up to 30 s", () => {
  assert.equal(reconnectDelay(0), 1000);
  assert.equal(reconnectDelay(1), 2000);
  assert.equal(reconnectDelay(4), 16000);
  assert.equal(reconnectDelay(5), 30000);
  assert.equal(reconnectDelay(12), 30000);
});

test("the live dot says whether updates are live or polled", () => {
  assert.equal(liveDotText(true), "Live updates");
  assert.equal(liveDotText(false), "Offline — polling every 10 s");
});
