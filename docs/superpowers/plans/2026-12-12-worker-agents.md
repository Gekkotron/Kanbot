# Worker agents (Claude Code, Codex, Gemini CLI) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** One board-wide setting picks the CLI (Claude Code, Codex, Gemini CLI) that new workers run on, and the usage gate reads and enforces the usage of every CLI in use.

**Architecture:**
- **Workers:** a `worker_provider` text setting is read at launch. The worker row records its
  provider (`workers.provider`), and every later `se` call for that worker uses the row's
  provider.
- **Usage:** usage becomes one `UsageGate` per CLI provider, held in a `UsageGates` set. The
  dispatcher asks the worker agent's gate, and the review queue asks the reviewer's and the
  fixer's gates.
- **New windows:** Codex fills the existing 5-hour and week windows, and Gemini fills a new `day`
  window.

**Tech Stack:** Rust (axum, rusqlite, serde_json), plain JS ES modules (node tests), `se`/`curl` through `src/ext` `Cmd`.

**Spec:** `docs/superpowers/specs/2026-12-12-worker-agents-design.md`

## Global Constraints

- No `worker_provider` row = Claude, and every existing test passes unchanged (acceptance 1).
- Provider values are `claude`, `codex` and `gemini` only. The error text is
  `worker must be claude, codex or gemini`.
- Schema is additive only: `add_column(&tx, "workers", "provider", "TEXT")`, where NULL means
  claude. No backfill.
- Every process goes through `src/ext` (`Cmd`). Tests use `ext::fake`. Never run a real `codex`,
  `gemini`, `claude` or `se` launch in tests.
- No token in an argv, a log line or an error text. Headers go through a 0600 file that is
  deleted afterwards, as `src/ext/usage.rs` does.
- Files stay under about 400 lines, so split before crossing it. No home paths or personal
  names in code, docs or fixtures.
- `docs/BEHAVIOR.md` is the contract: additions only, documented in the same task as the code.
- Before every commit run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`, plus `node --test static/js/` when JS changed.
- Commit as Gekkotron (`git -c user.name=Gekkotron -c
  user.email=60887050+Gekkotron@users.noreply.github.com commit`), with a message ending
  `Co-Authored-By: Claude <noreply@anthropic.com>`.
- Verify with an isolated `CARGO_TARGET_DIR` when results look stale (shared target dir, see
  project memory).

## Review Focus

1. **The setting changes while a worker runs.** Relay, resume, wake and reopen must still use the
   row's provider. The test is in Task 4.
2. **`se` refuses the provider** (`provider 'gemini' is not enabled for this workspace`). The
   card goes back without blocking, the project shows the problem, and there is no start loop.
   The test is in Task 4.
3. **The Codex or Gemini login file is missing, malformed, expired or uses an API key.** The gate
   shows the error and holds nothing. It never panics, and the token never shows in the error.
   The tests are in Task 8.
4. **A Gemini worker's `se agent read` answers with a screen instead of `messages`.** A question
   in it is still found. The test is in Task 3.
5. **Old rows and clients.** NULL `workers.provider` reads as Claude, and an old client's
   `usage` object fields are unchanged. The tests are in Tasks 2 and 9.

---

### Task 1: Worker settings (`worker_provider`, `worker_model`) on `/api/settings/review`

**Files:**
- Create: `src/domain/worker_settings.rs` (pure)
- Modify: `src/domain/mod.rs` (declare it); `src/domain/provider.rs` (add `WORKER_VALUES`)
- Modify: `src/store/settings.rs` (add `worker_settings(conn)`)
- Modify: `src/api/settings_review.rs` (fields `worker` and `worker_model`)
- Test: `src/domain/worker_settings.rs` (`mod tests`), `src/api/tests_settings_review.rs`

**Interfaces:**
- Produces: `pub const KEY_WORKER: &str = "worker_provider"`, `pub const KEY_WORKER_MODEL: &str = "worker_model"`,
  `#[derive(Debug, Clone, PartialEq, Eq, Default)] pub struct WorkerSettings { pub provider: Provider /* default Claude */, pub model: String }`,
  `impl WorkerSettings { pub fn apply(&mut self, key: &str, value: &str); pub fn model(&self) -> Option<&str> /* None when empty */ }`,
  `pub fn store::settings::worker_settings(conn: &Connection) -> Result<WorkerSettings>`,
  `pub const WORKER_VALUES: &str = "worker must be claude, codex or gemini"`.
- `Provider` needs `Default` = `Claude`. Add `impl Default for Provider` if it is missing.

- [ ] **Step 1: Failing domain tests.**
  - `defaults_are_claude_and_no_model`: `WorkerSettings::default().provider == Provider::Claude`
    and `.model() == None`.
  - `rows_apply`: `apply("worker_provider"," Codex ")` gives Codex; `apply("worker_model","gpt-6.2-sol")`
    gives `model() == Some("gpt-6.2-sol")`.
  - `non_agent_and_unknown_are_ignored`: `apply("worker_provider","groq")` and `"openai"` leave Claude.
