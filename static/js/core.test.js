import { test } from "node:test";
import assert from "node:assert/strict";
import {
  escapeHTML, safeUrl, ageLabel, elapsedMin, elapsedLong, elapsedShort,
  httpErrorMessage, localTime, agentStale, ownerLabel, on, emit, canStartNow,
} from "./core.js";

const NOW = Date.parse("2026-01-10T12:00:00Z");
const ago = (ms) => new Date(NOW - ms).toISOString();
const MIN = 60000;
const HOUR = 60 * MIN;

test("escapeHTML escapes the five special characters and tolerates null", () => {
  assert.equal(escapeHTML(`<a href="x">'&'</a>`), "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;");
  assert.equal(escapeHTML(null), "");
  assert.equal(escapeHTML(undefined), "");
  assert.equal(escapeHTML(42), "42");
});

test("safeUrl keeps only http and https links", () => {
  assert.equal(safeUrl("https://github.com/o/r/pull/1"), "https://github.com/o/r/pull/1");
  assert.equal(safeUrl("HTTP://example.com"), "HTTP://example.com");
  assert.equal(safeUrl("javascript:alert(1)"), "");
  assert.equal(safeUrl("//evil.example"), "");
  assert.equal(safeUrl(null), "");
  assert.equal(safeUrl(undefined), "");
});

test("ageLabel counts minutes, hours and days", (t) => {
  t.mock.method(Date, "now", () => NOW);
  assert.equal(ageLabel(ago(10 * 1000)), "1m");
  assert.equal(ageLabel(ago(5 * MIN)), "5m");
  assert.equal(ageLabel(ago(3 * HOUR)), "3h");
  assert.equal(ageLabel(ago(47 * HOUR)), "47h");
  assert.equal(ageLabel(ago(72 * HOUR)), "3d");
  assert.equal(ageLabel(new Date(NOW + HOUR).toISOString()), "");
  assert.equal(ageLabel("not a date"), "");
});

test("elapsed helpers format a duration since a timestamp", (t) => {
  t.mock.method(Date, "now", () => NOW);
  assert.equal(elapsedMin(ago(90 * 1000)), 1);
  assert.equal(elapsedMin("garbage"), 0);
  assert.equal(elapsedMin(new Date(NOW + HOUR).toISOString()), 0);
  assert.equal(elapsedLong(ago(10 * 1000)), "just now");
  assert.equal(elapsedLong(ago(42 * MIN)), "42 min");
  assert.equal(elapsedLong(ago(65 * MIN)), "1 h 05");
  assert.equal(elapsedLong(ago(26 * HOUR)), "1 d 2 h");
  assert.equal(elapsedShort(ago(42 * MIN)), "42m");
  assert.equal(elapsedShort(ago(65 * MIN)), "1h05");
  assert.equal(elapsedShort(ago(26 * HOUR)), "1d2h");
});

test("httpErrorMessage unwraps the server's detail", () => {
  assert.equal(httpErrorMessage(new Error('HTTP 422: {"detail":"limit must be 1 to 20"}')), "limit must be 1 to 20");
  assert.equal(httpErrorMessage(new Error('HTTP 422: {"detail":[{"msg":"bad value"}]}')), "bad value");
  assert.equal(httpErrorMessage(new Error("HTTP 500: plain text")), "plain text");
  assert.equal(httpErrorMessage(new Error("HTTP 409: {}")), "HTTP 409: {}");
  assert.equal(httpErrorMessage(new Error("Failed to fetch")), "Failed to fetch");
});

test("localTime returns the input when it is not a date", () => {
  assert.equal(localTime("nope"), "nope");
  assert.notEqual(localTime("2026-01-10T12:00:00Z"), "2026-01-10T12:00:00Z");
});

test("agentStale flags a report older than five minutes", (t) => {
  t.mock.method(Date, "now", () => NOW);
  assert.equal(agentStale({ updated_at: ago(4 * MIN) }), false);
  assert.equal(agentStale({ updated_at: ago(6 * MIN) }), true);
  assert.equal(agentStale({ updated_at: "garbage" }), false);
});

test("ownerLabel names the owner kinds", () => {
  assert.equal(ownerLabel("user"), "user");
  assert.equal(ownerLabel("any"), "—");
  assert.equal(ownerLabel("zzz"), "");
});

test("the event bus calls every handler and collects promises", async () => {
  const seen = [];
  on("test:evt", (a) => seen.push(["a", a]));
  on("test:evt", async (a) => { seen.push(["b", a]); });
  await emit("test:evt", 7);
  assert.deepEqual(seen, [["a", 7], ["b", 7]]);
  await emit("test:nobody");
});

test("canStartNow is for an Approved card without a running worker", () => {
  assert.equal(canStartNow({ status: "approved" }), true);
  assert.equal(canStartNow({ status: "approved", worker: null }), true);
  assert.equal(canStartNow({ status: "approved", worker: { worktree: "wt" } }), false);
  assert.equal(canStartNow({ status: "approved", archived_at: "2026-01-01T00:00:00+00:00" }), false);
  assert.equal(canStartNow({ status: "backlog" }), false);
  assert.equal(canStartNow(null), false);
});
