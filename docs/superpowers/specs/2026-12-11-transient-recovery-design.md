# Transient-failure recovery: one classifier, one retry policy

Status: draft for approval · 2026-12-11

## Intent

When a network error, an API outage (GitHub, the Claude API, super.engineering) or a
Claude usage/rate limit leaves a card **Blocked** or **stuck** (a stopped worker, a review
that ended "try again later"), Kanbot retries it on its own until the cause clears, so
the board keeps moving overnight without a person clicking.

**Why now.** On the night of 2026-12-10, one 2-minute network blip (22:02–22:04Z) and a
macOS runner outage stranded six cards for 4–10 hours: T-521, T-532, T-551, T-558 and T-561
in Testing, and T-566 in Analyst. Each fix that night (T-569, T-573, T-580) added one more
error wording to one of four separate lists. The next new wording would strand a card again.

## Goals

1. **One classifier** for failure text: `Network`, `ApiOutage`, `UsageLimit { resets_at }`,
   or `Permanent`. It replaces the four lists that exist today:
   - `ext/gh_net.rs` `is_network_error`
   - `domain/stopped.rs` `transient_kind`
   - `ext/se_errors.rs` `is_transient`
   - `review/core.rs` `is_usage_limit` (and its copy in `ext/agent.rs`)
2. **One retry policy** for the recoverable classes:
   - when the next try is due: back-off 5, 10, 20, 40 min, then every 60 min;
   - a `UsageLimit` waits until its reset time (+2 min), whatever the back-off says;
   - `Network`/`ApiOutage` are retried for as long as the failure stays in those classes.
     There is no try cap; the 60-min ceiling is the only limit.
3. **Every existing retry path keeps its executor** and asks the shared classifier and
   policy instead of its own list:
   - the worker resume after an API error;
   - the review's retry of Blocked cards (A.2.8);
   - the "try again later" retry (T-573);
   - the dispatch launch retry and the start back-off;
   - the gh call retries.
4. **Three new paths** close the gaps found on main:
   - **A worker that blocks its own card** (actor `claude:T-…`) with a comment that
     classifies as recoverable: after the back-off, the card goes back to the status it
     was blocked from (In progress or Analyst), with `expected_from="blocked"`. That
     wakes the released worker (existing behaviour, T-413), and the resume prompt is
     relayed.
   - **"Could not start a worker" blocks** (autopilot `start.rs:306/314`) whose error
     classifies as recoverable: the card goes back to Approved after the back-off. These
     attempts don't count toward the 3-strikes start back-off.
   - **A worker stopped on a usage/rate limit**: it gets the resume prompt once the
     limit resets.
5. **The same kind of error twice in a row** is resumed again, on the policy's back-off.
   Today `plan.rs:260` never resends the same kind.
6. **Visible and quiet.** One comment when a card starts waiting
   (`↻ waiting: <class> — <first error line>; next try <time>`), one when a try is made
   (existing wording where there is one), and one every 6 h while it keeps failing.
   Nothing else.

## Non-goals

- A stall detector for a worker idle for hours with no error (a separate card if wanted).
- Changing the gone-worker resume (5 resumes, then Blocked "worker is gone"), worktree
  cleanup retries, or the sync PR lookup (it already keeps the last known values).
- Any new UI beyond comments. The card's history is the record.

## Anti-goals (a failure even if it "works")

- **Retrying permanent errors.** Auth failures, a missing branch or remote ref, a bad
  request, a content filter, a test failure or a merge conflict must never loop. When the
  class is unclear, the answer is `Permanent`.
- **Overriding a person.** A card a person moved (actor `user`, or any non-machine,
  non-worker actor) is never moved by recovery. Every move uses `expected_from`.
- **Retry storms.**
  - Retries go through the existing queues and limits: `max_workers_per_project`,
    `max_reviewers`, the load hold (T-517) and the Claude usage hold (T-523/T-531).
  - A `UsageLimit` retry never fires before its reset time.
  - Recovery never posts more than the three comments of goal 6 per waiting episode.
- **Hidden state.** Waiting state survives a restart (in `rule_firings` or a small
  table), so a restart neither resets the back-off nor fires everything at once.

## Constraints

- **Compatibility.** docs/BEHAVIOR.md is the contract. Every changed behaviour gets its
  section updated: A.1.4, A.1.8, A.2.8, A.4, and the T-573 section. Existing comment
  texts stay unless the doc changes them.
- **Code rules.**
  - TDD.
  - No source file over ~400 lines.
  - External commands only through `src/ext/` with fakes in tests.
  - The classifier and the policy are pure functions in `src/domain/`.
- **Reset time.** The `UsageLimit` reset time comes from the usage reader
  (`src/usage.rs`, `domain/usage.rs` `five_hour.resets_at`). When that is unavailable,
  it is parsed from the error text ("resets at …" / "limit will reset …"). When neither
  is available, it falls back to the back-off.

## Approaches considered

| | Approach | Trade-off |
|---|---|---|
| A | Patch each gap in place: widen `transient_block` to worker blocks, make launch blocks retryable, add limits to `transient_kind`, lift caps | Smallest, but keeps four lists; the next new wording strands a card again |
| **B** | **One shared classifier and policy; existing executors call it; three new executors for the gaps** | Medium-large; fixes the root cause and reuses tested executors |
| C | One new recovery sweep that replaces every existing retry path | Cleanest on paper, but rewrites seven tested paths at once; highest regression risk |