- [ ] **Step 2: Failing API tests** in `tests_settings_review.rs`.
  - `get_shows_worker_defaults`: GET has `"worker":"claude","worker_model":""`.
  - `patch_worker_and_model`: PATCH `{"worker":"codex","worker_model":"gpt-6.2-sol"}` answers both.
  - `changing_worker_clears_its_model`: after the previous patch, PATCH `{"worker":"gemini"}` gives
    `worker_model == ""`.
  - `same_worker_keeps_model`: PATCH `{"worker":"codex"}` while already codex keeps the model.
  - `bad_worker_is_400`: PATCH `{"worker":"groq"}` gives 400 with detail `worker must be claude, codex or gemini`.
- [ ] **Step 3: Run** `cargo test worker_settings settings_review`. Expected: FAIL (missing items).
- [ ] **Step 4: Implement.**
  - `apply` filters with `Provider::parse(..).filter(|p| p.is_agent())`.
  - The PATCH writes `KEY_WORKER`. When the stored provider differs from the new one and no
    `worker_model` is given, it also writes `KEY_WORKER_MODEL` empty (`set_text_settings` deletes
    rows on empty).
  - `public()` takes `&WorkerSettings` too. The GET and PATCH read both settings structs inside
    the same `st.store` call.
  - Model length goes through the existing `model()` check.
- [ ] **Step 5: Run** the same tests and `cargo test`. Expected: PASS.
- [ ] **Step 6: Document.** In `BEHAVIOR.md` A.2.11, add `worker`/`worker_model` (values,
  default, clear-on-change) and add the keys to the A.1.1 settings list. Then commit
  `feat(workers): worker agent setting (T-611)`.

### Task 2: `workers.provider` column

**Files:**
- Modify: `src/store/migrate.rs` (after `add_column(&tx, "workers", "model", "TEXT")`, add `add_column(&tx, "workers", "provider", "TEXT")`)
- Modify: `src/store/workers.rs` (`Worker.provider: Option<String>`, `COLUMNS` + `from_row` index 16)
- Modify: `src/store/worker_ops.rs` (`set_model` → `set_agent`)
- Modify: `src/autopilot/start_end.rs:100` (`record_started` takes the provider)
- Test: `src/store/workers.rs` tests, `src/store/migrate_tests.rs`

**Interfaces:**
- Produces: `impl Worker { pub fn provider(&self) -> Provider }` (NULL or unknown means
  `Provider::Claude`, via `Provider::parse`), and
  `pub fn worker_ops::set_agent(conn: &Connection, id: i64, provider: Provider, model: Option<&str>) -> Result<()>`
  (writes `provider` as `p.as_str()` and `model`; replaces `set_model`, whose callers move to it).
- `record_started(ctx, card_id, row_id, label, provider: Provider, model: Option<&str>, l: Launched)`.
  Its comment reads `autopilot: worker started in worktree X (label "L", Codex, model M)`. The
  provider part shows only when the provider is not Claude, so Claude's text is unchanged.

- [ ] **Step 1: Failing tests.**
  - `a_new_row_reads_as_claude`: insert via `NewWorker::claim` then `current` gives
    `provider == None` and `provider() == Provider::Claude`.
  - `set_agent_records_provider_and_model`: `set_agent(id, Provider::Gemini, Some("gemini-2.5-pro"))`,
    then `current` gives `provider == Some("gemini")` and `model == Some("gemini-2.5-pro")`.
  - Migration: open a v14 file without the column (the existing migrate test helper for added
    columns); after migration, `PRAGMA table_info(workers)` lists `provider`.
- [ ] **Step 2: Run** `cargo test --lib store::`. Expected: FAIL.
- [ ] **Step 3: Implement** the column, the field, `provider()`, `set_agent` and the
  `record_started` signature. Callers pass `Provider::Claude` for now; Task 4 wires the
  setting.
- [ ] **Step 4: Run** `cargo test`. Expected: PASS (the start comment for Claude is unchanged).
- [ ] **Step 5: Document.** Add the column to the `workers` table in BEHAVIOR.md (B.1.2 or
  wherever `model` is listed). Then commit `feat(workers): record each worker's CLI (T-611)`.

### Task 3: `se` calls take the provider

**Files:**
- Modify: `src/ext/se.rs` (`layout_run_tabs`, `catalog_model`, `agent`, `last_text`)
- Modify: `src/ext/se_agent.rs` (`pick_agent`, `pick_launched`)
- Modify the callers to pass the row's provider:
  - `src/autopilot/launch.rs` (`launch`, `run_agent`, `adopt`)
  - `src/autopilot/sync.rs:131`
  - `src/autopilot/relay.rs:38`
  - `src/autopilot/wake_deliver.rs:101,115`
  - `src/autopilot/resume.rs:147`
- Test: `src/ext/se_tests.rs`, `src/ext/se_agent_tests.rs`, fixture `src/ext/fixtures/se_read_screen.json` (create)

