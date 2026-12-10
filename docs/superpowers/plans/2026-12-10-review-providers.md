# Review providers Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let the review runner use Claude, Codex, Gemini, Groq or NVIDIA to review, and Claude, Codex or Gemini to fix, chosen in Settings or per run, with rate limits handled.

**Architecture:** The server stores the choice in the `settings` table and passes it to each `kanbot review` job as environment variables. The runner builds two `Agent`s (reviewer, fixer) behind one trait in `src/ext/agent.rs`; the chat APIs go through `curl` via `Cmd`. Limits on the review step follow the `review_fallback` setting.

**Tech Stack:** Rust (axum, rusqlite, serde_json), vanilla JS (`node --test`).

**Spec:** `docs/superpowers/specs/2026-12-10-review-providers-design.md`

## Global Constraints

- Defaults (`claude`/`claude`/`stop`) keep today's behavior: every existing test passes unchanged, comment texts unchanged.
- Processes only through `src/ext/` (`Cmd`); tests use `FakeCmd`, never a real `claude`, `codex`, `gemini` or `curl`.
- API keys never appear in argv, logs, comments or any API response.
- Codex, Gemini and the chat APIs never get `GH_TOKEN`.
- No file over ~400 lines; tests in sibling `*_tests.rs` files.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` green; use `CARGO_TARGET_DIR=$HOME/dev-scratch/cargo-target-kanbot-t522`.
- `Provider`, `Fallback` and the refusal texts live in `src/domain/provider.rs` (done).

## Review Focus

1. A Groq 429 whose `retry-after` is over 120 s must not sleep: it is a limit (test in Task 2).
2. "Request too large" arrives as 413 or as a 429/400 body: both are TooLarge, never retried (Task 2).
3. A non-Claude reviewer whose fallback is `fixer` while the fixer is the same provider: stop, never loop (Task 3).
4. A PATCH with an empty key clears it; a PATCH without the key field keeps it (Task 1).
5. A per-run reviewer survives a server restart requeue (Task 1).

---

### Task 1: Settings, API and job environment (server side)

**Files:**
- Create: `src/domain/review_settings.rs`, `src/api/settings_review.rs`, `src/api/tests_settings_review.rs`
- Modify: `src/domain/mod.rs`, `src/store/settings.rs`, `src/api/mod.rs` (routes, openapi), `src/api/review.rs`, `src/review/manual.rs`, `src/review/queue.rs`, `src/contract_tests/*` (fixture for the new GET route)

**Interfaces:**
- Produces `ReviewSettings { reviewer: Provider, reviewer_model: String, fixer: Provider, fixer_model: String, fallback: Fallback, groq_key: Option<String>, nvidia_key: Option<String> }` with `Default` (claude, "", claude, "", Stop, None, None) and `apply(&mut self, key: &str, value: &str)` (unknown keys and bad values ignored; a fixer that is not an agent is ignored). Keys: `review_provider`, `review_model`, `fix_provider`, `fix_model`, `review_fallback`, `groq_api_key`, `nvidia_api_key` (`REVIEW_SETTINGS_KEYS`).
- `store::settings::review_settings(conn) -> Result<ReviewSettings>`; `store::settings::set_text_settings(conn, &[(&str, Option<&str>)]) -> Result<()>` (None or empty deletes the row; unknown key -> `StoreError::Invalid`).
- `GET /api/settings/review` -> `{"reviewer","reviewer_model","fixer","fixer_model","fallback","keys":{"groq":bool,"nvidia":bool},"providers":[{"id","name","kind":"agent"|"api","default_model":str|null,"models":[str]}]}`. `keys.x` is true when the DB row or the server env var (`Provider::key_env`) is set.
- `PATCH /api/settings/review` body (all optional, `deny_unknown_fields`): `reviewer`, `reviewer_model`, `fixer`, `fixer_model`, `fallback`, `groq_api_key`, `nvidia_api_key`. 400 texts: `REVIEWER_VALUES`, `FIXER_VALUES`, `FALLBACK_VALUES`, `model is longer than 200 characters`, `API key is longer than 500 characters`. Values trimmed; `""` model or key clears the row. Responds with the GET body.
- `POST /api/tasks/{id}/review` body gains `reviewer: Option<String>`: unknown -> 400 `REVIEWER_VALUES`; from a machine actor -> 403 `only a person can choose the reviewer`. `Request` gains `reviewer: Option<Provider>`; `is_plain()` is false when it is set.
- Job ctx gains `"reviewer": "<id>"` when set; `fn reviewer_of(job: &JobRow) -> Option<Provider>` next to the mode reader in `queue.rs`.
- `ReviewService::spawn` reads `review_settings` from the store and sets on the job: `KANBAN_REVIEWER` (ctx override, else setting), `KANBAN_FIXER`, `KANBAN_REVIEW_FALLBACK`, and only when non-empty `KANBAN_REVIEWER_MODEL`, `KANBAN_FIXER_MODEL`, `GROQ_API_KEY`, `NVIDIA_API_KEY` (DB values; otherwise the job inherits the server env).

- [ ] **Step 1:** Tests for `ReviewSettings::apply` defaults/overrides/bad values (domain), `review_settings`/`set_text_settings` round trip and delete-on-empty (store).
- [ ] **Step 2:** API tests: GET defaults (`keys` false, 5 providers, groq `default_model` `openai/gpt-oss-120b`); PATCH sets every field; key never in any response body; PATCH without key fields keeps a stored key; `{"groq_api_key":""}` clears it; each 400 text; unknown field 422/400 as the repo's `ApiJson` does.
- [ ] **Step 3:** Review route tests: `{"reviewer":"groq"}` from a person queues with ctx reviewer `groq`; from `claude:T-1` -> 403; `{"reviewer":"x"}` -> 400.
- [ ] **Step 4:** Queue tests: a spawned job's `CmdSpec` env has `KANBAN_REVIEWER=groq` from settings, the ctx override wins, keys only when stored; a requeued job keeps its ctx reviewer.
- [ ] **Step 5:** Implement, add the contract fixture for the new GET route, run `cargo test`, commit `feat(review): review provider settings and per-run reviewer (T-522)`.

### Task 2: Agents in `src/ext/` (Codex, Gemini, chat API)

**Files:**
- Create: `src/ext/agent.rs`, `src/ext/codex.rs`, `src/ext/gemini.rs`, `src/ext/chat_api.rs` (+ `*_tests.rs` each)
- Modify: `src/ext/mod.rs`, `src/ext/claude.rs` (implements `Agent`; `ClaudeOut`/`ClaudeError` become aliases)

**Interfaces:**
- `agent.rs`: `pub struct AgentOut { value: Value, rc: Option<i32>, stderr: String }` (today's `ClaudeOut`, same methods `is_error/result/failed`); `pub enum AgentError { Unavailable, Timeout, Spawn(String), Limited(String), TooLarge(String), Rejected(String), Network(String) }`; in `claude.rs` `pub type ClaudeOut = AgentOut; pub type ClaudeError = AgentError;`.
- `pub struct ReviewReq<'r> { pub wt: &'r Path, pub pr_url: &'r str, pub number: i64, pub run_dir: &'r Path, pub n: u32, pub diff: &'r str }`
- `pub trait Agent { fn provider(&self) -> Provider; fn review(&self, req: &ReviewReq) -> Result<AgentOut, AgentError>; fn fix(&self, wt: &Path, brief: &str, coauthor: &str, run_dir: &Path, n: u32) -> Result<AgentOut, AgentError>; fn wants_diff(&self) -> bool { false } fn runner_commits(&self) -> bool { false } }`
- `pub fn agent_review_prompt(pr_url: &str, diff_path: &Path) -> String` (review instructions of `core::review_prompt` but "read the diff in <path>", plus: "Answer with only a JSON object matching this schema: <verdict_schema>"), `pub fn agent_fix_prompt(brief: &str) -> String` (`core::fix_prompt` text without the commit sentence: "Do not commit: leave your changes in the working tree; the runner commits them. Do not push, do not merge, do not rebase, do not post to GitHub.").
- `pub fn json_in(text: &str) -> Option<Value>`: the first JSON object in a reply, ```json fences stripped.
- Every agent normalises its reply to `AgentOut.value = {"is_error":bool,"result":str,"structured_output":<verdict obj, review only>}` so `core::parse_verdict` works unchanged. Each writes `<run_dir>/review-N.json|.log` / `fix-N.json|.log` like `Claude::call`.
- `Codex::new(cmd, bin: Option<PathBuf>, env, model: Option<String>)`: review = `<bin> exec --skip-git-repo-check --sandbox read-only --output-schema <run_dir>/verdict-schema.json -o <run_dir>/review-N.out [-m model] <prompt>`, cwd wt, writes the diff to `<run_dir>/review-N.diff`; reply = the `-o` file. Fix = `<bin> exec --skip-git-repo-check --sandbox workspace-write -c sandbox_workspace_write.network_access=true -o <run_dir>/fix-N.out [-m model] <agent_fix_prompt>`. `wants_diff` true, `runner_commits` true. Timeout `CLAUDE_TIMEOUT`.
- `Gemini::new(cmd, bin, env, model)`: review = `<bin> -p <prompt> --output-format json --approval-mode default --include-directories <run_dir> [-m model]`; stdout `{"response","error"}`; verdict = `json_in(response)`. Fix = `<bin> -p <agent_fix_prompt> --output-format json --approval-mode yolo [-m model]`. `wants_diff` and `runner_commits` true.
- CLI usage limits of Codex/Gemini (`core::is_usage_limit` or `resource_exhausted|quota exceeded|\b429\b`, on a failed run) -> `Err(AgentError::Limited(<first 200 chars>))`.
- `ChatApi::new(cmd, provider: Provider, key: Option<String>, model: String, clock: &dyn Clock)`: `review` posts `{"model","messages":[{"role":"system",...review instructions + schema},{"role":"user","content":"Pull request <url>\n\nRepository rules (CLAUDE.md):\n<≤4000 chars of wt/CLAUDE.md, if any>\n\nDiff:\n<diff>"}],"response_format":{"type":"json_object"}}` with `curl -sS --max-time 300 -K <run_dir>/curl-N.cfg -o <run_dir>/review-N.json -D <run_dir>/review-N.headers -w %{http_code} --data-binary @<run_dir>/review-N.req <url>`; the cfg file (mode 0600, removed after the call, also on error) holds `header = "Authorization: Bearer <key>"` and `header = "Content-Type: application/json"`. No key -> `Rejected("no API key: set it in Settings or <ENV>")` before any call. Status: 200 -> parse `choices[0].message.content` with `json_in` (unreadable -> `is_error` with the content head); 429 -> `retry-after` ≤ 120 s: `clock.sleep(secs)` and retry, at most 3 calls in all, then `Limited("rate limited, retry in <n> s")`; > 120 s or missing -> `Limited` with the header/`x-ratelimit-reset-*` value when present; 413, or a 4xx whose body says `request too large` / `context_length_exceeded` / `maximum context length` -> `TooLarge(<message head>)`; 401/403 -> `Rejected("HTTP <code>")`; 5xx -> `Network("<Name>: HTTP <code>")`; curl exit != 0 -> `Network(<stderr head>)`. `fix` -> `Err(AgentError::Spawn("<Name> cannot fix code"))`. `wants_diff` true.

- [ ] **Step 1:** Tests with `FakeCmd` for each agent: argv exactly as above, cwd, env has no `GH_TOKEN`, verdict normalised and readable by `core::parse_verdict`, limit text -> `Limited`.
- [ ] **Step 2:** Chat API tests: request body fields; key not in argv; cfg file gone after the call; 200 verdict; 429 `retry-after: 3` then 200 -> one sleep of 3 s; 429 `retry-after: 3600` -> `Limited`, no sleep; three short 429s -> `Limited`; 413 -> `TooLarge`; 429 body "Request too large" -> `TooLarge`; 401 -> `Rejected`; 503 -> `Network`; no key -> `Rejected`, no call.
- [ ] **Step 3:** Implement; `Claude` implements `Agent` with its current methods (provider Claude, `wants_diff` false, `runner_commits` false). All existing tests still pass. Commit `feat(review): Codex, Gemini and chat API agents (T-522)`.

### Task 3: Runner wiring (depends on Task 2)

**Files:**
- Create: `src/review/reviewer.rs` (+ `reviewer_tests.rs`)
- Modify: `src/review/config.rs`, `src/review/flow.rs`, `src/review/ondemand.rs`, `src/review/fix.rs`, `src/review/cli.rs`, `src/review/testutil.rs`, `src/ext/checkout.rs`

**Interfaces:**
- Consumes Task 2's `Agent`, `AgentOut`, `AgentError`, `ReviewReq`, `Codex`, `Gemini`, `ChatApi`.
- `ReviewConfig` gains `reviewer: Provider` (`KANBAN_REVIEWER`, bad/unset -> Claude), `reviewer_model_env: Option<String>` (`KANBAN_REVIEWER_MODEL`), `fixer: Provider` (`KANBAN_FIXER`, not an agent -> Claude), `fixer_model_env` (`KANBAN_FIXER_MODEL`), `fallback: Fallback` (`KANBAN_REVIEW_FALLBACK`), `groq_key`, `nvidia_key` (`GROQ_API_KEY`, `NVIDIA_API_KEY`), `codex_bin` (`CODEX_BIN`), `gemini_bin` (`GEMINI_BIN`); `fn model_for(&self, p: Provider, set: Option<&str>) -> Option<String>` = set, else `KANBAN_REVIEW_MODEL` when p is Claude, else `p.default_model()`; `fn agent_env(&self) -> Vec<(String,String)>` = PATH prefixed + git identity, no token.
- `Tools.claude` is replaced by `reviewer: &'a dyn Agent` and `fixer: &'a dyn Agent`. `Harness` passes its `Claude` as both.
- `ReviewGit::review_diff(wt, base) -> Result<String,String>` (fetch base, `git diff --no-color --no-ext-diff origin/<base>...HEAD`, hunks kept); `ReviewGit::commit_all(wt, message) -> Result<bool,String>` (`git add -A`, then `git commit -m <message>` only when `git status --porcelain` is not empty; true when it committed).
- `reviewer.rs`: `impl Run { pub(super) fn review_step(&mut self, number: i64, base: &str) -> Flow<AgentOut> }` used by `loop_` and `review_once`: diff only when `wants_diff`; reviewer Claude keeps `claude_result` + `usage_limit_check` exactly; a non-Claude reviewer's `Limited`/`TooLarge` -> with `Fallback::Fixer` and `fixer.provider() != reviewer.provider()`: comment `review: <Name> could not review (<why>); reviewing with <Fixer> instead` and run `fixer.review` (Claude path rules then apply); else `Stop::Block("review: <Name> could not review: <why>. Pick another reviewer in the Review & merge menu to review it now.")`. `Rejected(why)` -> Block `review: <Name> rejected the request: <why>`. `Network(e)` -> `Stop::Crash(e)` (becomes the network block). `Spawn/Timeout/Unavailable` -> as `claude_result` with the provider's name (Claude's texts unchanged: `review: claude CLI not found`, `review: claude timed out`; others `review: codex CLI not found`, `review: codex timed out`).
- `usage_limit_check(&self, out, p: Provider)`: Claude text unchanged; others `review: <Name> usage limit reached, click Review & merge to retry`.
- `fix_round`: uses `self.t.fixer`; when `runner_commits()`, after the call `commit_all(wt, "fix: review findings, round <n> (<Name>)\n\nCo-Authored-By: <p.coauthor()>")` before the head check; a fixer `Limited` -> same exit 75 path with its name.
- `cli.rs`: `fn build_agent<'a>(p: Provider, model: Option<String>, ...) -> Box<dyn Agent + 'a>`; Claude keeps `claude_env(token)`; others `agent_env()`; the `ChatApi` gets the clock.

- [ ] **Step 1:** Config tests for every new env var and `model_for`.
- [ ] **Step 2:** Runner tests via a scripted fake `Agent` (in `reviewer_tests.rs`): Groq clean -> merge as today; `Limited` + Stop -> Blocked with the exact text, no fixer call; `Limited` + Fixer -> comment, fixer review, merge; fallback Fixer with same provider -> Blocked; `TooLarge` same as Limited; `Rejected` -> Blocked; Review only + Limited -> comment, no move; runner-commit fixer -> `git add -A` and `git commit` calls with the co-author line, then push.
- [ ] **Step 3:** Implement, all tests green, commit `feat(review): runner picks reviewer and fixer, follows the fallback (T-522)`.

### Task 4: UI (depends on Task 1's API shape)

**Files:**
- Create: `static/js/review-settings.js`, `static/js/review-settings.test.js`
- Modify: `static/index.html` (Settings dialog fieldset; Review menu select), `static/js/settings.js`, `static/js/review-menu.js`, `static/js/review-menu.test.js`, `static/js/review.js`, CSS only if needed

**Interfaces:**
- Consumes Task 1's `GET|PATCH /api/settings/review` and the `reviewer` review body field.
- `review-settings.js`: `export function reviewPatch(form, current)` -> the PATCH body with only changed fields (keys only when typed; a Clear click sends `""`); `export function modelOptions(providers, id)` -> suggestion list; `export function fixerChoices(providers)` -> agents only.
- `review-menu.js`: `reviewBody(mode, force, brief, reviewer)` -> `undefined` only for plain merge without force and without reviewer; adds `reviewer` when set.

- [ ] **Step 1:** `node --test static/js/` tests for the helpers (changed-fields only, key omitted when blank, Clear sends `""`, reviewer in body makes a merge non-plain).
- [ ] **Step 2:** Settings dialog "Reviewer" fieldset (reviewer, model + datalist, fixer, fixer model, "When the reviewer cannot review": Stop and say why / Review with the fixer, Groq and NVIDIA keys as password inputs with "saved" placeholder and Clear). Review ▾ menu: "Reviewer" select, first option "Default (<name>)".
- [ ] **Step 3:** Commit `feat(ui): reviewer settings and per-run reviewer (T-522)`.

### Task 5: Docs and verification

- [ ] BEHAVIOR.md: A.2.4 (agents, usage-limit text per provider), A.2.10 (`reviewer` field, 400/403), new A.2.11 (settings route, keys, env to the job, fallback texts, chat API rate limits). ARCHITECTURE.md: module list (`domain/provider.rs`, `domain/review_settings.rs`, `api/settings_review.rs`, `ext/agent.rs`, `ext/codex.rs`, `ext/gemini.rs`, `ext/chat_api.rs`, `review/reviewer.rs`). README: one paragraph on choosing a reviewer.
- [ ] Full `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `node --test static/js/`, `scripts/memcheck.sh` if the CI memory job covers the runner.
