import { test } from "node:test";
import assert from "node:assert/strict";
import { entryBadge, logEntryHTML, logSummary, logTime } from "./worker-log.js";

const entry = (extra = {}) => ({
  at: "2026-12-09T10:00:05+00:00", session: "0ae8c5d4", role: "assistant", kind: "text", tool: null, text: "hi", ...extra,
});

test("each role and kind gets its badge", () => {
  assert.equal(entryBadge(entry({ role: "user" })), "prompt");
  assert.equal(entryBadge(entry()), "claude");
  assert.equal(entryBadge(entry({ kind: "tool_use", tool: "Bash" })), "Bash");
  assert.equal(entryBadge(entry({ kind: "tool_use", tool: null })), "tool");
  assert.equal(entryBadge(entry({ role: "user", kind: "tool_result" })), "result");
});

test("an entry shows its time with seconds, its badge and its escaped text", () => {
  const html = logEntryHTML(entry({ kind: "tool_use", tool: "Bash", text: "echo <b>&" }));
  assert.match(html, /^<li class="wlog__entry wlog__entry--tool_use wlog__entry--assistant">/);
  assert.match(html, /datetime="2026-12-09T10:00:05\+00:00"/);
  assert.ok(html.includes(`>${logTime("2026-12-09T10:00:05+00:00")}</time>`));
  assert.match(html, /<span class="wlog__badge">Bash<\/span>/);
  assert.ok(html.includes("echo &lt;b&gt;&amp;"));
  assert.ok(!html.includes("<b>"));
});

test("the log time keeps the seconds and passes bad input through", () => {
  assert.match(logTime("2026-12-09T10:00:05+00:00"), /05/);
  assert.equal(logTime("soon"), "soon");
});

test("the summary counts entries, the cut and the sessions", () => {
  assert.equal(logSummary({ entries: [], sessions: [], total: 0, truncated: false }), "No transcript found for this worker yet.");
  assert.equal(logSummary({ entries: [entry()], sessions: ["a"], total: 1, truncated: false }), "1 entry · 1 session");
  assert.equal(
    logSummary({ entries: [entry(), entry()], sessions: ["a", "b"], total: 412, truncated: true }),
    "412 entries, last 2 shown · 2 sessions",
  );
  assert.equal(
    logSummary({ entries: [entry(), entry()], sessions: ["a"], total: 3, truncated: true, partial: true }),
    "last 2 entries shown, older ones not counted · 1 session",
  );
});