**Interfaces:**
- `pub fn layout_run_tabs(&self, worktree: &str, provider: Provider, model: Option<&str>, label: &str, prompt: &str) -> Result<Value, String>`.
  It passes `--provider <provider.as_str()>`, and `catalog_model` resolves against
  `model_id::provider_models(&j, provider.as_str())`. When that catalog is empty (Gemini is not
  in `se chat providers`), the model passes through unchanged instead of being dropped.
- `pub fn agent(&self, worktree, target, label, provider: Provider)`.
- `pick_agent(agents, target, label, provider: &str)` and `pick_launched(agents, label, provider: &str)`.
  These filter on `provider_key == provider` where they filter on `"claude"` today.
- `launch(..., provider: Provider, model, brief)`.
- `last_text` keeps its signature. When `/response/targets/0/messages` is absent or empty, it
  returns the target's visible screen text: the first string found at `/response/targets/0/screen`,
  `/response/targets/0/screen/text` or `/response/targets/0/text`, in that order.

- [ ] **Step 1: Failing tests.**
  - `launch_passes_the_provider`: a fake `se` records the argv of
    `layout_run_tabs(wt, Provider::Codex, None, "T-1 x", "brief")`. It contains `--provider codex`
    and no `--model`.
  - `gemini_model_passes_through_without_catalog`: with the fake `chat providers` listing no
    gemini, `layout_run_tabs(wt, Provider::Gemini, Some("gemini-2.5-pro"), ..)` gives argv with
    `--model gemini-2.5-pro`.
  - `claude_launch_unchanged`: the existing Claude launch tests still pass (argv `--provider claude`).
  - `pick_agent_filters_on_provider`: agents `[claude "T-1 a", codex "T-1 a"]` with provider
    `"codex"` pick the codex one; with `"claude"`, the claude one.
  - `pick_launched_filters_on_provider`: the same, for `pick_launched`.
  - `last_text_reads_the_screen_fallback`: the fixture with no `messages` and a screen containing
    `QUESTION FOR HUMAN:\nWhich one?` gives `Some(..)` with that text.
- [ ] **Step 2: Run** `cargo test --lib ext::se`. Expected: FAIL (signatures).
- [ ] **Step 3: Implement.**
  - All callers pass `w.provider()` for an existing row.
  - The launch in `start.rs` passes `Provider::Claude` until Task 4.
  - `adopt` (`launch.rs:210`) passes the provider to `pick_launched`.
- [ ] **Step 4: Run** `cargo test`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(workers): se calls follow the worker's CLI (T-611)`.

### Task 4: The dispatcher starts workers on the chosen CLI

**Files:**
- Modify: `src/autopilot/start.rs:288-308` (read `WorkerSettings`, pick the model, pass the provider)
- Modify: `src/autopilot/model.rs` (`pub fn worker_model(provider: Provider, setting: Option<&str>, by_size: Option<&str>) -> Option<String>`)
- Modify: `src/autopilot/launch.rs` (`run_agent`: a "not enabled" refusal becomes `LaunchError::Refused`)
- Modify: `src/autopilot/dispatch.rs:319` (the `SeRefused` text for a provider refusal)
- Test: `src/autopilot/start_launch_tests.rs`, `src/autopilot/model.rs` tests, and a lifecycle test in `src/autopilot/lifecycle/`

**Interfaces:**
- Consumes: `store::settings::worker_settings` (Task 1), `set_agent` and `record_started(..provider..)`
  (Task 2), `launch(.., provider, ..)` (Task 3).
- `worker_model` rules:
  - The setting's model wins for every provider.
  - Claude then falls back to `by_size` (the size table, `KANBAN_WORKER_MODEL` for unsized cards,
    as today).
  - Codex and Gemini fall back to `None`.
- `pub fn provider_refusal(error: &str) -> bool` lives in `src/ext/se.rs`. It is true when
  `error` contains `is not enabled for this workspace` or `is not installed`.
- The dispatcher text for a provider refusal (`Start::SeRefused`) is
  `{Name} is not enabled in super.engineering: install it and turn it on there, or pick another worker agent in Settings`,
  where `{Name}` is `Codex` or `Gemini CLI` (or `Claude Code`).

- [ ] **Step 1: Failing tests.**
  - `model_rules`:
    - `worker_model(Claude, None, Some("haiku")) == Some("haiku")`;
    - `worker_model(Claude, Some("opus"), Some("haiku")) == Some("opus")`;
    - `worker_model(Codex, None, Some("haiku")) == None`;
    - `worker_model(Gemini, Some("gemini-2.5-flash"), None) == Some("gemini-2.5-flash")`.
  - `start_uses_the_worker_setting`: settings row `worker_provider=codex`. A card start launches
    with `--provider codex`, and the worker row has `provider == Some("codex")`.
  - `a_running_worker_keeps_its_cli`: start on claude, set `worker_provider=gemini`, then run a
    relay (an answer to a question). The `se agent read`/`send` target is picked among agents
    with `provider_key == "claude"`. Use the lifecycle harness: one card, start, then a setting
    change, then a sync with a human comment.
  - `provider_refusal_returns_the_card`: the fake `se layout run` fails with
    `provider 'gemini' is not enabled for this workspace (validation_failed)`. The card is back in
    its column (not blocked), the dispatcher's `last_error` contains
    `Gemini CLI is not enabled in super.engineering`, and a second dispatch pass in the same
    test does not start it again until the setting changes or the backoff passes (reuse the
    existing `backoff` for `SeRefused`).
