// The Reviewer part of the Settings dialog (docs/BEHAVIOR.md, A.2.11 and A.2.3). Pure helpers, so
// `node --test` can import this module.

const PLAIN = ["reviewer", "reviewer_model", "fixer", "fixer_model", "fallback", "followup_status"];
const MODELS = new Set(["reviewer_model", "fixer_model"]);
const KEYS = [["groq_api_key", "clear_groq"], ["nvidia_api_key", "clear_nvidia"]];

// The PATCH body for `form` against the settings `current` loaded from the server: only
// changed fields. A key is sent only when typed non-blank; its Clear click sends "".
export function reviewPatch(form, current) {
  const body = {};
  for (const k of PLAIN) {
    const v = MODELS.has(k) ? (form[k] || "").trim() : form[k];
    const was = MODELS.has(k) ? (current[k] || "") : current[k];
    if (v !== was) body[k] = v;
  }
  for (const [key, clear] of KEYS) {
    const typed = (form[key] || "").trim();
    if (form[clear]) body[key] = "";
    else if (typed) body[key] = typed;
  }
  return body;
}

// The model suggestions of provider `id`.
export function modelOptions(providers, id) {
  const p = (providers || []).find(x => x.id === id);
  return p ? p.models || [] : [];
}

// The model field after the provider changed to `id`: kept when blank or one of the new
// provider's suggestions, else cleared, so a model of the old provider is never saved for it.
export function modelAfterSwitch(providers, id, model) {
  const m = (model || "").trim();
  return m && modelOptions(providers, id).includes(m) ? m : "";
}

// The providers that can fix a PR: the agents.
export function fixerChoices(providers) {
  return (providers || []).filter(p => p.kind === "agent");
}
