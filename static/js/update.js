/* Settings › Update: Kanbot updating itself (GET/POST /api/system/update). One click
 * arms the button, a second click starts the update; the page then polls the status
 * and reloads once the restarted server answers. The header and the section also say
 * how many merged changes the running board does not have, and the section holds the
 * "Update automatically when idle" setting. */

import { $, api, toast, httpErrorMessage } from "./core.js";

export const UPDATE_ARM_MS = 5000;
const POLL_MS = 3000;
// A checkout build can take a while; past this the page stops watching.
const GIVE_UP_MS = 20 * 60 * 1000;
const LABEL = "Update Kanbot";
// How often the header asks again how far main is ahead (the server fetches at most
// every 10 min).
const BEHIND_POLL_MS = 5 * 60 * 1000;

// "N merged changes not running"; "" when none, or when it is unknown.
export function behindLine(st) {
  const n = st && st.behind;
  if (!Number.isInteger(n) || n <= 0) return "";
  return `${n} merged change${n === 1 ? "" : "s"} not running`;
}

// Why "Update automatically when idle" will not start the update; "" when nothing holds it.
export function holdLine(st) {
  if (!st || !st.held) return "";
  return `Automatic updates are held: ${st.held_reason}. Click Update to try again.`;
}

// The header button: the line and what a click does; "" hides it.
export function behindButton(st) {
  const line = behindLine(st);
  return line ? `${line} \u2014 Update` : "";
}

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

function paintBehind(st) {
  const text = behindButton(st);
  const btn = $("#btn-behind");
  btn.textContent = text;
  btn.hidden = !text;
  const line = $("#s-update-behind");
  line.textContent = behindLine(st);
  line.hidden = !line.textContent;
}

function paintHold(st) {
  const line = $("#s-update-held");
  line.textContent = holdLine(st);
  line.hidden = !line.textContent;
}

// The header button, on load and every few minutes.
async function refreshBehind() {
  try {
    paintBehind(await api("GET", "/api/system/update"));
  } catch { /* keep what is shown */ }
}

// Fill the section when Settings opens.
export async function refreshUpdate() {
  try {
    status = await api("GET", "/api/system/update");
  } catch {
    return;
  }
  $("#s-update-source").textContent = updateSourceLine(status);
  $("#s-auto-update").checked = !!status.auto_update;
  paintBehind(status);
  paintHold(status);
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
  paintHold(null);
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
    if (st) paintHold(st);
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

async function toggleAuto() {
  const box = $("#s-auto-update");
  const want = box.checked;
  try {
    const s = await api("PATCH", "/api/settings", { auto_update: want });
    box.checked = !!s.auto_update;
    refreshUpdate();
  } catch (e) {
    box.checked = !want;
    toast(httpErrorMessage(e), "err");
  }
}

export function initUpdate() {
  button().addEventListener("click", onClick);
  $("#s-auto-update").addEventListener("change", toggleAuto);
  // The header button opens Settings, whose Update section says the rest.
  $("#btn-behind").addEventListener("click", () => $("#btn-settings").click());
  refreshBehind();
  setInterval(refreshBehind, BEHIND_POLL_MS);
}