**Picked: B** (by the person, 2026-12-11), because it removes the duplicated lists, which
were the cause of each overnight strand, without rewriting the tested executors.

## Decided

- Claude usage and rate limits count as an "API cut": the card waits for the reset,
  then resumes (decided by the person).
- Approach B (decided by the person).
- *My calls, open to correction:*
  - recoverable classes retry with no try cap and a 60-min ceiling;
  - a 6-hourly "still failing" comment;
  - unclear text counts as `Permanent`;
  - worker-made blocks go back to the status they came from.

## Settled after the builder check (my calls, open to correction)

1. **Which caps are lifted.** For recoverable classes, these caps are lifted:
   - the A.2.8 review retry cap (5);
   - the T-573 "try again later" cap (`AGAIN_MAX` = 3);
   - the 3-strikes start back-off: recoverable start failures don't count toward it;
   - the "same kind twice is never resent" rule of the worker resume (`plan.rs:260`).

   These caps stay:
   - the in-call retries that last seconds (gh `NET_RETRY_PAUSES`, the launch's 4 tries
     over 5/10/20 s): they share only the classifier, not the policy;
   - the gone-worker resume cap (5).

   Permanent failures keep today's behaviour everywhere.
2. **Episodes.** An episode is one (card, stay in the current status) during which
   recoverable failures happen.
   - **It starts** at the first recoverable failure.
   - **It ends** when one of these happens:
     - a try succeeds (the worker's turn ends without an API error, the review run doesn't
       end in a recoverable failure, or a relaunched worker starts);
     - the card leaves the status for any reason;
     - a person moves the card;
     - a `Permanent` failure.
   - **A change of class** between Network, ApiOutage and UsageLimit continues the episode
     and its back-off count.
   - **The same kind twice** (goal 5) is two tries in one episode.
   - **Stored** per (card, episode) and survives restarts.
3. **Classifying a worker-made block.** Only the block move's own comment is classified,
   with a **strict** matcher. It must contain a machine-format error line:
   - `API Error…`
   - `error connecting to`
   - `fatal: unable to access`
   - `Could not resolve host`
   - `HTTP 5xx` or `429`
   - `could not configure socket`
   - `usage limit reached`

   Worker prose that only mentions an error ("tests failed after a timeout") is
   `Permanent`. Machine-produced texts use the normal matcher.
4. **gh call retries** use the classifier only; the policy is for card-level retries.
5. **Usage-limit waits.** The worker resume waits for the later of `resets_at` + 2 min and
   the release of the usage hold (T-523/T-531). A usage-limit stop counts toward neither
   the gone-worker cap nor the start back-off.
6. **A person acting mid-wait.** A person's move ends the episode (recovery then never
   touches the card). A person's comment doesn't end it; it is relayed as today.
7. **Return status.** Worker-made blocks are recovered only from Analyst or In progress,
   back to that status; a block from any other status is left alone. "Could not start"
   blocks go back to Approved even if the card's text was edited, but never if a person
   has moved the card since.
8. **List conflicts.** A wording transient in any of today's lists stays transient, except
   for an explicit `Permanent` list that always wins:
   - auth or permission errors (401/403 without "rate limit");
   - a missing remote ref or branch (`couldn't find remote ref`);
   - repo-denied;
   - bad request (400);
   - content filter;
   - merge conflict;
   - a test or compile failure.

   The bare `timeout` substring from `stopped.rs` counts only on `API Error` lines.

## Left to the builder

- The exact module layout, for example:
  - `src/domain/transient.rs` (classifier);
  - `src/domain/retry_policy.rs` (or extend the existing `domain/retry.rs`);
  - one new executor module per gap under `src/autopilot/` and `src/review/`.
- Where the waiting state lives: reuse `rule_firings` keys per (card, episode), or add a
  migration for a `recovery` table.
- How the existing tests for each list move onto the shared classifier. **Every wording in
  today's four lists must keep its class.** A table-driven test over all of them is the
  safety net.
- The order in which to land it: one PR per step is fine, starting with the classifier and
  the policy plus moving the existing callers, then the three new paths.

## Acceptance

- A table-driven classifier test covers every pattern in today's four lists, plus the texts
  seen overnight. Each keeps or gains the right class:
  - `error connecting to api.github.com`
  - `API Error: Connection lost mid-response`
  - `could not configure socket`
  - `Claude usage limit reached`
  - `429 Too Many Requests`
- Fake-`Cmd` lifecycle tests, one per row:
  - a worker blocks its card on a network error → back to In progress after the back-off,
    resumed;
  - a launch fails on a socket error during a 45-min `se` outage → back to Approved and
    started once `se` answers, never blocked for good;
  - a worker stops on a usage limit → resumed at `resets_at` + 2 min, not before;
  - the same kind of API error twice → resumed twice;
  - a review ends "try again later" for 3 hours of network errors → still retried every
    60 min;
  - a permanent error (auth, missing ref, test failure) → no retry;
  - a card a person blocked → never touched.
- A restart in the middle of a wait keeps the next-try time.
- The BEHAVIOR.md sections are updated.
- cargo fmt --check, clippy -D warnings and cargo test pass.
