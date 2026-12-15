// The Workers part of the Settings dialog (docs/BEHAVIOR.md, A.2.11): the CLI new workers start
// on, and its model. Pure helpers, so `node --test` can import this module.

export const WORKER_IDS = ["claude", "codex", "gemini"];
const CLI_NAMES = { claude: "Claude Code", codex: "Codex", gemini: "Gemini CLI" };

// The CLIs a worker can run on, in the order of WORKER_IDS. The names are the CLIs' own,
// never the server's provider names ("Claude", "Gemini"), which name the model family.
export function workerChoices(_providers) {
  return WORKER_IDS.map(id => ({ id, name: CLI_NAMES[id] }));
}

// The model input's placeholder: Claude falls back to the size table, the others to their CLI.
export function workerPlaceholder(id) {
  return id === "claude" ? "size table" : "CLI default";
}

export function workerHint(providers, id) {
  const p = workerChoices(providers).find(x => x.id === id);
  return `New workers start on ${p ? p.name : CLI_NAMES.claude}. Running workers keep theirs.`;
}

// Another CLI was picked: its model is never the old one's.
export function workerModelAfterSwitch(_model) {
  return "";
}

// The PATCH body for the form against the loaded settings: only changed fields.
export function workerPatch(form, current) {
  const body = {};
  if (form.worker !== current.worker) body.worker = form.worker;
  const model = (form.worker_model || "").trim();
  if (model !== (current.worker_model || "")) body.worker_model = model;
  return body;
}

// The CLI chip of a card whose worker is not on Claude; a Claude card's markup is unchanged.
export function workerCliChip(w) {
  const name = workerCliLabel(w);
  return name ? `<span class="chip chip--cli" title="Worker CLI">${name}</span>` : "";
}

// The CLI to show before a worker's model in the Agents drawer: nothing for Claude.
export function workerCliLabel(w) {
  const id = w && w.provider;
  return id && id !== "claude" && CLI_NAMES[id] ? CLI_NAMES[id] : "";
}
