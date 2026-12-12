/* The Agents panel and the header status: Claude sign-in and the automation pause. */

import { catchUpBoard } from "./board.js";
import { $, $$, state, api, toast, refreshErrors, escapeHTML, elapsedLong, AGENT_ICON, CI_ICON, emit, trapFocus, releaseFocus } from "./core.js";
import { updateRunningBadges } from "./sidebar.js";
import { holdTitle, holdNotice } from "./hold.js";
import { workerCliLabel } from "./worker-settings.js";
import { usageLine, usageNotice, usageMeters, pacingLine } from "./usage.js";

// ----------------------------------------------------------- Agents panel

let agentsClock = null;

export async function loadAgents() {
  try {
    state.agents = await api("GET", "/api/agents");
  } catch (e) {
    refreshErrors.fail("Agents", e);
    return;
  }
  refreshErrors.ok("Agents");
  renderAgentsButton(state.agents);
  updateRunningBadges();
  if (!$("#agents-modal").hidden) renderAgentsPanel(state.agents);
}

export function renderAgentsButton(data) {
  const btn = $("#btn-agents");
  if (!btn || !data) return;
  const c = data.counts || {};
  const n = (c.workers || 0) + (c.jobs_running || 0);
  const needs = c.needs_me || 0;
  const st = needs > 0 ? "needs" : n > 0 ? "running" : "idle";
  btn.dataset.state = st;
  const held = holdTitle(data.hold) ||
    (data.usage?.hold ? `New workers and reviews wait: ${data.usage.hold}` : "");
  btn.dataset.held = held ? "1" : "";
  btn.querySelector(".agents-btn__label").textContent =
    (st === "needs" ? `${needs} needs you` : st === "running" ? `${n} running` : "idle") +
    (held ? " \u00b7 held" : "");
  btn.title = held || "Running agents";
  btn.setAttribute("aria-label", `Running agents: ${n}` + (needs ? `, ${needs} need you` : "") +
    (held ? `. ${held}` : ""));
}

export function agentsRowAttrs(projectId, taskId) {
  return taskId && projectId ? ` class="agents__row is-link" role="button" tabindex="0" data-project="${escapeHTML(projectId)}" data-task="${escapeHTML(taskId)}"` : ` class="agents__row"`;
}

