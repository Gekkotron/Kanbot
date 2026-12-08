import { test } from "node:test";
import assert from "node:assert/strict";
import { shownAgentState, cardWorkState, agentChipsHTML, agentDetailLine } from "./agent-status.js";

const fresh = () => new Date().toISOString();
const old = () => new Date(Date.now() - 10 * 60 * 1000).toISOString();
const worker = { started: "2026-12-08T22:00:00Z", branch: "b", worktree: "kb-t-1-x" };
const agent = (state, extra = {}) => ({ state, worktree: "kb-t-1-x", updated_at: fresh(), ...extra });

test("a running worker shows every agent state, in words", () => {
  for (const [state, word] of [["working", "working"], ["idle", "waiting"], ["question", "question"], ["gone", "gone"]]) {
    const t = { worker, agent: agent(state) };
    assert.equal(shownAgentState(t), state);
    assert.match(agentChipsHTML(t), new RegExp(`chip--agent-${state}.*> ?\\S* ${word}</span>`));
  }
});

test("a released worker shows only working, question and approval", () => {
  assert.equal(shownAgentState({ worker: null, agent: agent("idle") }), null);
  assert.equal(shownAgentState({ worker: null, agent: agent("gone") }), null);
  assert.equal(shownAgentState({ worker: null, agent: agent("question") }), "question");
  assert.equal(agentChipsHTML({ worker: null, agent: agent("gone") }), "");
});

test("the PR chip stays without an agent chip", () => {
  const html = agentChipsHTML({ worker: null, agent: agent("idle", { pr_number: 12, ci: "success", pr_url: "https://x/12" }) });
  assert.match(html, /chip--pr-success/);
  assert.doesNotMatch(html, /chip--agent/);
});

test("the light follows the agent, not the worker row", () => {
  assert.equal(cardWorkState({ worker, agent: agent("working") }), "working");
  assert.equal(cardWorkState({ worker, agent: agent("idle") }), null, "waiting is not working");
  assert.equal(cardWorkState({ worker, agent: agent("gone") }), null);
  assert.equal(cardWorkState({ worker, agent: null }), "working", "just started, not synced yet");
  assert.equal(cardWorkState({ worker, agent: agent("working", { updated_at: old() }) }), "stale");
  assert.equal(cardWorkState({ running: ["review"], agent: null }), "working");
  assert.equal(cardWorkState({ agent: null }), null);
});

test("an idle agent stopped on an error reads as stopped, with the error under the title", () => {
  const t = { worker, agent: agent("idle", { detail: "API Error: Output blocked by content filtering policy" }) };
  assert.match(agentChipsHTML(t), /chip--agent-gone.*stopped<\/span>/);
  assert.equal(agentDetailLine(t), "API Error: Output blocked by content filtering policy");
  assert.equal(cardWorkState(t), null);
  assert.equal(agentDetailLine({ worker, agent: agent("idle") }), "");
  assert.equal(agentDetailLine({ worker, agent: agent("question", { detail: "Which one?\nmore" }) }), "Which one?");
});
