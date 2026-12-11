// Why a card is blocked, and the Recheck button of the Blocked column (docs/BEHAVIOR.md,
// A.2.9). The text helpers are pure, so `node --test` can import this module.
import { api, toast, localTime, httpErrorMessage } from "./core.js";

// The first line of the comment that moved the card into Blocked, or "".
export function blockedReasonLine(t) {
  const why = t && t.status === "blocked" && t.blocked_reason;
  return why && why.comment ? why.comment.split("\n")[0] : "";
}

// The tooltip: the whole comment, who blocked the card and when.
export function blockedReasonTitle(t) {
  const why = t && t.blocked_reason;
  if (!why || !why.comment) return "";
  return `${why.comment}\n— blocked by ${why.actor}, ${localTime(why.ts)}`;
}

const plural = (n, one, many) => `${n} ${n === 1 ? one : many}`;

// One sentence for the answer of POST /api/projects/{id}/recheck-blocked.
export function recheckSummary(res) {
  const items = (res && res.items) || [];
  if (items.length === 0) return "No blocked card to recheck";
  const count = (a) => items.filter(i => i.action === a).length;
  const parts = [];
  if (count("done")) parts.push(`${count("done")} moved to Done (PR merged)`);
  if (count("retried")) parts.push(`${plural(count("retried"), "review", "reviews")} restarted`);
  if (count("left")) parts.push(`${count("left")} still blocked: the reason is on each card`);
  return `Rechecked ${plural(items.length, "card", "cards")}: ${parts.join(", ")}`;
}

// Ask the server to recheck the project's blocked cards; the board reloads from the live
// feed when cards move.
export async function recheckBlocked(projectId, button) {
  if (button) button.disabled = true;
  try {
    // The server runs one `gh` lookup per blocked card before it answers: no time limit.
    const res = await api("POST", `/api/projects/${encodeURIComponent(projectId)}/recheck-blocked`, undefined, { timeoutMs: 0 });
    toast(recheckSummary(res));
  } catch (e) {
    toast(`Recheck failed: ${httpErrorMessage(e)}`, "err");
  } finally {
    if (button) button.disabled = false;
  }
}
