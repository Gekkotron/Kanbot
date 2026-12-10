/* Settings › Update: Kanbot updating itself (GET/POST /api/system/update). One click
 * arms the button, a second click starts the update; the page then polls the status
 * and reloads once the restarted server answers. */

import { $, api, toast, httpErrorMessage } from "./core.js";

export const UPDATE_ARM_MS = 5000;
const POLL_MS = 3000;
// A checkout build can take a while; past this the page stops watching.
const GIVE_UP_MS = 20 * 60 * 1000;
const LABEL = "Update Kanbot";

// The hint under the button: the running version and what an update does.
export function updateSourceLine(st) {
  if (!st) return "";
  const what = st.method === "checkout"
    ? `builds main from the checkout at ${st.source}`
    : "installs the latest release from GitHub";
  return `Running v${st.version}. Update ${what}.`;
}

export function lastLogLine(lines) {
  const kept = (lines || []).filter((l) => l.trim() !== "");
  return kept.length ? kept[kept.length - 1] : "";
}

// What a status answer (null: no answer) means for an update started while the server
// that started it had `startedAt`.
export function updateOutcome(startedAt, st) {
  if (!st) return { phase: "waiting", detail: "restarting…" };
  if (st.started_at !== startedAt) {
    return { phase: "restarted", text: `Kanbot updated (v${st.version}). Reloading…` };
  }
  if (st.state === "failed") {
    const why = st.exit_code == null
      ? "it was stopped"
      : lastLogLine(st.log_tail) || `exit ${st.exit_code}`;
    return { phase: "failed", text: `Update failed: ${why}` };
  }
  if (st.state === "done") {
    return {
      phase: "installed",
      text: "Update installed. Restart kanbot to use it (no background service to restart).",
    };
  }
  return { phase: "waiting", detail: lastLogLine(st.log_tail) };
}

let status = null;
let armTimer = null;
let pollTimer = null;

function button() { return $("#btn-update"); }

function disarm() {
  if (armTimer) { clearTimeout(armTimer); armTimer = null; }
  const btn = button();
  btn.textContent = LABEL;
  btn.classList.remove("btn--primary");
}

function showProgress(text) {
  const el = $("#s-update-progress");
  el.textContent = text;
  el.hidden = !text;
}

// Fill the section when Settings opens.
export async function refreshUpdate() {
  try {
    status = await api("GET", "/api/system/update");
  } catch {
    return;
  }
  $("#s-update-source").textContent = updateSourceLine(status);
  if (pollTimer) return;
  button().disabled = status.state === "running";
  showProgress(status.state === "running" ? "An update is running…" : "");
}

async function start() {
  const btn = button();
  disarm();
  btn.disabled = true;
  const startedAt = status && status.started_at;
  try {
    await api("POST", "/api/system/update");
  } catch (e) {
    btn.disabled = false;
    toast(httpErrorMessage(e), "err");
    return;
  }
  btn.textContent = "Updating…";
  showProgress("Updating… the board reloads when the new version answers.");
  watch(startedAt);
}

function watch(startedAt) {
  const since = Date.now();
  const stop = () => { clearInterval(pollTimer); pollTimer = null; };
  pollTimer = setInterval(async () => {
    let st = null;
    try { st = await api("GET", "/api/system/update"); } catch { st = null; }
    const out = updateOutcome(startedAt, st);
    if (out.phase === "waiting") {
      if (Date.now() - since > GIVE_UP_MS) {
        stop();
        disarm();
        button().disabled = false;
        showProgress("The update is taking long; see the update log in the data dir (logs/kanbot-update.log).");
        return;
      }
      if (out.detail) showProgress(`Updating… ${out.detail}`);
      return;
    }
    stop();
    status = st;
    disarm();
    button().disabled = false;
    showProgress(out.phase === "failed" ? `${out.text} (log: ${st.log})` : "");
    toast(out.text, out.phase === "failed" ? "err" : "info");
    if (out.phase === "restarted") setTimeout(() => location.reload(), 1200);
  }, POLL_MS);
}

function onClick() {
  const btn = button();
  if (armTimer) { start(); return; }
  btn.textContent = "Click again to update";
  btn.classList.add("btn--primary");
  armTimer = setTimeout(disarm, UPDATE_ARM_MS);
}

export function initUpdate() {
  button().addEventListener("click", onClick);
}
