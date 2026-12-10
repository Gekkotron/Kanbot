import { test } from "node:test";
import assert from "node:assert/strict";
import { reviewPatch, modelOptions, fixerChoices, modelAfterSwitch } from "./review-settings.js";

const current = {
  reviewer: "claude", reviewer_model: "", fixer: "claude", fixer_model: "", fallback: "stop",
  followup_status: "backlog", keys: { groq: false, nvidia: true },
};
const form = (extra = {}) => ({
  reviewer: "claude", reviewer_model: "", fixer: "claude", fixer_model: "", fallback: "stop",
  followup_status: "backlog", groq_api_key: "", nvidia_api_key: "", clear_groq: false, clear_nvidia: false, ...extra,
});
const providers = [
  { id: "claude", kind: "agent", models: ["a", "b"] },
  { id: "groq", kind: "api", models: ["llama"] },
  { id: "codex", kind: "agent", models: [] },
];

test("an untouched form changes nothing", () => {
  assert.deepEqual(reviewPatch(form(), current), {});
});

test("only changed fields are sent, models trimmed", () => {
  assert.deepEqual(
    reviewPatch(form({ reviewer: "codex", reviewer_model: " gpt ", fallback: "fixer" }), current),
    { reviewer: "codex", reviewer_model: "gpt", fallback: "fixer" },
  );
  assert.deepEqual(reviewPatch(form({ fixer: "gemini", fixer_model: "m" }), current),
    { fixer: "gemini", fixer_model: "m" });
});

test("a null stored model equals a blank input", () => {
  assert.deepEqual(reviewPatch(form(), { ...current, reviewer_model: null }), {});
});

test("a key is sent only when typed non-blank", () => {
  assert.deepEqual(reviewPatch(form({ groq_api_key: "   " }), current), {});
  assert.deepEqual(reviewPatch(form({ groq_api_key: " gsk_1 " }), current), { groq_api_key: "gsk_1" });
});

test("Clear sends an empty key and wins over typed text", () => {
  assert.deepEqual(reviewPatch(form({ clear_nvidia: true }), current), { nvidia_api_key: "" });
  assert.deepEqual(reviewPatch(form({ clear_groq: true, groq_api_key: "x" }), current), { groq_api_key: "" });
});

test("modelOptions lists the provider's models, else none", () => {
  assert.deepEqual(modelOptions(providers, "claude"), ["a", "b"]);
  assert.deepEqual(modelOptions(providers, "nope"), []);
  assert.deepEqual(modelOptions(undefined, "claude"), []);
});

test("fixerChoices keeps agents only", () => {
  assert.deepEqual(fixerChoices(providers).map(p => p.id), ["claude", "codex"]);
  assert.deepEqual(fixerChoices(undefined), []);
});

test("switching provider clears a model the new provider does not suggest", () => {
  // Claude `opus` -> Groq: Groq would be asked for `opus` and every review would fail.
  assert.equal(modelAfterSwitch(providers, "groq", "opus"), "");
  assert.equal(modelAfterSwitch(providers, "codex", "a"), "");
  assert.equal(modelAfterSwitch(providers, "nobody", "a"), "");
});

test("switching provider keeps a blank model or one of the new provider's suggestions", () => {
  assert.equal(modelAfterSwitch(providers, "groq", "llama"), "llama");
  assert.equal(modelAfterSwitch(providers, "groq", " llama "), "llama");
  assert.equal(modelAfterSwitch(providers, "groq", ""), "");
  assert.equal(modelAfterSwitch(undefined, "groq", "x"), "");
});

test("the follow-up column is sent when changed", () => {
  assert.deepEqual(reviewPatch(form({ followup_status: "approved" }), current),
    { followup_status: "approved" });
});