export function renderAgentsPanel(data) {
  const body = $("#agents-body");
  if (!data) {
    body.innerHTML = `<div class="agents__empty">Couldn't load agents. Retrying\u2026</div>`;
    return;
  }
  const focused = document.activeElement && body.contains(document.activeElement) ? document.activeElement.dataset.task : null;
  const parts = [];
  const meters = usageMeters(data.usage);
  if (meters) {
    const pace = pacingLine(data.usage);
    parts.push(`<section class="agents__sec agents__usage"><h3>Claude usage</h3>${meters}` +
      (pace ? `<div class="usage-pacing">${escapeHTML(pace).replace(/5-hour burn \S+$/, (b) => `<span class="usage-pacing__burn">${b}</span>`)}</div>` : "") + `</section>`);
  } else {
    const line = usageLine(data.usage);
    if (line) parts.push(`<div class="agents__usage">${escapeHTML(line)}</div>`);
  }
  const notice = holdNotice(data.hold);
  if (notice) parts.push(`<div class="agents__hold" role="status">\u23f8 ${escapeHTML(notice)}</div>`);
  const unotice = usageNotice(data.usage);
  if (unotice) parts.push(`<div class="agents__hold" role="status">\u23f8 ${escapeHTML(unotice)}</div>`);

  const ws = data.workers || [];
  parts.push(`<section class="agents__sec"><h3>Workers</h3>` + (ws.length ? ws.map((w) => {
    const a = w.agent || {};
    const icon = a.state && AGENT_ICON[a.state] ? `<span class="chip chip--agent chip--agent-${escapeHTML(a.state)}${w.stale ? " is-stale" : ""}" title="${escapeHTML(a.state)}">${AGENT_ICON[a.state]}</span>` : "";
    const pr = a.pr_number != null && CI_ICON[a.ci] ? `<span class="chip chip--pr chip--pr-${escapeHTML(a.ci)}" title="PR #${escapeHTML(String(a.pr_number))} \u00b7 CI ${escapeHTML(a.ci)}">#${escapeHTML(String(a.pr_number))} ${CI_ICON[a.ci]}</span>` : "";
    const q = a.state === "question" && a.detail ? `<div class="agents__question">${escapeHTML(a.detail.split("\n")[0])}</div>` : "";
    const cli = workerCliLabel(w);
    const cliChip = cli ? `<span class="agents__muted">${escapeHTML(cli)}</span> ` : "";
    const el = w.started ? `<span class="agents__muted" data-started="${escapeHTML(w.started)}">${escapeHTML(elapsedLong(w.started))}</span>` : "";
    return `<div${agentsRowAttrs(w.project_id, w.task_id)}><div class="agents__line">
      <span class="agents__muted">${escapeHTML(w.project_name || "")}</span> \u00b7 <strong>${escapeHTML(w.task_id)}</strong> \u00b7 ${escapeHTML(w.title || "")}
      ${icon} ${cliChip}${el} ${pr}</div>${q}</div>`;
  }).join("") : `<div class="agents__empty">No worker running</div>`) + `</section>`);

  const js = data.jobs || [];
  parts.push(`<section class="agents__sec"><h3>Board jobs</h3>` + (js.length ? js.map((j) => {
    const what = j.rule === "review" ? "\u{1F50D} review" : escapeHTML(j.rule || "");
    const st = j.status === "running"
      ? `<span class="agents__muted" data-started="${escapeHTML(j.started_at || "")}" data-job="1">running ${j.started_at ? escapeHTML(elapsedLong(j.started_at)) : "0 min"}</span>`
      : `<span class="agents__muted">queued #${escapeHTML(String(j.position ?? ""))}</span>`;
    const who = j.task_id ? `<strong>${escapeHTML(j.task_id)}</strong> \u00b7 ${escapeHTML(j.title || "")}` : `<span class="agents__muted">(card deleted)</span>`;
    return `<div${agentsRowAttrs(j.project_id, j.task_id)}><div class="agents__line">${j.project_id ? `<span class="agents__muted">${escapeHTML(projectName(j.project_id))}</span> \u00b7 ` : ""}${who} \u00b7 ${what} \u00b7 ${st}</div></div>`;
  }).join("") : `<div class="agents__empty">No board job</div>`) + `</section>`);

  body.innerHTML = parts.join("");
  if (focused) {
    const row = [...body.querySelectorAll("[data-task]")].find((el) => el.dataset.task === focused);
    if (row) row.focus();
  }
}

export function projectName(id) {
  const p = (state.projects || []).find((x) => x.id === id);
  return p ? p.name : id;
}

export function tickAgentsElapsed() {
  $$("#agents-body [data-started]").forEach((el) => {
    const s = el.dataset.started;
    if (!s) return;
    el.textContent = el.dataset.job ? `running ${elapsedLong(s)}` : elapsedLong(s);
  });
}

export async function openAgentsPanel() {
  if (!state.agents) await loadAgents();
  renderAgentsPanel(state.agents);
  $("#agents-modal").hidden = false;
  trapFocus($("#agents-modal"));
  clearInterval(agentsClock);
  agentsClock = setInterval(tickAgentsElapsed, 60000);
  loadAgents();
}

export function closeAgentsPanel() {
  if ($("#agents-modal").hidden) return;
  clearInterval(agentsClock);
  agentsClock = null;
  $("#agents-modal").hidden = true;
  releaseFocus($("#agents-modal"));
  catchUpBoard();
}

export async function onAgentsRowClick(e) {
  const row = e.target.closest(".agents__row.is-link");
  if (!row) return;
  const { project, task } = row.dataset;
  closeAgentsPanel();
  if (project !== state.projectId) await emit("project:select", project);
  emit("task:open", task);
}