- [ ] **Step 2: Run** `cargo test --lib autopilot::`. Expected: FAIL.
- [ ] **Step 3: Implement.**
  - The display names `Claude Code`, `Codex` and `Gemini CLI` come from a new
    `Provider::cli_name()` in `domain/provider.rs`, to keep `name()` unchanged.
  - `resume.rs` and `wake_deliver.rs` relaunch with `w.provider()` and `w.model`.
- [ ] **Step 4: Run** `cargo test`. Expected: PASS.
- [ ] **Step 5: Document** the launch in BEHAVIOR.md A.2 and the dispatcher error text in A.1.8.
  Then commit `feat(workers): start workers on the chosen CLI (T-611)`.

### Task 5: Brief, actor and stop texts per CLI

**Files:**
- Modify: `templates/worker-brief.md`, `src/autopilot/brief.rs` (`BriefVars` gains `provider: Provider`)
- Modify: `src/domain/actor.rs` (`gemini` in `MACHINE_ACTORS` and in the `is_machine_actor` prefixes)
- Modify: `src/autopilot/recover_worker.rs:117` (match `format!("{}:{id}", w.provider().as_str())`)
- Modify: `src/domain/stopped.rs` (`USAGE_LINES`), `src/domain/transient.rs` (usage-limit patterns)
- Test: the tests in `brief.rs`, `actor.rs`, `stopped.rs` and `transient.rs`, and `recover_worker_tests.rs`

**Interfaces:**
- The brief renders:
  - `X-Kanban-Actor: {provider}:{card_id}`;
  - "the repo's CLAUDE.md or AGENTS.md" in both places that say CLAUDE.md;
  - the PR footer: Claude keeps
    `🤖 Generated with [Claude Code](https://claude.com/claude-code)`; Codex gets
    `🤖 Generated with Codex`; Gemini gets `🤖 Generated with Gemini CLI`.
- The co-author line:
  - Claude keeps the `Co-Authored-By: {coauthor}` instruction.
  - Codex and Gemini drop that instruction, unless `KANBAN_COAUTHOR` is set explicitly. Then it
    is kept with that value: `Config.coauthor` becomes `Option<String>`, with `None` when unset
    and `DEFAULT_COAUTHOR` applied only for Claude.
- Usage-limit lines added to `USAGE_LINES` and to the `transient` usage-limit class: the exact
  strings from the research notes appended to this plan (Codex: the `You've hit your usage limit`
  family; Gemini: its quota-exhausted messages).

- [ ] **Step 1: Failing tests.**
  - `codex_brief`: `provider: Codex` renders `X-Kanban-Actor: codex:T-012`,
    `🤖 Generated with Codex`, and no `Co-Authored-By`.
  - `claude_brief_unchanged`: the existing brief tests stay green.
  - `gemini_is_a_machine_actor`: `is_machine_actor(Some("gemini:T-1"))`.
  - `recover_matches_the_worker_prefix`: a Codex worker's block by `codex:T-1` is recovered like
    a `claude:T-1` one is today.
  - `codex_and_gemini_usage_lines_stop`: `stop_error(<each new line>)` is `Some`, and its
    `classify` class is `UsageLimit`.
- [ ] **Step 2: Run** the tests. Expected: FAIL.
- [ ] **Step 3: Implement.** The template uses `{{actor_prefix}}`, `{{pr_footer}}` and a
  `{{coauthor_step}}` sentence that renders empty for no trailer. Keep `brief.rs` under 400
  lines (move the tests to `brief_tests.rs` if needed).
- [ ] **Step 4: Run** `cargo test`. Expected: PASS.
- [ ] **Step 5: Document** the actor prefix and the stop texts in BEHAVIOR.md (A.1.4, B.1.4).
  Then commit `feat(workers): brief, actor and stop texts per CLI (T-611)`.

### Task 6: Worker log note, the CLI in `/api/agents`, and the Settings "Workers" fieldset

**Files:**
- Modify: `src/api/worker_log.rs` (a non-Claude worker gets an empty log with a note)
- Modify: `src/api/agents.rs` (each worker gets `"provider"`)
- Modify: `static/partials/settings.html`, `static/js/review-settings.js` (or create
  `static/js/worker-settings.js` if it passes about 150 lines), `static/js/agents.js`
- Test: `src/api/tests_misc.rs` (or the file with the worker log tests), `static/js/review-settings.test.js`, `static/js/agents.test.js`

