import { test } from "node:test";
import assert from "node:assert/strict";
import {
  liveActions, debounceWait, reconnectDelay, liveDotText, shouldPoll, connectLive,
  LIVE_DEBOUNCE_MS, LIVE_MAX_WAIT_MS, RECONNECT_MAX_MS,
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
  const top = () => 0.999999;
  assert.equal(RECONNECT_MAX_MS, 30000);
  assert.equal(reconnectDelay(0, top), 1000);
  assert.equal(reconnectDelay(1, top), 2000);
  assert.equal(reconnectDelay(4, top), 16000);
  assert.equal(reconnectDelay(5, top), 30000);
  assert.equal(reconnectDelay(12, top), 30000);
});

test("the reconnect delay is jittered over the upper half of each step", () => {
  const low = () => 0;
  assert.equal(reconnectDelay(0, low), 500);
  assert.equal(reconnectDelay(4, low), 8000);
  assert.equal(reconnectDelay(12, low), 15000);
  assert.equal(reconnectDelay(4, () => 0.5), 12000);
});

test("the reconnect delay stays bounded with the real random source", () => {
  for (let retry = 0; retry < 40; retry++) {
    const cap = Math.min(RECONNECT_MAX_MS, 1000 * 2 ** retry);
    for (let i = 0; i < 50; i++) {
      const d = reconnectDelay(retry);
      assert.ok(d >= cap / 2 && d <= cap, `retry ${retry}: ${d} outside [${cap / 2}, ${cap}]`);
    }
  }
  // Tabs reconnecting after the same restart do not all pick the same delay.
  const seen = new Set(Array.from({ length: 50 }, () => reconnectDelay(5)));
  assert.ok(seen.size > 1);
});

test("a WebSocket that cannot be created is retried", (t) => {
  const saved = {
    WebSocket: globalThis.WebSocket, location: globalThis.location, document: globalThis.document,
  };
  t.after(() => {
    for (const [k, v] of Object.entries(saved)) {
      if (v === undefined) delete globalThis[k]; else globalThis[k] = v;
    }
  });
  let created = 0;
  globalThis.WebSocket = class { constructor() { created++; throw new Error("blocked"); } };
  Object.defineProperty(globalThis, "location", {
    value: { protocol: "http:", host: "127.0.0.1:7777" }, configurable: true, writable: true,
  });
  globalThis.document = { querySelector: () => null };
  t.mock.method(Math, "random", () => 0.999999);
  t.mock.timers.enable({ apis: ["setTimeout"] });

  connectLive();
  assert.equal(created, 1);
  t.mock.timers.tick(999);
  assert.equal(created, 1);
  t.mock.timers.tick(1);
  assert.equal(created, 2, "the first retry comes after the first backoff step");
  t.mock.timers.tick(2000);
  assert.equal(created, 3, "and keeps backing off");
});

test("the offline poll runs only while disconnected and visible", () => {
  assert.equal(shouldPoll(false, false), true);
  assert.equal(shouldPoll(false, true), false);
  assert.equal(shouldPoll(true, false), false);
  assert.equal(shouldPoll(true, true), false);
});

test("the live dot says whether updates are live or polled", () => {
  assert.equal(liveDotText(true), "Live updates");
  assert.equal(liveDotText(false), "Offline — polling every 10 s");
});
