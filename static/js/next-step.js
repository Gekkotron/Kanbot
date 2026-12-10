// The next step a card waits on a person for: the line under its title that says what to do
// (docs/BEHAVIOR.md, B.5.1). Pure functions, so `node --test` can import this module.
import { escapeHTML } from "./core.js";
import { cardWorkState } from "./agent-status.js";

// The worker's PR, else a PR linked by hand (`pr_url` on a board card, `links` on a full one).
function prUrl(t) {
  if (t.agent && t.agent.pr_url) return t.agent.pr_url;
  if (t.pr_url) return t.pr_url;
  const l = (t.links || []).find(x => x.type === "pr");
  return l ? l.value : null;
}

function step(kind, text, title) {
  return { kind, text: `Next: ${text}`, title };
}

// Why the merge line shows: the tooltip of "press Review & merge".
function mergeTitle(ci, autoMerge) {
  const press = "open the card and press Review & merge";
  if (!autoMerge) return `${ci === "success" ? "CI is green and " : ""}Auto-merge is off: ${press}`;
  if (ci === "success") {
    return `CI is green, but no automatic review will start (it already ran for this card, or automation is paused): ${press}`;
  }
  return `Auto-merge only reviews a pull request whose CI is green, and this one reports no CI: ${press}`;
}

// `{kind, text, title}` for card `t` (a board card) of a project whose Auto-merge is
// `autoMerge`, or null when nobody needs to act: the board, a worker or a review is on it,
// or the column has its own line (a question, a stopped agent, a blocked reason). The board
// reviews a green card by itself only while the card says so (`auto_review`): not when its
// automatic review already ran, nor while automation is paused, nor without CI.
export function nextStep(t, autoMerge) {
  if (!t || t.archived_at) return null;
  if (t.status === "uat") {
    return step("accept", "accept it and move it to Done", "The card waits for your acceptance");
  }
  if (t.status !== "testing") return null;
  if (cardWorkState(t) === "working") return null;
  if ((t.queued || []).some(q => q.rule === "review")) return null;
  if (!prUrl(t)) {
    return step("test", "test it, then move it to Done", "No pull request on this card: check the work yourself");
  }
  const ci = (t.agent && t.agent.ci) || "none";
  if (ci === "failure") {
    return step("fix", "fix the failing CI (Fix now)",
      "The pull request's CI fails: Review & merge would stop on it");
  }
  if (ci === "pending") return null;
  if (ci === "success" && t.auto_review) return null;
  return step("merge", "press Review & merge", mergeTitle(ci, autoMerge));
}

// The card's next-step line, or "" when there is none.
export function nextStepHTML(t, autoMerge) {
  const s = nextStep(t, autoMerge);
  if (!s) return "";
  return `<div class="card__next card__next--${s.kind}" title="${escapeHTML(s.title)}">👉 ${escapeHTML(s.text)}</div>`;
}
