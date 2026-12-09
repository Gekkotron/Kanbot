// What a card says about its agent: the agent chip and the working light. Pure functions,
// so `node --test` can import this module (it has no document).
import { escapeHTML, localTime, agentStale, safeUrl, AGENT_ICON, CI_ICON } from "./core.js";

// The word on the chip, and what it means (the chip's tooltip).
export const AGENT_WORD = {
  working: ["working", "the agent is working"],
  question: ["question", "the agent asked a question: answer it on the card"],
  approval: ["approval", "the agent waits for a permission: open its tab"],
  idle: ["waiting", "the agent finished its turn and waits for input: check the card or its tab"],
  unknown: ["unknown", "super.engineering does not say what the agent is doing"],
  gone: ["gone", "no agent in its worktree: the worker stopped or its tab was closed"],
};
const STOPPED = ["stopped", "the agent stopped on an error and will not go on by itself: open its tab"];

// An idle agent whose last message was an error (the sync puts it in `detail`).
export function agentStopped(t) {
  return shownAgentState(t) === "idle" && !!t.agent.detail;
}

// The line under the card title: the question asked, or the error the agent stopped on.
export function agentDetailLine(t) {
  const st = shownAgentState(t);
  if ((st === "question" || agentStopped(t)) && t.agent.detail) return t.agent.detail.split("\n")[0];
  return "";
}

// Whether the card needs a person: a fresh question, a permission, or a running worker that
// stopped on an error. The server counts the same for the sidebar badges.
export function needsMe(t) {
  const a = t && t.agent;
  if (!a || agentStale(a)) return false;
  return a.state === "question" || a.state === "approval" || agentStopped(t);
}

// Whether a worker runs for the card right now.
export function hasWorker(t) {
  return !!(t && t.worker && t.worker.started);
}

// The agent state the card shows, or null. A card's last worker stays tracked after it is
// released (its PR and CI keep updating), but "waiting", "gone" or "unknown" from a worker
// that no longer runs says nothing: only a card with a running worker shows those.
export function shownAgentState(t) {
  const a = t && t.agent;
  if (!a || !AGENT_WORD[a.state]) return null;
  if (hasWorker(t)) return a.state;
  return ["working", "question", "approval"].includes(a.state) ? a.state : null;
}

// "working" when a review job runs or the agent works (or a worker just started and the sync
// has not seen its agent yet); "stale" when the only signal is a "working" report gone
// quiet. A worker whose agent waits, asks or is gone is not working: no light.
export function cardWorkState(t) {
  if ((t.running || []).length > 0) return "working";
  const a = t.agent;
  if (a && a.state === "working") return agentStale(a) ? "stale" : "working";
  if (hasWorker(t) && (!a || a.state === "unknown")) return "working";
  return null;
}

// The agent chip (icon and word) and the PR chip of a card.
export function agentChipsHTML(t) {
  const a = t && t.agent;
  if (!a) return "";
  const stale = agentStale(a);
  const suffix = stale ? " · stale: sync not running?" : "";
  const cls = stale ? " is-stale" : "";
  let out = "";
  const st = shownAgentState(t);
  if (st) {
    const stopped = agentStopped(t);
    const [word, meaning] = stopped ? STOPPED : AGENT_WORD[st];
    const kind = stopped ? "gone" : st;
    const icon = AGENT_ICON[kind] || "?";
    const title = `${meaning} · ${a.worktree || "-"} · updated ${localTime(a.updated_at)}${suffix}`;
    out += `<span class="chip chip--agent chip--agent-${escapeHTML(kind)}${cls}" title="${escapeHTML(title)}">${icon} ${word}</span>`;
  }
  if (a.pr_number != null && CI_ICON[a.ci]) {
    const title = `PR #${a.pr_number} · CI ${a.ci}${suffix}`;
    out += `<span class="chip chip--pr chip--pr-${escapeHTML(a.ci)}${cls}" data-pr-url="${escapeHTML(safeUrl(a.pr_url))}" title="${escapeHTML(title)}">#${escapeHTML(String(a.pr_number))} ${CI_ICON[a.ci]}</span>`;
  }
  return out;
}
