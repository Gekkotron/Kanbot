/* The Settings dialog: agent limits, autopilot, snapshot, update, phone access, profile and
 * theme. */

import { catchUpBoard } from "./board.js";
import { usageLine } from "./usage.js";
import { initUpdate, refreshUpdate } from "./update.js";
import { initPhone, refreshPhone } from "./phone.js";
import { workerPatch, workerChoices, workerPlaceholder, workerHint, workerModelAfterSwitch } from "./worker-settings.js";
import { reviewPatch, modelOptions, fixerChoices, modelAfterSwitch } from "./review-settings.js";
import { $, $$, LS, PROFILES, PROFILE_LABELS, state, api, toast, localTime, httpErrorMessage, trapFocus, releaseFocus } from "./core.js";

export const SETTINGS_FIELDS = {
  max_workers_total: "#s-max-total",
  max_workers_per_project: "#s-max-per-project",
  max_reviewers: "#s-max-reviewers",
  max_load: "#s-max-load",
  usage_hold_5h: "#s-usage-hold-5h",
  usage_hold_week: "#s-usage-hold-week",
  auto_agents_max: "#s-auto-agents-max",
};

// The range each field accepts (PATCH /api/settings); max_load 0 turns the hold off.
const FIELD_RANGE = {
  max_load: [0, 1000], usage_hold_5h: [0, 100], usage_hold_week: [0, 100], auto_agents_max: [1, 50],
};

// "" when `v` fits field `k`, else the message to show.
export function limitError(k, v) {
  const [lo, hi] = FIELD_RANGE[k] || [1, 20];
  if (Number.isInteger(v) && v >= lo && v <= hi) return "";
  if (k === "max_load") return "The load limit must be a whole number from 0 to 1000";
  if (k.startsWith("usage_hold")) return "The usage limit must be a whole number from 0 to 100";
  if (k === "auto_agents_max") return "Auto agents: a whole number from 1 to 50";
  return "Limits must be whole numbers from 1 to 20";
}

// The fields auto agents replace: hidden while it is on, their values kept.
export function autoAgentsHidden(on) {
  return on ? ["#s-max-total", "#s-max-per-project", "#s-usage-pace"] : [];
}

const AUTO_REPLACES = autoAgentsHidden(true);

// Show the auto ceiling or the limits it replaces, from the checkbox.
function paintAutoAgents() {
  const on = $("#s-auto-agents").checked;
  const hidden = autoAgentsHidden(on);
  for (const sel of AUTO_REPLACES) $(sel).closest(".field").hidden = hidden.includes(sel);
  $("#s-auto-agents-max").closest(".field").hidden = !on;
}
let loadedSettings = null;
let loadedReview = null;
let clearKeys = { groq: false, nvidia: false };

const opt = (v, t) => `<option value="${v}">${t}</option>`;

function paintModels(kind) {
  const id = $(kind === "fixer" ? "#s-fixer" : "#s-reviewer").value;
  const p = ((loadedReview && loadedReview.providers) || []).find(x => x.id === id);
  $(kind === "fixer" ? "#s-fixer-models" : "#s-reviewer-models").innerHTML =
    modelOptions(loadedReview && loadedReview.providers, id).map(m => opt(m, m)).join("");
  $(kind === "fixer" ? "#s-fixer-model" : "#s-reviewer-model").placeholder =
    (p && p.default_model) || "CLI default";
}

// A person picked another reviewer or fixer: drop a model the new provider does not suggest.
function switchProvider(kind) {
  const id = $(kind === "fixer" ? "#s-fixer" : "#s-reviewer").value;
  const input = $(kind === "fixer" ? "#s-fixer-model" : "#s-reviewer-model");
  input.value = modelAfterSwitch(loadedReview && loadedReview.providers, id, input.value);
  paintModels(kind);
}

function paintWorker() {
  const provs = loadedReview.providers;
  const id = $("#s-worker").value;
  $("#s-worker-models").innerHTML = modelOptions(provs, id).map(m => opt(m, m)).join("");
  $("#s-worker-model").placeholder = workerPlaceholder(id);
  $("#s-worker-hint").textContent = workerHint(provs, id);
}

// A person picked another worker CLI: the model field is emptied.
function switchWorker() {
  const input = $("#s-worker-model");
  input.value = workerModelAfterSwitch(input.value);
  paintWorker();
}

function paintKey(name) {
  const input = $(`#s-${name}-key`);
  input.value = "";
  const saved = !!(loadedReview && loadedReview.keys[name]) && !clearKeys[name];
  input.placeholder = saved ? "saved" : "";
  $(`#btn-${name}-clear`).disabled = !saved;
}

