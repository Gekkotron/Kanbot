// The Review split button of the card dialog (docs/BEHAVIOR.md, A.2.10): Review & merge,
// Review only, Fix now… and Force. Pure helpers, so `node --test` can import this module.

const ENDED = new Set(["done", "cancelled"]);

function prUrl(t) {
  if (t.agent && t.agent.pr_url) return t.agent.pr_url;
  const l = (t.links || []).find(x => x.type === "pr");
  return l ? l.value : null;
}

function action(enabled, why) {
  return { enabled, why: enabled ? "" : why };
}

// What the Review section offers for card `t` (the full card), with `card` its board entry
// (running and queued jobs) and `force` the Force checkbox. `show`: whether the section
// appears at all; each action is `{enabled, why}`.
export function reviewActions(t, card, force) {
  const show = !!prUrl(t) && !t.archived_at && !ENDED.has(t.status);
  const busy = !!(card && (card.running || []).includes("review"));
  const waiting = !!(card && (card.queued || []).some(q => q.rule === "review"));
  const testing = t.status === "testing";
  const jobWhy = busy ? "A review is already running (tick Force to replace it)"
    : "A review is already queued for this card (tick Force to replace it)";
  const jobFree = !(busy || waiting) || force;
  const statusWhy = "The card is not in Testing (tick Force to run it anyway)";
  const onDemand = (testing || force)
    ? action(jobFree, jobWhy)
    : action(false, statusWhy);
  const merge = !testing
    ? action(false, "Merging needs the card in Testing")
    : action(jobFree, jobWhy);
  return { show, busy, waiting, merge, review: onDemand, fix: onDemand };
}

// The request body of an action: none for a plain Review & merge, which keeps the route's
// original contract. `reviewer` ("" = the default) is this run's reviewer.
export function reviewBody(mode, force, brief, reviewer) {
  if (mode === "merge" && !force && !reviewer) return undefined;
  const body = { mode, force: !!force };
  if (reviewer) body.reviewer = reviewer;
  if (mode === "fix") body.brief = (brief || "").trim();
  return body;
}

// The text box of Fix now starts with the last review's important findings, else a note on
// the failing CI, else empty. `t.history` is oldest first.
export function prefillBrief(t) {
  const rows = t.history || [];
  for (let i = rows.length - 1; i >= 0; i--) {
    const c = rows[i].comment || "";
    if (rows[i].action !== "comment" || !c.startsWith("🔍 review round")) continue;
    const important = c.split("\n").filter(l => l.startsWith("[important]"));
    if (important.length) {
      return `Fix these blocking review findings on this PR:\n${important.join("\n")}`;
    }
    break;
  }
  if (t.agent && t.agent.ci === "failure") {
    return "CI is failing on this PR. Read the failing checks (gh pr checks, then gh run view <id> --log-failed) and fix them.";
  }
  return "";
}