**Interfaces:**
- `GET /api/tasks/{id}/worker/log` for a worker whose row provider is not Claude answers 200
  with the usual shape, no entries, and `"note": "The worker log is available for Claude Code workers only."`.
  (Add `note`. Claude's answer gains no field.)
- `/api/agents` `workers[]` gains `"provider": "claude"|"codex"|"gemini"`.
- Settings fieldset `#s-workers`, above `#s-review`:
  - `<select id="s-worker">` with options `claude` (Claude Code), `codex` (Codex) and
    `gemini` (Gemini CLI);
  - `<input id="s-worker-model" list="s-worker-models">`, with the placeholder `size table`
    for Claude and `CLI default` otherwise, and a datalist from `providers[].models` of the GET;
  - the hint `New workers start on <CLI>. Running workers keep theirs.`
  - Saving PATCHes `/api/settings/review` with `worker` and `worker_model`. When the select
    changes, the model input is emptied in the form.
- The drawer's worker row shows `Codex` or `Gemini CLI` before the model when the provider is
  not Claude.

- [ ] **Step 1: Failing tests.**
  - `log_of_a_codex_worker_has_the_note`.
  - `agents_list_the_worker_provider`.
  - JS: `worker select fills from settings and saves`; `changing worker clears the model`;
    `drawer shows the CLI for a codex worker`.
- [ ] **Step 2: Run** `cargo test` and `node --test static/js/`. Expected: FAIL.
- [ ] **Step 3: Implement**, reusing the review fieldset's markup classes and save path.
- [ ] **Step 4: Run** both. Expected: PASS.
- [ ] **Step 5: Document** the A.3.1 `provider` field and the log `note`. Then commit
  `feat(workers): worker agent in Settings and the Agents drawer (T-611)`.

### Task 7: A `day` usage window

**Files:**
- Modify: `src/domain/usage.rs` (`Reading.day`, `hold`), `src/domain/usage_forecast.rs` (`Kind::Day`)
- Test: `src/domain/usage_forecast_tests.rs`, `src/domain/usage.rs` tests

**Interfaces:**
- `Reading { five_hour, week, day: Option<Window> }`, where `Default` leaves all `None`.
- `pub const DAY_SECS: i64 = 24 * 3600`.
- `Kind::Day`:
  - its window comes from `r.day`, its length is `DAY_SECS`, and its burn span equals the
    5-hour span (`BURN_SPAN_5H`);
  - its hold is `l.hold_5h`;
  - its label in texts and `bound` is `"daily"`.
- Every `[Kind::FiveHour, Kind::Week]` loop becomes `Kind::ALL = [FiveHour, Week, Day]`.
- `hold()` checks the day after the 5-hour and the week: `held: daily usage 92% >= 90%`.
- `Forecast` gains `pub day: Option<Outlook>`.
- `readings` (the drawer chart) uses the 5-hour window, else the day window when there is no
  5-hour.

- [ ] **Step 1: Failing tests.**
  - `day_hold_uses_the_5h_limit`: `Reading{day: Some(Window{pct:92.0, resets_at: now+3600}), ..}`
    with `hold_5h=90` gives `Some("held: daily usage 92% >= 90%")`.
  - `day_forecast_and_cap`: a series of day readings with agents builds a `Forecast` with `day`
    set, `bound == Some(Kind::Day)` when it is the tightest, and a cap below the ceiling.
  - `claude_reading_has_no_day`: `parse(<existing fixture>)` gives `day == None`, and every
    existing forecast test passes unchanged.
- [ ] **Step 2: Run** `cargo test --lib domain::usage`. Expected: FAIL.
- [ ] **Step 3: Implement.** If `usage_forecast.rs` passes about 400 lines, move the `Kind`
  table into `src/domain/usage_kind.rs`.
- [ ] **Step 4: Run** `cargo test`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(usage): a daily usage window (T-611)`.

### Task 8: Codex and Gemini usage sources

**Files:**
- Modify: `src/ext/usage.rs`:
  - the `UsageSource` trait gains a default `fn parse(&self, body: &str) -> Result<Reading, String> { crate::domain::usage::parse(body) }`;
  - the curl and 0600 header-file helper moves to `pub(crate) fn curl_with_headers(cmd, scratch, url, method, headers: &[(&str, &str)], body: Option<&str>) -> Result<String, String>`, which `ClaudeUsage` then uses.
- Create: `src/ext/usage_codex.rs` (`CodexUsage`), `src/ext/usage_gemini.rs` (`GeminiUsage`)
- Create: `src/domain/usage_parse.rs` (pure: `parse_codex(body) -> Result<Reading,String>`,
  `parse_codex_rollout(line) -> Option<Reading>`, `parse_gemini_quota(body, model: Option<&str>) -> Result<Reading,String>`)
- Test: `src/ext/usage_codex_tests.rs`, `src/ext/usage_gemini_tests.rs`, and `src/domain/usage_parse.rs` tests with fixtures under `src/domain/fixtures/usage/` (create)
- Modify: `src/gemini.rs`/`src/serve.rs` only through Task 9

**Interfaces:**
- `CodexUsage::from_process(cmd, scratch)`:
  - It reads `$CODEX_HOME/auth.json`, else `~/.codex/auth.json`, and implements `UsageSource`.
  - Its `parse` is `parse_codex`.
  - When the endpoint fails or there is no ChatGPT token, `fetch` returns `Err` with one of the
    texts below. It falls back to the newest rollout file's last `token_count` line only when
    `auth.json` has ChatGPT tokens but the request fails with a network error.
- `GeminiUsage::from_process(cmd, scratch, model: Option<String>)` reads
  `~/.gemini/oauth_creds.json` and `~/.gemini/settings.json`.
- Error texts, exact:
  - `no Codex login found: log in with codex`
  - `Codex uses an API key: no plan usage to read`
  - `no Gemini login found: log in with gemini`
  - `the Gemini login has expired; it renews the next time gemini runs`
  - `Gemini uses an API key: no quota to read`
- Endpoint, headers, auth fields and response shape: see **Research notes** at the end of this
  plan. They are source-verified; use those field names exactly.

- [ ] **Step 1: Failing pure parse tests**, from fixtures built from the research notes.
  - Codex: the 5-hour and week percentages and `resets_at`.
  - Codex rollout line: the same windows.
  - Gemini: `day.pct = 100*(1-remainingFraction)` of the bucket whose `modelId` matches the
    model, else the lowest `remainingFraction`. `resets_at` comes from `resetTime`.
  - Malformed input gives `Err("unexpected usage answer")`.
- [ ] **Step 2: Failing source tests**, using the fake `Cmd` and temp dirs for the login files:
  - each error text above;
  - the token never appears in any recorded argv;
  - the header file is deleted after the call;
  - the curl URL and method match the research notes.
- [ ] **Step 3: Run** `cargo test --lib ext::usage domain::usage_parse`. Expected: FAIL.
- [ ] **Step 4: Implement.** Kanbot never refreshes a token. An expired Gemini token (`expiry_date`
  in ms at or before now) gives the expired text without calling curl.
- [ ] **Step 5: Run** `cargo test`. Expected: PASS.
- [ ] **Step 6: Document** both sources in BEHAVIOR.md A.1.6 (files read, endpoints, texts).
  Then commit `feat(usage): read Codex and Gemini plan usage (T-611)`.

### Task 9: One usage gate per CLI

**Files:**
- Create: `src/usage_gates.rs` (`UsageGates`; keep `src/usage.rs` for the single gate)
- Modify: `src/usage.rs` (refresh parses via `self.source.parse`; `public_at` adds `day`)
- Modify: `src/store/workers.rs` (`running_agents_on`)
- Modify: `src/serve.rs` (build three sources; `usage_tick` refreshes each gate in use)
- Modify:
  - `src/api/mod.rs` (`AppState.usage: Arc<UsageGates>`)
  - `src/api/agents.rs` and `src/api/usage.rs` (the worker gate's object plus `provider`/`providers`)
  - `src/api/testutil.rs` (tests build `UsageGates::claude_only(gate)`)
- Modify:
  - `src/autopilot/mod.rs` and `src/autopilot/dispatch_pace.rs` (the worker gate)
  - `src/review/queue.rs:181,271` (reviewer and fixer gates)
  - `src/review/fixture.rs`
- Test: `src/usage_gates_tests.rs` (create), `src/usage_tests.rs`, `src/api/tests_usage*.rs` (whichever covers `/api/usage`), `src/autopilot/dispatch_usage_tests.rs`, `src/review/queue_tests.rs`

**Interfaces:**
- `pub struct UsageGates { pub claude: Arc<UsageGate>, pub codex: Arc<UsageGate>, pub gemini: Arc<UsageGate> }`,
  with these functions:
  - `pub fn off() -> Arc<Self>`;
  - `pub fn claude_only(g: Arc<UsageGate>) -> Arc<Self>`;
  - `pub fn get(&self, p: Provider) -> &Arc<UsageGate>` (non-CLI providers give `claude`, but
    callers only pass CLIs);
  - `pub fn in_use(w: &WorkerSettings, r: &ReviewSettings, running: &[Provider]) -> Vec<Provider>`:
    the worker provider first, then the reviewer and fixer when they are CLIs, then the
    providers of running workers, without duplicates.
- `pub fn running_agents_on(conn: &Connection, rule_key: &str, p: Provider, reviewer: Provider) -> Result<i64>` counts:
  - running workers whose `COALESCE(provider,'claude') = p`;
  - plus running review jobs when `p == reviewer`, where `reviewer` is the job's ctx `reviewer`
    when set (`json_extract(ctx,'$.reviewer')`), else the review setting.
- `UsageGate::refresh(&self, s, agents)` is unchanged. The tick calls it once per gate in
  `in_use`, with `running_agents_on` for that provider. A gate whose provider is not in use is
  not read.
- `/api/agents` and `/api/usage` `usage`: the worker gate's object, exactly as today, plus
  `"day": {"pct","resets_at"}|null`, `"provider": "<worker provider>"` and
  `"providers": [ {same object for each other provider in use, with "provider"} ]`.
  `forecast` gains `"day"`.
- The dispatcher uses `gates.get(worker.provider)` for the hold and the cap. The review queue
  holds a job when `gates.get(reviewer).hold(&s)` or `gates.get(fixer).hold(&s)` is `Some`, and
  uses `full` on the reviewer's gate.

- [ ] **Step 1: Failing tests.**
  - `in_use_orders_and_dedupes`.
  - `running_agents_on_counts_by_provider`: 2 claude workers, 1 codex worker and 1 review with
    reviewer codex. Codex gives 2 and claude gives 2.
  - `dispatcher_waits_on_the_worker_gate`: worker codex, the codex gate's reading over its hold,
    the claude gate free. No start, and the dispatcher's hold text names the hold.
  - `claude_hold_does_not_stop_codex_workers`: the claude gate is held, the worker setting is
    codex, so a worker starts.
  - `review_waits_on_its_reviewer_gate`: reviewer gemini over its hold, so the job stays queued.
  - `usage_object_is_unchanged_for_claude_only`: with defaults, the `/api/agents` `usage` has
    exactly the old keys plus `day: null`, `provider: "claude"` and `providers: []`.
  - `usage_lists_other_providers_in_use`: reviewer codex makes `providers[0].provider == "codex"`.
- [ ] **Step 2: Run** `cargo test`. Expected: FAIL.
- [ ] **Step 3: Implement.** `serve.rs` builds `ClaudeUsage`, `CodexUsage` and
  `GeminiUsage::from_process(.., worker model when the worker agent is Gemini)`.
- [ ] **Step 4: Run** `cargo test`, then `scripts/memcheck.sh` if it runs locally without Docker
  (otherwise leave it to CI and say so in the PR). Expected: PASS.
- [ ] **Step 5: Document** A.1.6 (a gate per CLI, who waits on what) and A.3.1 (`day`,
  `provider`, `providers`). Then commit `feat(usage): one usage gate per CLI (T-611)`.

### Task 10: Usage blocks per CLI in the Agents drawer

**Files:**
- Modify: `static/js/usage.js` (render one block per provider object), `static/css/*.css` only if a new class is needed
- Test: `static/js/usage.test.js`

**Interfaces:**
- Consumes the `usage` object of Task 9. Blocks render in this order: `usage` itself (the
  worker CLI), then each `usage.providers[]`.
- The heading is `<CLI name> usage`: `Claude usage`, `Codex usage` or `Gemini CLI usage`. With
  only Claude in use, the heading is exactly `Claude usage` as today.
- Claude and Codex show the two T-596 meters. A block with `day` set and no `five_hour` shows
  one meter titled `Today`, with the same fill, hatch, hold tick and status line (the hold is
  `limits.hold_5h`).
- A block with only `error` shows the error line, as today.

- [ ] **Step 1: Failing JS tests.**
  - `renders one block per provider`.
  - `gemini block has one Today meter`.
  - `claude-only output unchanged`: the existing snapshot-style assertions pass.
- [ ] **Step 2: Run** `node --test static/js/usage.test.js`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `node --test static/js/`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(usage): usage per CLI in the Agents drawer (T-611)`.

### Task 11: Docs and final checks

**Files:**
- Modify:
  - `docs/ARCHITECTURE.md` (layout lines for `domain/worker_settings.rs`, `domain/usage_parse.rs`, `ext/usage_codex.rs`, `ext/usage_gemini.rs`, `usage_gates.rs`; and `usage.rs`: "the usage gate of one CLI")
  - `README.md` (a short "Worker agent" section: enable Codex or Gemini in super.engineering, then pick it in Settings)

- [ ] **Step 1:** Update the docs. Grep `docs/BEHAVIOR.md` for `Claude usage` and `--provider claude`
  and fix any remaining statement that is now wrong.
- [ ] **Step 2:** Run `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test && node --test static/js/`.
  Expected: all green.
- [ ] **Step 3:** Commit `docs: worker agents (T-611)`.

---

## Research notes (source-verified; used by Tasks 5 and 8)

Read from openai/codex and google-gemini/gemini-cli `main` on 2026-12-12. Nothing was checked
against a live answer (neither CLI is installed here), so parsers must be lenient: unknown
fields are ignored, and a missing optional field is not an error.

### Codex (paths under `codex-rs/`)
- **Endpoint:** `GET https://chatgpt.com/backend-api/wham/usage`, with no body
  (`backend-client/src/client/rate_limit_resets.rs`, `model-provider/src/chatgpt_base_url.rs`).
- **Headers:**
  - `Authorization: Bearer <tokens.access_token>`
  - `chatgpt-account-id: <tokens.account_id>` (omit it when null)
  - `User-Agent: codex_cli_rs` (Codex sends `codex_cli_rs/<version> (...)`; the bare prefix is enough)
- **Response:**
  ```json
  {"plan_type":"plus","rate_limit":{"allowed":true,"limit_reached":false,
   "primary_window":{"used_percent":42,"limit_window_seconds":18000,"reset_after_seconds":7200,"reset_at":1765560000},
   "secondary_window":{"used_percent":13,"limit_window_seconds":604800,"reset_after_seconds":400000,"reset_at":1765960000}}}
  ```
  - `used_percent` is a number (i32; accept f64), and `reset_at` is in unix seconds.
  - `rate_limit` and the windows can be null.
  - Map each window by `limit_window_seconds`, not by its name: up to 6 h goes to `five_hour`,
    from 6 days goes to `week`, and anything else is ignored. No window at all gives
    `Err("no usage in the answer")`.
- **auth.json** (`$CODEX_HOME/auth.json`, else `~/.codex/auth.json`):
  ```
  {"auth_mode":"chatgpt"|"apikey"|..., "OPENAI_API_KEY":string|null,
   "tokens":{"id_token":..,"access_token":..,"refresh_token":..,"account_id":string|null}|null,
   "last_refresh":"<RFC3339>"}
  ```
  - A ChatGPT login has `tokens.access_token` present.
  - `auth_mode == "apikey"`, or `OPENAI_API_KEY` set with no tokens, gives
    `Codex uses an API key: no plan usage to read`.
  - A missing or unreadable file gives `no Codex login found: log in with codex`.
- **Rollout fallback:**
  - Files are `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl` (local-time dirs); take the
    newest by path.
  - A line is `{"timestamp":..,"type":"event_msg","payload":{"type":"token_count","info":..,"rate_limits":{"primary":{"used_percent":42.0,"window_minutes":300,"resets_at":1765560000},"secondary":{"used_percent":13.0,"window_minutes":10080,"resets_at":1765960000}}}}`.
    The wrapper (`payload`) is not verified, so look for `rate_limits` at `/payload/rate_limits`,
    then `/msg/rate_limits`, then `/rate_limits`.
  - Map windows by `window_minutes` (up to 360 goes to `five_hour`, from 8640 goes to `week`).
  - Take the last line with a non-null `rate_limits`.
- **Usage-limit texts** (`protocol/src/error.rs`) use the curly apostrophe U+2019:
  `You’ve hit your usage limit.` followed by a plan-specific suffix, or
  `You’ve hit your usage limit for {limit_name}.`. Match on `hit your usage limit` for both the
  U+2019 and the ASCII apostrophe. Also `Quota exceeded. Check your plan and billing details.`

### Gemini CLI (paths under `packages/`)
- **Quota call:** `POST https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota`
  (`core/src/code_assist/server.ts`). The env `CODE_ASSIST_ENDPOINT` overrides the base.
  - Body: `{"project":"<project id>"}`.
  - Headers: `Authorization: Bearer <access_token>`, `Content-Type: application/json`,
    `User-Agent: GeminiCLI`.
  - Response: `{"buckets":[{"modelId":"gemini-2.5-pro","tokenType":"REQUESTS","remainingAmount":"87","remainingFraction":0.87,"resetTime":"2026-12-13T08:00:00Z"}]}`.
    Skip buckets without `modelId` or `remainingFraction`.
  - Compute `pct = 100 × (1 − remainingFraction)`, and take `resets_at` from `resetTime`
    (RFC 3339). The bucket is the one whose `modelId` equals the worker model, else the default
    `gemini-2.5-pro`, else the lowest `remainingFraction`. No usable bucket gives
    `Err("no usage in the answer")`.
- **Project id:**
  - From env `GOOGLE_CLOUD_PROJECT`, else `GOOGLE_CLOUD_PROJECT_ID` (an all-digit value is
    ignored).
  - Else from `POST https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist`, with body
    `{"metadata":{"ideType":"IDE_UNSPECIFIED","platform":"PLATFORM_UNSPECIFIED","pluginType":"GEMINI"}}`,
    reading the response's `cloudaicompanionProject`, a string.
  - With no project, give `Err("no Gemini Code Assist project found: run gemini once")`.
  - Keep the project id in the source after the first good answer, so that call happens once
    per process.
- **Login:**
  - `~/.gemini/oauth_creds.json` holds `access_token`, `refresh_token`, `token_type` and
    `expiry_date` (epoch **milliseconds**). It is written 0600.
  - The file is missing when Gemini keeps its login in the keychain
    (`FORCE_ENCRYPTED_FILE_ENV_VAR`). Treat that as `no Gemini login found: log in with gemini`.
- **Auth type:** `~/.gemini/settings.json` `security.auth.selectedType`. Values:
  - `oauth-personal`: read the quota;
  - `gemini-api-key`, `vertex-ai`, `gateway` or `compute-default-credentials`: give
    `Gemini uses an API key: no quota to read`;
  - missing: try the OAuth file.
- **Default model:** `gemini-2.5-pro` (`core/src/config/models.ts`). For the Settings
  suggestions, use `gemini-2.5-pro`, `gemini-3-pro-preview` and `gemini-3.5-flash`.
- **Usage-limit texts:**
  - `You have exhausted your daily quota on this model.` (`googleQuotaErrors.ts`)
  - `Usage limit reached for <model>.` (`cli/src/ui/hooks/useQuotaAndFallback.ts`)
  - Server reason `QUOTA_EXHAUSTED` (terminal). `RATE_LIMIT_EXCEEDED` and
    `MODEL_CAPACITY_EXHAUSTED` are transient (network/API class), not usage limits.
- **Terminal input:** Enter submits one line (`docs/reference/keyboard-shortcuts.md`). Large
  pastes collapse to a placeholder. `se agent send` handles the input; the relay text stays as
  it is.
