/* Review tokens (Kanbot): the card's total in its Review section and the
   stats dialog's "Review tokens by card, last 24 h". */

import { escapeHTML } from "./core.js";

// 950 → "950", 12345 → "12.3k", 2100000 → "2.1M".
export function fmtTokens(n) {
  const v = Number(n) || 0;
  if (v >= 1e6) return `${(v / 1e6).toFixed(1)}M`;
  if (v >= 1e3) return `${(v / 1e3).toFixed(1)}k`;
  return String(v);
}

// A cost claude reported, in dollars; "" when none was.
export function fmtCost(c) {
  return c == null ? "" : `$${Number(c).toFixed(2)}`;
}

const cacheOf = (u) => (u.cache_read_tokens || 0) + (u.cache_creation_tokens || 0);

// The card's line, from `review_usage` of GET /api/tasks/{id}; "" before the first call.
export function reviewUsageText(u) {
  if (!u || !u.calls) return "";
  const cost = u.cost_usd == null ? "" : ` · ${fmtCost(u.cost_usd)}`;
  return `Review tokens: ${fmtTokens(u.input_tokens)} in · ${fmtTokens(u.output_tokens)} out`
    + ` · ${fmtTokens(cacheOf(u))} cache${cost} (${u.calls} call${u.calls === 1 ? "" : "s"})`;
}

// The stats dialog's table, from `review_tokens` of GET /api/stats.
export function reviewTokensTable(rt) {
  const cards = (rt && rt.cards) || [];
  const head = `<h3>Review tokens by card, last 24 h</h3>`;
  if (!cards.length) {
    return `<section class="stats__sec">${head}<div class="agents__muted">No review calls in the last 24 h</div></section>`;
  }
  const th = `<tr><th>Card</th><th>Calls</th><th>In</th><th>Out</th><th>Cache</th><th>Cost</th></tr>`;
  const rows = cards.map((c) => `<tr>
    <td><a href="/t/${encodeURIComponent(c.id)}" title="${escapeHTML(c.title)}">${escapeHTML(c.id)}</a> ${escapeHTML(c.title)}</td>
    <td>${c.calls}</td><td>${fmtTokens(c.input_tokens)}</td><td>${fmtTokens(c.output_tokens)}</td>
    <td>${fmtTokens(cacheOf(c))}</td><td>${fmtCost(c.cost_usd) || "—"}</td></tr>`).join("");
  return `<section class="stats__sec">${head}<div class="stats__table-wrap"><table class="stats__table stats__tokens">`
    + `<thead>${th}</thead><tbody>${rows}</tbody></table></div></section>`;
}
