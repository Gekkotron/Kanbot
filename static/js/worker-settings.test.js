import { test } from "node:test";
import assert from "node:assert/strict";
import { workerPatch, workerChoices, workerPlaceholder, workerHint, workerModelAfterSwitch, workerCliLabel, workerCliChip } from "./worker-settings.js";

const providers = [
  { id: "claude", name: "Claude", models: ["opus"] },
  { id: "codex", name: "Codex", models: ["gpt-6.2-sol"] },
  { id: "gemini", name: "Gemini", models: ["gemini-2.5-pro"] },
  { id: "groq", name: "Groq", kind: "api", models: [] },
];
const current = { worker: "claude", worker_model: "" };

test("worker select fills from settings and saves", () => {
  assert.deepEqual(workerChoices(providers).map(p => [p.id, p.name]),
    [["claude", "Claude Code"], ["codex", "Codex"], ["gemini", "Gemini CLI"]]);
  assert.equal(workerPlaceholder("claude"), "size table");
  assert.equal(workerPlaceholder("codex"), "CLI default");
  assert.equal(workerPlaceholder("gemini"), "CLI default");
  assert.equal(workerHint(providers, "gemini"), "New workers start on Gemini CLI. Running workers keep theirs.");
  assert.deepEqual(workerPatch({ worker: "claude", worker_model: "" }, current), {});
  assert.deepEqual(workerPatch({ worker: "codex", worker_model: " gpt-6.2-sol " }, current),
    { worker: "codex", worker_model: "gpt-6.2-sol" });
  assert.deepEqual(workerPatch({ worker: "claude", worker_model: "opus" }, { worker: "claude", worker_model: null }),
    { worker_model: "opus" });
});

test("changing worker clears the model", () => {
  assert.equal(workerModelAfterSwitch("gpt-6.2-sol"), "");
  assert.equal(workerModelAfterSwitch(""), "");
});

test("drawer shows the CLI for a codex worker", () => {
  assert.equal(workerCliLabel({ provider: "codex" }), "Codex");
  assert.equal(workerCliLabel({ provider: "gemini" }), "Gemini CLI");
  assert.equal(workerCliLabel({ provider: "claude" }), "");
  assert.equal(workerCliLabel({}), "");
});

test("the card shows the CLI chip only for a worker that is not on Claude", () => {
  assert.equal(workerCliChip({ provider: "codex" }), `<span class="chip chip--cli" title="Worker CLI">Codex</span>`);
  assert.equal(workerCliChip({ provider: "gemini" }), `<span class="chip chip--cli" title="Worker CLI">Gemini CLI</span>`);
  assert.equal(workerCliChip({ provider: "claude" }), "");
  assert.equal(workerCliChip({ started: "x" }), "");
  assert.equal(workerCliChip(null), "");
});
