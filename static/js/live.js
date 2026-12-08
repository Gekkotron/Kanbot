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

export function setLiveDot(on) {
  liveConnected = on;
  const dot = $("#live-dot");
  if (!dot) return;
  const text = on ? "Live updates" : "Offline \u2014 polling every 10 s";
  dot.dataset.live = on ? "on" : "off";
  dot.title = text;
  dot.setAttribute("aria-label", text);
}

// Debounced reload of board and sidebar (badges, Needs me chip, tab title).
// A steady stream of messages cannot postpone it past LIVE_MAX_WAIT_MS.
export function scheduleBoardReload() {
  const now = Date.now();
  if (!liveBoardTimer) liveBoardFirst = now;
  clearTimeout(liveBoardTimer);
  const wait = Math.max(0, Math.min(LIVE_DEBOUNCE_MS, liveBoardFirst + LIVE_MAX_WAIT_MS - now));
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

export function connectLive() {
  const proto = location.protocol === "https:" ? "wss:" : "ws:";
  let ws;
  try {
    ws = new WebSocket(`${proto}//${location.host}/ws`);
  } catch {
    setLiveDot(false);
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
    setLiveDot(false);
    const delay = Math.min(30000, 1000 * 2 ** liveRetry++);
    setTimeout(connectLive, delay);
  };
  ws.onerror = () => { try { ws.close(); } catch {} };
}

export function onLiveMessage(msg) {
  switch (msg.type) {
    case "task":
    case "agent":
    case "jobs":
      scheduleAgentsReload();
      if (msg.type !== "jobs") scheduleStatsReload();
      scheduleBoardReload();  // also refreshes badges for other projects
      if (msg.id && state.modalTask && state.modalTask.id === msg.id) {
        reloadOpenTask(msg.id);
        if (msg.type === "jobs") refreshOpenReview(msg.id);
      }
      break;
    case "project":
      if (msg.id === state.projectId) scheduleBoardReload();
      else loadProjects();
      break;
    case "autopilot":
      scheduleAgentsReload();
      if (!$("#settings-modal").hidden) refreshAutopilot();
      break;
  }
}

// Start the socket, the polling fallback (only while the socket is down), the
// safety reload while connected, and the wake-up hooks.
export function initLive() {
  loadAgents();
  setInterval(() => { if (!liveConnected) { loadBoard(); loadProjects(); loadAgents(); } }, 10000);
  connectLive();

  // Safety net while connected: time-based state (stale workers, age chips),
  // links added without a history row, same-column reorders, half-open sockets.
  setInterval(() => { if (liveConnected) scheduleBoardReload(); }, LIVE_SAFETY_MS);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") scheduleBoardReload();
  });
  window.addEventListener("online", scheduleBoardReload);
}