function paintReview() {
  const r = loadedReview;
  const provs = r.providers;
  $("#s-reviewer").innerHTML = provs.map(p => opt(p.id, p.name)).join("");
  $("#s-fixer").innerHTML = fixerChoices(provs).map(p => opt(p.id, p.name)).join("");
  $("#s-worker").innerHTML = workerChoices(provs).map(p => opt(p.id, p.name)).join("");
  $("#s-worker").value = r.worker || "claude";
  $("#s-worker-model").value = r.worker_model || "";
  paintWorker();
  $("#s-reviewer").value = r.reviewer;
  $("#s-fixer").value = r.fixer;
  $("#s-reviewer-model").value = r.reviewer_model || "";
  $("#s-fixer-model").value = r.fixer_model || "";
  $("#s-fallback").value = r.fallback;
  $("#s-followup").value = r.followup_status || "backlog";
  clearKeys = { groq: false, nvidia: false };
  paintModels("reviewer");
  paintModels("fixer");
  paintKey("groq");
  paintKey("nvidia");
}

function reviewForm() {
  return {
    reviewer: $("#s-reviewer").value,
    reviewer_model: $("#s-reviewer-model").value,
    fixer: $("#s-fixer").value,
    fixer_model: $("#s-fixer-model").value,
    fallback: $("#s-fallback").value,
    followup_status: $("#s-followup").value,
    groq_api_key: $("#s-groq-key").value,
    nvidia_api_key: $("#s-nvidia-key").value,
    clear_groq: clearKeys.groq,
    clear_nvidia: clearKeys.nvidia,
  };
}

function clearKey(name) {
  clearKeys[name] = true;
  paintKey(name);
}

export async function fetchSettings() {
  loadedSettings = await api("GET", "/api/settings");
  return loadedSettings;
}

export async function openSettings() {
  try {
    await fetchSettings();
    loadedReview = await api("GET", "/api/settings/review");
  } catch (e) {
    toast(`Failed to load settings: ${httpErrorMessage(e)}`, "err");
    return;
  }
  paintReview();
  for (const [k, sel] of Object.entries(SETTINGS_FIELDS)) $(sel).value = loadedSettings[k];
  $("#s-autopilot-enabled").checked = !!loadedSettings.autopilot_enabled;
  $("#s-usage-pace").checked = !!loadedSettings.usage_pace;
  $("#s-auto-agents").checked = !!loadedSettings.auto_agents;
  paintAutoAgents();
  const sel = $("#s-profile");
  sel.innerHTML = PROFILES.map(p => `<option value="${p}">${PROFILE_LABELS[p]}</option>`).join("");
  sel.value = currentProfile();
  $("#settings-modal").hidden = false;
  trapFocus($("#settings-modal"));
  $(loadedSettings.auto_agents ? "#s-auto-agents-max" : "#s-max-total").focus();
  refreshAutopilot();
  refreshUsageLine();
  refreshUpdate();
  refreshPhone();
  stopAutopilotPoll();
  autopilotTimer = setInterval(refreshAutopilot, 5000);
}

// The usage line under the usage limits; empty when the read fails.
async function refreshUsageLine() {
  const el = $("#s-usage-line");
  el.textContent = "";
  try {
    el.textContent = usageLine(await api("GET", "/api/usage"));
  } catch { /* nothing to show */ }
}

export function closeSettings() {
  stopAutopilotPoll();
  $("#settings-modal").hidden = true;
  releaseFocus($("#settings-modal"));
  catchUpBoard();
}

// ---- Autopilot (inside Settings) ----
let autopilotTimer = null;
let autopilotStatus = null;

function stopAutopilotPoll() {
  if (autopilotTimer) { clearInterval(autopilotTimer); autopilotTimer = null; }
}

// One status line: when the part last ran and what it said.
export function autopilotLine(part) {
  if (!part || !part.last_at) return "never";
  return `${localTime(part.last_at)} \u2014 ${part.last_result ?? ""}`;
}

// The last errors of the sync and dispatch passes, joined; "" when there are none.
export function autopilotErrors(st) {
  return [st && st.sync, st && st.dispatch]
    .map((p) => p && p.last_error)
    .filter(Boolean)
    .join(" \u00b7 ");
}

// The toast for a Run now answer: `result` on success, the server's message on
// failure. A 501 means the runner is not built into this server yet.
export function runNowMessage(answer, err) {
  if (!err) return { text: `Run: ${answer.result}`, kind: "info" };
  if (String(err.message).startsWith("HTTP 501")) {
    return { text: "Run now is not available yet", kind: "err" };
  }
  return { text: httpErrorMessage(err), kind: "err" };
}

export function renderAutopilot() {
  const st = autopilotStatus;
  if (!st) return;
  $("#s-autopilot-sync-text").textContent = autopilotLine(st.sync);
  $("#s-autopilot-dispatch-text").textContent = autopilotLine(st.dispatch);
  const errs = autopilotErrors(st);
  const el = $("#s-autopilot-error");
  el.textContent = errs;
  el.hidden = !errs;
  const running = !!((st.sync && st.sync.running) || (st.dispatch && st.dispatch.running));
  $("#btn-autopilot-run").disabled = !st.enabled || !!st.paused || running;
}

