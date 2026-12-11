# Transient-failure recovery Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Kanbot retries, on its own and until the cause clears, any card that a network error, an API outage or a Claude usage/rate limit left Blocked or stuck.

**Architecture:** One pure classifier (`src/domain/transient.rs`) replaces the four error lists. One pure retry policy (extending `src/domain/retry.rs`) gives the next-try time and the comment texts. The existing executors keep their own state and ask both. Three new executors close the gaps. They keep their per-card episode state in a new `recovery` table, so a restart neither resets the back-off nor fires everything at once.

**Tech Stack:** Rust 2024, rusqlite, regex, chrono. Tests: `cargo test` with fake `Cmd` (`src/ext/fake.rs`) and throwaway SQLite stores.

**Spec:** `docs/superpowers/specs/2026-12-11-transient-recovery-design.md`. Read it, and its "Settled after the builder check" section, before any task.

## Global Constraints

- docs/BEHAVIOR.md is the contract. Each task that changes a behaviour updates its section (A.1.4, A.1.8, A.2.8 with its T-573 part, A.4) in the same commit. Existing comment texts stay unless this plan changes them.
- TDD. No source file over ~400 lines: split into sibling files (`foo_tests.rs` via `#[path]`, as the codebase does). Spawn external commands only through `src/ext/`.
- The classifier and the policy are pure functions in `src/domain/`, with no store and no clock reads. Pass `now` in.
- When the class is unclear, the answer is `Permanent`. The explicit Permanent list always wins (spec settled #8).
- Never move a card a person moved. Every recovery move passes `expected_from`. "Person" means `!is_machine_actor(actor)` (`src/domain/actor.rs`).
- Card-level retries go through the existing queues and limits. A `UsageLimit` try never fires before its reset time + 2 min, nor while the Claude usage hold (`UsageGate::hold`) is on.
- At most three kinds of recovery comment per waiting episode: the waiting comment, one per try, and a still-failing comment every 6 h.
- Before each commit: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`. Verify with an isolated `CARGO_TARGET_DIR` (memory `shared-cargo-target-stale-builds`).
- No home paths or personal names in code, docs, fixtures or commit messages. Commits as Gekkotron (memory `push-as-gekkotron`).

## Decisions this plan adds (the spec left them to the builder)

1. **State.** The new paths use a `recovery` table, added to the `V14` batch in `src/store/migrate.rs` (`CREATE TABLE IF NOT EXISTS`; the schema version stays 14). The review paths keep their own state (history for A.2.8, `rule_firings` for T-573). They gain only the cap lift, the policy delay and a 6-hourly note.
2. **Review paths do not post `↻ waiting`.** Their block comment, or the run's "try again later" line, already marks the start. They post the 6-hourly still-failing comment in place of the give-up comment when the class is recoverable.
3. **A.2.8 classes.** `review: <provider> timed out` blocks are not classified: they keep the cap of 5. A `NO_RUNNER_BLOCK` is `ApiOutage`. A `NETWORK_BLOCK` is `classify(rest)`, and a `Permanent` of kind `unknown` there counts as `Network`, because the block asserts a network error. A checkout block is `classify(rest)`.
4. **T-573 classes.** Exit 75 is recoverable: `UsageLimit` when the newest `agent:review` comment of the stay classifies as `UsageLimit`, else `ApiOutage`. Any other exit code and a spawn failure stay `Permanent`: cap 3, delays 10/20/40 min.
5. **Worker-block episodes** survive the recovery's own round trip (blocked → in progress → blocked again). A new recoverable worker block continues the episode's try count when the previous try was less than `EPISODE_GAP_SECS` = 2 h ago. Otherwise a new episode starts.
6. **Worker-stop try 1** is immediate for `Network`/`ApiOutage` (today's behaviour). Try n ≥ 2 waits `retry_delay_secs(n-1)` from the failure it answers.
7. **Comment formats** (all new):
   - waiting: `↻ waiting: <class name> — <error line>; next try <YYYY-MM-DD HH:MM> UTC`
   - try: `↻ trying again (try <n>) after: <error line>`
   - still failing: `↻ still failing: <class name> — <error line>; <n> tries since <YYYY-MM-DD HH:MM> UTC; next try <YYYY-MM-DD HH:MM> UTC`

   Class names: `network error`, `API outage`, `usage limit`. The error line is cut to 200 characters.

## Review Focus

- **A worker's prose that only mentions an error** ("tests failed after a timeout", "the API was slow"): `classify_strict` says `Permanent` and the card stays blocked. Test in Task 1 (`strict_ignores_prose`) and Task 9 (`a_prose_block_is_never_touched`).
- **A permanent wording inside a transient line** (`fatal: unable to access …: The requested URL returned error: 403`, `HTTP 403: API rate limit exceeded`): the first is `Permanent`; the second is `UsageLimit` (kind `rate_limit`), because a 403 counts as auth only without "rate limit". Task 1 table rows.
- **A restart while a card waits:** the next try keeps its time and fires once. Tests in Task 7 (`start_wait_survives_a_restart`) and Task 10 (`stop_wait_survives_a_restart`) rebuild the service on the same store file.
- **A person moves the card mid-wait, then a machine moves it back:** recovery never touches it again for that episode. Tests in Task 8 (`a_person_moved_card_is_left_alone`) and Task 9 (same name).
- **The usage reader's reset is in the past or missing** (a weekly limit, or no reading): fall back to the reset parsed from the error text, then to the back-off. Never fire at once. Task 2 test `usage_limit_falls_back_in_order`.

---

## Kanban and PRs

Five PRs, one card each, created with `kanban_create` (project `kanbot`) before PR 1 starts. Follow the board workflow: `in_progress` before editing, comments as you go, then `kanban_link(pr)` and `testing`. Never `done`.

| PR | Tasks | Card title |
|---|---|---|
| 1 | 1–3 | One transient-failure classifier and retry policy |
| 2 | 4–5 | Review retries: no cap for recoverable failures |
| 3 | 6–8 | Start failures: recover from network and se outages |
| 4 | 9 | Recover cards a worker blocked on a transient error |
| 5 | 10 | Resume a worker stopped by a usage limit or a repeated API error |

Each PR branches from the latest `origin/main`: `feat/transient-<n>-<slug>`.

---

### Task 1: The classifier

**Files:**
- Create: `src/domain/transient.rs`, `src/domain/transient_tests.rs`
- Modify: `src/domain/mod.rs` (add `pub mod transient;`)

**Interfaces:**
- Produces:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum Class { Network, ApiOutage, UsageLimit { resets_at: Option<i64> }, Permanent }
  impl Class {
      pub fn is_recoverable(self) -> bool;          // all but Permanent
      pub fn name(self) -> &'static str;            // "network error" | "API outage" | "usage limit" | "permanent"
      pub fn key(self) -> &'static str;             // "network" | "api_outage" | "usage_limit" | "permanent" (stored)
      pub fn from_key(key: &str) -> Class;          // unknown -> Permanent; UsageLimit with resets_at None
  }
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct Failure { pub class: Class, pub kind: &'static str }
  pub fn classify(text: &str) -> Failure;           // machine-produced text
  pub fn classify_strict(text: &str) -> Failure;    // worker prose: only machine-format lines count
  pub fn error_line(text: &str) -> String;          // the first matching line, else the first non-empty one; trimmed, <= 200 chars
  pub fn parse_reset(text: &str) -> Option<i64>;    // unix seconds
  ```

**The rules** (case-insensitive; regexes in `OnceLock`, as in `gh_net.rs`):
1. **Permanent wins.** If any pattern below matches the whole text, the class is `Permanent` with this kind:
   - `auth`: `bad credentials|authentication_error|permission_error|permission denied`, or an HTTP/API status 401 or 403 (`(http|status|status code|api error:?|error:?)\s*\(?40[13]\b`, `returned error: 40[13]`), but a 401/403 counts only when the text has no `rate limit`;
   - `missing_ref`: `couldn't find remote ref|is missing on the remote`;
   - `repo_denied`: `could not resolve to a repository|http 404|repository not found`;
   - `bad_request`: a status 400 in the same style, `invalid_request_error|prompt is too long`;
   - `content_filter`: `content filtering policy|violate our usage policy`;
   - `merge_conflict`: `merge conflict|conflict \(content\)|not mergeable`;
   - `test_failure`: `\btest result: failed|\btests? failed|could not compile|error\[e\d{4}\]|compilation failed`.
2. **Then the first match, in this order:**
   - `UsageLimit`:
     - kind `rate_limit`: `\b429\b|too many requests|rate[ _]limit(ed)?[ _](error|exceeded)|rate limit exceeded`;
     - kind `usage_limit`: `usage limit reached|hit your [a-z0-9 -]*limit|limit will reset|resource_exhausted|quota exceeded`;
     - `resets_at` = `parse_reset(text)`.
   - `ApiOutage`:
     - kind `overloaded`: `overloaded|\b529\b`;
     - kind `server`: `http 5\d\d`, `\b5\d\d (bad gateway|service unavailable|gateway timeout|internal server error)`, the bare phrases `bad gateway|service unavailable|gateway timeout|internal server error`, and `server_status` (moved from `stopped.rs`) on an `API Error` line;
     - kind `se`: `could not verify app instance`.
   - `Network`:
     - kind `sleep`: `went to sleep`;
     - kind `timeout`: `timed out|tls handshake timeout|i/o timeout`, plus the bare `timeout` only on a line that starts with `API Error` (settled #8);
     - kind `connection`: `connection (error|reset|refused|lost|closed)|econnreset|socket hang up|fetch failed|network error|network is unreachable|unexpected eof|broken pipe|error connecting to \S|check your internet connection|failed to connect to \S` (not git's bare `fatal: unable to access` prefix, which also fronts certificate problems and HTTP 404/407);
     - kind `dns`: `could not resolve host|no such host`;
     - kind `socket`: `could not configure socket`.
3. Otherwise `Permanent`, kind `unknown`.

`classify_strict` keeps only the lines matching one marker: `API Error`, `error connecting to`, `fatal: unable to access`, `Could not resolve host`, `HTTP 5\d\d`, `\b429\b`, `could not configure socket`, `usage limit reached`. It classifies those lines joined with `\n`. With no such line it returns `Permanent`/`unknown`.

`parse_reset`:
- `usage limit reached\|(\d{10})` gives that timestamp;
- an RFC 3339 time after `reset(s)?( at)?` gives that time;
- anything else (for example `resets 3pm`) gives `None`.

- [ ] **Step 1: Write the table-driven test** `every_wording_keeps_its_class` in `transient_tests.rs`. It must hold one row per wording below, each as `(text, expected Class key, expected kind)`:
  - Every positive string in today's tests, with its class and kind:
    - `gh_net.rs`, `network_blips_are_recognised`: `Network` or `ApiOutage`. The `HTTP 50x`/`503` rows are `ApiOutage`/`server`; the rest are `Network`.
    - `stopped.rs`, `transient_errors_have_a_kind`: the same kinds (sleep, overloaded, connection, timeout, server).
    - `se_tests.rs`, the `is_transient` positives: `Network`/`socket|connection|timeout` or `ApiOutage`/`se`.
    - `core_tests.rs`, `usage_limits_are_recognised`: `UsageLimit`. The exception is `{"type":"overloaded_error"}`, which is `ApiOutage`/`overloaded`.
    - The `limit_re` words in `ext/agent.rs`: `RESOURCE_EXHAUSTED`, `Quota exceeded`, `429`.
  - The overnight texts with expected classes:
    - `error connecting to api.github.com` → network/connection;
    - `API Error: Connection lost mid-response` → network/connection;
    - `se layout run tabs failed (4): could not configure socket: Invalid argument (os error 22)` → network/socket;
    - `Claude usage limit reached` → usage_limit/usage_limit;
    - `429 Too Many Requests` → usage_limit/rate_limit.
  - Every negative string in those four tests: `Permanent`. The kind is `auth`, `repo_denied`, `bad_request`, `content_filter`, `merge_conflict` or `unknown`, as the rules say.
  - Settled #8 rows:
    - `fatal: unable to access 'https://github.com/o/r/': The requested URL returned error: 403` → permanent/auth;
    - `HTTP 403: API rate limit exceeded` → usage_limit/rate_limit;
    - `fatal: couldn't find remote ref feat/x` → permanent/missing_ref;
    - `test result: FAILED. 3 passed; 1 failed` → permanent/test_failure;
    - `the build timeout was raised` → permanent/unknown (bare timeout, not on an API Error line);
    - `API Error: Request timeout` → network/timeout.

  Also write:
  - `strict_ignores_prose`: `classify_strict("Blocked: tests failed after a timeout")` and `classify_strict("the API was slow, so I stopped")` are `Permanent`, while `classify_strict("Blocked.\nAPI Error: Connection error.\nWill retry")` is `Network`.
  - `reset_times_are_read`:
    - `parse_reset("Claude AI usage limit reached|1765450800") == Some(1765450800)`;
    - `parse_reset("limit will reset at 2026-12-11T15:00:00Z") == Some(1765465200)`;
    - `parse_reset("resets 3pm") == None`.
  - `error_line_is_the_matching_line`: for `"I stopped.\nAPI Error: 529 overloaded\nbye"` it gives `"API Error: 529 overloaded"`, and a 300-char line comes back cut to 200 chars.
- [ ] **Step 2:** Run `cargo test transient::` and expect a compile failure (the module is missing).
- [ ] **Step 3:** Implement `src/domain/transient.rs` per the rules above.
- [ ] **Step 4:** Run `cargo test transient::` and expect PASS.
- [ ] **Step 5:** Commit `feat(transient): one classifier for failure text`.

### Task 2: The retry policy

**Files:**
- Modify: `src/domain/retry.rs` (keep `MAX_RETRIES` and `retry_delay_secs` as they are; add below; move the tests to `retry_tests.rs` if the file passes ~200 lines)

**Interfaces:**
- Consumes: `Class` (Task 1).
- Produces:
  ```rust
  pub const USAGE_RESET_GRACE_SECS: i64 = 120;
  pub const STILL_FAILING_SECS: i64 = 6 * 3600;
  pub const EPISODE_GAP_SECS: i64 = 2 * 3600;
  /// When try `attempt` (1-based) is due after a failure at `failed_at`.
  pub fn next_try_at(class: Class, attempt: u32, failed_at: DateTime<Utc>, usage_reset: Option<DateTime<Utc>>) -> DateTime<Utc>;
  pub fn note_due(noted_at: DateTime<Utc>, now: DateTime<Utc>) -> bool;   // now - noted_at >= STILL_FAILING_SECS
  pub fn waiting_comment(class: Class, error_line: &str, next_at: DateTime<Utc>) -> String;
  pub fn try_comment(attempt: u32, error_line: &str) -> String;
  pub fn still_failing_comment(class: Class, error_line: &str, tries: u32, since: DateTime<Utc>, next_at: DateTime<Utc>) -> String;
  ```
`next_try_at`:
- the base is `failed_at + retry_delay_secs(attempt)`;
- for `UsageLimit` the result is `max(base, reset + USAGE_RESET_GRACE_SECS)`, where `reset = usage_reset.filter(|r| r > failed_at).or(class resets_at as DateTime)`; with neither it is just `base`;
- `Network` and `ApiOutage` have no cap (the 60-min ceiling of `retry_delay_secs` is the only limit).

The comment texts follow Decision 7.

- [ ] **Step 1: Write the tests:**
  - `backoff_has_no_cap`: `next_try_at(Network, n, t0, None) - t0` in minutes for n = 1..=8 is `[5,10,20,40,60,60,60,60]`.
  - `usage_limit_waits_for_the_reset`: with `UsageLimit{resets_at: None}`, attempt 1, `failed_at = t0` and `usage_reset = Some(t0 + 3h)`, the result is `t0 + 3h + 2min`.
  - `usage_limit_falls_back_in_order`:
    - `usage_reset = Some(t0 - 1h)` and text `resets_at = Some(t0+1h)` give `t0+1h+2min`;
    - with both `None`, the result is `t0+5min`.
  - `still_failing_every_six_hours`: `note_due` is false at 5h59m and true at 6h.
  - `comment_texts`: assert the exact strings for a fixed `t0 = 2026-12-11T10:00:00Z`, for example `waiting_comment(Network, "error connecting to api.github.com", t0+5min) == "↻ waiting: network error — error connecting to api.github.com; next try 2026-12-11 10:05 UTC"`.
- [ ] **Step 2:** Run `cargo test domain::retry` and expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test domain::retry` and expect PASS.
- [ ] **Step 5:** Commit `feat(retry): one policy for card-level retries`.

### Task 3: Move the four lists onto the classifier

**Files:**
- Modify:
  - `src/ext/gh_net.rs`: delete the regex. Keep `NET_RETRY_PAUSES`, and keep `is_network_error` as `matches!(classify(t).class, Network | ApiOutage)`. Its tests stay.
  - `src/ext/se_errors.rs`: `is_transient` becomes `matches!(classify(e).class, Network | ApiOutage)`. `is_refusal`, `is_unreachable` and `is_timeout` stay as they are.
  - `src/domain/stopped.rs`: `transient_kind(e)` becomes `Some(f.kind)` when `classify(e)` is `Network | ApiOutage`, else `None`. Delete `server_status` (it moved). `UsageLimit` stays `None` here until Task 10.
  - `src/review/core.rs`: delete `usage_limit_re`. `is_usage_limit(t)` becomes `f.class` is `UsageLimit` or `f.kind == "overloaded"` (this keeps the review's exit 75 on `overloaded_error`).
  - `src/ext/agent.rs`: delete `limit_re`. `is_limit` becomes `core::is_usage_limit`.
  - `docs/BEHAVIOR.md` A.4: one paragraph saying that every transient check uses the classifier in `domain/transient.rs`, with the Permanent list.
  - `docs/ARCHITECTURE.md`: the module list gains `transient.rs`.
- Leave alone: `src/selfupdate/hold.rs`. It calls `is_network_error` and keeps its own git/cargo patterns, which are outside the spec's four lists.

**Interfaces:**
- Consumes: `classify`, `Class`, `Failure` (Task 1). The public names above keep their signatures, so no caller changes.

- [ ] **Step 1:** Run `cargo test` before touching anything and note the count (the baseline).
- [ ] **Step 2:** Make the changes above.
- [ ] **Step 3:** Run `cargo test`: every existing test passes unchanged, among them `gh_net`, `stopped`, `se_tests`, `core_tests`, `agent_tests`, `selfupdate::hold` and `network_tests`. A test that now fails is a wording that lost its class: fix the classifier, never the old test, unless the test asserts a wording the spec reclassifies (only settled #8 does that; name it in the commit message).
- [ ] **Step 4:** Run fmt, clippy and the tests, with an isolated `CARGO_TARGET_DIR`.
- [ ] **Step 5:** Commit `refactor(transient): the four error lists ask the classifier`. Push, open PR 1, link it on its card, move the card to `testing`, and watch CI (memory `ci-macos-runner-flake`).

### Task 4: A.2.8: no cap for recoverable blocks

**Files:**
- Modify: `src/review/retry.rs`, `src/review/retry_tests.rs`, `docs/BEHAVIOR.md` A.2.8

**Interfaces:**
- Consumes: `classify`, `Class` (Task 1); `retry_delay_secs`, `note_due`, `still_failing_comment` (Task 2).
- Produces:
  - `fn block_class(comment: &str) -> Class` (private; Decision 3);
  - `Plan::Retry` gains a `capped: bool` field;
  - `retry_comment(reason: &str, attempt: u32, capped: bool) -> String`. It keeps today's text when capped, and gives `review: retrying after a transient failure (<reason>), attempt N` when not.
  - `Plan` gains a `Note { reason: String, tries: u32, since: String }` variant: the 6-hourly still-failing comment.

`plan()` changes:
- When `block_class` is recoverable, `done >= MAX_RETRIES` no longer gives up: it retries.
- Before a `Retry` of a recoverable episode with `done >= 1`, if no comment starting with `↻ still failing` by `agent:review` exists in the last 6 h (the hourly retry comments must not count, or the note never fires), and the episode's first block is ≥ 6 h old, the first sweep posts the note (`Plan::Note`), and the same sweep then goes on to the retry.

Keep the `transient_block` candidate list as it is. Only the cap depends on the class.

- [ ] **Step 1: Write the tests in `retry_tests.rs`:**
  - `a_network_block_retries_past_five`: 7 earlier retries plus a block `review: network error: error connecting to api.github.com` give `Plan::Retry { attempt: 8, capped: false, .. }`, and the due time is block ts + 60 min.
  - `a_runner_outage_retries_past_five`: the same with `NO_RUNNER_BLOCK`.
  - `a_timeout_block_still_gives_up_after_five`: `review: claude timed out` with 5 retries gives `Plan::GiveUp`.
  - `a_permanent_checkout_block_still_gives_up`: `review: could not check out the PR branch: HTTP 401: Bad credentials` with 5 retries gives `GiveUp`.
  - `uncapped_retry_comment_has_no_total`: assert the exact string.
  - `still_failing_is_noted_every_six_hours`: an episode whose first block is 6h05m old with no note gives `Note`; with a note 1 h old it gives no note.
  - A lifecycle test on the service (use the `retry_tests.rs` fixture): a card blocked by `review: network error: …` and retried 6 times is moved back to Testing a 7th time.
- [ ] **Step 2:** Run `cargo test review::retry` and expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test review::` and expect PASS.
- [ ] **Step 5:** Update BEHAVIOR.md A.2.8:
  - the cap is lifted for recoverable classes (with Decision 3's class per block kind);
  - the uncapped comment text;
  - the still-failing comment.
- [ ] **Step 6:** Commit `feat(review): retry recoverable blocks with no cap`.

### Task 5: T-573: no cap for "try again later"

**Files:**
- Modify: `src/review/again.rs`. It is already 416 lines: first move `Step`, `plan_again` and `next_retry` into a new `src/review/again_plan.rs` as a pure refactor commit. Also modify `src/review/again_tests.rs` and `docs/BEHAVIOR.md` (the T-573 part of A.2.8).
- Add the `rule_firings` key `AGAIN_NOTED_KEY = "builtin:review-again-noted"` (anchor = stay, fired_at = the last note).

**Interfaces:**
- Consumes: Task 1 and Task 2; `self.usage` (`UsageGate`, already on `ReviewService`); `UsageGate::five_hour_resets_at` (below).
- Produces:
  - `fn again_class(c: &Connection, id: &str, stay: &str, tail: &str) -> Result<Class>` (Decision 4);
  - `again_comment(k: u32, capped: bool, reason: &str) -> String`. When uncapped it gives `review: trying again (k) after: <reason>`; the capped text is unchanged;
  - `UsageGate::five_hour_resets_at(&self) -> Option<i64>` in `src/usage.rs`: the `five_hour.resets_at` of the last fresh reading. A test goes in `usage_tests.rs`.

Changes:
- `next_retry` has no upper bound for a recoverable class: it returns the first k ≥ 1 with no `<stay>#<k>` row.
- The due test becomes `now >= next_try_at(class, k, ended, usage_reset)` for a recoverable class; it keeps `waited >= again_delay_secs(k)` for `Permanent`.
- `GiveUp` happens only for `Permanent`.
- Before queueing a recoverable retry, if the stay is ≥ 6 h old and `AGAIN_NOTED_KEY` for the stay is missing or ≥ 6 h old, post `still_failing_comment` (actor `agent:review`) and record the key.

- [ ] **Step 1: Write the tests:**
  - `exit_75_is_retried_every_hour_for_three_hours`: drive `try_again_ended_runs_at` with a fake clock. Each retry ends 75 again, through the fixture's job finish. Assert:
    - retries at +5, +15, +35, +75, +135 and +195 min from the first end;
    - none of them is a give-up comment;
    - one `↻ still failing` comment only after 6 h. Extend the drive to 6h10m to check it.
  - `a_crash_still_gives_up_after_three`: exit 1 three times gives the unchanged give-up comment.
  - `a_spawn_failure_still_counts`: the T-577 test stays green as it is.
  - `a_usage_limit_run_waits_for_the_reset`: the stay's last review comment is `review: Claude usage limit reached, click Review & merge to retry`, and the fake usage reading has a reset at +2 h. Nothing is queued before +2h02m, and one retry is queued after.
- [ ] **Step 2:** Run `cargo test review::again` and expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test` and expect PASS.
- [ ] **Step 5:** Update the BEHAVIOR.md T-573 part: the recoverable classes, the uncapped text, the policy delays, the reset wait and the noted key.
- [ ] **Step 6:** Commit, push, open PR 2, then the board and CI steps as in Task 3.

### Task 6: The `recovery` table

**Files:**
- Modify: `src/store/migrate.rs` (append to `V14`), `src/store/schema.sql` only if it lists the v14 tables too (check), `src/store/mod.rs` (`pub mod recovery;`)
- Create: `src/store/recovery.rs`, `src/store/recovery_tests.rs`

```sql
CREATE TABLE IF NOT EXISTS recovery (
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    episode     TEXT NOT NULL,
    class       TEXT NOT NULL,
    tries       INTEGER NOT NULL DEFAULT 0,
    error       TEXT NOT NULL,
    started_at  TEXT NOT NULL,
    next_at     TEXT,
    noted_at    TEXT NOT NULL,
    pending     INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (task_id, path)
);
```

**Interfaces:**
- Produces:
  ```rust
  pub const PATH_START: &str = "start";
  pub const PATH_WORKER_BLOCK: &str = "worker_block";
  pub const PATH_WORKER_STOP: &str = "worker_stop";
  #[derive(Debug, Clone, PartialEq, Eq, Default)]
  pub struct Episode { pub task_id: String, pub path: String, pub episode: String, pub class: String,
      pub tries: u32, pub error: String, pub started_at: String, pub next_at: Option<String>,
      pub noted_at: String, pub pending: bool }
  pub fn get(c: &Connection, task_id: &str, path: &str) -> Result<Option<Episode>>;
  pub fn list(c: &Connection, path: &str) -> Result<Vec<Episode>>;
  pub fn put(tx: &Connection, e: &Episode) -> Result<()>;            // upsert
  pub fn end(tx: &Connection, task_id: &str, path: &str) -> Result<bool>;
  /// A recoverable failure seen at `now` in episode `episode`. A missing row, or a row of
  /// another episode when `continue_from` is false, starts a new one (tries 0, waiting
  /// comment). Otherwise (same episode, or `continue_from`) the row takes `episode`, keeps
  /// `tries`, next_at moves to next_try_at(class, tries + 1, now, usage_reset), and the
  /// still-failing comment is posted when note_due(noted_at, now). Comments are posted here
  /// with `actor`. Returns the row.
  pub fn failed(tx: &Connection, task_id: &str, path: &str, episode: &str, continue_from: bool,
      f: Failure, error_line: &str, now: DateTime<Utc>, usage_reset: Option<DateTime<Utc>>,
      actor: &str) -> Result<Episode>;
  /// A try was made: tries + 1, next_at = None, pending = `pending`.
  pub fn tried(tx: &Connection, task_id: &str, path: &str, pending: bool) -> Result<()>;
  /// Whether a person (not is_machine_actor) moved the card after `since`.
  pub fn person_moved_since(c: &Connection, task_id: &str, since: &str) -> Result<bool>;
  ```
`failed` sets `next_at = next_try_at(class, tries + 1, now, usage_reset)`, the class key from `f.class.key()`, and `error = error_line`.

- [ ] **Step 1: Write the tests** (throwaway store from `store/testutil.rs`):
  - `failed_starts_an_episode_with_one_waiting_comment`;
  - `a_second_failure_moves_next_at_without_a_comment`;
  - `a_failure_six_hours_on_posts_still_failing`;
  - `another_episode_starts_over`;
  - `a_continued_episode_keeps_its_tries` (`continue_from: true`);
  - `tried_counts_and_clears_next_at`;
  - `end_deletes`;
  - `rows_survive_a_reopen` (open the store again on the same file);
  - `person_moved_since_ignores_machines` (a move by `autopilot` or `claude:T-1` is false, by `user` true);
  - in `migrate_later_tests.rs`, `a_v14_database_gains_the_recovery_table`.
- [ ] **Step 2:** Run `cargo test store::recovery` and expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test store::` and expect PASS.
- [ ] **Step 5:** BEHAVIOR.md: add the `recovery` table to the B.1.2 table list (schema v14) with one line per column.
- [ ] **Step 6:** Commit `feat(store): a recovery table for waiting episodes`.

### Task 7: Recoverable start failures don't strike

**Files:**
- Modify: `src/autopilot/start.rs` (`start_failed`, `block_half_started`, `record_started`), `src/autopilot/dispatch.rs` (the skip check in the loop), `src/autopilot/start_retry_tests.rs`, `src/autopilot/dispatch_backoff_tests.rs`, `docs/BEHAVIOR.md` A.1.8 step 4

**Interfaces:**
- Consumes: `classify`, `error_line` (Task 1); `recovery::{failed, end, list, PATH_START}` and `person_moved_since` (Task 6); `ctx.usage.five_hour_resets_at()` (Task 5).

Changes:
- **`start_failed`**: when `classify(&error)` is recoverable, it calls `recovery::failed(tx, card, PATH_START, "start", false, …, AUTOPILOT_ACTOR)` and `abandon(..., None)`, with no `could not start` comment and no `backoff.record_failure`. It returns `Start::Failed`. A `Permanent` error: `recovery::end`, then today's strikes, unchanged.
- **`block_half_started`**: when the error is recoverable, it also calls `recovery::failed(..., PATH_START, "start", false, …)` in the block's transaction. The block comment is unchanged.
- **`record_started`**: `recovery::end(tx, card, PATH_START)` in its transaction.
- **dispatch loop**: once per pass, read `recovery::list(PATH_START)` into a map.
  - Skip a non-forced candidate whose row has `next_at > now`, unless `person_moved_since(card, row.started_at)`. In that case `end` the row and go on.
  - A forced start ignores the row.

- [ ] **Step 1: Write the tests:**
  - `a_socket_error_never_strikes`: 5 starts in a row fail with `could not configure socket`, the fake clock moves past each `next_at`, and the card is back in Approved each time, never Blocked. It gets one `↻ waiting` comment and no `could not start a worker` comment.
  - `start_wait_survives_a_restart`: after one failure, build a new `Ctx` on the same store with a fresh in-memory `Backoff`. The card is still skipped until `next_at`.
  - `a_permanent_error_still_blocks_on_the_third`: `se worktree create failed (3): worktree has uncommitted changes` three times gives today's block.
  - `a_started_card_ends_the_episode`: after a recoverable failure, a successful start removes the row.
  - `a_person_move_ends_the_wait`: a `user` move approved→analyst→approved after the failure lets the next pass start it at once.
  - Acceptance row 2, `a_45_minute_se_outage_never_blocks`: the fake `se` fails every create with the socket error for 45 fake minutes, then succeeds. The card starts on the first pass after 45 min whose `next_at` has passed (tries at about +5, +15, +35, then +75), and it is never Blocked.
- [ ] **Step 2:** Run `cargo test autopilot::` and expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test autopilot::` and expect PASS.
- [ ] **Step 5:** BEHAVIOR.md A.1.8 step 4: recoverable start failures, the persistent wait, and the episode's end.
- [ ] **Step 6:** Commit `feat(autopilot): recoverable start failures wait instead of striking`.

### Task 8: "Could not start" blocks go back to Approved

**Files:**
- Create: `src/autopilot/recover.rs`, `src/autopilot/recover_tests.rs`
- Modify: `src/autopilot/mod.rs` (`mod recover;`), `src/autopilot/dispatch.rs` (`run_dispatch` calls the sweep just before `resume::resume_gone`, and the summary lists the ids like `resumed`), `docs/BEHAVIOR.md` A.1.8

**Interfaces:**
- Consumes: Task 1, Task 2 and Task 6.
- Produces:
  ```rust
  /// The cards a start block left Blocked on a recoverable error, moved back to Approved
  /// once their try is due. Never fails.
  pub fn recover_start_blocks(ctx: &Ctx, now: DateTime<Utc>) -> Vec<String>;
  /// The error of an autopilot start block, from its comment: the text after
  /// `autopilot: could not start a worker: `, `autopilot: could not start a worker 3 times in a row: `
  /// or `… was created but the worker did not start: `.
  fn start_block_error(comment: &str) -> Option<&str>;
  ```

The sweep does nothing while `automation_paused` is set. Candidates are cards in `blocked`, not archived, whose latest move into `blocked` has actor `autopilot` and a start-block comment whose error `classify` calls recoverable.
- If there is no `PATH_START` row, call `recovery::failed` (`episode` `"start"`, `continue_from: false`, `now` = the block's ts). This covers older blocks.
- When `next_at <= now` (and, for `UsageLimit`, `ctx.usage.hold(&settings).is_none()`):
  - in one transaction: `task_ops::move_to(card, "approved", AUTOPILOT_ACTOR, Some(&try_comment(tries+1, line)), None, Some("blocked"))`, then `recovery::tried(.., false)`;
  - a `Conflict` means someone moved it: `end` the row.
- A `Permanent` start block is left alone (and `end` any row).

The dispatcher then starts the card normally. `launch` reuses an existing worktree of that name, so a half-started card gets no second worktree.

- [ ] **Step 1: Write the tests:**
  - `a_half_started_socket_block_returns_to_approved`: block made by `block_half_started` with `could not configure socket`; nothing at +4 min; Approved at +5 min with `↻ trying again (try 1) after: …`.
  - `an_old_three_strike_block_with_a_network_error_returns`;
  - `a_permanent_start_block_stays`;
  - `a_person_moved_card_is_left_alone`: a person moved the card to Blocked themselves, so the latest block move is by `user`.
  - `the_restarted_card_reuses_its_worktree`: the fake `se` sees a `worktree create` conflict, then `workspace list` finds the existing one, and the launch goes there.
- [ ] **Step 2:** Run `cargo test autopilot::recover` and expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test` and expect PASS.
- [ ] **Step 5:** BEHAVIOR.md A.1.8: the recovery of start blocks.
- [ ] **Step 6:** Commit, push, open PR 3, then the board and CI steps.

### Task 9: Worker-made blocks

**Files:**
- Modify:
  - `src/autopilot/recover.rs`. If it passes ~400 lines, put this sweep in `src/autopilot/recover_worker.rs`.
  - `src/autopilot/dispatch.rs`: call the sweep next to `recover_start_blocks`.
  - `src/domain/stopped.rs`: add `block_resume_prompt`.
  - `src/autopilot/plan.rs` and `src/autopilot/sync.rs`: the pending resume.
  - `docs/BEHAVIOR.md` A.1.4 and A.1.8.

**Interfaces:**
- Consumes: `classify_strict`, `error_line` (Task 1); policy (Task 2); `recovery::*` with `PATH_WORKER_BLOCK` (Task 6).
- Produces:
  ```rust
  pub fn recover_worker_blocks(ctx: &Ctx, now: DateTime<Utc>) -> Vec<String>;
  /// stopped.rs
  pub fn block_resume_prompt(status: &str, error_line: &str) -> String;
  // "Your card was blocked on a transient error (<error line>) and is back in <status>. Check git status first, then carry on with the task."
  /// plan.rs: Snapshot gains
  pub block_resume: Option<String>,   // the error line, when the card's PATH_WORKER_BLOCK row is pending
  /// plan.rs: Send gains
  pub block_resume: bool,             // once delivered, sync.rs clears `pending`
  ```

The sweep (nothing while `automation_paused` is set):
- **Candidates:** cards in `blocked`, not archived, whose latest move into `blocked` has an actor starting with `claude:` and `from_status` in `analyst | in_progress` (settled #7), and whose own comment `classify_strict` calls recoverable.
- **Rows:** the row's `episode` is the block's history id.
  - A row of another block id whose last try is < `EPISODE_GAP_SECS` old continues the episode: call `failed` with the new id and `continue_from: true`, which keeps `tries`.
  - Otherwise a new episode starts.
- **When due** (and, for `UsageLimit`, no usage hold): in one transaction, `move_to(card, from_status, AUTOPILOT_ACTOR, Some(try_comment), None, Some("blocked"))` and `tried(.., pending = true)`.
- **The worker:** the existing re-open (T-413, `reopen_returned` in the sync) makes the worker `running`. `process_card` reads the row, and when `pending` it sets `snap.block_resume`. `plan_waiting` (idle, running, no question) then sends `block_resume_prompt(status label, line)`, with the human's comments appended as today's `RESUME_PROMPT` combination does. Once the send is delivered, `execute` sets `pending = false`.
- **The episode ends** (`end` the row; the sweep checks the `PATH_WORKER_BLOCK` rows each pass) when:
  - the card is in a status other than `blocked | analyst | in_progress`;
  - a person moved the card after `started_at`;
  - its latest worker block classifies `Permanent`.

- [ ] **Step 1: Write the tests:**
  - Acceptance row 1, `a_worker_network_block_returns_and_is_resumed`:
    - a `claude:T-1` block from `in_progress` with `Blocked: API Error: Connection error.` gets one `↻ waiting` comment;
    - at +5 min the card is In progress with `↻ trying again (try 1) after: API Error: Connection error.`;
    - the next sync pass (fake `se`: agent idle) sends `block_resume_prompt("In progress", …)` once, and `pending` is cleared.
  - `a_second_block_within_two_hours_continues_the_backoff`: the try after the second block is due at +10 min.
  - `a_prose_block_is_never_touched`: `Blocked: tests failed after a timeout`.
  - `a_block_from_testing_is_left_alone`.
  - `a_person_moved_card_is_left_alone`: after the waiting comment a `user` moves it to Analyst and back to Blocked. The row ends and nothing moves it.
  - Acceptance row 7, `a_card_a_person_blocked_is_never_touched`: a `user` block with `API Error: Connection error.`.
  - `a_person_comment_does_not_end_the_wait`: a `user` comment mid-wait keeps the row, and the comment is relayed with the resume.
- [ ] **Step 2:** Run `cargo test autopilot::` and expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test` and expect PASS.
- [ ] **Step 5:** Update BEHAVIOR.md: A.1.8 (the worker-block recovery) and A.1.4 (the block resume prompt).
- [ ] **Step 6:** Commit, push, open PR 4, then the board and CI steps.

### Task 10: Workers stopped by a usage limit or the same API error again

**Files:**
- Modify:
  - `src/domain/stopped.rs`: `stop_error` replaces `api_error` at its call sites; keep `api_error` only if other callers use it.
  - `src/autopilot/plan.rs`: `plan_waiting`. If plan.rs passes ~400 lines, move `plan_waiting` and its helpers to `src/autopilot/plan_wait.rs`.
  - `src/autopilot/sync.rs`: read and write the row, and fill the usage view.
  - `src/autopilot/plan_tests.rs`, `src/autopilot/sync_outage_tests.rs` (or a new `sync_stop_tests.rs`).
  - `docs/BEHAVIOR.md` A.1.4.

**Interfaces:**
- Consumes: `classify`, `error_line` (Task 1); `next_try_at`, `note_due`, the comments (Task 2); `recovery::Episode`, `PATH_WORKER_STOP` (Task 6); `UsageGate::five_hour_resets_at`, `UsageGate::hold` (Task 5).
- Produces:
  ```rust
  /// stopped.rs: the line a stopped worker ended on: its first non-empty line, when it starts
  /// with `API Error`, or when it is a usage-limit line (classify = UsageLimit and it starts with
  /// `Claude AI usage limit reached`, `Claude usage limit reached`, `You've hit your` or `You have hit your`).
  pub fn stop_error(text: &str) -> Option<&str>;
  /// plan.rs
  pub struct UsageView { pub resets_at: Option<DateTime<Utc>>, pub held: bool }
  // Snapshot gains: pub stop_episode: Option<Episode>, pub usage: UsageView, pub moved_at: String
  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum EpisodeChange { Keep, Put(Episode), End }
  // Actions gains: pub episode: EpisodeChange
  ```

The `plan_waiting` rules replace today's `m.resumed` kind check. Keep writing `m.resumed = Some(kind)` on each resume, so the memo stays readable.
- **No episode:** the worker finished a turn (a question, or idle with no `stop_error`) → `End`. A `Permanent` stop error → `End`, no resume.
- **A recoverable stop error is "fresh"** when there is no row, the row's `episode` differs from `snap.moved_at`, or `m.last_state` is not `idle` (the worker ran since the last pass). On a fresh failure:
  - a new episode gets `next_at` = now when the class is not `UsageLimit` (Decision 6), else `next_try_at(class, 1, now, usage.resets_at)`, and a `↻ waiting` comment. It goes in `acts.comments`, posted by the sync with its actor;
  - a continuing episode gets `next_at = next_try_at(class, tries, now, usage.resets_at)` (try n waits `retry_delay_secs(n-1)`), plus the still-failing comment when `note_due`.
- **Resume** when `next_at <= now` and (`class != UsageLimit` or `!usage.held`): send `RESUME_PROMPT` (combined with the human's comments as today), `tries + 1`, `next_at = None`.
- **`execute`** applies `acts.episode` after the send: `recovery::put` or `end`.
- **Settled #5:** a usage-limit stop counts toward neither the gone-worker cap (`resume.rs` counts only its own comments) nor the start back-off. A test pins it.
- The status detail for an idle worker uses `stop_error` in place of `api_error`.

- [ ] **Step 1: Write the tests:**
  - Pure, in `plan_tests.rs`:
    - `the_same_error_twice_is_resumed_twice`: two `API Error: Connection error.` stops, with a working pass between them: resume 1 at once, resume 2 at failure + 5 min;
    - `a_usage_limit_waits_for_the_reset`: `Claude AI usage limit reached|<t0+3h>` with `usage.resets_at = t0+3h`: no send at t0+3h01m, send at t0+3h02m;
    - `a_usage_limit_waits_for_the_hold`: due, but `usage.held` → no send;
    - `a_permanent_stop_is_never_resumed`: `API Error: 401 authentication_error` → `End`, no send;
    - `a_finished_turn_ends_the_episode`.
  - Acceptance row 3, through the sync with fake `se` and a fake usage source: `a_worker_stopped_on_a_usage_limit_resumes_after_the_reset`.
  - Acceptance row 4: `the_same_kind_twice_is_resumed_twice` through the sync.
  - `stop_wait_survives_a_restart`: a new `Ctx` on the same store keeps `next_at`.
  - `a_usage_stop_does_not_count_as_a_gone_resume`.
- [ ] **Step 2:** Run `cargo test autopilot::` and expect FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test` and expect PASS.
- [ ] **Step 5:** BEHAVIOR.md A.1.4: the resume rules (usage limit, repeat, policy, waiting/still-failing comments). Remove "once per kind of error in a row".
- [ ] **Step 6:** Commit, push, open PR 5, then the board and CI steps.

## Acceptance map

| Spec acceptance | Test |
|---|---|
| Classifier table over the four lists and the overnight texts | Task 1 `every_wording_keeps_its_class` |
| A worker blocks on a network error → back to In progress, resumed | Task 9 `a_worker_network_block_returns_and_is_resumed` |
| A launch fails during a 45-min `se` outage → Approved, started, never blocked | Task 7 `a_45_minute_se_outage_never_blocks` |
| A worker stops on a usage limit → resumed at reset + 2 min | Task 10 |
| The same API error twice → resumed twice | Task 10 |
| "Try again later" for 3 h → retried every 60 min | Task 5 `exit_75_is_retried_every_hour_for_three_hours` |
| A permanent error → no retry | Task 4 (timeout and auth), Task 8, Task 9 (prose), Task 10 (401) |
| A card a person blocked → never touched | Task 9 `a_card_a_person_blocked_is_never_touched` |
| A restart mid-wait keeps the next try | Task 7 and Task 10 `*_survives_a_restart` |
| BEHAVIOR.md sections updated | Tasks 3–10 |
