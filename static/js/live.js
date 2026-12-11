/* Live updates over /ws: debounced reloads, the live dot and the polling fallback. */

import { loadAgents } from "./agents.js";
import { loadBoard } from "./board.js";
import { $, state } from "./core.js";
import { refreshOpenReview } from "./review.js";
import { refreshAutopilot } from "./settings.js";
import { loadProjects } from "./sidebar.js";
import { scheduleStatsReload } from "./stats.js";
import { reloadOpenTask } from "./task-modal.js";

// ----------------------------------------------------------- Live updates (/ws)

let liveSocket = null;
let liveConnected = false;
let liveRetry = 0;
let liveBoardTimer = null;
let liveBoardFirst = 0;  // when the pending debounced reload was first requested
export const LIVE_DEBOUNCE_MS = 300;
export const LIVE_MAX_WAIT_MS = 1000;
export const LIVE_SAFETY_MS = 60000;

export function liveDotText(on) {
  return on ? "Live updates" : "Offline \u2014 polling every 10 s";
}

export function setLiveDot(on) {
  liveConnected = on;
  const dot = $("#live-dot");
  if (!dot) return;
  const text = liveDotText(on);
  dot.dataset.live = on ? "on" : "off";
  dot.title = text;
  dot.setAttribute("aria-label", text);
}

// Debounced reload of board and sidebar (badges, Needs me chip, tab title).
// A steady stream of messages cannot postpone it past LIVE_MAX_WAIT_MS.
export function debounceWait(now, first, debounceMs, maxWaitMs) {
  return Math.max(0, Math.min(debounceMs, first + maxWaitMs - now));
}

export function scheduleBoardReload() {
  const now = Date.now();
  if (!liveBoardTimer) liveBoardFirst = now;
  clearTimeout(liveBoardTimer);
  const wait = debounceWait(now, liveBoardFirst, LIVE_DEBOUNCE_MS, LIVE_MAX_WAIT_MS);
  liveBoardTimer = setTimeout(() => {
    liveBoardTimer = null;
    loadBoard();
    loadProjects();
  }, wait);
}


let liveAgentsTimer = null;

export function scheduleAgentsReload() {
  clearTimeout(liveAgentsTimer);
  liveAgentsTimer = setTimeout(() => { liveAgentsTimer = null; loadAgents(); }, LIVE_DEBOUNCE_MS);
}

// Reconnect backoff: a step of 1 s, doubling, at most 30 s, with "equal jitter"
// (a random delay in the upper half of the step) so the tabs that lost the same
// server restart do not all reconnect in lockstep.
export const RECONNECT_MAX_MS = 30000;

export function reconnectDelay(retry, rand = Math.random) {
  const step = Math.min(RECONNECT_MAX_MS, 1000 * 2 ** retry);
  return Math.round(step / 2 + rand() * (step / 2));
}

function scheduleReconnect() {
  setLiveDot(false);
  setTimeout(connectLive, reconnectDelay(liveRetry++));
}

export function connectLive() {
  const proto = location.protocol === "https:" ? "wss:" : "ws:";
  let ws;
  try {
    ws = new WebSocket(`${proto}//${location.host}/ws`);
  } catch {
    // The constructor throws on a blocked or malformed URL: retry like a close.
    scheduleReconnect();
    return;
  }
  liveSocket = ws;
  ws.onmessage = (ev) => {
    let msg;
    try { msg = JSON.parse(ev.data); } catch { return; }
    if (msg.type === "hello") {
      liveRetry = 0;
      setLiveDot(true);
      // Catch up on anything missed while disconnected.
      scheduleBoardReload();
      scheduleAgentsReload();
      if (state.modalTask) reloadOpenTask(state.modalTask.id);
      return;
    }
    onLiveMessage(msg);
  };
  ws.onclose = () => {
    if (liveSocket !== ws) return;
    scheduleReconnect();
  };
  ws.onerror = () => { try { ws.close(); } catch {} };
}

// What a live message asks for, in order. `ctx` is { projectId, modalTaskId,
// settingsOpen }; settingsOpen is a function, read only for autopilot messages.
export function liveActions(msg, ctx) {
  switch (msg.type) {
    case "task":
    case "agent":
    case "jobs": {
      const actions = ["agents"];
      if (msg.type !== "jobs") actions.push("stats");
      actions.push("board");  // also refreshes badges for other projects
      if (msg.id && ctx.modalTaskId === msg.id) {
        actions.push("task");
        if (msg.type === "jobs") actions.push("review");
      }
      return actions;
    }
    case "project":
      return [msg.id === ctx.projectId ? "board" : "projects"];
    case "autopilot":
      return ctx.settingsOpen() ? ["agents", "autopilot"] : ["agents"];
    default:
      return [];
  }
}

const LIVE_RUN = {
  agents: () => scheduleAgentsReload(),
  stats: () => scheduleStatsReload(),
  board: () => scheduleBoardReload(),
  task: (msg) => reloadOpenTask(msg.id),
  review: (msg) => refreshOpenReview(msg.id),
  projects: () => loadProjects(),
  autopilot: () => refreshAutopilot(),
};

export function onLiveMessage(msg) {
  const actions = liveActions(msg, {
    projectId: state.projectId,
    modalTaskId: state.modalTask ? state.modalTask.id : null,
    settingsOpen: () => !$("#settings-modal").hidden,
  });
  for (const a of actions) LIVE_RUN[a](msg);
}

// The polling fallback runs while the socket is down, and not in a hidden tab:
// the tab catches up when it is shown again (see initLive).
export function shouldPoll(connected, hidden) {
  return !connected && !hidden;
}

function pollOnce() {
  loadBoard();
  loadProjects();
  loadAgents();
}

// Start the socket, the polling fallback, the safety reload while connected,
// and the wake-up hooks.
export function initLive() {
  loadAgents();
  setInterval(() => { if (shouldPoll(liveConnected, document.hidden)) pollOnce(); }, 10000);
  connectLive();

  // Safety net while connected: time-based state (stale workers, age chips),
  // links added without a history row, same-column reorders, half-open sockets.
  setInterval(() => { if (liveConnected) scheduleBoardReload(); }, LIVE_SAFETY_MS);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState !== "visible") return;
    if (liveConnected) scheduleBoardReload();
    else pollOnce();  // the poll skipped while hidden: catch up now
  });
  window.addEventListener("online", scheduleBoardReload);
}