export async function refreshAutopilot() {
  try {
    autopilotStatus = await api("GET", "/api/autopilot/status");
  } catch { return; }
  if ($("#settings-modal").hidden) return;
  renderAutopilot();
}

export async function toggleAutopilot() {
  const box = $("#s-autopilot-enabled");
  const want = box.checked;
  try {
    const s = await api("PATCH", "/api/settings", { autopilot_enabled: want });
    if (loadedSettings) loadedSettings.autopilot_enabled = s.autopilot_enabled;
    box.checked = !!s.autopilot_enabled;
  } catch (e) {
    box.checked = !want;
    toast(httpErrorMessage(e), "err");
    return;
  }
  refreshAutopilot();
}

export async function runAutopilotNow() {
  const btn = $("#btn-autopilot-run");
  btn.disabled = true;
  let msg;
  try {
    // A full sync and dispatch pass (gh, git, sessions) runs before the answer: no time limit.
    msg = runNowMessage(await api("POST", "/api/autopilot/run", undefined, { timeoutMs: 0 }));
  } catch (e) {
    msg = runNowMessage(null, e);
  }
  toast(msg.text, msg.kind);
  refreshAutopilot();
}

export async function saveSettings() {
  const body = {};
  for (const [k, sel] of Object.entries(SETTINGS_FIELDS)) {
    const raw = $(sel).value.trim();
    const v = raw === "" ? NaN : Number(raw);
    const err = limitError(k, v);
    if (err) { toast(err, "err"); return; }
    if (!loadedSettings || v !== loadedSettings[k]) body[k] = v;
  }
  // The API takes strict booleans for its switches.
  const pace = $("#s-usage-pace").checked;
  if (!loadedSettings || pace !== !!loadedSettings.usage_pace) body.usage_pace = pace;
  const auto = $("#s-auto-agents").checked;
  if (!loadedSettings || auto !== !!loadedSettings.auto_agents) body.auto_agents = auto;
  const review = loadedReview ? {
    ...workerPatch({ worker: $("#s-worker").value, worker_model: $("#s-worker-model").value },
      { worker: loadedReview.worker || "claude", worker_model: loadedReview.worker_model }),
    ...reviewPatch(reviewForm(), loadedReview),
  } : {};
  if (Object.keys(body).length === 0 && Object.keys(review).length === 0) { closeSettings(); return; }
  try {
    if (Object.keys(body).length) loadedSettings = await api("PATCH", "/api/settings", body);
    if (Object.keys(review).length) loadedReview = await api("PATCH", "/api/settings/review", review);
  } catch (e) {
    toast(httpErrorMessage(e), "err");
    return;
  }
  toast("Settings saved");
  closeSettings();
}

// ----------------------------------------------------------- Snapshot

export async function snapshot() {
  try {
    const r = await api("POST", `/api/snapshot`);
    toast(`Snapshot → ${r.path.split("/").pop()}`);
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
  }
}

// ----------------------------------------------------------- Theme

export function toggleTheme() {
  state.theme = state.theme === "light" ? "dark" : "light";
  localStorage.setItem(LS.THEME, state.theme);
  document.documentElement.setAttribute("data-theme", state.theme);
}

// ----------------------------------------------------------- Profile

export function currentProfile() {
  return document.documentElement.getAttribute("data-profile") || "standard";
}
export function setProfile(name) {
  if (!PROFILES.includes(name)) return;
  document.documentElement.setAttribute("data-profile", name);
  localStorage.setItem(LS.PROFILE, name);
  const sel = $("#s-profile");
  if (sel) sel.value = name;
}
export function toggleProfile() {
  const next = PROFILES[(PROFILES.indexOf(currentProfile()) + 1) % PROFILES.length];
  setProfile(next);
  toast(`Theme style: ${PROFILE_LABELS[next]}`);
}

export function initSettings() {
  $("#btn-settings").addEventListener("click", openSettings);
  $$("[data-close-settings]").forEach((el) => el.addEventListener("click", closeSettings));
  $("#btn-save-settings").addEventListener("click", saveSettings);
  $("#s-worker").addEventListener("change", switchWorker);
  $("#s-reviewer").addEventListener("change", () => switchProvider("reviewer"));
  $("#s-fixer").addEventListener("change", () => switchProvider("fixer"));
  $("#btn-groq-clear").addEventListener("click", () => clearKey("groq"));
  $("#btn-nvidia-clear").addEventListener("click", () => clearKey("nvidia"));
  $("#s-autopilot-enabled").addEventListener("change", toggleAutopilot);
  $("#s-auto-agents").addEventListener("change", paintAutoAgents);
  $("#btn-autopilot-run").addEventListener("click", runAutopilotNow);
  $("#btn-settings-snapshot").addEventListener("click", snapshot);
  initUpdate();
  initPhone();
  $("#s-profile").addEventListener("change", (e) => setProfile(e.target.value));
  $("#btn-theme").addEventListener("click", toggleTheme);
}
