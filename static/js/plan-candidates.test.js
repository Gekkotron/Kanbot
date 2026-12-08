import { test } from "node:test";
import assert from "node:assert/strict";
import { humanSize, humanTime } from "./plan-candidates.js";

test("humanSize picks the unit", () => {
  assert.equal(humanSize(512), "512 B");
  assert.equal(humanSize(2048), "2.0 KB");
  assert.equal(humanSize(3 * 1024 * 1024), "3.0 MB");
});

test("humanTime counts back from now and falls back to a date", () => {
  const now = 1_800_000_000;
  assert.equal(humanTime(now - 30, now), "just now");
  assert.equal(humanTime(now - 300, now), "5 min ago");
  assert.equal(humanTime(now - 7200, now), "2 h ago");
  assert.equal(humanTime(now - 3 * 86400, now), "3 d ago");
  assert.equal(humanTime(now - 30 * 86400, now), new Date((now - 30 * 86400) * 1000).toISOString().slice(0, 10));
});