// ----------------------------------------------------------- Claude auth indicator

export async function refreshClaudeAuth() {
  const btn = $("#btn-claude-auth");
  if (!btn) return;
  try {
    const r = await api("GET", "/api/system/claude-auth-status");
    btn.classList.remove("claude-auth--ok", "claude-auth--no", "claude-auth--unknown", "is-busy");
    // Shown only when it needs attention: reviews can't run without a signed-in CLI.
    btn.hidden = !!(r.available && r.loggedIn);
    if (!r.available) {
      btn.classList.add("claude-auth--no");
      btn.title = "Claude CLI not found — install Claude Code";
    } else if (r.loggedIn) {
      btn.classList.add("claude-auth--ok");
      btn.title = `Claude CLI: signed in (${r.authMethod || "ok"})`;
    } else {
      btn.classList.add("claude-auth--no");
      btn.title = "Claude CLI: NOT signed in — click to log in";
    }
  } catch (e) {
    btn.classList.remove("claude-auth--ok", "claude-auth--unknown");
    btn.classList.add("claude-auth--no");
    btn.hidden = false;
    btn.title = `Status check failed: ${e.message}`;
  }
}

export async function clickClaudeAuth() {
  const btn = $("#btn-claude-auth");
  if (!btn) return;
  // If already signed in — click does nothing (just a status toast).
  if (btn.classList.contains("claude-auth--ok")) {
    toast("Claude CLI is signed in");
    return;
  }
  btn.classList.add("is-busy");
  try {
    const r = await api("POST", "/api/system/claude-auth-login");
    toast(`Browser login launched (pid ${r.pid}). Finish OAuth and wait ~10 s.`);
    // Re-poll after 10/30/60 s.
    [10, 25, 60].forEach(sec => setTimeout(refreshClaudeAuth, sec * 1000));
  } catch (e) {
    toast(`Auth login: ${e.message}`, "err");
    btn.classList.remove("is-busy");
  }
}

// ----------------------------------------------------------- Automation pause

export async function refreshAutomation() {
  try {
    const st = await api("GET", "/api/automation/status");
    state.automationPaused = !!(st.rules && st.rules.paused);
  } catch (e) {
    refreshErrors.fail("Automation status", e);
    return;
  }
  refreshErrors.ok("Automation status");
  const btn = $("#btn-automation");
  btn.classList.toggle("is-paused", state.automationPaused);
  btn.textContent = state.automationPaused ? "▶" : "⏸";
  btn.title = state.automationPaused
    ? "Automation is PAUSED — the autopilot starts no workers. Click to resume."
    : "Pause automation (the autopilot starts no workers)";
  $("#paused-banner").hidden = !state.automationPaused;
}

export async function toggleAutomation() {
  const next = !state.automationPaused;
  try {
    await api("POST", "/api/automation/pause", { paused: next });
    toast(next ? "Automation paused" : "Automation resumed");
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
  }
  await refreshAutomation();
}

export function initAgents() {
  $$("[data-close-agents]").forEach((el) => el.addEventListener("click", closeAgentsPanel));
  $("#btn-agents").addEventListener("click", openAgentsPanel);
  $("#agents-body").addEventListener("click", onAgentsRowClick);
  $("#agents-body").addEventListener("keydown", (e) => {
    if (e.key !== "Enter" && e.key !== " ") return;
    if (!e.target.closest(".agents__row.is-link")) return;
    e.preventDefault();
    onAgentsRowClick(e);
  });
}

// The header: Claude sign-in (polled every 60 s) and the automation pause (every 30 s).
export function initHeaderStatus() {
  $("#btn-claude-auth").addEventListener("click", clickClaudeAuth);
  $("#btn-automation").addEventListener("click", toggleAutomation);
  $("#btn-resume-automation").addEventListener("click", toggleAutomation);
  refreshAutomation();
  setInterval(refreshAutomation, 30000);
  refreshClaudeAuth();
  setInterval(refreshClaudeAuth, 60000);
}
