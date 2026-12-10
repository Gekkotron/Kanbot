import { test } from "node:test";
import assert from "node:assert/strict";
import { fmtTokens, fmtCost, reviewUsageText, reviewTokensTable } from "./review-tokens.js";

const usage = (over = {}) => ({
  calls: 2, input_tokens: 15, output_tokens: 3120, cache_read_tokens: 211876,
  cache_creation_tokens: 18342, cost_usd: 0.75, ...over,
});

test("token counts are shortened to k and M", () => {
  assert.equal(fmtTokens(950), "950");
  assert.equal(fmtTokens(12345), "12.3k");
  assert.equal(fmtTokens(2100000), "2.1M");
  assert.equal(fmtTokens(null), "0");
});

test("a cost has two decimals, and none is empty", () => {
  assert.equal(fmtCost(0.4123), "$0.41");
  assert.equal(fmtCost(null), "");
  assert.equal(fmtCost(undefined), "");
});

test("the card line sums the cache and counts the calls", () => {
  assert.equal(reviewUsageText(usage()),
    "Review tokens: 15 in · 3.1k out · 230.2k cache · $0.75 (2 calls)");
  assert.equal(reviewUsageText(usage({ calls: 1, cost_usd: null })),
    "Review tokens: 15 in · 3.1k out · 230.2k cache (1 call)");
});

test("a card with no review calls has no line", () => {
  assert.equal(reviewUsageText(undefined), "");
  assert.equal(reviewUsageText(usage({ calls: 0 })), "");
});

test("the stats table lists the cards in the order given, escaped", () => {
  const html = reviewTokensTable({ since: "x", cards: [
    { id: "T-2", title: "<b>dear</b>", project_id: "p", ...usage() },
    { id: "T-1", title: "cheap", project_id: "p", ...usage({ calls: 1, cost_usd: null }) },
  ] });
  assert.match(html, /Review tokens by card, last 24 h/);
  assert.ok(html.indexOf("T-2") < html.indexOf("T-1"));
  assert.match(html, /&lt;b&gt;dear&lt;\/b&gt;/);
  assert.match(html, /href="\/t\/T-2"/);
  assert.match(html, /<td>—<\/td>/, "no cost shows a dash");
});

test("an empty window says so", () => {
  assert.match(reviewTokensTable({ cards: [] }), /No review calls in the last 24 h/);
  assert.match(reviewTokensTable(undefined), /No review calls in the last 24 h/);
});
