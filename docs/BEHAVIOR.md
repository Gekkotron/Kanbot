# Compatibility contract: existing databases and clients

This document is the exact behavior Kanbot keeps so that existing agent-kanban databases
(schema v13), agents, MCP clients and running workers keep working. It lists commands,
constants, JSON shapes, regexes, status codes and message texts. Treat them as a contract.
[ARCHITECTURE.md](ARCHITECTURE.md) explains how the code is organized.

Conventions:
- "board" is the Kanbot server; "se" is the super.engineering CLI; "gh" is the GitHub CLI.
- Part A covers the autopilot, review and merge, and the agents, live and stats routes.
  Part B covers the store, the REST API, MCP, plan import and the browser.
- Section numbers (A.1.3, B.2.3, ...) are stable references used by issues and code
  comments. Numbers are not renumbered, so some numbers in a series are absent.
- Where Kanbot differs from what existing agent-kanban data or clients did, the Kanbot behavior
  is stated; the previous behavior is noted only where it matters for importing existing data.

Kanbot-specific behavior in one place:

| Topic | Kanbot behavior |
|---|---|
| Worker state | `workers` and `worker_sync` tables (schema v14). JSON worker files from an existing install are imported once (A.1.5) |
| Pause flag | `settings.automation_paused` (0/1), set by `POST /api/automation/pause` |
| Conflict at merge | a reviewed PR that conflicts when it is merged goes back through the conflict step instead of Blocked (A.2.3 `_merge`) |
| Autopilot pass | `POST /api/autopilot/run` runs one sync + dispatch pass |
| Worker start | the dispatcher starts workers itself (A.1.8) |
| Forced start | `POST /api/tasks/{id}/start` starts one Approved card next, regardless of the caps (A.1.8) |
| `/mcp` | streamable HTTP serving the 16 `kanban_*` tools; no `/sse` |
| Identity | `KANBAN_GH_USER`, `KANBAN_GIT_NAME`, `KANBAN_GIT_EMAIL` have no default (A.1.1) |
| Review fix budgets | base-branch merges (3 rounds) and code fixes for CI and review findings (2 rounds) are counted apart (A.2.3) |
| Comment edit | `PATCH /api/tasks/{id}/comment/{hid}`: the author edits a comment in its first 60 s, until it is sent to a worker (B.1.5 `edit_comment`) |
| Worker log | `GET /api/tasks/{id}/worker/log`: the current worker's messages and tool calls with their times, read from its Claude Code session files (A.3.4) |
| Review providers | the reviewer can be Claude, Codex, Gemini, Groq or NVIDIA and the fixer Claude, Codex or Gemini; `GET/PATCH /api/settings/review`, a `reviewer` field on `POST /api/tasks/{id}/review`; `worker_provider` and `worker_model` settings choose the worker CLI (A.2.11) |
| Review follow-up | a merge with review findings still open files them as one follow-up card, once per PR; credential exposure, data loss and regressions are never `nit` in the review prompts (A.2.3, A.2.4) |
| Merged on GitHub | the 60 s review sweep moves a Testing or UAT card whose project PR is merged to Done (A.2.1) |
| Logs | `kanbot.log` and `review.log` lines start with an ISO-8601 UTC time and the level or the card; each `*.log` of the log dir is kept under 5 MiB (A.5) |

---

# Part A. Autopilot, review, agents, live updates and stats

## A.0 Quick map

- `kanbot serve` runs three loops: the 60 s sync, the dispatcher (event-driven, plus after each
  sync), and the 60 s review sweep.
- Sync = per-card status push + question relay + worker release + worktree cleanup
  (deterministic).
- The dispatcher claims Approved cards and starts workers (A.1.8).
- Sync, cleanup, the agents route and stats all read the `workers` and `worker_sync` tables.
- Shared helpers: one `pr_url` resolver, one `gh_user()`, one finished-state map, and two
  `ci_state` functions over two inputs (`gh pr view` `statusCheckRollup` for sync, `gh pr
  checks` buckets for review).

## A.1 Autopilot

### A.1.1 Config (read from the environment at call time)
- `KANBAN_DATA_DIR`: where the state and runs live (see ARCHITECTURE.md, "Data and
  configuration").
- `KANBAN_AUTOPILOT_ROOT`: directory passed as `--worktree` in the sync preflight (A.1.3).
  Default: the data dir. The preflight accepts any JSON answer, so any directory works.
- `KANBAN_SE_BIN` default `~/.super.engineering/bin/se` (home expanded).
- `KANBAN_ORCA_BIN` (Kanbot) default `orca` (`orca-ide` on Linux), looked up on the tool `PATH`
  when it has no directory; home expanded. It runs the workers of the projects set to Orca.
- **Launcher routing (Kanbot, T-642).** A project's `launcher` (B.1.9: `se`, the default, or
  `orca`) names the app that runs its workers. The dispatcher reads each project in its own
  launcher's inventory (A.1.8 step 1) and starts its workers there. The sync, the relay, the
  comment wake, the resume and the cleanup reach a worker through the launcher of its
  `workers.project_id` project, as set now: changing a project's launcher while its workers
  run leaves them unreachable. Messages name the launcher: `super.engineering` or `Orca`.
  The `orca` command lines are those of the Orca backend (docs/superpowers/specs/
  2026-12-11-orca-launcher-design.md). On a board with no project set to Orca, every command,
  message and timeout below is unchanged and Orca is never run.
- **`KANBAN_GH_USER` has no default.** When unset, the autopilot reports the project problem
  `set KANBAN_GH_USER ...` (A.1.8) and Review & merge refuses with that reason.
- **A project's own GitHub account (Kanbot, T-699).** A project's `gh_user` (B.1.9; NULL by
  default) replaces `KANBAN_GH_USER` for its cards: the brief's `GH_TOKEN` line, the project
  problem (none when the project names an account, even with `KANBAN_GH_USER` unset), the
  sync's PR and CI reads and its repository-denial comment, the worktree cleanup's GitHub reads,
  the Review & merge and auto-review refusals, the auto-review CI sweep, review-again, the
  merged-PR sweep, and the blocked recheck and retry. The review runner gets it as
  `KANBAN_GH_USER` in its environment, so its token, fetch and push, and its
  `refused, <repo> is not owned by <user>` check use it. Each account's token is read once per
  pass (`gh auth token --user <login>`). Git identity (`KANBAN_GIT_NAME`, `KANBAN_GIT_EMAIL`)
  stays the board's. A project without one behaves exactly as before.
- **`KANBAN_GIT_NAME` and `KANBAN_GIT_EMAIL` have no default.** When either is unset, the worker
  brief omits the commit-identity line and the review runner's git environment sets no author
  identity.
- `KANBAN_COAUTHOR` default `Claude <noreply@anthropic.com>`: used in the `Co-Authored-By` line
  of the worker brief and the review fix prompt. Unset, the default applies to Claude workers
  only; a Codex or Gemini worker's brief then has no co-author instruction (set explicitly, the
  value is kept for every CLI).
- Settings rows `worker_provider` and `worker_model` (A.2.11): the agent CLI of workers; no row = Claude.
- `KANBAN_AUTOPILOT_EXCLUDE`: comma list of board project ids to skip.
- `KANBAN_WORKER_MODELS` (Kanbot): the worker's model per card size, as `S=haiku,M=sonnet,
  L=opus,XL=opus` (the default). Entries override the default for the sizes they name; an
  empty model (`S=`) and `off` (every size) leave the choice to the provider (no `--model`).
  Entries with an unknown size, whitespace in the model or a model starting with `-` are
  ignored with a warning. `KANBAN_WORKER_MODEL`: the model of a card not sized yet; unset, the
  provider's default. See A.1.8, Launch.
  Before a launch with a model (start or resume), Kanbot reads `se chat providers --json`,
  because `se` accepts only an id of the Claude catalog: an id it lists is used as is; an alias
  (`haiku`) becomes the newest `claude-<alias>-<version>` id (`claude-haiku-5-5`), never a
  bracketed variant; a model it does not list is dropped (no `--model`, the provider's
  default) with a warning in `kanbot.log`. When the catalog cannot be read, the model is
  passed as configured. The stored and commented model stays the configured one.
- `FALLBACK_TOTAL=4`, `FALLBACK_PER_PROJECT=2` (used when settings cannot be read).
- Subprocess env: copy of the environment with `PATH = "<dir of se bin>:/opt/homebrew/bin:/usr/bin:/bin"`.
- Board URL: `http://${KANBAN_HOST:-127.0.0.1}:${KANBAN_PORT:-7777}`.
- Settings table keys (ints stored as text, `PATCH /api/settings`): `max_workers_total` (default 4),
  `max_workers_per_project` (default 2), `max_reviewers` (default from env
  `KANBAN_REVIEW_MAX_CONCURRENT` clamped 1..20, junk -> 1), `max_load` (Kanbot, 0..1000,
  0 = off; no row = twice the CPU count; the load hold of A.1.6), `usage_hold_5h` (Kanbot,
  0..100, default 90, 0 = off), `usage_hold_week` (Kanbot, 0..100, default 98, 0 = off),
  `usage_pace` (Kanbot, 0/1, default 1; the usage gate of A.1.6), `autopilot_enabled` (0/1),
  `automation_paused` (0/1, set only through `POST /api/automation/pause`), `auto_update`
  (Kanbot, 0/1, default 0; the update tick of B.2.3, `GET /api/system/update`), `auto_agents`
  (Kanbot, 0/1, default 0; the usage forecast sets the number of agents, A.1.6) and
  `auto_agents_max` (Kanbot, 1..50, default 8; its ceiling). Per-project:
  `projects.max_workers` (nullable int override), `projects.priority` (high|normal|low; anything
  else = normal), `projects.auto_merge` (0/1), `projects.path`, `description`, `goal`.
- Turning `autopilot_enabled` off->on triggers a dispatcher run and publishes live
  `{"type":"autopilot"}`. Changing `max_reviewers` updates the review limit and drains the queue.

### A.1.2 Runner schedule
- Sync every 60 s. Loop poll granularity 0.5 s. A person's comment (actor `user`) brings the
  next sync forward (`wake_sync`, see B.2.5): it runs at the next look, and a wake that arrives
  while a sync runs makes one more run after it. (Kanbot, T-589: any person's comment; before,
  only one on a card whose worker waited.)
- While `autopilot_enabled` is false (or `automation_paused` is set), the sync and the
  dispatcher do nothing, and the next sync is due immediately once it is enabled again. When
  enabled and due, a pass runs unless that kind is already running. Kanbot (T-589): meanwhile
  the comment intake (A.1.4) alone still runs, every 60 s and at once on a `wake_sync`, so a
  person's comment is noted as `the autopilot is off` / `automation is paused` right away.
- Review sweep: every 60 s regardless of `autopilot_enabled`, the retry of transient blocks
  (A.2.8), then the merged-PR sweep (`sweep_merged_prs`, A.2.1), then `sweep_github_ci`
  (Auto-merge is a per-project opt-in; each sweep itself honors `automation_paused`).
  (Kanbot, T-750) Before all of them runs the checkout sweep (`sweep_orphaned_checkouts`,
  A.2.3 below), so a dead checkout of a card the retry restarts goes in the same sweep; it
  also runs once at each server start after the queue is restored.
- Checkout sweep (Kanbot, T-750; A.2.3 step 8 leaves a checkout behind when its runner died):
  every `<runs dir>/<card>/review-*/wt` that exists is a candidate; a worker worktree and any
  other folder are never looked at. The live set is read under the queue's gate: a card is
  live when it has a running `command_jobs` row and either this process holds its child and
  the child has not ended, or (after a restart) the queue's tick would keep its row
  (`runner_may_live`, A.2.2): its pid and start time still match (`ps -o lstart=`), or `ps`
  cannot tell (could not start, e.g. EAGAIN, timed out, or failed other than with exit 1 and
  no output, i.e. no such pid) and the run is not more than 1 h past `RUN_DEADLINE_SEC`. A
  candidate whose card is not live is removed only once its run dir, and every entry in it,
  has also gone unchanged for 1 h (twice the longest agent call):
  `git -C <repo> worktree remove --force <wt>` then `worktree prune`, where `<repo>` is read
  from the `.git` file of the checkout (`gitdir: <repo>/.git/worktrees/<name>`; a relative
  gitdir, as `worktree.useRelativePaths` writes it, is relative to the real path of the
  checkout); a checkout whose `.git` file does not say so is logged and left alone. A failed
  remove is logged (`review checkout <wt> not removed`, with git's message) and tried again
  by the next sweep. A job list that cannot be read removes nothing. A card's running review
  is never touched, even while an older run dir of the same card is a candidate: that one
  goes once the card has no live runner.
- Status per kind: `{last_at (UTC iso secs), last_result, last_error, running}`. Error
  classification of a result string: starts `error:`, or starts `skip:` and contains `not
  reachable`, or starts `open failed`/`send failed`, or (Kanbot) a sync result that reports failed
  cards (`synced ...; N failed (first: ...)`, A.1.3). Each record publishes live
  `{"type":"autopilot"}`.
- `GET /api/autopilot/status` -> `{enabled, paused, sync:{last_at,last_result,last_error,running},
  dispatch:{...same}}` (503 if the runner is missing).
- `POST /api/autopilot/run` runs one sync + dispatch pass and returns `{"result": str}`; 409 when
  a pass is already running or the autopilot is off.
- Sleep assertion: after every sync and dispatcher pass, while at least one `workers` row is
  `running`, the board holds one assertion that keeps the machine from idle-sleeping, and ends
  it (`kill -TERM <pid>`) once none runs; it is started again if it died. macOS: `caffeinate -i
  -w <board pid>`; Linux: `systemd-inhibit --what=idle:sleep --who=kanbot --why="kanbot workers
  running" --mode=block tail --pid=<board pid> -f /dev/null`; other systems: none. Started
  detached (output in `<data dir>/logs/awake.log`); both wait on the board's pid, so they end
  with it. A failed start is logged once and retried each pass. Closing a laptop's lid still
  sleeps it: a worker mid-reply then stops on an API error (A.1.4).
- The previous `POST /api/autopilot/tick` and the `main` and `tick` status fields are not
  served.

### A.1.3 Sync pass (`run_sync`, every 60 s while enabled)
Order:
1. Preflight (else return `"skip: board or super.engineering not reachable (...)"`): the
   project list is readable (5 s timeout) and `se agents list --worktree <root> --output json`
   returns a JSON object (any JSON, even an error, passes).
   **Kanbot (T-642):** super.engineering is probed this way when a project that is not
   archived and not excluded uses it, or when none does, or when one of its projects has a
   tracked worker. Orca is probed (`orca status --json`, ready and reachable) only when a
   tracked worker's project uses it. When every probed launcher fails, the pass returns
   `"skip: board or <Name> not reachable (<error>)"` (`; <Name> not reachable (<error>)` for
   each further one). When only some fail, the pass goes on: the open cards of the failed
   launcher are skipped as in the mid-pass case below, and the result starts with `"skip:
   <Name> not reachable (<error>); skipped T-5"` (no `skipped` part when none was skipped).
2. Kanbot (T-589): the comment intake (A.1.4) routes the new human comments, in one
   transaction (a failure is logged and the pass goes on). Then re-open (A.1.6) the workers
   whose card came back to work, then `run_once`: for every tracked card -> `_process` (so a
   re-opened worker gets the relay in the same pass).
3. `release_finished`.
4. `cleanup_released` (failures logged, appended to the message, never fatal).
5. Result string: `"synced N card(s)"` + `"; M failed (first: T-1: <error>)"` + `"; re-opened T-1, ..."` + `"; released T-1 (done), ..."` + `"; worktrees T-1 (deleted), ..."`.
   **Kanbot change:** a card whose `_process` fails is skipped for this pass as before, and is
   also counted: the `failed` part (only when M > 0) names the first one with its error on one
   line, cut to 200 characters (`…`), and makes the pass an error for `last_error` (A.1.2).
   **Kanbot change (T-673):** the detail of a failed `se` or `git` call (`se <cmd> failed (<code>): <detail>`, `git <cmd> failed: <detail>`) is its stderr without the `\r`-redrawn progress segments (`Updating files:  39%`); the `fatal:`/`error:` lines are kept first, then the latest other lines that fit; cut to 200 characters, no ellipsis (`src/ext/error_text.rs`). The text shape is unchanged.
   **Kanbot change:** when a card's `_process` fails because super.engineering stopped
   answering after the preflight (an `se` error saying `could not configure socket`, `could not
   verify app instance`, `connection refused`/`reset`, `broken pipe` or `timed out`, or `se`
   not runnable) and a second preflight probe then fails too (no JSON object, or one of those
   errors), the pass makes no more `se`
   calls: that card and every later open card are
   skipped for this pass (closed cards that only need their status cleared still sync: they
   need no `se`), one WARN is logged, `release_finished` still runs, `cleanup_released` does
   not, and the result is `"skip: super.engineering not reachable mid-pass (<error>); skipped
   T-1, T-2; synced N card(s)"` + the `failed`, `re-opened` and `released` parts (an error for
   `last_error`). Other `se` errors (one card's agent unknown, …), and transport errors after
   which the probe still succeeds (one hung agent timing out), only skip that card.
   **Kanbot (T-642):** an outage is per launcher. Only the open cards whose worker uses the
   launcher that went down are skipped; the others sync. Each launcher that does not answer
   adds its own `skip: <Name> not reachable[ mid-pass] (<error>); skipped …` part, in the
   order super.engineering, Orca, before `synced N card(s)`. The cleanup runs, but leaves the
   worktrees of a launcher that does not answer for a later pass (so a board on
   super.engineering alone cleans nothing in that pass, as before). Orca's unreachable errors
   are its codes `runtime_unavailable`, `runtime_timeout`, `remote_runtime_unavailable` and
   `invalid_runtime_response`, or `orca` not runnable.

Tracked cards: the `workers` rows that have a `worktree` (any state, running or released); for
a card started more than once, the newest row.

Per card `_process` (all `se` calls have `--output json`, 20 s timeout; writes use the actor
`agent:kanban-sync`):
1. Load the card with no history. closed = status in {done, cancelled} or `archived_at` set.
   - closed and memo.pushed empty: skip card untouched.
   - closed and memo.pushed set: plan = delete the agent status (404 ignored) and reset the
     memo to empty.
2. Find worker: `se agents list --worktree <entry.worktree> --output json` -> `response.agents[]`.
   Exit nonzero with `error.code=="not_found"` => no agent. Other failure => card skipped this
   pass (exception logged). Pick: if entry.`target` set, the agent whose `stable_target_id ==
   target`; else the one `claude` agent whose `label` starts with the same card id as the
   worker's label (a worktree may also hold an idle Claude Code tab); else if exactly one
   agent with `provider_key=="claude"` use it (restart recovery); with no target, first claude
   agent. If a `stable_target_id` is found that differs from the stored one (or none is
   stored, as after a `layout run` that gave none): update the worker row's `target=<new>`
   (in one transaction, only if worktree and old target are unchanged) and use it.
3. Last text: `se agent read --worktree <wt> --to id:<stable_target_id> --last 1 --output json`
   -> `response.targets[0].messages[-1].text`.
4. Worker state (`worker_state`): no agent -> `gone`; raw `state` map {working->working,
   idle->idle, review->idle}; unmapped: lowercase contains "approv" or "permission" ->
   `approval` else `unknown`; mapped idle AND last text contains a question -> `question`. The
   sync sets `workers.gone_since` on the first pass that finds no worker and clears it when one
   is found again.
5. PR + CI: PR url = first valid (`^https://github\.com/[^/]+/[^/]+/pull/\d+$`) of: worker row
   `pr`; card `links[]` with `type=="pr"`; the agent status `pr_url`; else `gh pr list --head
   <branch> --json url --limit 1` (cwd=worktree), first for the branch checked out in the
   worktree (`git -C <worktree> rev-parse --abbrev-ref HEAD`, run only when no URL is known:
   a worker may switch to a branch of its own; skipped when git fails, `HEAD` is detached, or
   it is a shared branch other than the row's `branch`: `main`, `master`, `develop`, or the
   repo's target branch (`git -C <worktree> symbolic-ref --short refs/remotes/origin/HEAD`,
   asked only then); a shared branch's PR is the repo's release PR, not the card's),
   then, if that found no PR and it differs, for the row's `branch` (the PR may have been
   opened there before the switch); no branch at all, no lookup. A worktree that is not a
   directory on disk (deleted while its card is still tracked) gets no git call and no
   branch lookup: no PR unless a known source has one, and no warning. If url: `gh pr
   view <url> --json number,state,statusCheckRollup` -> number, CI state. gh env: `GH_TOKEN`
   from `gh auth token --user <gh_user>` (cached per pass). On any gh error keep the last memo
   values for pr_url/pr_number/ci.
   A gh error saying the account cannot see the repository (`Could not resolve to a
   Repository`, `HTTP 404`, or `HTTP 403` without `rate limit`) is permanent: the memo's
   `pr_denied` gets the time, and the lookup is skipped (last values kept, nothing logged)
   until `pr_denied` is 1 h old; each try that is refused again logs one WARN and restarts the
   hour. The first refusal of an episode (memo `pr_denied` empty) comments once, actor
   `agent:kanban-sync`: `"⚠ The board's GitHub account (<gh_user>) cannot see this card's
   repository, so the sync cannot follow its PR and CI. gh said: <error>\n\nTo fix it, give
   that account access to the repository, or run the board with KANBAN_GH_USER set to an
   account that can see it. Until then the sync tries again once an hour."` (` (<gh_user>)`
   left out when unset). When the refused account is the card's project's own `gh_user`
   (B.1.9, which overrides KANBAN_GH_USER), the comment starts `"⚠ This project's GitHub
   account (<gh_user>)"` and its fix reads `"or set the project's GitHub account (in its
   settings) to an account that can see it."` instead. A lookup that works clears `pr_denied`. (Kanbot; agent-kanban
   retried every pass.)
6. CI state derivation (`ci_state`, from the statusCheckRollup list): empty -> `none`; per
   check value = first non-empty of `conclusion`, `state`, `status`, uppercased; any in
   {FAILURE, ERROR, CANCELLED, TIMED_OUT} -> `failure`; all in {SUCCESS, SKIPPED, NEUTRAL} ->
   `success`; else `pending`.
7. If state is question or idle and the memo has `waiting` comments: load those comments (the
   card's `user` comment rows whose ids are in `waiting`). (Kanbot, T-589; agent-kanban loaded
   the newest 100 history rows.)
8. Plan (pure `plan_card`), memo per card in `worker_sync` (see A.1.5).
   - Status payload `PUT /api/tasks/{id}/agent-status`: `{"state","detail","worktree","pr_url","pr_number","ci"}`;
     `detail` = question capped to 2000 chars (`text[:1999]+"…"`) only when state==question,
     else null; `worktree` = basename of path. Put only if sha1(json sorted keys of payload) !=
     memo.pushed OR no `pushed_at` OR age >= HEARTBEAT=120 s (the heartbeat keeps the board's
     NEEDS_ME staleness window of 300 s alive).
   - Question relay, comment relay and resume (A.1.4).
   - Local macOS notification (`osascript -e 'display notification "<msg>" with title "Kanban"'`)
     on state change into `question` ("<id>: worker asks a question") or `approval` ("<id>:
     worker needs approval"). Best effort.
9. Execute in order, checkpointing the memo after irreversible steps: PUT status; for each
   comment `POST /api/tasks/{id}/comment {"text"}` then persist q_key,q_at,relayed=[],delivered=false;
   if a text to send: re-read the agent and last text, re-verify the state is still `question`
   with the same extracted question (for an idle worker: still `idle` with the same last
   message, i.e. sha1 == q_key), then `se agent send --worktree <wt> --to id:<tid> --prompt
   <text> --output json` (not_found => false); success -> persist
   q_key,q_at,relayed,delivered,resumed,waiting, comment `"↻ resumed after: <error line>"` if it was a
   resume and `"↪ sent to the worker"` if it carried comments, then PUT the status again as
   `working` with no detail (the worker is busy with the text; the memo records that push and
   `last_state=working`, so the card leaves `question` in this pass, not the next); else the
   comments it carried go back to `waiting` (out of `relayed`, `delivered=false`) and go out at
   the worker's next idle, with no comment now; a resume alone that is no longer needed says
   nothing either, and the status stays as read. (Kanbot, T-589: agent-kanban commented `"not
   delivered: the worker is no longer waiting"` and dropped the comments. That text is no
   longer written; rows of it still count in A.1.8 step 5.)

### A.1.4 Worker question relay
- Marker: line starting with `QUESTION FOR HUMAN:` (case-sensitive, at line start).
  `extract_question(text)`: scan lines from the LAST to first; the first line found (i.e. the
  last in the text) starting with the marker -> strip the marker from that line, join from that
  line to the end of the text with `\n`, `.strip()`. None if absent/empty text.
- The worker brief instructs the worker to end its turn with that line (not to use the
  interactive question tool); the answer arrives as the next message.
- Episode key `q_key = sha1(last_text or question)`. New key => comment `"❓ Worker asks:
  {question}\n\nReply in a comment to answer."` and memo `q_at=now, relayed=[], delivered=false`.
- **Comment intake** (Kanbot, T-589; `src/autopilot/intake.rs`, rules in
  `src/domain/comment_route.rs`; sync step 2, and while the autopilot is off or paused, A.1.2).
  It reads the history rows with `action=="comment"` and `actor=="user"` (exact string; agent
  and automation comments never count) whose id is greater than the `meta` key
  `comment_cursor`, and routes each card's batch once, in one transaction that also moves the
  cursor to the last id. Its first run only sets the cursor to the newest history id: comments
  made before it are left alone. Per card, in order:
  - archived card: note `the card is archived`; card in Backlog, Done or Cancelled: note `the
    card is in Backlog` (`Done`, `Cancelled`); project excluded from the autopilot
    (`KANBAN_AUTOPILOT_EXCLUDE`), archived or gone: note `its project is not run by the
    autopilot`;
  - card in Approved: nothing (the worker the queue starts reads it in its brief, A.1.8);
  - the card's newest `workers` row is `running`: queued for the relay, even while the
    autopilot is off (it goes out once the sync runs again);
  - card assigned to `user` (any case; a step only a person does, as for the auto-refill):
    note `the card is assigned to a person`;
  - the card has no `workers` row (the autopilot never worked on it; an interactive session
    does, and a comment is for that session): note `the autopilot has not worked on the
    card`. The dispatcher's comment wake (A.1.8) applies the same rule;
  - autopilot off or paused: note `the autopilot is off` / `automation is paused`;
  - otherwise (Analyst, In progress, Testing, UAT, Blocked): queued for a comment wake (A.1.8).
  Queued = the ids are appended to the card's memo `waiting`. A note is one comment per card
  and batch, actor `agent:kanban-sync`: `"💬 noted, no worker woken: <why>"`.
- Answer detection: the card's `user` comments whose ids are in memo `waiting`, sorted by id,
  texts joined with `"\n\n"`, whenever they were written (so a comment written while the worker
  worked reaches it at its next idle; agent-kanban took only those with `ts > q_at` and so lost
  them). Sent once per episode (`delivered` latch) as `"Answer from the human (via the board)
  to your question: " + text`; sent ids leave `waiting` and join `relayed`. A waiting id no
  longer on the card is dropped. (`relay_text`, the `ts > q_at` rule, is still how A.1.8 step 5
  finds the answer to a lost worker's question.)
- An idle worker (finished or stopped on an error) also waits: the same episode rule applies
  with `q_key = sha1(last_text)` (sha1 of "" when empty) and no comment when it starts; q_at is
  when the sync first saw that last message. The waiting comments are sent once per episode as
  `"Message from the human (via the board): " + text`. Only to a worker whose `workers` row is
  `running` (a released worker's tab gets nothing from the relay; a question is still relayed
  as above): a released worker's comments wait for a comment wake (A.1.8). A person moving the
  card back to work re-opens the row (A.1.6), so the relay reaches the worker again.
- Each human comment gets one machine comment saying what happened to it: `↪ sent to the
  worker`, a wake's `↺ worker woken in …` or `▶ new worker started for your comment` (A.1.8), or
  a `💬 noted` note. A comment that has to wait for the caps, a hold or a project problem gets
  at most one `⏳ queued: …` before that. No comment is relayed twice.
- Leaving the question and idle states (working, approval, unknown) resets
  q_key/q_at/delivered, except for `gone`: a worker that is gone keeps its episode, because
  super.engineering may bring the same conversation back (after a restart, once its tab is
  opened), still asking. The same last message then gives the same key, so there is no second
  "❓ Worker asks" comment, and an answer given while it was gone is relayed as usual. (Kanbot;
  agent-kanban reset the episode on `gone` too.)
- A terminal worker's sleeping conversation cannot be reached from the CLI: `se agent send
  --to id:conv:claude:<id>` answers `not_found` and `se chat send` asks to open it on the
  desktop. `se chat list` shows a terminal worker's conversation as `sleeping` even while it
  runs. So a worker se has not restored is reached through the resume (A.1.8 step 5).
- **Idle nudge** (Kanbot, T-716; `src/autopilot/plan_nudge.rs`, texts in
  `src/domain/idle_nudge.rs`). A `running` worker that is idle with no question, whose last
  message is not a stop line, with no comment waiting and nothing else sent this pass, whose
  card is in `analyst` or `in_progress`, and that has been idle (now minus the memo's `q_at`)
  for `IDLE_NUDGE_SECS` (900 s), gets one text: `Your card is still in <Analyst|In progress> on
  the board, but you have been idle for a while.` (with `Its PR is linked and its CI passed, so
  it looks finished: move the card to Testing.` when the card has a PR and CI is `success`),
  then to move it with `kanban_move` or say what blocks it, and to check the response of an HTTP
  move. Once it is sent, the sync comments `⏰ The worker has been idle for 15 min and the card
  is still in <status>. ...` (actor `agent:kanban-sync`) and stores a `recovery` row, path
  `idle_nudge`, `episode` = the card's `moved_at`. A row with the card's current `moved_at`
  means the stay was nudged: one text and one comment per stay (a move starts a new stay). A
  text that was not delivered leaves no row, so the next pass tries again.
- States used by the board: working|question|approval|idle|gone|unknown. The sync sets
  `detail` for `question` (the question) and for `idle` when the worker's last message has a
  stop line (`stop_error`): its first non-empty line, when it starts with `API Error`, or when
  it is a usage-limit line (it classifies as a usage limit and starts with `Claude AI usage
  limit reached`, `Claude usage limit reached`, `You've hit your` (ASCII or curly apostrophe,
  Codex too), `You have hit your`, `Quota exceeded`, `You have exhausted your` or `Usage limit
  reached for` (Gemini CLI)). The classifier also knows `exhausted your ... quota` and
  `QUOTA_EXHAUSTED` as usage limits, and `MODEL_CAPACITY_EXHAUSTED` as an API outage. The
  worker stopped on an error instead of finishing.
- Resume after a stop on an error or a usage limit (only a `running` worker, idle, whose last
  message has a stop line; T-595). The line is classified (`domain::transient::classify`): a
  `Permanent` one (content filter, bad request, bad authentication, ...) is never resumed, the
  worker shows stopped until a person acts, and a stored wait is ended. A recoverable one
  (`Network`, `ApiOutage` or `UsageLimit`) is resumed on the shared back-off, every time the
  worker stops again, not once per kind of error:
  - The wait is the card's `recovery` row on path `worker_stop` (B.1.2), so a restart keeps it.
    Its `episode` is the card's `moved_at`; `tries` counts the resumes. A worker that ran and
    stops 2 h or more after the row's last resume (the newest `↻ resumed after` comment of the
    sync since the row's `started_at`; `started_at` when it made none) starts a new episode,
    as a worker block does (A.1.8), so a long turn that ends on an unrelated error is tried at
    once with a new `↻ waiting` note.
  - A failure is fresh when the card has no waiting row, the row is of another episode, the row's
    `next_at` is empty (its try was just sent), or the worker really ran since the last pass
    (the memo's `last_state` is `working`, `approval` or `question`; a `gone` or unknown state
    in between, an agent-state glitch, is not a run, so an idle, gone, idle flicker does not
    move `next_at`). A new episode (no row of this `moved_at`) is tried at once, except after a
    usage limit, and the autopilot comments `↻ waiting: <class> — <line>; next try <time>`. A
    continuing episode's `next_at` is `next_try_at(class, tries, now, usage reset)`: the next
    try waits 5, 10, 20, 40, then 60 minutes; the autopilot comments `↻ still failing: ...`
    when the last note is 6 hours old.
  - A usage-limit stop waits for the reset plus 2 minutes: the board's reset of the worker
    CLI's limit (the 5-hour window's; Gemini's day window's, T-736) when it falls within one
    window (5 hours; 24 hours for Gemini's day window) after the stop, else the epoch in the
    line (`usage limit reached|<epoch>`), never less than the back-off. Gemini's day reset
    counts only when the reading shows the day spent (95% used or more) or the failure text
    names the daily quota (`exhausted your daily quota`, `QUOTA_EXHAUSTED`); a per-minute
    `Quota exceeded` / `RESOURCE_EXHAUSTED` with quota left waits only the back-off
    (`UsageReset::for_failure`). This also holds for a start or worker block (A.1.8). It is
    also held back while the usage hold is on (`UsageGate::hold`), and sent once it lifts. A
    rate limit (kind `rate_limit`: an `API Error: 429 ... rate_limit_error`, a per-minute
    limit) keeps the usage-limit class but waits only the back-off (its first try 5 minutes
    after the stop, or the epoch in the line): neither the board's 5-hour reset nor the usage
    hold applies to it.
  - When `next_at` has passed (and a usage limit is not held), the sync sends `"Your last turn
    ended on a transient API error. Continue from where you stopped: check git status first,
    then carry on with the task."`, sets `resumed=<kind>`, sets `tries+1` and `next_at` to
    none, and comments `"↻ resumed after: <line>"` once sent. A send that is not delivered
    leaves the row as it was, so the next pass plans it again.
  - A turn that ends normally (a question, or idle with a last message that is not a stop line)
    clears `resumed` and ends the row, and so does a permanent stop line. Nothing else ends it:
    working, approval, gone, unknown and idle with no last message, or an empty or blank one (a
    glitch), keep the row, so the next pass is the same episode (no second `↻ waiting`, the
    back-off is kept).
  - A usage-limit stop counts toward neither the gone-worker cap (A.1.8, which counts its own
    comments) nor the start back-off.
- Resume after a worker block (Kanbot, A.1.8): when the card's `worker_block` row is `pending`
  (the autopilot moved the card back from Blocked after a transient error), the sync reads
  it into the plan. A `running` worker that is idle with no question gets `"Your card was
  blocked on a transient error (<error line>) and is back in <In progress|Analyst>. Check git
  status first, then carry on with the task."`, with the human's messages after it as in the
  rule below (blank line, then `Message from the human (via the board): ...`). Once sent, the
  row's `pending` is cleared, so it goes once; if the send is not delivered it is planned
  again next pass. This resume leaves `resumed` and the `↻ resumed after` comment alone.
- When a resume and comments are due in the same pass, one text goes: the resume text, a blank
  line, then the message text.
- Nothing but the card's owner answers a question; there is no automatic answering.

### A.1.5 State
- `workers` (schema v14) holds one row per worker start. Fields: `id`, `task_id`, `project_id`,
  `label`, `worktree` (abs path), `branch`, `target` (se stable id), `pr`, `state`
  (running|done|blocked|cancelled), `started`, `ended`, `released_by`, `worktree_cleanup`
  (deleted|closed|failed|gone), `cleanup_checked`, `gone_since`, `model` (the `--model` it was
  launched with, NULL for the provider's default; added to the v14 table later, like
  `worker_sync.resumed`), `provider` (the CLI it was launched with: `claude`, `codex` or
  `gemini`; NULL, or an unknown value, reads as Claude; added the same way). A card started again gets a new row; its current worker is its newest
  row.
- `worker_sync` (schema v14), one row per card: `task_id`, `pushed` (sha1), `pushed_at` (iso),
  `q_key`, `q_at`, `relayed` (JSON array of history ids), `delivered`, `last_state`, `pr_url`,
  `pr_number`, `ci`, `resumed` (kind of the transient error last resumed after; added to the v14
  table later, idempotently and without a version bump, so a v14 file from an older kanbot
  gains it on open), `pr_denied` (when the board's GitHub account was last found unable to see
  the card's repository, A.1.3 step 5; added the same way), `waiting` (Kanbot, T-589: JSON array
  of the history ids of human comments not yet handed to a worker, A.1.4; `TEXT NOT NULL
  DEFAULT '[]'`, added the same way), `waiting_note` (why they wait, set once the `⏳ queued`
  comment was posted; added the same way).
- `meta` key `comment_cursor` (Kanbot, T-589): the highest history id the comment intake has
  routed (A.1.4). An older server ignores it.
- `recovery` (schema v14; created if missing on every open, so a v14 file from an older kanbot
  gains it), one row per card and recovery path while a card waits after a transient failure
  (the state survives a restart): `task_id` (FK, cascade), `path` (`start`, `worker_block`,
  `worker_stop` or `idle_nudge`; with `task_id` the primary key), `episode` (identifies the
  failure run), `class` (`network`, `api_outage` or `usage_limit`), `tries` (tries made so
  far), `error` (last error line), `started_at` (iso, when the episode began), `next_at` (iso
  of the next try, NULL while a try is running), `noted_at` (iso of the last comment left, for
  the 6 h "still failing" note), `pending` (0/1, a try is awaiting its outcome). An
  `idle_nudge` row (A.1.4, "Idle nudge") is no failure run: it records that the card's current
  stay was nudged, with `episode` = the card's `moved_at`, `started_at` and `noted_at` = when
  the nudge was sent, `class` and `error` empty, `tries` 0, `next_at` NULL and `pending` 0.
- Every read-modify-write on these tables is one SQLite transaction.
- **Import of JSON worker files (once, at the first `serve`).** Existing installs kept the
  state in JSON files. If `workers` is empty and `<data dir>/*-main-agent-state.json` exist,
  every entry that is a dict with a truthy `worktree` is inserted; the card id is the object
  key and the project comes from the card. Then `sync-state.json` is imported into
  `worker_sync`. The files are left untouched, and the import is logged and idempotent. Entry
  shape of the files:
```json
{"T-012": {"label":"T-012 Short title","worktree":"/abs/path","started":"2026-12-07T10:00:00Z",
  "state":"running|done|blocked|cancelled","owner":"kanban-main",
  "target":"<se stable_target_id>","branch":"...","pr":"https://github.com/o/r/pull/1",
  "ended":"UTC","released_by":"kanban-sync",
  "worktree_cleanup":"deleted|closed|failed|gone","cleanup_checked":"UTC"}}
```
  The file timestamps use the format `%Y-%m-%dT%H:%M:%SZ`; the import normalizes them to
  `+00:00`. The memo file shape is `{card_id: {pushed(sha1), pushed_at(iso), q_key, q_at,
  relayed:[history ids], delivered:bool, last_state, pr_url, pr_number, ci}}`.
- Stats read `started`/`ended` from `workers` (A.3.3).

### A.1.6 Worker caps, priority, hold rule
- running = `workers` rows with `state=="running"`. Count total, and per `project_id`.
- Caps: settings (`max_workers_total`, `max_workers_per_project`) + per-project `max_workers`
  (non-null); fallback 4/2 if settings cannot be read. (Kanbot, T-623) While `auto_agents` is on
  the total is the start value `min(max_workers_total, auto_agents_max)` until the agent cap
  below takes over, and a project without its own `max_workers` may run up to
  `auto_agents_max` (its own `max_workers` still wins).
- Board projects considered: not `archived`, id not in the exclude set.
- Approved cards: each project's Approved column (fields `id,title,priority,moved_at`).
- Pick order: project priority (high=0, normal=1, low=2) then card priority (critical 0, high 1,
  normal 2, low 3; unknown=2) then `moved_at` ascending (oldest first, "" sorts first).
- `problem(repo)`: `"board project has no repo path"` if no path or not a dir; `"repo not
  registered in super.engineering"` if realpath(repo) not in se primary checkouts; and the
  missing-gh-user problem (`set KANBAN_GH_USER ...`). Cards of problem projects are skipped.
- se projects: `se workspace list --json` -> recursively walk; every dict with `is_primary` true
  and `path` and `project_id` => map realpath(path)->project_id. (`se_project` is what
  `--project` gets.)
- Target branch: `git -C <repo> symbolic-ref --short refs/remotes/origin/HEAD`, take after the
  first `/`; fallback `main`. The dispatcher asks git for it only for projects with Approved
  cards; a worker started for a comment (A.1.8 step 3) asks before its start.
- Claim algorithm (in one transaction): if the card already has a running row -> ok
  (idempotent). total >= total_cap -> refuse; project running >= project cap (`proj_caps.get(project,
  default)`) -> refuse; HOLD RULE: `held = high-priority projects that have Approved cards, a
  valid repo path in se, and ZERO running workers`, excluding the case where the claiming
  project is itself in that waiting list (then `held=[]`); if `total + len(held) >= total_cap`
  -> refuse ("held for high-priority project(s)"). Never stop running workers. Success inserts
  `{"label": card, "started": now, "state":"running"}`. `high_candidates` is computed before
  the transaction (board/se I/O); `held_slots` is pure inside it.
- Load hold (Kanbot, T-517; `src/load.rs`, the load read through `src/ext/load.rs`): one gate
  shared by the dispatcher and the review queue. It reads the 1-minute load average
  (`getloadavg`) and holds while it is above `max_load` (default twice the logical CPU count,
  `0` = off). A hold ends only once the load is under 80 % of `max_load` (hysteresis: with
  `max_load` 20 it holds above 20 and resumes under 16). A load that cannot be read holds
  nothing. While held the dispatcher claims no card (forced starts still go, as with the caps)
  and the review queue starts no review (A.2.2); running workers and reviews are never
  stopped, and the sync, reconcile and resume of gone workers go on. The dispatcher's
  `last_result` then ends `held: load 75.0 > 20 (N card(s) waiting)` (between the two
  thresholds: `held: load 18.0, resumes below 16.0`). Each change of the gate is logged and
  publishes live `{"type":"autopilot"}`; `GET /api/agents` shows it as `hold` (A.3.1).
- Usage gate (Kanbot, T-523; `src/usage.rs`, rules in `src/domain/usage.rs`, the read in
  `src/ext/usage.rs`): the Claude subscription usage, shared by the dispatcher and the review
  queue. It reads `GET https://api.anthropic.com/api/oauth/usage` (header `anthropic-beta:
  oauth-2025-04-20`) with Claude Code's own login token: on macOS the keychain item
  `Claude Code-credentials` of `$USER` (`security find-generic-password -s … -a … -w`), else, or
  when that fails, `$CLAUDE_CONFIG_DIR/.credentials.json` or `~/.claude/.credentials.json`
  (`claudeAiOauth.accessToken`, `expiresAt` in ms). Kanbot never refreshes the token: an
  expired or missing one, or a failed request, is an `error` and holds nothing. The token goes
  to `curl` in a header file (mode 0600, deleted after the call), never in argv, a log line or
  an answer. `five_hour` and `seven_day` give each window's percentage (`utilization_precise`,
  else `utilization`) and `resets_at`; a window whose reset time has passed counts as 0 %.
  Reads: at most every 5 min (a failure too), one at a time, from a 60 s background tick (the
  first one 60 s after start) and from `GET /api/usage`, and only while a rule is on or the
  board looked in the last 10 min (`GET /api/agents`, `GET /api/usage`). A reading older than
  30 min counts as unknown. Rules (running workers and reviews are never stopped; forced
  starts still go):
  - Hold: 5-hour usage >= `usage_hold_5h`, or weekly usage >= `usage_hold_week` (0 = off).
    While held the dispatcher claims no card and the review queue starts no review, as with the
    load hold (the load hold's text wins when both hold). Texts: `held: 5-hour usage 92% >= 90%`,
    `held: weekly usage 99% >= 98%`; the dispatcher's `last_result` ends `<text> (N card(s)
    waiting)`.
  - Forecast (T-531; pure in `src/domain/usage_forecast.rs`): each good read is kept in memory
    (5 h of them, lost on restart) with the agents running at that moment (running workers +
    running reviews). Burn rate of a window = least-squares slope of its readings over the last
    30 min (2 h for the week, whose percent moves slowly), at least two readings 4 min apart and
    of the same window (reset times within 60 s); else, after a restart, the average since the
    window opened (`used % / elapsed`, once 30 min in). Forecast at the reset = used + burn x
    time left; `hold_at` = when the target is reached at that burn, if before the reset. The
    target is `usage_hold_5h` (`usage_hold_week` for the week), 100 when that hold is off.
    Per-agent rate = burn / mean agents of those readings, smoothed (`0.5 x new + 0.5 x old`),
    kept unchanged by reads with no agent running.
  - Agent cap (`usage_pace` 1; 0 turns the controller off, the forecast still shows): allowed
    agents of a window = (target - used) / (per-agent rate x hours left), so the weekly budget
    is spread evenly over the time left in the week; the cap aims at the tighter of the two
    windows, clamped to [1, `max_workers_total`]. It moves at most one step per read: up once a
    whole agent more fits (allowed >= cap + 1), down once the cap overshoots by more than a
    quarter agent (allowed < cap - 0.25); the first estimate, and the first read of a new
    5-hour window, set it straight. Without a per-agent rate (no agent ran yet) there is no
    cap.
    (Kanbot, T-623) Auto agents (`auto_agents` 1, whatever `usage_pace` says): the ceiling is
    `auto_agents_max` instead of `max_workers_total`, so the cap may rise above the manual total;
    it starts at `min(max_workers_total, auto_agents_max)` (also the cap while no per-agent
    rate exists, and after a read error or a stale reading the dispatcher's total), the first
    estimate may lower that start at once but raises it one step per read, and the cap applies
    even at the ceiling (`at most 8 of 8 agents`). (T-647) A reset frees budget, so it never lowers
    the auto cap: through a new 5-hour or weekly window the cap is kept (raised to the start value
    if below it), and the first estimate after that reset may lower it at once, then it rises one step per
    read again. While no window has an outlook (right after a reset, before the new window has a
    burn) and a per-agent rate is known, the cap still applies, with the text `usage reset, no burn
    yet: at most 8 of 8 agents`, so the dispatcher does not fall back to the start value. Turned off, a cap above `max_workers_total`
    is clamped to it at the next forecast. Running agents are never stopped, and the holds
    still apply.
    The cap counts workers and reviews: while it is below the ceiling (or auto agents are on) the
    dispatcher's total cap for the run is `cap - running reviews - startable queued reviews`
    (at least 0), and the review queue starts no review while running workers + reviews >= cap.
    (Kanbot, T-603) Queued reviews come before new workers because a review finishes a card
    and a worker starts one; otherwise the dispatcher, which runs right after the sync that
    frees a slot, would always take it. Only the queued reviews that could start now count:
    `min(queued, max(0, max_reviewers - running reviews))`; the ones waiting behind
    `max_reviewers` hold no slot. A run whose cards wait for that reason says `waiting for N
    queued review(s) first`, N being that count: (T-616) only when a refused claim (board cap,
    or a slot held for a high-priority project) would have passed with the total
    `cap - running reviews`; running workers that fill the cap anyway, or a full project,
    do not say it. A board-cap refusal ends the run, so it asks the same for every open
    project still in the queue: a full first project does not hide a later one the reviews
    kept waiting. A result line that says
    something else (started, held, skipped...) gets the part `usage: 5-hour usage on course for
    112% at the reset (hold 90%, burn 21.0%/h): at most 2 of 4 agents` (`weekly usage …` when
    the week sets the cap); an empty run stays `nothing to start`. While a hold is on the cap is
    not applied (nothing starts anyway).
  A change of the hold, or of the cap number (not of its wording), is logged (one kanbot.log
  line each: `usage: new workers and reviews wait (<hold>)`, `usage: new workers and reviews
  may start again`, `usage: <cap text>`, `usage: no agent cap, up to N workers`; the gates of
  Codex and Gemini CLI say `usage (Codex): ...` and `usage (Gemini CLI): ...`) and publishes
  live `{"type":"autopilot"}`. (T-647) A read that fails with a new or different error logs the
  WARN line `usage: read failed: <error>` (the same error again logs nothing), and the first good
  read after a failure logs `usage: read again after a failure` (with the same `usage (<CLI>)`
  prefix for Codex and Gemini CLI).
  `GET /api/usage` and `GET /api/agents` (`usage`) show it (A.3.1).
  One gate per CLI (Kanbot, T-611; `src/usage_gates.rs`): Claude, Codex and Gemini each have
  their own gate, readings, forecast and agent cap. The dispatcher holds and caps workers on the
  gate of the worker agent (`worker_provider`) only: a held Claude gate does not stop Codex
  workers. A hold of a CLI other than Claude names it in the dispatcher's line: `held: Codex
  5-hour usage 95% >= 90% (N card(s) waiting)`. The paced total counts per CLI: the running and
  queued reviews subtracted from the worker CLI's cap are the ones whose reviewer or fixer is
  that CLI (a job's reviewer is its ctx `reviewer`, else the review setting; its fixer is the
  `fix_provider` setting; a job counts once), and the running workers on other CLIs take
  none of its cap (they still count toward the board total, `max_workers_total`, which also
  bounds it): total = min(ceiling, cap - reviews on the CLI + running workers on other CLIs).
  The Gemini quota is read for the current `worker_model` while the worker agent is Gemini CLI
  (empty: `gemini-2.5-pro`); a change of the setting applies on the next read, with no restart. A review waits when the gate of its reviewer or of its fixer holds (the run's own
  reviewer, `ctx.reviewer`, wins over the `review_provider` setting; Groq and Nvidia have no
  gate), and the cap that stops it is the reviewer's gate's (the fixer's when the reviewer has no
  CLI). The agents a gate's forecast counts are the running workers on that CLI plus the running
  reviews whose reviewer or fixer is that CLI (a review runs both; it counts once). The 60 s tick reads the settings once and reads only the
  gates in use: the worker agent, the reviewer, the fixer and the CLIs of running workers. The
  recovery of blocks caused by a usage limit (A.1.5) still looks at the Claude gate. A Gemini
  window is the `day` window (its hold is `usage_hold_5h`, its label `daily`).
  Other CLIs' sources (Kanbot, T-611; `src/ext/usage_codex.rs`, `src/ext/usage_gemini.rs`, parsers in
  `src/domain/usage_parse.rs`; same rules as the Claude read: no refresh, token only in the 0600
  header file, `curl` through the same helper, error texts without the token):
  - Codex: `GET https://chatgpt.com/backend-api/wham/usage` with `Authorization: Bearer
    <tokens.access_token>`, `chatgpt-account-id: <tokens.account_id>` (left out when null) and
    `User-Agent: codex_cli_rs`, using `$CODEX_HOME/auth.json` or `~/.codex/auth.json`.
    `rate_limit.primary_window` and `secondary_window` (`used_percent`, `limit_window_seconds`,
    `reset_at` in unix seconds) map by length, not by name: up to 6 h is `five_hour`, from 6 days
    is `week`, any other is ignored. Only when `auth.json` has a ChatGPT token and `curl` fails
    with a network error (exit 6, 7, 28, 35, 52, 56, or a timeout) does the read fall back to the
    last line with `rate_limits` of the newest `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl`
    (`primary`/`secondary`: `used_percent`, `window_minutes` up to 360 is `five_hour`, from 8640
    is `week`, `resets_at`); an HTTP answer never falls back. Texts: `no Codex login found: log
    in with codex` (no file, bad JSON or no token), `Codex uses an API key: no plan usage to
    read` (`auth_mode` `apikey`, or `OPENAI_API_KEY` set and no token).
  - Gemini: `~/.gemini/oauth_creds.json` (`access_token`, `expiry_date` in ms) and
    `~/.gemini/settings.json` (`security.auth.selectedType`; any value but `oauth-personal` is the
    API-key text, a missing one tries the OAuth file). `POST
    https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota` with body
    `{"project":"<id>"}` and headers `Authorization: Bearer`, `Content-Type: application/json`,
    `User-Agent: GeminiCLI`. The project is `$GOOGLE_CLOUD_PROJECT`, else
    `$GOOGLE_CLOUD_PROJECT_ID` (an all-digit value is ignored), else `cloudaicompanionProject` of
    `POST ...:loadCodeAssist` (body `{"metadata":{"ideType":"IDE_UNSPECIFIED","platform":
    "PLATFORM_UNSPECIFIED","pluginType":"GEMINI"}}`), kept in memory after the first good answer.
    The bucket of `buckets[]` is the worker model's `modelId`, else `gemini-2.5-pro`, else the one
    with the lowest `remainingFraction`; `day.pct` is `100 x (1 - remainingFraction)` and
    `day.resets_at` is its `resetTime`. Texts: `no Gemini login found: log in with gemini`, `the
    Gemini login has expired; it renews the next time gemini runs` (`expiry_date` at or before
    now, no request made), `Gemini uses an API key: no quota to read`, `no Gemini Code Assist
    project found: run gemini once`.
  - Both parsers answer `unexpected usage answer` for a body that is not a JSON object and
    `no usage in the answer` when no window can be read.
- Release: `done|blocked|cancelled` sets `state`, `ended`.
- Auto-release (`release_finished`, sync step 3): for each running row fetch the card;
  `finished_state`: status `testing` -> `done` if the card has a link `type=="pr"` with a
  value; (Kanbot, T-670) without a PR it is also `done` once the worker no longer works: its
  agent status is `idle` or `gone` (no status row counts as `gone`) and the card moved to
  `testing` 10 min (`IDLE_TESTING_GRACE_SECS`, 600 s) ago or more. The card stays in Testing,
  waiting for the person; only the slot is freed (`released_by` `kanban-sync`). A worker whose
  agent is `working`, `question`, `approval` or `unknown`, or inside the grace period, keeps
  its slot. Moving the card back to `analyst`/`in_progress` re-opens the row (below), and the
  worktree is untouched meanwhile: cleanup (A.1.7) waits on a card that is not final.
  Otherwise `testing` stays running; `blocked`->`blocked`; `uat`/`done`/`cancelled`->`done`. Cards back
  in approved/backlog are released as `cancelled` by the dispatcher (A.1.8). Card fetch failure
  keeps the row. The update sets `state, released_by:"kanban-sync", ended:now` after re-reading
  inside the transaction.
- Re-open (`reopen_returned`, sync step 2, Kanbot): a card's newest row with a worktree that
  the sync released (`state` done or blocked, `released_by=="kanban-sync"`), whose
  `worktree_cleanup` is empty, goes back to `running` (`ended`, `released_by`, `gone_since`
  cleared) when its card (not archived) is in `analyst` or `in_progress` with `moved_at >=
  ended`. In the same transaction the card gets the `agent:kanban-sync` comment `"↺ the card
  is back in <status>: its worker in <worktree name> gets your comments again"`. The worker
  then counts as running again: the relay sends it the person's comments (A.1.4), and a lost
  agent is resumed in the same worktree and branch (A.1.8 step 5), so its PR stays the same.
  A row released `cancelled`, or by the autopilot, or whose worktree was cleaned up or closed
  stays released: moving such a card to Approved starts a new worker, and a person's comment on
  it wakes or starts one (A.1.8, comment wakes).

### A.1.7 Worktree cleanup (runs each sync after release)
Pending entries: worker rows with `worktree` and `state != running` and (`worktree_cleanup`
missing, OR in {closed, failed} and `cleanup_checked` missing/older than RECHECK=3600 s).
Per entry:
- Load the card; 404 => card None (deleted: result `failed` "card no longer on the board", no
  comment); other error => skip, no stamp.
- A blocked card that will come back is skipped before anything else (no stamp, no se call,
  the worktree stays): a worker block that A.1.8 ("Recovery of worker blocks") brings back,
  and a half-started start block (`autopilot: worktree <path> was created but the worker did
  not start: <error>`) whose latest block A.1.8 ("Recovery of start blocks") calls
  recoverable; any other start block is cleaned up as below. Both need the card not archived; a permanent or archived one is
  closed as below.
- Card not final (final = done, blocked, cancelled) or (seen==closed and status != done): if
  seen is not None re-stamp `cleanup_checked` and continue; else (seen None) wait.
- Project path map from the project list (id->path). `se workspace list --json` once per pass
  (60 s timeout); walk for dicts with `id`, `project_id`, `path`; se failure => result `failed`
  with the message. **Kanbot (T-642):** the list is the worker's launcher's (`orca repo list`
  and `orca worktree list` for Orca), read once per pass and launcher. A worker whose launcher
  did not answer this pass (A.1.3) is skipped before anything else (no stamp, no call).
- Item match: project ids whose `is_primary` item has realpath == project repo; the item in those
  projects whose realpath(path)==realpath(entry.worktree) (if the worktree has a `/`) or
  `item.worktree == basename(worktree)`.
- Decision order: worktree equals repo or item.is_primary -> `failed` "primary worktree, left
  alone"; item missing: path absent on disk -> `gone` (no comment), else `failed` "worktree not
  found in <Name> for this project" (`super.engineering` or `Orca`).
- `decide`: card.status != done -> close ("card <status>"); the item's PR state is merged
  (`item.pr.state` lowercase == "merged") -> the clean check below; else a card with **no PR**
  (no valid PR url in entry.pr, the card's `pr` links or its agent status, and the item shows
  no PR state) -> the no-PR check below; else not merged -> close ("PR not merged"). The clean
  check: `local.uncommitted != 0 or local.unpushed != 0` (must both == 0) -> close ("uncommitted
  or unpushed work"); else delete.
- **No-PR check (T-726):** a Done card that needed no PR (a worker concluded "no code change
  needed"). `local.uncommitted` must be 0: a dirty tree -> close ("no PR and uncommitted work"),
  an unknown count -> close ("no PR and uncommitted count unknown"). Then HEAD must already be on
  the target branch: `git -C <item path> rev-list --count origin/<target>..HEAD` == 0, where
  `<target>` is the repo's target branch (`git::target_branch`, `main` by default). Yes -> delete
  (the unpushed count does not matter: a commit not on the target branch fails this check).
  Commits off the target branch -> close ("no PR and unmerged commits"); a git error -> close
  ("no PR and git could not check the commits: <error>"). The same check verifies the `--force`
  exception below for such a card.
- merged = `item.pr.state` lowercase == "merged", else `gh pr view <url> --json state` == MERGED
  (gh error => not merged). PR url: entry.pr, else the card pr link (valid url only).
- **Kanbot (T-642):** Orca lists no `local` counts. For a `done` card whose item lacks them,
  git gives them before `decide`: uncommitted = the lines of `git -C <item path> status
  --porcelain`; unpushed = 0 when uncommitted is 0 and HEAD is the head commit of one of the
  card's PRs (the check of the `--force` exception below), else unknown. A count git cannot
  give stays unknown, so the worktree is closed, never deleted (a card with no PR does not need
  the unpushed count: see the no-PR check). Orca's delete is `orca
  worktree rm --worktree id:<item.id> [--force] --json`, its close `orca terminal close
  --worktree id:<item.id> --all --json` (it keeps the files).
- Actions: delete = `se worktree delete <item.id> --json`; if refused fall through to
  `se worktree close <item.id> --json` -> `closed` (reason "delete refused (...)"); close
  failure -> `failed`. (`se` calls here use `--json`, 60 s timeout.)
- The one `--force` exception: a delete refused with an error containing `no upstream` (case
  insensitive; the branch was pushed without `-u`) is retried as `se worktree delete <item.id>
  --force --json`, but only when the work is verified to be on GitHub: `git -C <worktree>
  rev-parse HEAD` equals `gh pr view <url> --json headRefOid` for one of the card's PR urls
  (worker row, `pr` links, agent status; a card may carry an older PR first). For a card with
  no PR the check is the no-PR check above (HEAD on the target branch) instead. Any
  git/gh error or a mismatch means no force: close, reason `delete refused (...); not forced:
  <why>` (e.g. `HEAD <8 chars> is not the PR head <8 chars>`). A forced delete that is refused
  too closes with `...; forced delete refused (...)`. A forced delete that succeeds is `deleted`.
  The worker brief tells workers to push with `git push -u origin <branch>`.
- `seen == closed` re-check that again decides close: result closed, no se call. One that now
  decides delete runs the actions above (so a merged, clean, no-upstream worktree is deleted).
  closed + failed result stays `closed`.
- Transient `se` errors (text containing `could not configure socket`, `could not verify app
  instance`, `connection refused`, `connection reset`, `broken pipe` or `timed out`, any case):
  a delete that fails that way does not fall through to close; it is `failed` "delete failed
  (...)". A first attempt (seen None) whose `failed` reason is transient is not recorded and
  not commented: the row is tried again on a later sync, 2 min after the first failure, then
  4, 8 and 16 min (doubling). The 5th transient failure in a row is recorded `failed` with
  ` (tried 5 times)` after the reason, and commented. Any other result forgets the count. The
  count is in memory only: a restart starts it again. Non-transient refusals (dirty or
  unpushed work, not found) are commented at once, as above.
- Record `worktree_cleanup` + `cleanup_checked` (only if the row is unchanged since read). If the
  result equals the previous one, no comment. Comments (POST comment): `"worktree {name}
  deleted"`, `"worktree {name} closed, files kept on disk: {reason}"`, `"worktree {name} cleanup
  failed: {reason}. Clean it up by hand."` (none for gone / deleted-card).
- Result list reported in the sync message.

### A.1.8 What the dispatcher does
The dispatcher starts workers; it is deterministic code, not an LLM. It runs when a card moves
to `approved`, after every sync pass, when settings or project caps change, when a worker is
released, and on `POST /api/autopilot/run`. It never runs while the autopilot is off or paused,
and runs never overlap (a run that comes due while one is active runs once more after it).
A move into `approved` by a machine actor (the autopilot's own move back after a failed start,
the review runner, an agent) does not wake it: only a person or an outside client does. The
60 s sync pass still picks those cards up.

1. **Projects.** Not archived and not in the exclude set. Each gets its repo path, se project id, se workspace id (the
   `response.workspaces[]` entry that holds the project) and target branch (A.1.6). A project with a `problem` shows `⚠ autopilot: <problem>` on its
   project row (the `problem` field of `GET /api/projects`), gets no card comment, and its cards
   are skipped. Problems are: no path, repo not in super.engineering, missing gh user, and a
   project whose `blank_worktree_creation` is present and not `available` (`super.engineering
   cannot create worktrees for this project (<value>)`).
   **Kanbot (T-642):** the run reads one inventory per launcher used by those projects
   (super.engineering alone when there are none): `se workspace list`, or `orca repo list
   --json` then `orca worktree list --limit 100000 --json` (an Orca repo is a project, its id
   also the workspace; a list Orca marks `truncated` fails the read with `[list_truncated]`). Each project is looked up in its own launcher's, and the texts name it: `repo
   not registered in Orca`, `Orca cannot create worktrees for this project (<value>)`. When no
   launcher answers, the run returns `"skip: <Name> not reachable (<error>)"` (joined with `;
   ` when several fail; `skip: super.engineering not reachable (...)` on a board on it alone,
   as before). When only some answer, the projects of a launcher that did not get the problem
   `<Name> not reachable`, the others start as usual, the run's result ends with `; <Name>
   not reachable (<error>)`, and its `last_error` is `skip: <Name> not reachable (<error>)`
   unless a start failed first. `GET /api/projects` reads the problem from the last run that
   read the project's launcher.
2. **Reconcile.** Release every running worker whose card went back to `approved` or `backlog`
   as `cancelled`.
3. **Auto-refill, then queue.** Kanbot. First, for every project of step 1 with
   `auto_refill` on and no `problem` (so not archived and not excluded either): when it has
   fewer Approved cards than `refill_min`, up to `refill_min - <Approved count>` Backlog cards
   move to Approved (`expected_from: backlog`, actor `autopilot`, comment `autopilot:
   auto-refill (Approved below <refill_min>)`). Only agent-ready cards move, all of:
   non-blank `acceptance`; a size (not `""`); an assignee other than `user` (any case), or
   none; no `external_blocker` (blank counts as none); no blocker card (`task_blockers`)
   that is neither `done` nor `cancelled`; not archived. The rest stays in Backlog: a step
   only a person can do is kept out by assigning it to `user` or giving it an external
   blocker. Pick order inside a project: card priority, then oldest `moved_at` (A.1.6
   without the project rank). A refused move (someone moved the card meanwhile) is skipped
   without a comment. Each move logs `dispatch: <card>: refilled (backlog -> approved)`.
   A machine move into Approved wakes no run, so when a card moved the run reads the projects
   again (step 1) before the queue, and the promoted cards can be claimed in the same run.
   The run's result starts with `refilled <n> (<project> <n>, ...)` (projects in step 1
   order); a run with nothing else to report says only that part. With `auto_refill`
   off (the default) nothing here happens and Backlog -> Approved stays a person's move.

   Then the **comment wakes** (below), then the **queue**: Approved cards in pick order (A.1.6). Claim each if the caps and the
   hold rule allow; otherwise skip the rest of that project, or stop at the total cap. While the load
   hold or the usage hold is on (A.1.6) no card is claimed; the usage gate's agent cap lowers
   the total cap of the run (less the running reviews). Forced cards
   (below) come first, in pick order, and their claim skips the caps, the hold rule and the
   back-off window.
4. **Start one card.**
   - Claim: insert a `workers` row in `running` (same transaction as the cap check; the
     cap check counts as running the `running` rows and the rows the next sync re-opens,
     A.1.6 "Re-open": a released row of a card back in Analyst or In progress), then
     `POST /api/tasks/{id}/move {"to_status":"analyst","comment":"autopilot: claimed, starting a worktree","expected_from":"approved"}`
     with actor `autopilot`. If the move is refused, delete the row and skip the card.
   - Brief: fetch the card (`description`, `acceptance`, attachments' `path`) and the project
     (`description`, `goal`); render the worker brief (below) and write it to
     `<data dir>/briefs/<card>.md`.
   - Create (step one): `se worktree create --workspace <se_workspace> --project <se_project> --label "<T-012> <short title>" --worktree-name kb-<t-012>-<slug> --background --json`.
     Short title: first 40 chars of the title, cut at a word. The worktree name is `kb-` + the
     lowercase card id + `-` + the slug of the short title (lowercase `[a-z0-9-]`), at most 40
     characters; the branch is left to `se`. This is the "exact blank mode" that `se` allows an
     external process; the task-bearing mode (`--from-file`, `--provider`) needs a session that
     super.engineering launched and answers `forbidden` to the service.
   - Resolve the path: the first absolute `worktree_path`/`path`/`worktree` string in the
     answer; else `se workspace list --json`, the item of the project with `project_id ==
     <se_project>` and `worktree == <name>`: its `path` and `branch`. The list is read up to 3
     times, 1 s apart.
   - Launch (step two): `se layout run tabs --worktree <path> --provider <provider> [--model <model>] --label "<label>" --prompt "<brief text>" --output json` (`--from-file` of `layout run` takes a JSON-lines layout). A running worker keeps the CLI stored on its row: changing the setting only affects workers started later. Kanbot: `--provider` and `--model` come from the `worker_provider` and `worker_model` settings (A.2.11; no row = `claude`), read when the card is claimed; the setting's model wins for every CLI, and only Claude without one follows the card's size when the card is claimed (`KANBAN_WORKER_MODELS`, A.1.1: S haiku, M sonnet, L and XL opus); a card not sized yet gets `KANBAN_WORKER_MODEL`, else no `--model`, so the provider's default. When step one fails (not a refusal) and `se workspace list` already holds the worktree `<name>` of that project, it is reused: first registered again with `se worktree open <path> --label "<label>" --json` (A.4), since sync may have closed it (its files are kept), then launched. Only a reused worktree is opened: a fresh one is not (`se workspace list` does not say whether a reused one is closed, so it is always opened). A transient open failure is tried again like a transient launch failure (below: after 5, 10 and 20 s, stopped when the card leaves `analyst` or the autopilot is turned off or paused). A failed open (any other error at once, a transient one after 4 tries, then `<error>` ends with ` (4 tries)`; an open Kanbot killed at its timeout is not run again) is a launch failure: the card blocks with `worktree <path> was created but the worker did not start: se worktree open failed (<code>): <error>` (below), and no agent is started in it. A launch failure blocks the card (below) and ends the pass; its row keeps the CLI and the model (`provider`, `model`), so a comment wake of that blocked card relaunches on the same CLI.
   - On success: store the worktree path, the `stable_target_id` of the launch answer, the
     branch (from the list, else `git -C <worktree> rev-parse --abbrev-ref HEAD`) and the model,
     and comment `autopilot: worker started in worktree <basename> (label "<label>")`; with a
     model, `autopilot: worker started in worktree <basename> (label "<label>", model <model>)`;
     a worker on another CLI than Claude adds its name after the label:
     `(label "<label>", Codex, model <model>)`.
   - On a recoverable failure of step one (the classifier of A.4: a network blip, an API
     outage, a usage limit, so `could not configure socket` and the other transient `se` texts):
     the card moves `analyst -> approved` and the row is deleted, with no `could not start a
     worker` comment and no strike. The card waits on a persistent back-off kept in the
     `recovery` table (path `start`, episode `start`, B.1.1): `next_at` is 5, 10, 20, 40, then 60
     min after each failure (a usage limit waits for its reset when known); the first failure
     leaves `↻ waiting: <class> — <error>; next try <time>`, and a still-failing note follows at
     most every 6 h. A pass skips the card while `next_at` is in the future, however many passes
     run, unless a person moved the card since the episode began (then the wait ends and the card
     starts at once). A forced start (below) ignores the wait; one made during it counts as a try. The wait is
     written in the same transaction as the move back to Approved, and only when that move
     happened (a card a person moved meanwhile gets no row and no waiting comment). A pass that finds `next_at` past
     tries the start again: that counts a try, and a new failure moves `next_at` on. The wait
     survives a restart, and such errors never block the card, however long `se` is down. It
     ends (the row is deleted) when the worker starts, or on a failure that is not recoverable;
     and at the start of each dispatcher run, for a card that left `approved | analyst |
     blocked` (the Backlog, say) or that a person moved since the row's `started_at`: a later
     failure then starts a new episode with the first wait. A half-started worktree (step two) that fails on a recoverable error is still blocked as
     below, and also records the wait. A comment start (step 3, claimed from a column other
     than Approved) has no persistent wait: all its failures, recoverable or not, take the
     in-memory back-off below, and it goes back to the column it was claimed from.
   - On any other failure of step one or of the path lookup: move `analyst -> approved` with `autopilot:
     could not start a worker: <error>`, delete the row, record the error in
     `status.last_error`, and leave the card alone for 10 minutes (back-off, in memory). The 3rd
     failure in a row moves it to `blocked` with `autopilot: could not start a worker 3 times
     in a row: <error>` (a card a person moved meanwhile stays put and gets that text as a
     plain comment) and releases the row `blocked`; nothing retries it. A card in back-off
     is simply skipped: no `se` call, no claim, no comment and no history row, however many
     passes run in the window. A start that succeeds, or the block, clears its count. A
     restart forgets the back-off.
   - On failure of step two (the worktree exists): a transient `se` error (the texts of A.1.7:
     `could not configure socket`, `could not verify app instance`, `connection refused`,
     `connection reset`, `broken pipe`, or `timed out` in `se`'s own error text, such as
     `connection timed out` reaching the app) launches again in the same worktree, in the same pass,
     after 5, 10 and 20 s; the create is not repeated. Before each further try the card and the
     settings are read again: if the card left `analyst`, or the autopilot was turned off or
     paused, there is no further try, and `<error>` ends with ` (stopped after try <n>: the card
     moved to <status>)`, `(... : the card is gone)`, `(... : the autopilot was turned off)` or
     `(... : automation was paused)`.
     A launch Kanbot killed at its 60 s timeout (`<error>` is `se layout run failed (signal):
     timed out`, whatever `se` exited with) is never run again: `se` may have started the agent
     before it was killed, and a second launch would put a second worker in the same checkout.
     Kanbot reads `se agents list --worktree <path> --output json` instead: the one running
     `claude` agent (state `working`, `idle`, `review`, or one waiting for an approval or a
     permission) whose label starts with the card id is kept, and the start succeeds with its
     `stable_target_id`. An exited agent of an earlier attempt, a tab with another or no label,
     or two such agents are never kept: `<error>` then ends with ` (no running agent of this
     card in the worktree; not tried again)`, or ` (its agents cannot be read: <error>; not
     tried again)` when the list fails.
     When the launch still fails (any other error at once, a transient one after 4 tries in a
     row, then `<error>` ends with ` (4 tries)`), the card moves to `blocked` with `autopilot:
     worktree <path> was created but the worker did not start: <error>`; the row keeps the
     worktree and is released `blocked`. A card a person moved meanwhile stays where it was
     put (the move expects `analyst`), gets the same text as a plain comment, and its row is
     released `blocked` all the same. It is
     never retried by this step.
   - Recovery of start blocks (Kanbot): each dispatcher run, just before step 5, looks at the
     cards in Blocked (not archived) whose latest move into `blocked` was made by `autopilot`
     with a start-block comment: `autopilot: could not start a worker: <error>`, `autopilot:
     could not start a worker 3 times in a row: <error>` or the `was created but the worker did
     not start: <error>` form above. When the classifier (A.4) calls `<error>` recoverable, the
     card waits on the `start` row of the `recovery` table (B.1.1); a block that has no row yet
     (made before this existed, or by a 3rd strike) gets one at the block's time, with the first
     `next_at` 5 min after it. When `next_at` has passed (or is empty), and for a usage limit
     only while the usage hold of A.1.6 on the worker setting's CLI (the one the retry starts
     on) is lifted, the card moves `blocked -> approved` (it must
     still be `blocked`) as `autopilot` with `↻ trying again (try <n>) after: <error line>`, and the row counts the
     try (`tries` + 1, `next_at` empty), in one transaction. The same run's queue then starts
     it like any Approved card; a worktree the half-started try left is reused (step 4, launch),
     so there is no second one. A new failure of that start goes on in the same episode: it
     is not counted twice and moves `next_at` on the back-off. A card whose move finds it
     already moved by someone else ends the episode (the row is deleted). A start block on a
     permanent error, a block made by a person, and any block while `automation_paused` is set
     are left alone (a permanent one also deletes a leftover row). The run's result lists
     the cards as `tried again <ids> (transient start failure)`. The episode ends when the
     worker starts (the row is deleted).
   - Recovery of worker blocks (Kanbot): the same run, right after the start-block recovery,
     looks at the cards in Blocked (not archived) whose latest move into `blocked` was made by
     the card's own worker (the actor is exactly `<the worker's CLI>:<the card id>`, e.g.
     `claude:T-12`, `codex:T-12`) from `analyst` or
     `in_progress`.
     The classifier's strict form (A.4, `classify_strict`: only the lines in a machine
     format, so worker prose like `tests failed after a timeout` or `the build could not
     resolve host x; needs a human` is never taken for an error) must call the block's comment
     recoverable. An error marker counts at the start of a line, behind a markdown prefix
     (`- `, `> `, a backtick) and a timestamp (`2026-12-11T10:00:00Z `), or right after a
     `: ` / `; `; only `could not resolve host` may have a tool error code in between
     (`curl: (6) Could not resolve host: x`, `[6] ...`), so a numbered list in prose
     (`two issues: (1) HTTP 503 from staging`) is not an error line; `could not resolve host`
     also counts right after a `(` (cargo's
     `[6] Couldn't resolve host name (Could not resolve host: x)`). A leading `Blocked:` (any case) is dropped from each line, so the error line
     is `API Error: Connection error.`. The card waits on the
     `worker_block` row of `recovery` (B.1.1); the episode id is the block's history row id.
     The row is created when the run first sees the block (the first `next_at` is 5 min after
     the block's time, comment `↻ waiting: ...`). A new block of the same card, with an
     earlier row whose last try (the newest `↻ trying again` move of `autopilot` out of
     `blocked` into `analyst` or `in_progress`, made since the row's `started_at`; a start
     block's try moves to `approved` and does not count; `started_at` when it made none) is less than 2 h before the block, continues that
     episode: the id changes, `tries` is kept and `next_at` follows the longer back-off (10
     min after a first try), with no second waiting comment. With a longer gap it starts a
     new episode. When `next_at` has passed, and for a usage limit only while the usage hold
     of the CLI its worker row runs on is lifted, the card moves `blocked -> <its from column>` (it must still be `blocked`) as
     `autopilot` with `↻ trying again (try <n>) after: <error line>`, and the row counts the
     try and sets `pending`, in one transaction. A card moves only when a start would be
     allowed (the caps, the held slots, the load hold and, for the CLI its worker row runs on,
     the usage hold of A.1.6 and the refusal hold of step 4; the worker setting's CLI does
     not hold it). Until the sync
     re-opens a moved card's worker, that row counts as running in every cap check (this
     sweep, this run's queue and any later run, step 4 "Claim"), so N due blocks with one free
     slot give one move and no Approved card takes a returning worker's slot. The sync then re-opens the worker (A.1.6,
     "Re-open") and resumes it with the block resume prompt (A.1.4). The worktree of a card
     that the test below brings back is not cleaned up (A.1.7).
     A card comes back only when its own worker can be re-opened: the newest `workers` row is
     still `running`, or is `done|blocked` released by the sync (`kanban-sync`) with no
     worktree cleanup recorded and a worktree set (A.1.6). Any other block (an old one whose
     worktree was already closed, one with no worker row, one by another card's worker) is
     left alone: no row, no comment, the card stays Blocked. The same test, applied to a
     card that is not archived, decides whether the cleanup keeps the worktree.
     The episode ends (the row is deleted) when the card is in a status other than
     `blocked | analyst | in_progress` (or archived or gone), when a person moved it after
     `started_at`, or when its latest block is no longer a recoverable worker block. Prose
     blocks, blocks made by a person, blocks from other columns (a block from Testing is
     left alone) and every block while `automation_paused` is set are left alone. The
     run's result lists the moved cards as `tried again <ids> (worker block)`.
   - If `se` refuses (an error with `forbidden`, `permission` or
     `unavailable`): the pass stops, `status.dispatch.last_error` says `super.engineering
     refused to create a worktree: <error>` (Kanbot: `Orca refused …` for a project on Orca,
     whose refusals are its codes `runtime_access_denied`, `incompatible_runtime`,
     `unsupported_capability`, `capability_unsupported`, `authentication_required` and
     `confirmation_required`), and the claimed card goes back to `approved`
     without a comment (the claim comment stays in its history). No other card is touched and
     nothing is put in back-off. While `se` refuses, each pass costs one claim and one move
     back, so two history rows.
   - If the launch (step two) fails because the CLI of the worker settings is off or missing in
     super.engineering (`<error>` contains `is not enabled for this workspace` or `is not
     installed`, e.g. `provider 'gemini' is not enabled for this workspace
     (validation_failed)`): handled like the refusal above (the pass stops, the card goes back
     to `approved`, no comment), but `last_error` is `{Name} is not enabled in
     super.engineering: install it and turn it on there, or pick another worker agent in
     Settings` (`{Name}`: `Claude Code`, `Codex` or `Gemini CLI`, from the provider of the refused launch).
     `<error>` must name the provider (`provider '<p>'`): another tool's `is not installed` is
     not a provider refusal. The refused CLI is then held in memory for 10 minutes (a
     restart forgets it): while it holds, the dispatcher claims no card and creates no worktree
     (forced starts excepted, like any hold), and the run's result and `last_error` carry the
     `{Name} is not enabled in super.engineering: ...` text (the hold of the load or of the
     usage gate, when one is on, takes the result line instead). The refused card's own
     back-off and in-a-row failure count are not touched. After the 10 minutes the next pass
     tries one card again. The worktree of that try is kept and reused by the next one.
5. **Gone and dead workers.** Only running workers whose card is still in `analyst` or
   `in_progress` are considered.
   - **Resume.** A worker whose agent is gone (`gone_since` set) and whose worktree is still a
     directory on disk gets a new agent in the same worktree: `se layout run tabs --worktree
     <wt> --provider <row provider> [--model <row model>] --label "<row label>" --prompt "<resume
     prompt>" --output json`, on the model the row was launched with.
     The prompt says the earlier agent was lost, points to the card and its history
     (`<board>/api/tasks/<card>`) and `git log`, then appends the brief from
     `<data dir>/briefs/<card>.md` when there is one. On success the row's `target` becomes the
     answer's `stable_target_id` (NULL when it has none) and `gone_since` restarts at now; the
     card gets `autopilot: the worker was gone, resumed it in <worktree> (attempt N of 5)`.
     (Kanbot, T-642) A worker whose project's launcher did not answer this run's inventory
     (step 1), or was not read this run (an archived or excluded project whose launcher no
     open project uses), is not resumed this run and nothing is written; it is considered
     again once that launcher answers.
   - **Open question.** The new agent is a new conversation, so the question the lost one
     asked goes in its prompt. That is the card's last `agent:kanban-sync` comment starting
     with `❓ Worker asks: ` since the row's `started`, unless a later `agent:kanban-sync`
     comment is `↪ sent to the worker` or `not delivered: the worker is no longer waiting`.
     The prompt ends with `Before the restart you asked the human: <question>`, then either the
     answer (the `user` comments after it, as in A.1.4, with the relay prefix) or a line
     saying there is no answer yet and to ask again with `QUESTION FOR HUMAN:` if it still
     needs one. After an answer, the card also gets `↪ sent to the resumed worker (in its
     resume prompt)` (actor `autopilot`), and in the same transaction the answer's ids leave
     the memo's `waiting` and join `relayed`, so the relay (A.1.4) does not send it again at
     the resumed agent's first idle. A later resume hands the answer over again, since
     each resumed agent starts from scratch.
   - **Schedule.** At most 5 resumes per worker row, counted from those comments (actor
     `autopilot`, since the row's `started`). Resume N happens once the worker has been gone
     for max(15 min, retry delay N), the retry delay being 5, 10, 20, 40, then 60 minutes:
     so 15, 15, 20, 40 and 60 minutes. The first one waits the full 15 minutes because a
     super.engineering restart re-finds its agents in that time.
   - **Block.** After the 5th resume, or when the worktree is no longer on disk, a worker gone
     for 15 minutes blocks its card: `autopilot: the worker is gone (no agent in <worktree> for
     15 min)`, and the row is released `blocked`. A resume whose launch fails blocks the card
     at once with `autopilot: the worker is gone (no agent in <worktree> for 15 min) and could
     not be resumed: <error>`. If `se` refuses (A.1.8 step 4), nothing changes and the next
     pass tries again.
   - A claim that never got a worktree in 15 minutes is blocked with `autopilot: the worker
     never started (no worktree after 15 min)`.
   - The run's result lists `resumed <cards> (worker gone)` and `blocked <cards> (worker
     gone)`.

**Forced start** (`POST /api/tasks/{id}/start`, Kanbot only). A person asks for one Approved
card to start now, even when the caps, the hold rule, the pick order or the back-off would
make it wait.
- The route checks at once, in this order, and answers `{"detail"}` errors: 503 `autopilot
  runner not started`; 404 `task <id> not found`; 409 `only an Approved card can be started;
  this one is in <status>` (`the archive` for an archived card); 409 `its project is excluded
  from the autopilot`; 409 `its project cannot start workers: <problem>`; 409 `this card
  already has a running worker`; 409 `the autopilot is off` or `automation is paused`.
- Otherwise it records the request, comments `start requested: the autopilot starts this card
  next, regardless of the worker caps` with the caller's actor, wakes the dispatcher and
  answers 200 `{"result": "start queued"}`.
- The next run starts the card first (step 3) and the request is used up, whatever the
  outcome: failures are handled as for any card (step 4), including the 3-in-a-row block. If
  `se` refuses, the request stays for the next run. A request whose card left Approved (or
  was archived) is dropped; one whose project has a problem waits until it is fixed.
- The forced worker counts toward the caps like any other, so the other cards wait for slots
  as usual. Requests are kept in memory, like the back-off: a restart forgets them and the
  card stays in the normal queue.
- No MCP tool: the 16 tools are unchanged.

**Comment wakes** (Kanbot, T-589; `src/autopilot/wake.rs`, `wake_deliver.rs`). Each run, after
the auto-refill and before the queue, every card whose memo has `waiting` comments (A.1.4) and
whose newest `workers` row is not `running` (a running one is the relay's) is handled, in card
id order. Writes use the actor `autopilot`.
- The card is read again and routed as by the intake: a card now archived, closed, in Backlog or
  of a project the run does not know (excluded or archived), or a card with no `workers` row
  (`the autopilot has not worked on the card`: an interactive session works it, and no worker
  takes it over) gets the `💬 noted, no worker woken: <why>` note and its comments are
  forgotten; a card now in Approved forgets them (its brief
  carries them).
- Waiting: a project `problem` (`its project cannot start workers: <problem>`), the load
  hold, or the usage or refusal hold (step 4) of the CLI the worker runs on: a released
  worker's own CLI, the worker setting's for a new one (its text without `held: `), the caps and the hold rule (`worker caps full
  (<refusal>)`), or, for a new worker, a project no super.engineering workspace holds (`its
  project cannot start workers: no super.engineering project or workspace`; Kanbot: `no Orca
  project or workspace` for a project on Orca). The first time, the card gets `⏳ queued: <why>; your comment goes to a worker
  once one can run` and memo `waiting_note=<why>`; later runs say nothing until the comments go
  out. A card in back-off after a failed start (step 4) is skipped quietly.
- **Wake** (the newest row's worktree is still a directory on disk, whatever its
  `worktree_cleanup`): in one transaction with the cap check, the row goes back to `running`
  (`ended`, `released_by`, `gone_since`, `worktree_cleanup`, `cleanup_checked` cleared, so its
  next release is cleaned up afresh). A worktree the cleanup `closed` is first opened again:
  `se worktree open <path> --json`. Then the comments (texts joined with a blank line) go to its
  agent (picked as in `_process` step 2, A.1.3): an idle one gets `se agent send` with `A person commented on card <T-1>
  after you stopped (it was in <Column>; it is back in In progress). When you are done, move the
  card on as your brief says.\n\nMessage from the human (via the board): <text>`; with no agent
  (or a send that answers `not_found`), a new session starts in the same worktree and branch:
  `se layout run tabs --worktree <wt> --provider <row provider> [--model <row model>] --label "<row
  label>" --prompt <prompt> --output json`, the prompt saying the card is picked up again
  because of a comment, pointing to `kanban_get` / `<board>/api/tasks/<T-1>` and `git log`,
  then the brief from `<data dir>/briefs/<card>.md`, then the message; the row's `target`
  becomes the answer's `stable_target_id` (as a resume does). An agent that is working (or
  waits for an approval) is left alone: the relay sends the comments at its next idle.
  On success the card moves from Testing, UAT or Blocked to In progress (`expected_from` its
  column; a person's move meanwhile leaves it, the text becomes a plain comment), the move (or
  a comment, for a card already in Analyst or In progress) saying `↺ worker woken in <worktree
  name>: your comment was sent to it`, `…: a new session in the same worktree and branch got
  your comment` or `…: it gets your comment once it is idle`; the sent ids leave `waiting` for
  `relayed`, and the episode (q_key, q_at, delivered) starts afresh. When `se` fails, the row
  gets its release back: a refusal stops the run's comment wakes (its `last_error` says
  `super.engineering refused a comment wake: <error>`, `Orca refused …` for a project on
  Orca); an unreachable `se` leaves the comments for the next run; any other error starts a
  new worker instead (below). Kanbot (T-642): on Orca, a wake sends to a chat agent with
  `orca agent send --id <id> --text <text> --json`; Orca cannot send to a terminal agent, so
  the comment then goes to a new session in the same worktree (the Orca backend first closes
  the terminal of each terminal agent of the worker's CLI (T-611) listed there, found by its pane in `orca terminal
  list --worktree path:<p> --limit 1000 --json` (the row's `leafId`, or its `recordedPaneKey`
  for an orphaned PTY) and closed with `orca terminal close --terminal <handle> --json`; the
  worktree's other terminals, a person's shells included, keep running. When such an agent's
  pane matches no row while other terminals are listed, the terminal list is one Orca says it
  cut short (`truncated`: a pane may lie past its last row, T-686, T-703), or Orca refuses the
  close with `terminal_tab_pinned`, it closes them all with `orca terminal close --worktree
  path:<p> --all --json` instead, so two workers never share the worktree; no pane is closed
  one at a time off a cut-short list).
- **New worker** (no worktree on disk: deleted, or the wake failed): a start as in step 4
  within the caps, on the repo's target branch (asked of git before the start, A.1.6), claiming the card from its column (`expected_from` that column,
  comment `autopilot: claimed for a person's comment, starting a worktree`) to Analyst; a
  start that fails puts it back in that column (not Approved) with the usual comment and
  back-off. Its brief carries the card's human comments. Once it runs, the card gets `▶ new
  worker started for your comment` and the ids leave `waiting` for `relayed`. A start blocked
  (3 failures, or a worktree without an agent) forgets the comments: the block says why.
- The run's result starts with `comments: woke T-1; started T-2; queued T-3` (the parts that
  happened), before the queue's parts.

Worker rules (stated in the brief): never merge, never force-push, never push to the target
branch, never use docker or an emulator.

Writes use the actor `autopilot` (a machine actor); sync writes keep `agent:kanban-sync`.

Details the contract above leaves open, as implemented:
- `POST /api/autopilot/run` answers `{"result": "sync: <result>; dispatch: <result>"}`; its 409
  details are `the autopilot is off`, `automation is paused` and `a pass is already running`.
- The project `problem` texts are `board project has no repo path`, `repo not registered in
  super.engineering` (checked against the primary checkouts the last dispatcher run read, so it
  is skipped until one ran) and `set KANBAN_GH_USER to the GitHub account the workers push as`.
  Excluded projects show none.
- The `se worktree create --json` answer has no documented shape: the worktree path is the
  first absolute string under `worktree_path`, `path` or `worktree`, and the target the first
  `stable_target_id`; when there is no path the workspace list is searched (step 4). A
  worktree that is still not found is a start failure, not a blocked card.
- A running row that never got a worktree (a crash between the claim and the start) is
  released `blocked` after the same 15 minutes (`autopilot: the worker never started (no
  worktree after 15 min)`).
- A card whose start failed is back in Approved and is tried again after the 10 minute
  back-off, at most 3 times in a row (step 4).
- The sync follows each card's newest `workers` row, and only when that row has a worktree.

**Worker brief** (`templates/worker-brief.md`). Placeholders: `<T-012>`, `<Project name>`,
`<board URL>`, `<board_id>`, project goal line (only if goal non-empty), `<title>`,
`<priority>`, size line (Kanbot: `Size: <size>`, or for a card not sized yet `Size: not set
yet: size it in step 1 (S, M, L or XL) with PATCH /api/tasks/<T-012> {"size"}.`; the board API
list carries `PATCH /api/tasks/<T-012> {"size"}` and step 1 says to set the card's size if it
has none), `<description>`, `<acceptance or "none given: define it in your plan">`, Images
line (only if attachments, one `path` per line), comments block (Kanbot, T-589; only if the
card has `user` comments: `Comments from the human on this card, oldest first (read the whole
history with the `kanban_get` MCP tool or GET <board>/api/tasks/<T-012>):`, then
`(<n> older comment(s) not shown)` when some are left out, then each comment after a `---`
line and a closing `---`; the newest comments in full while they fit in 6000 characters, the
newest one always, cut with `…` when it alone is longer), `<target>` (repo target branch). The identity
parts come from variables, not constants:
- (Kanbot, T-716) three lines after the board API list: move cards with the `kanban_move` MCP
  tool when available; with the HTTP API check the response (`curl -sS --fail-with-body`) and
  read the card again before reporting a move; write the curl flags in each command, never keep
  them in a shell variable (zsh does not split it and the board answers 400)
- the worker commits with `<KANBAN_GIT_NAME>` and `<KANBAN_GIT_EMAIL>` (the commit-identity line
  is omitted when either is unset)
- the co-author line is `Co-Authored-By: <KANBAN_COAUTHOR>` (Codex and Gemini workers: left out
  unless `KANBAN_COAUTHOR` is set)
- the PR body ends with `🤖 Generated with [Claude Code](https://claude.com/claude-code)`
  (Codex: `🤖 Generated with Codex`; Gemini: `🤖 Generated with Gemini CLI`)
- the brief says "the repo's CLAUDE.md or AGENTS.md" wherever it names the repo's agent docs
- `GH_TOKEN=$(gh auth token --user <KANBAN_GH_USER>)` (Kanbot: the project's `gh_user` when it
  sets one, A.1.1)
- the worker sends `X-Kanban-Actor: <cli>:<T-012>` (`claude`, `codex` or `gemini`, the CLI the
  worker was started on, A.2.11), moves analyst->in_progress, links the PR,
  moves in_progress->testing, blocks on failure, and ends its turn with `QUESTION FOR HUMAN:`
  when it needs a human.

## A.2 Review and merge

### A.2.1 Entry points and triggers
- Manual: `POST /api/tasks/{id}/review` -> 404 if no card; 409 + reason if `review_refusal`; else
  `submit_review(mode="button")`. Kanbot: the route takes an optional JSON body for Review only,
  Fix now and Force (A.2.10); no body, an empty body, `{}` or `{"mode":"merge"}` without force
  is this request, unchanged. Kanbot: when the actor (`resolve_actor`) is not a machine actor,
  the click is a person's "try again" and gets a fresh run budget (A.2.2), so it starts or queues
  a review and never moves the card to Blocked; an agent calling the route stays capped
  (agent-kanban counted every click). Kanbot: who resets the budget by moving a card out of
  Blocked is decided in A.2.2: a person or an interactive agent session (actor exactly
  `claude`), never a worker (`claude:T-…`), an `agent:*` actor or automation. Response `{"ok":true,"result":str,"queued":{rule,position,...}|null}`;
  if queued: result text `"Review queued: waiting for a free reviewer slot (N ahead of it)"` or
  `"(next in line)"`.
- `review_refusal(task)`: archived -> "card is archived"; status != testing -> "card must be in
  testing (is X)"; no PR (agent status pr_url, else first link type pr) -> "card has no PR
  (agent status or pr link)"; review already running or queued for the card -> "a review is
  already queued or running for this card".
- Auto (`maybe_auto_review(store, task_id, github_ci=None)`), never raises, submits mode `auto`
  when ALL: task exists, status testing, not archived; project.`auto_merge` true; automation not
  paused; PR url known; (worker agent status `ci=="success"` OR `github_ci == (url,"success")`);
  `review_refusal` is None; no `rule_firings` row for (rule_key `builtin:review-auto`, task,
  anchor=task.`moved_at`) (once per stay in Testing; moved_at has 1 s resolution). After submit
  it writes `record_rule_firing("builtin:review-auto", task_id, moved_at)`.
- Callers of `maybe_auto_review`: the history tail on `move` into testing and `create` into
  testing (skipped if the actor is a quiet actor); `PUT /api/tasks/{id}/agent-status` (after
  every push); project update when `auto_merge` goes false->true (for every Testing card of the
  project); `POST /api/tasks/{id}/links` with `type=="pr"` on a Testing card (if it returns None
  then `check_github_soon` = background sweep for that card).
- GitHub sweep `sweep_github_ci(store, only=None)` every 60 s (+`check_github_soon`): candidates
  = (automation not paused) for each project with auto_merge, each Testing card (optionally only
  one id) whose agent status ci != success, `review_refusal` None, no rule_firing for the current
  moved_at. `github_ci_states(urls)`: `core.ci_state(gh.checks(url))`, per-url failure => `none`
  (fail closed; no gh client => all `none`). Then `maybe_auto_review(..., github_ci=(url, state))`
  per card. Kanbot: a failure to read the checks (or no gh client) reads as `unknown`, not
  `none`: it starts nothing, says nothing and ends no wait below.
- Kanbot: CI watch of a swept card whose review did not start (`review/waiting.rs`, T-518;
  agent-kanban never reviewed a PR without green CI, so a conflicting PR, on which GitHub runs no
  checks, or a repo without CI sat in Testing silently). On state `none`, `pending` or `failure`
  the sweep reads the PR head (`gh pr view --json headRefOid,mergeable`; an error or no head
  says nothing; Kanbot T-573: `--json headRefOid,mergeable,baseRefName`):
  - `mergeable == CONFLICTING` -> the auto review is submitted at once, on the conditions of
    `maybe_auto_review` but CI (same `builtin:review-auto` dedupe): the run's conflict step
    merges the base on its merge budget (A.2.3).
  - Else the sweep records when it first saw that head in that state (`rule_firings` keys
    `builtin:review-ci-none`, `builtin:review-ci-pending`, `builtin:review-ci-red`; anchor = head
    sha). A new head, or another state, starts the wait again: recording one state drops the
    card's rows of the other two and the earlier heads' rows; `success` drops all three.
  - `none` (no checks reported) for 600 s on the same head -> the auto review is submitted as
    for a conflict: a repo without CI. Checks that are only slow to register show up within that
    time (pending, then green or red) and end the wait.
  - Red CI watch (`review/red_ci.rs`): `failure` for 600 s on the same head -> comment (actor
    `agent:review`) `review: waiting, CI is failing: <failing check names, ", " joined> (push a
    fix, or click Review & merge to let the review try one)` and record key
    `builtin:review-ci-red-comment` with anchor = head sha: once per head, so a push that stays
    red gets its own comment after its own 600 s.
  - Red CI and a moved base (T-573): a base-branch fix (a push to `main`) can turn a red PR
    green, but re-running its checks would test the old base again. On every sweep where the
    head has been `failure` for 600 s, the sweep reads the base branch's commit (`gh api
    repos/<o/r>/git/ref/heads/<baseRefName>`, `object.sha`; no base name, an error or no sha
    -> nothing). Key `builtin:review-ci-red-base`, anchor = that sha: the first one seen is only
    recorded. Each later sha not seen yet is recorded and the PR branch is updated once
    (`gh pr update-branch <url>`, a merge commit, never a rebase). Then the card gets the comment
    `review: CI is failing and <base> moved to <sha7>: merged it into the PR branch, so CI
    runs again on the new base`, or, when the update fails, `review: CI is failing and <base>
    moved to <sha7>, but the PR branch could not be updated: <gh error>`. The new head's CI
    is watched as usual and a green head starts the auto review. Any state other than
    `failure` (and an unread one aside) drops the card's `builtin:review-ci-red-base` rows:
    the next red wait compares with the base it sees then. So does a new stay in Testing
    (T-575): rows recorded before the card's `moved_at` are dropped before the base is
    compared, so a card that left Testing red and came back red only records its base. Each
    GitHub sweep first deletes the `builtin:review-ci-red-base` rows of every card not in
    `testing` or archived (done, back to work, gone).
  - `pending` for 1800 s on the same head -> comment `review: waiting, CI still pending after 30
    min: <names of the checks in bucket pending, ", " joined> (re-run it on GitHub, or click
    Review & merge)`, key `builtin:review-ci-pending-comment`, once per head.
  - Refused auto review (T-554): when the conflict or the 600 s no-checks path would submit the
    review but it is refused, comment (actor `agent:review`) `review: auto review not started
    (<cause>): <reason>`, cause `the PR conflicts with its base` or `no CI checks after 10 min`,
    reason `Auto-merge is off for this project`, `automation is paused` or the `review_refusal`
    text (`a review is already queued or running for this card`, ...); key
    `builtin:review-auto-refused-comment`, anchor = head sha, once per head (a push can say it
    again). Silent when the card left Testing, its PR changed or its auto review already fired
    this stay. The sweep lists no refused card, so this covers a refusal that appears between
    the listing and the start (a toggle, a click, a pause while `gh` runs).
  A green PR is auto-reviewed as above and never commented on.
- Kanbot: merged on GitHub (`review/merged.rs`, `sweep_merged_prs`). A review moves a card to
  Done only when it merges the PR or finds it merged, so a PR a person merges on GitHub (the end
  of `🛡 ... needs your merge`) would leave its card in Testing. Each 60 s sweep, unless
  `automation_paused` is set or `KANBAN_GH_USER` is unset: every unarchived card of any project
  in `testing` or `uat` with a PR and no review job (`builtin:review`) queued or running (that
  review finds a merged PR itself, A.2.3 step 5). Its PR is the one the review would take (A.2.3
  step 2): candidates are the agent status's `pr_url`, then every `pr` link; when the project's
  origin is a known GitHub repo (`git -C <path> remote get-url origin`, read once per project
  per sweep) the first candidate of that repo, else the first candidate; none, or not a GitHub
  PR URL -> skipped. So a card with PRs in two repos counts as merged only when the project
  repo's PR is. The card's memo `pr_denied` (A.1.3 step 5) is shared with the sync: while it is
  under 1 h old the PR is not read (no gh call, nothing logged). `gh pr view <url> --json state`
  == `MERGED` (an error or another state changes nothing) -> move `<column> -> done` (`expected_from` = that column, actor `agent:review`,
  comment `✅ PR #N was merged on GitHub`); a card moved meanwhile is left. Cards in other
  columns are never read (the Blocked column has the Recheck button, A.2.9). The worktree is
  then cleaned up by the sync as for a board merge (A.1.7: card done, PR merged).
  A gh error saying the account cannot see the repository (as A.1.3 step 5 classifies it) sets
  the memo's `pr_denied` to the time (a card without a memo gets one) and logs one WARN; the
  first refusal of an episode (`pr_denied` empty) posts A.1.3 step 5's comment once, actor
  `agent:review`. A read that works clears `pr_denied`. Any other gh error logs a WARN and is
  retried on the next sweep.
- Kanbot: PR in the description (`review/described.rs`). Each 60 s sweep, before the merged-PR
  sweep and the GitHub sweep, while automation is not paused, looks at every unarchived Testing
  and UAT card of every (unarchived) project, Auto-merge or not, that has no PR (no agent status
  `pr_url`, no `pr` link) and is a record card: no agent status row, no `workers` row, and no
  history row naming a column other than Testing or UAT (it was created straight into one of
  them). A card an agent or a person worked on may cite a PR only as context, so it is never
  linked here. If its description names exactly one GitHub PR URL
  (`https://github.com/<o>/<r>/pull/<n>`, cut after the number; the project repo's only when
  the origin of the project path is known, any repo otherwise), the sweep adds it as a `pr`
  link and comments (actor `agent:review`) `🔗 PR #<n> linked from the description`, then
  pushes the `task` message with action `link`. None or several such URLs: nothing. The card
  then has a PR for the merged-PR sweep above (in the same tick), the GitHub sweep, the auto
  review and Review & merge.
- Job keys: `REVIEW_KEY="builtin:review"` keys the job queue and run counters;
  `AUTO_KEY="builtin:review-auto"` only keys the `rule_firings` dedupe. Persisted review jobs
  survive a restart (A.2.2); a job queued under `builtin:review` by an agent-kanban server also
  survives a migration.
- The review job runs `kanbot review <task_id> <mode>` with `env={"KANBAN_URL": board_url}`,
  `log_file=<log dir>/review.log` (`KANBAN_LOG_DIR` or `<data dir>/logs`; line format A.5),
  `max_concurrent=settings.max_reviewers`, `max_runs=REVIEW_MAX_RUNS=3`.

### A.2.2 Job queue semantics (CommandRunner)
- Key `(rule_key, task_id)`. Submit: already running -> "already running"; already queued ->
  "already queued"; `max_runs` check via `command_runs.runs >= max_runs` -> move the card to
  `blocked` with actor `automation` and comment `"'review' already ran N times for this task
  (max_runs=3); not launching again. To allow new runs, a person or an interactive session must
  move the card out of Blocked, or a person must click Review & merge."` (Kanbot; agent-kanban
  ended with `Move the card out of Blocked to allow new runs.`). Else
  queue (+persist) if stopping, automation paused, or running count for the key >= max_concurrent,
  or (Kanbot) the load hold or the usage hold of A.1.6 is on, or running workers + reviews fill
  the usage gate's agent cap; else start. The drain (every 2 s tick, after a finish, a limit
  change) also starts nothing while either hold is on or the agent cap is full.
- Start: `bump_command_runs(+1)` (INSERT runs, last_started_at); spawn in its own session
  (survives a server restart), stdin devnull, stdout+stderr appended to the log file, env =
  server env + LANG fallback `en_US.UTF-8` + job env. Persist the `command_jobs` row state=running
  with pid and `proc_start` (`ps -o lstart=`).
- Finish: exit code 75 (EX_TEMPFAIL) or spawn failure => `runs -= 1` (not counted); store
  `last_rc`; delete the job row; keep the last 20 in `history`; drain the queue; publish live
  `{"type":"jobs","id":task_id}`. A nonzero rc is recorded in `last_errors`. (Kanbot) The same
  transaction notes an `auto` run that ended with exit 75 or a crash for its retry (A.2.8).
- Restart (`restore`): running rows are re-attached only if the pid is alive AND proc_start
  matches; the watcher polls `kill(pid,0)` every 2 s. (Kanbot, T-750) Restore and the 2 s tick
  share one check (`runner_may_live`): a row is finished (or, at restore, treated as lost)
  only when `ps -o lstart= -p <pid>` shows it gone: no pid recorded, no such pid (exit 1, no
  output), or another start time. When `ps` cannot tell (it could not start, e.g. EAGAIN under
  load, timed out, or failed otherwise; or no proc_start was recorded and the pid runs), the
  row is kept until `started_at` is more than `RUN_DEADLINE_SEC` + 1 h ago (the runner checks
  its deadline between steps, so its last step may run over), then finished. A running row
  whose process is gone is queued again once when its card is still in `testing` and not
  archived: the row becomes
  queued (pid, proc_start and started_at cleared, `queued_at` now, `"requeued": true` added to
  its ctx), its run is not counted (`runs - 1`), and the card gets `review: the review was
  interrupted by a restart, queued it again`. A row already requeued once, or whose card left
  Testing, is deleted. Queued rows are resubmitted in order (card deleted/archived => row
  dropped; rows older than ORPHAN_TTL of 7 days are dropped).
- `command_runs` is reset (DELETE rows for the task) when a card moves out of `blocked` by a
  non-machine actor or (Kanbot) by an interactive agent session, actor exactly `claude` (the MCP
  default when `KANBAN_ACTOR` is unset): such a session acts on a person's request, as when an
  owner asks Claude to fix and unblock a card. Workers (`claude:T-…`, `codex*`, `gemini*`), `agent:*` and
  the other machine actors never reset it, so nothing automatic can loop the review. Kanbot
  `resets_review_budget`; agent-kanban reset only for non-machine actors. Also reset (Kanbot)
  when a person clicks Review & merge on a card with no job queued or running: in the submit
  transaction, before the `max_runs` check.
- When a job ends, `command_runs.last_rc` keeps its exit code and (Kanbot) `last_reviewer` the
  `reviewer` of its ctx (NULL when the run followed the settings), for the A.2.8 retry.
- Tables: `command_runs(rule_key, task_id, runs, last_started_at, last_rc, PK(rule_key,task_id))`
  (Kanbot adds `last_reviewer`);
  `command_jobs(rule_key, task_id, state queued|running, rule_name, ctx JSON, pid, proc_start,
  queued_at, started_at, PK(rule_key,task_id))`; `rule_firings(rule_key, task_id, anchor,
  fired_at, PK(rule_key,task_id,anchor))` (review-auto with anchor=moved_at; Kanbot: the CI
  watch of A.2.1 with anchor=PR head sha). All
  cascade on task delete.
- `GET /api/agents` includes `commands.running/queued`: `{running:[{rule,task_id,pid,started_at}],
  queued:[{rule,task_id,queued_at}],orphaned,finished}`.

### A.2.3 Runner steps (`kanbot review <task_id> <button|auto|review|fix>`)
The `review` and `fix` modes (Kanbot) take the same `start()` with the differences listed in
A.2.10, then stop after one step.

Constants: `POLL_SEC=30`, `CI_DEADLINE_SEC=1800`, `RERUN_GRACE_SEC=120`, `RUN_DEADLINE_SEC=7200`,
`MAX_FIX_ROUNDS=2`, `MAX_MERGE_ROUNDS=3` (Kanbot), `STALE_POLLS=6`, `PUSH_OUTPUT_CHARS=1500`, `CLAUDE_TIMEOUT_SEC=1800`,
`DEPS_TIMEOUT_SEC=900`. Exit codes: 0 normal/handled, 75 retry-later (not counted as a run), 1
crash/usage. Run dir: `$KANBAN_RUNS_DIR` or `<data dir>/runs` + `/<task_id>/review-<UTC
yyyymmddThhmmssZ>/` (holds `runner.log`, `review-N.json/.log`, `fix-N.json/.log`, `wt/`).
Board client: base `$KANBAN_URL` (default http://localhost:7777), header `X-Kanban-Actor:
agent:review`, timeout 20 s. `move` returns False on 4xx (card moved), raises otherwise;
`comment` swallows errors.
GH client: token from `gh auth token -u <gh_user>` (fail => "no gh token for X"; on a startup
failure the runner comments `review: could not start: <e>` and exits 1); all gh calls with
`GH_TOKEN`.

start():
1. `method = $KANBAN_MERGE_METHOD` (valid: merge|squash; "rebase" never).
2. Fetch the card; if not testing/archived -> comment `review: card is <status>[ (archived)], not
   Testing`, exit 0. PR candidates = `card.agent.pr_url`, then every `links[type=pr]` (no
   repeats); none -> `review: card has no PR`, exit 0. Kanbot only: the project repo is `owner/repo`
   of `git -C <project.path> remote get-url origin` (https, `ssh://` or scp-style, an SSH host
   alias `github.com-*` counts as GitHub). When it is known, candidates whose PR repo differs
   (case-insensitive) are not reviewed: one comment lists them, a line each, `review: PR in
   another repo, review it there: <url>`; the PR url is the first remaining candidate; none left
   -> those lines plus `review: no PR of <owner/repo> on this card, nothing to merge`, exit 0
   (the card stays in Testing). Origin unknown -> the first candidate, as agent-kanban does.
3. URL must match `https://github.com/<owner>/<repo>/pull/<n>` and owner (case-insens.) ==
   gh_user, else comment `review: refused, <repo> is not owned by <user>`, exit 0.
4. mode auto and project.auto_merge off -> comment `review: auto-merge was turned off, not
   merging`, exit 0.
5. `_fresh_pr`: `gh pr view <url> --json number,state,isDraft,headRefName,headRefOid,baseRefName,mergeable,url,files,changedFiles`.
   MERGED -> move Testing->Done with comment `✅ PR #N was already merged` (comment only if the
   move is refused), exit 0. Not OPEN -> Block `review: PR #N was closed without merging`. Draft
   -> comment `review: PR #N is a draft, nothing to do`, exit 0.
6. Project path required (else Block `review: project has no local path`); invalid method env ->
   Block. `_pick_method`: `gh api repos/<owner>/<repo>` flags
   `allow_merge_commit`/`allow_squash_merge`; preference order `[preferred] + [merge, squash]`; if
   no flags present, assume both; if none allowed -> Block `review: the repository allows only
   rebase merges, and the review never rebases`; API error -> preferred or `merge`.
7. Checkout: `git -C <repo> fetch origin +refs/heads/<head>:refs/remotes/origin/<head>`; `git -C
   <repo> worktree add --detach <run_dir>/wt origin/<head>`. Failure -> Block `review: could not
   check out the PR branch: ...` (the error capped at 300 chars). (Kanbot) An error containing
   `couldn't find remote ref` (the branch is gone from the remote) -> Block `review: the PR
   branch <head> is missing on the remote: check the PR (closed with its branch deleted, or the
   wrong PR linked), re-link it, then move the card to Testing`. Git env: identity `GIT_AUTHOR/COMMITTER_NAME|EMAIL` from
   `KANBAN_GIT_NAME` / `KANBAN_GIT_EMAIL` (no default; see A.1.1); PATH appended with
   `~/.local/bin:/opt/homebrew/bin:/usr/local/bin`. (Kanbot) `GH_TOKEN` (the
   `KANBAN_GH_USER` token read at start) only on the calls that reach `origin`: every `git
   fetch origin ...` and `git push --no-verify origin HEAD:<head>`, so gh's credential helper (`gh auth
   git-credential`) authenticates an HTTPS `origin` as that user rather than as gh's active
   account. Every other git call and the dependency installs get none: the installs run the
   PR's lifecycle scripts (A.2.11, child environment). (Kanbot, T-585) The PR's lifecycle
   scripts and the fixer run unsandboxed and can write the repo's `.git/config`, and
   anything it makes a fetch or push run would run with the token. So the fetches and the
   push carry this command-line config, in this order (passed as `GIT_CONFIG_COUNT`,
   `GIT_CONFIG_KEY_<n>`, `GIT_CONFIG_VALUE_<n>`; git reads it after the repo's config, so
   it wins, and passes it to its own child processes). (T-687) Command-line config already
   in the runner's environment (read once when the run starts) is kept: its entries come
   first, unchanged, and these 12 are numbered after them, so they still win:
   - `core.hooksPath=/dev/null`: no repo hook. husky's `prepare` points `core.hooksPath`
     into the PR's own `.husky/`, and a fetch or push runs more than `pre-push`:
     `reference-transaction` on every ref it updates, `pre-auto-gc` from a fetch's
     automatic maintenance. The push also adds `--no-verify`. CI checks the pushed commit
     instead, as it does for every push.
   - `credential.helper=` (empty), then `credential.helper=!gh auth git-credential`: the
     empty value drops every helper read before it (the repo's, URL-scoped
     `credential.<url>.helper`, the user's own), so gh's helper is the only one asked for
     the password and the only one told it on `store`.
   - `core.askPass=<user's>` and `core.sshCommand=<user's>`: no repo-chosen password prompt
     or SSH command, but the user's own one is kept. Read once, at the run's first fetch,
     never from the repo's config: `core.sshCommand` from the runner's own command-line
     config above (its last entry; an empty value counts as unset; T-705), else the user's
     global config file, else the system one (`git config --global|--system --includes --get`, run in the
     project's repo, so a global `includeIf "gitdir:..."` matches it as in the fetch itself;
     T-687), else `GIT_SSH` from the runner's environment (single-quoted for the shell),
     else `ssh`; `core.askPass` the same way, else `SSH_ASKPASS`, else empty. This keeps git's own order (command-line config
     before the files, `core.sshCommand` before `GIT_SSH`, `core.askPass` before `SSH_ASKPASS`), which a pinned value would
     otherwise cut short. `GIT_SSH_COMMAND` / `GIT_ASKPASS` in the runner's environment
     still win over both. A `core.sshCommand` set only in the repo's own `.git/config` (a
     per-repo key, say) is ignored on these calls; pick the key with an SSH host alias in
     `~/.ssh/config` (`git@github.com-work:o/r.git`), which plain `ssh` honours, or set the
     command in the user's global config (an `includeIf "gitdir:..."` there works) or
     `GIT_SSH_COMMAND`.
   - `protocol.ext.allow=never`, `protocol.file.allow=never`, `protocol.git.allow=never`:
     no transport that runs a local program the repo's config picks (`ext::<command>`, a
     local path's `remote.<name>.uploadpack` / `receivepack`, which are multi-valued with
     the repo's value first and cannot be pinned, `git://`'s `core.gitProxy`). The review's
     `origin` is GitHub over HTTPS or SSH. `GIT_ALLOW_PROTOCOL` in the runner's own
     environment still wins over every `protocol.*` setting: `scripts/memcheck.sh` sets it
     to `file`, as its scratch `origin` is a local path.
   - `core.fsmonitor=false`, `core.alternateRefsCommand=true`,
     `fetch.recurseSubmodules=false`, `maintenance.auto=false`: no other local program a
     fetch runs. A fetch reads the index for its submodule check, which runs a repo-set
     fsmonitor program; once `objects/info/alternates` is written it runs
     `core.alternateRefsCommand` (`true` lists no alternate refs); it fetches no submodule;
     and it skips the `git maintenance run --auto` it would end with. That step's `gc
     --auto`, which the repo's `gc.auto` / `gc.autoPackLimit` can trigger, repacks with
     `--cruft`, which runs every `gc.recentObjectsHook` through the shell. That key is
     multi-valued, so it cannot be pinned.
   Not covered: network config in the repo (`http.proxy`, `http.sslVerify`,
   `url.<base>.insteadOf`) still applies to these calls; only keeping the lifecycle
   scripts and the fixer away from `.git/config` closes that.
8. Always at the end: `git -C <repo> worktree remove --force <wt>` + `worktree prune`.
   (Kanbot, T-750) A failed remove is logged as a warning with git's message; the sweep below
   tries it again. A runner that never reaches this step leaves its `wt` behind.

loop() (each iteration checks the 2 h deadline -> Block `review: run exceeded 2 h`; card still
Testing and not archived else comment `review: card left Testing, stopping` exit 0; fresh PR):
1. If `mergeable=="CONFLICTING"` and PR head != local HEAD: `_settle_pr` (poll up to 6x30 s until
   heads match, else re-sync the checkout and restart the iteration).
2. If still CONFLICTING: fix round with brief `This PR conflicts with <base>. Resolve the merge
   conflicts: merge origin/<base> into this checkout (git fetch origin <base>; a merge commit,
   never a rebase) and resolve them.` (a Codex or Gemini fixer: the runner starts the merge and
   the brief differs, A.2.11).
3. `_wait_ci`: loop {2 h check; fresh PR; local sha = `git rev-parse HEAD`; if PR `headRefOid` !=
   sha: `git fetch` + `git checkout --detach origin/<head>`, state pending; else `gh pr checks
   <url> --json name,state,bucket,link` (read stdout even on nonzero exit; "no checks reported" =>
   []; other failure raises), `core.ci_state`; once any checks seen, a later empty list counts as
   pending; Kanbot: so does an empty list less than `NO_CHECKS_GRACE_SEC=120` s after the run's
   own push (a fix round's, a base merge's), as GitHub may not have registered that push's checks
   yet}. On `failure`, within 120 s of a rerun -> keep polling. Kanbot: when every failing
   check (bucket fail/cancel) links an Actions job (`.../actions/runs/<run>/job/<job>`) and `gh api
   repos/<o/r>/actions/jobs/<job>` shows no `runner_name` and no `steps`, the jobs never ran (a
   GitHub runner outage, not a code failure): no fix round. Up to `MAX_RUNNER_RERUNS=2` times per
   run: `gh run rerun <run> --failed -R <o/r>` for each of their runs, comment `review: <names
   joined ", "> never got a GitHub runner (no steps ran), re-running it|them (N of 2)`, restart
   the 30-min CI deadline and keep polling. The third time -> Block `review: CI never got a GitHub
   runner (runner outage) after 2 re-runs: <names>` (a transient block, A.2.8). A check with no
   Actions job link, a job lookup error, or a job with a runner or steps is a real failure: first
   time per sha -> `gh run list -R <o/r> --branch <head> --json
   databaseId,conclusion,headSha` and `gh run rerun <id> --failed -R <o/r>` for runs with
   `headSha==PR head` and conclusion in {failure,cancelled,timed_out}; then wait up to
   RERUN_GRACE_SEC=120 s polling every 30 s; still failing => return failure. `success` or `none`
   returns. Kanbot (T-565): GitHub runs no `pull_request` checks on a conflicting PR, so a PR
   that starts conflicting while the run waits (the base moved) would wait 30 min for checks
   that never come. Each poll's fresh PR (no extra call) is read for that: with the PR head equal
   to the local sha, when the state is `pending` (no checks after checks were seen, or pending
   checks) or `none` and `mergeable` is `CONFLICTING`, the wait ends at once and the loop takes
   step 2's merge round on the merge budget (taken even if the next read of `mergeable` is
   stale, as for a conflict at merge time), then waits for the new head's CI. `UNKNOWN` (GitHub
   still computing) keeps waiting. Kanbot (T-557): a job still queued with no runner is the same outage. While CI is
   `pending` (so every other check is done or pending too), the run notes when it first saw
   each pending check pending. Once every pending check has been pending for
   `QUEUED_NO_RUNNER_SEC=600` s, links an Actions job, and `gh api repos/<o/r>/actions/jobs/<job>`
   shows `status` `queued` with no `runner_name` and no `steps`, the run first reads the repo's
   running jobs (T-566): `gh api repos/<o/r>/actions/runs?status=in_progress&per_page=100`, then
   `gh api repos/<o/r>/actions/runs/<id>/jobs?per_page=100` for each run. A job `in_progress` on
   the same runner OS as a queued one (by its `labels`: the `macos*`, `ubuntu*`/`linux*` or
   `windows*` family, or a shared label when neither names an OS; a `self-hosted` job shares a
   pool only with `self-hosted` jobs, never with a hosted image) means it waits on the
   account's concurrency limit: no cancel, the 600 s of those checks restart, the 30-min
   deadline still runs. A failed read (of a queued job or of the running jobs) makes no cancel
   at this poll and keeps the 600 s running; the jobs are read again after a back-off that
   starts at one poll (30 s) and doubles after each failed read in a row, up to 600 s, and a
   read that works resets it (T-613). Otherwise, within
   `MAX_RUNNER_RERUNS`,
   `gh run cancel <run> -R <o/r>` for each of their runs (GitHub cancels no single job), comment
   `review: <names joined ", "> waited over 10 min in the queue with no GitHub runner, cancelling
   and re-running it|them (N of 2)`, restart the 30-min CI deadline and the 600 s of those
   checks. The cancelled jobs then fail with no steps and take the path above, with no second
   count or comment: `gh run rerun <run> --failed`. A refused re-run (the cancelled run is still
   finishing) keeps the run on that free re-run, tried again at the next poll; the runs that were
   accepted in the same poll get `RERUN_GRACE_SEC`, as any re-run does (T-586). A refused run
   leaves the cancelled set once CI is no longer `failure`, so a later failure of it is a fresh
   runner outage, charged on the budget. Still refused 30
   min after the cancel (timed from the cancel, not from a re-run accepted meanwhile, T-613)
   -> comment `review: GitHub refused to re-run the cancelled CI run for 30
   min, click Review & merge to retry`, exit 75. Budget spent -> the same Block `review: CI
   never got a GitHub runner (runner outage) after 2 re-runs: <names>`. A pending check with no
   Actions job link, or beside a job that has a runner (read once, then waited on), keeps the
   30-min wait. A job GitHub cancelled itself with no steps (bucket fail or cancel) is a
   no-runner job as above. Pending past 30 min -> comment `review: CI still pending after 30
   min, click Review & merge to retry`, exit 75.
   - CI green = `core.ci_state`: [] -> `none`; any bucket in {fail, cancel} -> `failure`; all
     buckets subset of {pass, skipping} -> `success`; else `pending` (fail closed).
   - Kanbot (T-520): when any bucket is `pending`, `gh pr view <url> --json statusCheckRollup`
     (best effort: a failure changes nothing). A pending check whose rollup entry (same
     `detailsUrl` as its `link`, or same name when it has no link) has a conclusion and a real
     `completedAt` at least `STALE_CHECK_GRACE_SEC=180` s ago takes that conclusion's bucket:
     SUCCESS -> pass; SKIPPED, NEUTRAL -> skipping; CANCELLED -> cancel; FAILURE, TIMED_OUT,
     ERROR, STARTUP_FAILURE, ACTION_REQUIRED -> fail. GitHub sometimes leaves a finished check
     run `IN_PROGRESS`; a check still running has no conclusion and stays pending. This applies
     to every `gh pr checks` read (wait, pre-merge check, red-CI sweep).
4. Failure: fix round with brief `CI is failing on this PR. Fix the failures below.\n\n<Failing
   checks: names (buckets fail/cancel)\n<gh run view <id> --log-failed -R <o/r> last 1500 chars
   each>>` (text capped 3000).
5. Review: `reviewed = HEAD sha`; `reviews += 1`; run claude (A.2.4) with the full review
   prompt, or (Kanbot, T-529) the re-review prompt when the review before asked for a fix
   round (step 6) and no merge round came since; usage-limit detect;
   `parse_verdict`; unparsable -> Block `review: could not read the review verdict: <err>`
   (Kanbot, T-675: a reply that is not a failed run is asked for once more first, of the
   agent that gave it: after a fallback (A.2.11), the fixer again, without a second fallback
   comment; T-683).
   Comment `findings_comment(n, findings)`: `🔍 review round N: clean` or `🔍 review round N:` +
   lines `[important|nit] file[:line] — summary`.
6. `important` findings -> fix round `Fix these blocking review findings on this PR:\n<[sev]
   file:line — summary lines>`. Nits never block. Else `_merge`.

Re-review (**Kanbot change from the Python runner**, T-529; agent-kanban reviewed the whole PR
again each round, and a fresh full review tended to raise new, unrelated findings that cost
another fix round): before step 6's fix round the run keeps `reviewed` and the blocking finding
lines. The next review (step 5) uses them once: its prompt (A.2.4) lists those findings and the
range `git diff <kept sha>..<HEAD sha>`, so CI fix rounds in between are part of the range.
Any merge round (step 2, the conflict detour) drops them: the review after it is a full one,
of the merge result. The first review of a run, a review after a clean review whose merge saw
the head move, and Review only (A.2.10) are full reviews. The verdict schema, the
`🔍 review round N` comment and the budgets do not change. `runner.log` (and so `review.log`)
says which kind each round was: `review round N: full review of PR #<n>`, or `review round N:
re-review of the fix, <old sha7>..<new sha7>, K finding(s) to confirm`. Every reviewer
re-reviews: Claude with the A.2.4 prompt, Codex, Gemini and the chat APIs with their own
re-review prompt and the diff of the fix only (A.2.11).

_fix_round(budget, brief): the conflict brief (step 2) takes a round from the merge budget
(`MAX_MERGE_ROUNDS`); CI (step 4), review findings (step 6) and an on-demand `fix` brief take
one from the code budget (`MAX_FIX_ROUNDS`). Budget used up -> Block, code:
`review: still not clean after 2 code-fix rounds (CI and review findings):\n<remaining>`;
merge:
`review: still not clean after 3 merge rounds (conflicts with the base branch):\n<remaining>`.
rounds++ (merge rounds++ too for a merge round); deps install (A.2.5); old=HEAD; run claude
fix; usage-limit check; if HEAD unchanged -> Block `review: fix round N produced no commit:
<result, last 300 chars>` (the agent's result says why, e.g. nothing to fix; bare line when the
result is empty; kanbot addition, the Python runner gave the bare line only); claude rc!=0 or
is_error -> Block `review: fix
round N failed: <result[:300]>`; card still testing check; deps again; `git -C <wt> push origin
HEAD:<head>`. OK -> comment `🔧 fix round N:` + commit subjects (`git log --first-parent
--format=%s <old>..HEAD`). Push failure: only a line matching `^\s*! \[rejected\]` counts as a
race: first time comment `review: push rejected (someone pushed meanwhile); re-checking` +
refresh the checkout; second -> Block `review: push rejected twice: <tail 1500>`; non-race ->
Block `review: push failed: <tail>`. **Kanbot change:** the push and the dependency installs run
with `NO_COLOR=1` and `FORCE_COLOR=0`, and every quoted command output (push and install tails,
`git` errors, the merge refusal, CI failed logs) goes through `ext::plain` first: terminal escape
sequences and control chars stripped, `\r` overwrites resolved, box-drawing rules over 3 chars
shortened, blank runs collapsed, trimmed; the tail or head is cut after that, so a push
rejection's text is not pushed out by colour codes (the push runs no repo hook, so no hook
output comes back from it). Rounds are numbered across both budgets (`🔧 fix round 3`,
`fix-3.json` after two merge rounds). **Kanbot change from the Python runner**: agent-kanban
counted conflict, CI and review fixes together (`rounds >= 2` -> Block `review: still not clean
after 2 fix rounds:\n<remaining>`), so on a busy repo two base merges used up the budget and a
later review finding was never fixed. Kanbot gives merge-only rounds their own budget of 3.

_merge(reviewed, method): fresh PR; if head != reviewed -> `_head_moved` (first time refresh the
checkout and loop; second -> Block `review: PR head kept moving while merging, not merging`).
Re-read checks: need `success`, or (`none` AND mode != auto AND no checks ever seen in this run);
Kanbot: `none` with no checks ever seen in this run is enough in mode auto too (T-518: the sweep
starts such a review only after the PR reported no checks for 600 s, or on a conflict, and
`_wait_ci` waits out the grace after the run's own push);
else head_moved path with `review: CI is no longer green (<state>) after the review`. In auto
mode: sensitive-file gate (A.2.6); if hits OR `changedFiles - len(files) > 0` -> comment `🛡
reviewed and green, but it touches <files joined ", " | "N+ files" | "more files than GitHub
lists (N changed)"[ and K more files not listed]>: needs your merge (click Review & merge)`,
finish with NO merge (card stays Testing). Auto and project.auto_merge now off -> comment
`review: auto-merge was turned off, not merging`. Card not Testing -> comment `review: card left
Testing, not merging`. Merge: `gh pr merge <url> --<merge|squash> --match-head-commit <reviewed
sha>`; failure text matching `head branch was modified|head commit` (case-insens.) => head_moved
path; failure text containing `merge commit cannot be cleanly created` (case-insens.) => conflict
detour (below); (Kanbot) a network error (below) => Block `review: network error: gh pr merge
failed: <text[:300]>`, the merge is never sent twice (it may have gone through: the A.2.8 retry
reads the PR again and finds it merged); else Block `review: merge refused: <text[:400]>` (branch
protection, required reviews, ...).

Conflict detour (**Kanbot change from the Python runner**, which blocked with `review: merge
refused: ...` when another PR merged between the review and the merge): taken when the fresh PR
of `_merge` (after the head check, before the checks) has `mergeable == CONFLICTING`, or on the
refusal above. Keep the PR's own diff at the reviewed head (`git -C <wt> fetch origin
+refs/heads/<base>:refs/remotes/origin/<base>`, then `git -C <wt> diff --no-color --no-ext-diff
origin/<base>...HEAD` without `index` lines and with each `@@ ... @@` line reduced to `@@`;
unreadable = none), comment `review: PR #N conflicts with <base> since the review (another PR
merged first); merging <base> again` and loop. The next pass takes step 2 (the conflict brief fix
round, same round budget) even when `mergeable` no longer says CONFLICTING, then waits for CI.
Before step 5's review, a kept diff is compared with the PR's diff now: equal -> comment `review:
merging <base> left the PR's changes as reviewed, not reviewing again` and `_merge` the current
head without a review; else review as usual. The kept diff is used once. Success: `POST /api/tasks/{id}/move
{"to_status":"done","comment":"✅ merged #N at <sha7>","expected_from":"testing"}`; if the move is
refused: plain comment; on a move error comment `<msg> (could not move the card: e)`. (Stats
counts `✅ merged #%` comments.)

Open findings at merge (**Kanbot**, T-561; agent-kanban left them in the `🔍 review round`
comment of a Done card, where nobody acted on them): the run keeps the non-`important`
findings of its last full review, plus those of every re-review after it (a re-review reads
only the fix, so the full review's nits are still open); a full review replaces them. When `gh
pr merge` succeeds with findings kept, the run, after the move to Done, posts `POST
/api/tasks/{id}/review-followup {"pr_url":<url>,"findings":[{severity,file,line,summary}]}`.
Once per PR: a card of the parent's project (archived ones too) that the same actor created
(its `create` history row) and that has a `url` link equal to `pr_url` is the follow-up already
filed, and the board answers with it. (Kanbot, T-584) A blank `file` is a PR-wide finding: the
line reads `- [sev] (whole PR) — summary`; a finding with a blank summary is left out, and the
others are filed (400 only when none has a summary). A trailing `/` on `pr_url` is dropped.
Else it files one card in the parent's project: title `Review follow-up: <N>
open finding(s) of PR #<n> (<card id>)`, description `PR #<n> (<url>) of <card id> was merged
with these review findings still open:` + a `- [sev] file[:line] — summary` line each + `Fix the
real defects, each with a test; answer the others in a comment.`, acceptance `Every finding above
is fixed with a test, or answered with why it needs no change.`, priority normal, no size, a
`url` link to the PR (not `pr`: the worker sync and the review runner would take a `pr` link as
the new card's own PR), status the `review_followup_status` setting (A.2.11; `backlog` default,
or `approved`), actor `agent:review`. Created -> comment `📝 <N> open finding(s) of PR #<n> filed
as <id>`; one filed before for that PR -> `runner.log` line only; an error -> comment `review:
could not file the open findings of PR #<n> as a follow-up card: <e>`, the merge stands. No
merge (gate, refusal, Block, an `already merged` PR found by a later run) files nothing.
(Kanbot, T-606) `<N>` in that comment counts only the findings that have a summary, as the
card's title does; when none has one, the runner files nothing and says nothing.

Block(reason): `POST move {"to_status":"blocked","comment":reason,"expected_from":"testing"}`; if
refused, plain comment. Other terminal handlers: ClaudeUnavailable -> Block `review: <e>`;
ClaudeTimeout -> Block `review: claude timed out`; unexpected exception -> comment `review: runner
crashed: <e>`, exit 1. (Kanbot) An unexpected error that is a network error (below) -> Block
`review: network error: <e>` instead, which the A.2.8 retry brings back to Testing.

(Kanbot) Network errors of the review's `gh` calls: stderr matching (case-insens.) `tls handshake
timeout`, `i/o timeout`, `operation timed out`, `connection timed out`, `connection reset`,
`connection refused`, `could not resolve host`, `no such host`, `network is unreachable`,
`unexpected eof`, `http 5\d\d`, `bad gateway`, `service unavailable`, `gateway timeout`,
`5\d\d internal server error`, `something went wrong while executing your query` (GitHub's
GraphQL 5xx), or gh's offline message `error connecting to <host>` /
`check your internet connection`. Every `gh` call of the runner except `gh pr merge` is run again
after 2 s and then 5 s when it fails with one; the board's GitHub sweeps do not retry (they run
again within a minute).

### A.2.4 Claude invocations (headless, cwd = checkout)
- Binary resolution: `$CLAUDE_BIN`, else `~/.local/bin/claude` if executable, else `which claude`,
  else newest `~/Library/Application Support/Claude/claude-code/*/claude.app/Contents/MacOS/claude`;
  none => ClaudeUnavailable("claude CLI not found"). Optional `--model $KANBAN_REVIEW_MODEL`.
  stdin devnull, own session, timeout 1800 s (SIGTERM, wait 15 s, SIGKILL -> ClaudeTimeout).
  stdout parsed as one JSON object (`is_error`, `result`, `structured_output`); non-JSON =>
  `{is_error:true,result:<last 300 chars>}`. Env: gh token env + PATH prefixed with tool dirs +
  git identity. (Kanbot) Only the review call gets `GH_TOKEN` (its prompt runs `gh pr diff`);
  the fix call gets none (A.2.11, child environment).
- Review: `claude -p <review_prompt> --output-format json --json-schema <VERDICT_SCHEMA json> --permission-mode dontAsk --allowedTools Bash Read Grep Glob --disallowedTools "Bash(git push:*)" "Bash(gh pr merge:*)" "Bash(git rebase:*)"`.
  Prompt: `Review pull request <url> for correctness bugs before it is merged. The PR head is checked
  out in the current directory; read the diff with \`gh pr diff <n>\` and read the surrounding code
  as needed. Look for real defects: logic errors, broken edge cases, crashes, races, data loss,
  security problems, and violations of the repo's CLAUDE.md rules. Verify each finding against the
  code before reporting it. Report every finding in the structured output: severity 'important'
  for a bug that must be fixed before merge, 'nit' for anything else (style, minor cleanups).
  Credential or secret exposure, data loss and a regression of an existing behavior are never
  'nit': report them as 'important', so a fix round handles them. An empty findings list means
  the PR is clean. Do not edit any file and do not post anything to GitHub.`
  The `Credential or secret exposure ...` sentence (the severity rule) is a **Kanbot
  addition** (T-561): nits never block a merge, and reviewers had tagged a credential leak and
  a regression `nit`. It follows the severity definition in every review prompt: the
  re-review below, and Codex's, Gemini's and the chat APIs' (A.2.11).
- Re-review (Kanbot, T-529; A.2.3 step 5): the same line with this prompt: `Re-review pull
  request <url> after a fix round. The previous review round of PR #<n>, at commit <old sha>,
  asked to fix these findings:\n<[sev] file:line — summary lines>\nThe fix is the change since
  then; the PR head (<new sha>) is checked out in the current directory: read the change with
  \`git diff <old sha>..<new sha>\` and read the surrounding code as needed. (1) confirm that
  each finding above is fixed: report one that is not fixed again, with severity 'important'.
  (2) check that change for regressions: logic errors, broken edge cases, crashes, races, data
  loss, security problems, and violations of the repo's CLAUDE.md rules. Do not re-review code
  that change did not touch: the rest of the PR was reviewed in the previous round. Verify each
  finding against the code before reporting it. Report every finding in the structured output:
  severity 'important' for a bug that must be fixed before merge, 'nit' for anything else
  (style, minor cleanups). <severity rule> An empty findings list means the findings are fixed
  and the change is
  clean. Do not edit any file and do not post anything to GitHub.`
- VERDICT_SCHEMA: `{"type":"object","required":["findings"],"properties":{"findings":{"type":"array","items":{"type":"object","required":["severity","file","summary"],"properties":{"severity":{"enum":["important","nit"]},"file":{"type":"string"},"line":{"type":["integer","null"]},"summary":{"type":"string"}}}}}}`.
  `parse_verdict`: `is_error` -> fail with `result[:300]` (or "no structured_output");
  `structured_output.findings` must be a list and every item valid (strict; any bad item fails
  the whole verdict); bool is not a line number. Kanbot (T-675): `structured_output` an object
  with no `findings` key -> `the reviewer answered with a JSON object without a \`findings\`
  list (keys: <sorted, up to 5>), not a verdict` (never the raw values).
- Fix: `claude -p "<findings_text>\n\nFix only these. Run the repo's checks; its dependencies are
  already installed when it has a lockfile, so install nothing else. Run checks in the foreground
  and wait for them to finish: no background tasks or monitors, and do not end your turn while
  anything you started is still running. CI after the push is the real verification. Commit your
  changes (git commit; the author identity is already set) with a message ending with the line \`Co-Authored-By: <KANBAN_COAUTHOR>\`. Do not push, do not merge, do not
  rebase, do not post to GitHub." --output-format json --permission-mode dontAsk --allowedTools Bash Read Edit Write Grep Glob --disallowedTools <same 3 denied>`.
  The foreground sentence is a kanbot addition: `claude -p` stops background tasks some minutes
  after the last turn, so a fix agent that ended its turn "waiting for the tests" lost them and
  committed nothing. The prompt forbids them rather than the runner keeping `claude -p` alive.
- Usage limit (`is_usage_limit`): if rc != 0 or is_error, and `result + stderr(last 2000)` matches
  (case-insens.) `usage limit reached|hit your [a-z0-9 -]*limit|limit will reset|\brate[ _]limit(ed)?[ _](error|exceeded)\b|\btoo many requests\b|\boverloaded_error\b`
  -> comment `review: Claude usage limit reached, click Review & merge to retry`, exit 75.
- (Kanbot) The reviewer and the fixer may be another provider (Codex, Gemini, Groq, NVIDIA;
  A.2.11). Claude's invocations above stay as they are when Claude is chosen. A non-Claude
  provider that hits its usage limit comments `review: <Name> usage limit reached, click Review
  & merge to retry` (`<Name>`: `Codex`, `Gemini`, `Groq`, `NVIDIA`), exit 75.
- Tokens (Kanbot): after every review and fix call (before the usage-limit check), the answer's
  `usage` (`input_tokens`, `output_tokens`, `cache_read_input_tokens`,
  `cache_creation_input_tokens`), `total_cost_usd`, `num_turns` and the model (the
  `modelUsage` key with the highest `costUSD`, else `KANBAN_REVIEW_MODEL`) are read. An answer
  with no `usage` object, or one without the input or output count, records nothing; cache
  counts default to 0, cost and turns to null. Otherwise the run logs
  `usage: <kind> <round>, model <model|default>, tokens in <n> out <n> cache read <n> write
  <n>, cost $<4 decimals>|unknown[, <n> turns]` (kind `review`, `fix`, or `merge` for a fix
  round that only clears conflicts; round = the review or fix round number) and posts the
  call to `POST /api/tasks/{id}/review-usage`. A refused post is a warning, never a stop.
  The model fallback is the `--model` of the agent that made the call; a non-Claude
  reviewer or fixer (A.2.11) answers with no `usage` and so records nothing.

### A.2.5 Dependency install (before every fix-round claude call and before push)
Runs in the checkout root, then in each direct subfolder in name order (hidden folders and
`node_modules` skipped), each one only if it has a `package.json` and a lockfile (a monorepo often
has none at the root; kanbot addition, the Python runner looked at the root only). First lockfile
present wins: `pnpm-lock.yaml`
-> `pnpm install --frozen-lockfile`; `yarn.lock` -> `yarn install --frozen-lockfile` (or `yarn
install --immutable` if `.yarnrc.yml` exists); `bun.lock`/`bun.lockb` -> `bun install
--frozen-lockfile`; `package-lock.json`/`npm-shrinkwrap.json` -> `npm ci`. Skipped if sha256 over
(package.json + lockfiles) name+bytes equals the last install digest for that folder (a failed
install is not retried unchanged). A failing folder does not stop the others; failure only comments
`review: could not install dependencies, the push may fail: <tail 600>`, one line per failed folder,
prefixed `<folder>: ` outside the root.

### A.2.6 Auto-merge blockers (sensitive files; only in mode `auto`)
`SENSITIVE_PATTERNS = ["**/migrations/**", "*migration*", ".github/**", "*.lock", "package-lock.json", "pnpm-lock.yaml", "uv.lock", "Cargo.lock", "Podfile.lock", "gradle/libs.versions.toml", ".env*", "*secret*", "*.pem", "*.key"]`
Glob-to-regex: `**/` -> `(?:.*/)?`; `**` -> `.*`; `*` -> `.*` (crosses `/`!); `?` -> `.`; others
escaped; anchored full-match. A path is sensitive if the regex matches the full path OR its
basename. Case-sensitive. Note `*migration*` and `*secret*` match anywhere in the path/basename.
Also blocks when the PR lists fewer files than `changedFiles` (GitHub truncates at 100). Button
mode (a human click) never applies the gate and may merge when no CI checks exist (`none` ok only
if no checks ever seen; Kanbot: mode `auto` too, see `_merge`).

### A.2.7 Card moves and comments summary (actor `agent:review`)
- Moves: testing->done (merge or already-merged), testing->blocked (any Block),
  blocked->testing (a retry after a transient failure, A.2.8). Comments: listed above verbatim;
  plus the `automation` actor move to blocked on max_runs, and the server's CI watch comments
  `review: waiting, CI is failing: ...` and `review: waiting, CI still pending after 30 min: ...`
  (A.2.1), `review: CI is failing and <base> moved to ...` (A.2.1) and `review: trying again
  (k of 3) after: ...` / `review: tried again 3 times, ...` (A.2.8).
- Review never touches Approved/in_progress; mode `auto` never overrides a human's Blocked.
  Modes `review` and `fix` never move the card (A.2.10).

### A.2.8 Retry after a transient failure (every 60 s, with the GitHub CI sweep)
Nothing happens while `automation_paused` is set; `autopilot_enabled` is not needed.
- Candidates: cards in `blocked`, not archived, whose latest move into `blocked` was made by
  `agent:review` with the comment `review: claude timed out` (Kanbot: or `review: <provider id>
  timed out` for codex, gemini, groq, nvidia) or a comment starting with
  `review: could not check out the PR branch` or (Kanbot) `review: CI never got a GitHub runner`
  or (Kanbot) `review: network error` (A.2.3).
  The reason is that comment without `review: `. (Kanbot) A checkout block whose comment
  contains `couldn't find remote ref` is not transient (the branch is gone from the remote and
  waiting won't bring it back), nor is `review: the PR branch <head> is missing on the remote`
  (A.2.3 step 7): neither is retried. Other fetch failures (network, auth) stay transient.
- Retries of the episode: moves `blocked -> testing` by `agent:review` whose comment starts with
  `review: retrying after a transient failure`, after the latest move into `testing` by any
  other actor (a person or worker sending the card to Testing starts a new episode).
- Retry N (at most 5) is due once the block is older than the retry delay N: 5, 10, 20, 40,
  then 60 minutes. A card without a PR, or with no `KANBAN_GH_USER`, is left alone. Due: in one
  transaction the card moves `blocked -> testing` (`expected_from: blocked`) with `review:
  retrying after a transient failure (<reason>), attempt N of 5` and its `command_runs` row is
  reset, so the max_runs budget does not stop the retries. Then a review is submitted: mode
  `auto` when the project has Auto-merge on (and the `rule_firings` dedupe is recorded for the
  new `moved_at`), else `button`. (Kanbot) It runs with the reviewer chosen for the run that
  failed (`command_runs.last_reviewer`, read in that transaction before the reset), else the
  settings' reviewer.
- After 5 retries the card stays blocked, and the comment `review: still failing after
  automatic retries (<reason>, 5 retries): move the card to Testing and click Review & merge to
  try again` is posted once for that block.
- (Kanbot, T-592) The cap of 5 applies by block kind. A block whose class (`domain::transient`)
  is recoverable has no cap: `review: network error` (its text classified, an unmatched one being network; an HTTP 503 is an outage, `HTTP 401: Bad credentials` is permanent and capped), `review: CI never got a GitHub
  runner` (API outage), and a checkout failure whose text classifies as network, outage or usage
  limit. (T-681) A `review: network error` block ending with `(json_validate_failed)` is capped:
  a diff the model cannot answer in JSON fails every retry, each one 3 paid calls. A timeout
  block, and a checkout failure that classifies as permanent (for example `HTTP
  401: Bad credentials`) or that nothing matches, keep the cap and the text above. The delay of
  retry N stays 5, 10, 20, 40, then 60 minutes. An uncapped retry moves the card with `review:
  retrying after a transient failure (<reason>), attempt N` (no `of 5`). (T-698) The cap
  counts only the episode's retries of capped blocks (a retry belongs to the latest block
  before it), and so does N in `attempt N of 5`: uncapped retries made earlier (a run of
  network errors) do not use it up, so a capped block that follows them still gets its 5
  retries. N of an uncapped retry counts every retry of the episode.
- (Kanbot, T-592) An uncapped episode with at least one retry whose first block (the first move
  into `blocked` by `agent:review` after the episode start) is 6 hours old gets, in the sweep
  that finds no comment by `agent:review` starting with `↻ still failing` in the last 6 hours
  (the hourly `review: retrying` comments do not count), the comment `↻ still failing: <class> — <error line>; <N> tries since
  <first block, UTC>; next try <due time, UTC>` (actor `agent:review`), and the same sweep then
  goes on to the retry if it is due. So it recurs about every 6 hours while the failure lasts. Only
  notes of the current episode count for that 6-hour dedupe (earlier episodes' notes are ignored).
- (Kanbot, T-573) An auto run that ends in Testing. Exit 75 (try again later) is not counted
  as a run and leaves the card in Testing, and so does a crash that Blocks nothing. The
  retries above only look at Blocked cards, so such a card would wait for a click.
  - When a job finishes (A.2.2) in mode `auto` with exit 75 or another nonzero code, and its
    card is still in `testing` and not archived, the same transaction records `rule_firings`
    key `builtin:review-again-due`, anchor `<moved_at>|<exit code>`, fired_at = the end. Any
    other finish of the card's job (exit 0, no code, a spawn failure, another mode) forgets
    it, along with the head below.
  - The 60 s sweep (after the A.2.8 retry above; nothing while `automation_paused` is set, and
    the rows are kept for later) takes each such row. The row is dropped (logged, no comment)
    when the card is gone, archived, out of `testing`, or moved since (`moved_at` differs: a new
    stay), when its project's Auto-merge is off, when it has no PR, or when there is no
    `KANBAN_GH_USER`. While a review job of the card is queued or running, it waits.
  - (T-592) The class of the ended run comes from the tail of the row's anchor. Exit 75 is
    recoverable: `usage limit` when the newest comment by `agent:review` of the stay (history
    rows of the card at or after `moved_at`) classifies as a usage limit
    (`domain::transient`), else `api outage`. The spawn-failure tail (`spawn`) is recoverable
    in the same way when the stay has an uncapped retry (a row `builtin:review-again`, anchor
    `<moved_at>#u1`), so a spawn failure never ends the retries of an exit-75 stay (except
    right after an upgrade, T-733 below). That holds
    whichever retry failed to spawn, a crash's capped retry included: the stay is looked at,
    not the slot, since a queued retry's failed start (T-579) does not know its slot. Any
    other exit code, and the `spawn` tail otherwise, are `permanent`: the cap of 3 and the
    delays below, the give-up comment unchanged.
  - Retry k of the stay is the first k in 1.. with no row `builtin:review-again`, anchor
    `<moved_at>#<k>` for a permanent run (only k in 1..3 count) or `<moved_at>#u<k>` for a
    recoverable one. The two are counted apart: a crash after any number of uncapped retries
    still has its 3. (T-733) Upgrade from a build before T-599: it recorded the uncapped
    retries as `<moved_at>#<k>` too, and those rows are not renamed (an unannounced slot of a
    spawn failure cannot be told capped or not). For a card already in `testing` at the
    upgrade, they count as the stay's permanent retries: a crash of that stay after 3 of them
    gives up at once, and so does a spawn failure before its first uncapped retry (there is
    no `<moved_at>#u1` yet, so the `spawn` tail is `permanent`, though the run that failed to
    start was an exit-75 retry). Its uncapped retries start again at 1 with the first delay,
    and the still-failing note's `<n>` counts from 0. That lasts until the card leaves Testing: a new
    stay starts clean. A database with no `builtin:review-again` row of a card in `testing`
    at the upgrade is not affected. A permanent run is due once it
    ended 10, 20, then 40 minutes ago (k = 1, 2, 3). A recoverable run has no cap and is due
    at `next_try_at`: the run's end plus the shared back-off (5, 10, 20, 40, then 60
    minutes for k = 1, 2, 3, ...); for a usage limit not before the reset of the reviewer
    CLI's last fresh usage reading (`UsageGates::limit_reset`: the 5-hour window's reset,
    Gemini's day window's, T-736), when it is after the run's end and within one window of it
    (5 hours; 24 hours for Gemini's day window), else the reset named in the comment, plus 2
    minutes. The comment does not carry the CLI's text, so Gemini's day reset counts only
    when the reading shows the day spent (95% used or more): a 429 or an overload with quota
    left waits the back-off.
    The sweep reads the PR head (`gh pr view --json headRefOid,mergeable,baseRefName`; a `gh`
    error waits) the first time it sees the row, records it (`builtin:review-again-head`,
    anchor = head sha), and reads it again when the retry is due. A different head drops the
    row: the run that failed was for another commit.
  - Due: in one transaction, check that no `builtin:review-again` row of retry k exists
    and no review job of the card is queued or running (either means another sweep or a click
    did it: nothing), drop the row, and read `command_runs.last_reviewer`. Then an `auto`
    review is submitted with that reviewer (no run-budget reset, no `builtin:review-auto`
    change). Only when that submit queues or starts the review (T-575) does the sweep record
    `builtin:review-again` for retry k and comment (actor `agent:review`) `review: trying
    again (k of 3) after: <reason>` (a permanent run), or, with no cap, `review: trying again
    (k) after: <reason>`. The reason is `the run asked to try again later (exit 75)`
    or `the review run crashed (exit <code>)`. A crash counts as a run (A.2.2), so a card that
    keeps crashing reaches max_runs and is moved to Blocked by `automation` as usual: that
    retry, like one that finds a job queued meanwhile, is neither recorded nor announced.
    A retry whose process cannot be spawned (T-577; the job finishes at once, not counted) is
    not announced, but its slot is used: `builtin:review-again` for retry k is recorded,
    the `builtin:review-again-head` row is put back as it was, and `builtin:review-again-due`
    is recorded again with anchor `<moved_at>|spawn` and fired_at = that sweep. Retry k+1 is
    then due after its own delay from the failure, its reason is `the review process could
    not be started`, and a spawn that keeps failing reaches the give-up below (a permanent
    run) or keeps being retried on the back-off (a stay with an uncapped retry).
    (T-579) A retry that was queued keeps the `builtin:review-again-head` row while it waits.
    When the queue later comes to start a queued `auto` review (a retry or not) and its
    process cannot be spawned, and its card is still in `testing` and not archived,
    `builtin:review-again-due` is recorded again in the same way (anchor `<moved_at>|spawn`,
    fired_at = the failure, the head row kept): a retry already announced keeps its slot, and
    the next retry or the give-up follows, so the card never shows `trying again` with
    nothing scheduled.
  - (T-592) Before queueing a recoverable retry, when the stay (`moved_at`) is at least 6
    hours old and `rule_firings` key `builtin:review-again-noted` (anchor = `moved_at`) is
    missing or its fired_at is at least 6 hours old, the sweep comments (actor `agent:review`)
    `↻ still failing: <class> — <error line>; <n> tries since <moved_at, UTC>; next try <due
    time, UTC>` (the error line from the newest review comment of the stay, else the reason)
    and records the key with fired_at = now. So it recurs about every 6 hours. It counts as
    A.2.8 does: `<n>` is the retries already run (k - 1 when retry k is about to start, so no
    note is posted before the first retry, k = 1), and `next try` is when retry k is due (the
    run's end plus its back-off, `next_try_at`): the time the note precedes, not an hour later.
  - With the 3 retries of a permanent run spent: comment once per stay (`builtin:review-again-gave-up`,
    anchor = `moved_at`) `review: tried again 3 times, still not reviewed (last: <reason>):
    click Review & merge to try again`, and drop the row.

### A.2.9 Recheck of blocked cards (on request: `POST /api/projects/{id}/recheck-blocked`)
A person asks for it with the Recheck button of the Blocked column. Needs the review queue (503
`review queue not started` otherwise); 404 for an unknown project. `autopilot_enabled` is not
needed. For each card of the project in `blocked`, not archived:
- The reason is the comment of its latest move into `blocked` (null when there is none).
- PR (the agent status's `pr_url`, else the first `pr` link) and `KANBAN_GH_USER` set: `gh pr
  view <url> --json state`. `MERGED`: the card moves `blocked -> done` (`expected_from:
  blocked`, actor = the request's actor, comment `recheck: PR <url> is already merged`); action
  `done`. `CLOSED`: action `left`, nothing moves. This runs even while `automation_paused` is set.
  A `gh` failure is added to the note and the recheck goes on.
- Else, a transient review block (A.2.8 candidate) whose 5 retries are not spent: unless
  `automation_paused` is set, the next retry runs now, without waiting for its delay (the same
  move, comment, `command_runs` reset and review as A.2.8); action `retried`. Retries spent,
  paused, or the review could not restart: action `left`.
- Any other card: action `left`, with a note on what a person can do.
- Response `{checked: n, items: [{id, title, action: done|retried|left, reason, note}]}`.
- The board (B.2.3) gives each card in `blocked` a `blocked_reason`: `{comment, actor, ts}` of
  that latest move into `blocked`, or null; the UI shows its first line under the card title.

### A.2.10 Review only, Fix now and Force (Kanbot; on request)
The card dialog's split button "Review & merge ▾" offers Review & merge, **Review only**,
**Fix now…** and a **Force** checkbox. They all use `POST /api/tasks/{id}/review`, the job queue
(one job per card, `max_reviewers`) and the run budget of A.2.2.
- Body (optional, JSON): `{"mode": "merge"|"review"|"fix", "force": bool, "brief": str,
  "reviewer": str}`, every field optional (`mode` defaults to `merge`, `force` to false, unknown
  fields ignored). No body, an empty body, `{}`, or mode `merge` without force and without
  `reviewer`: A.2.1 exactly. A body with a `reviewer` is not a plain click: it takes the
  on-demand path of this section, mode `merge` included. A body that does not parse
  -> 422 (it never falls back to a merge). Unknown mode -> 400 `mode must be merge, review or
  fix`. Mode `fix`: `brief` trimmed; empty -> 400 `a fix needs a brief`; over 20000 characters ->
  400 `the brief is longer than 20000 characters`. The brief is ignored in other modes.
  (Kanbot) `reviewer` (claude, codex, gemini, groq or nvidia; trimmed, any case)
  is the reviewer of this run instead of the setting `review_provider`; any other value -> 400
  `reviewer must be claude, codex, gemini, groq or nvidia`. It does not change the fixer.
- People only: `force: true` or mode `fix` from a machine actor (`is_machine_actor`) -> 403
  `only a person can force a review or run a fix`; a `reviewer` from a machine actor -> 403
  `only a person can choose the reviewer` (checked first). An agent may ask for mode `review` (capped by
  `max_runs`, as its Review & merge is).
- Refusals (409, in this order): archived -> `card is archived`; status != testing without force
  -> `card must be in testing (is X)`; with force and mode `merge` -> `merging needs the card in
  testing (is X); use Review only or Fix now`; no PR -> `card has no PR (agent status or pr
  link)`; a job queued or running for the card, without force -> `a review is already queued or
  running for this card`; no `KANBAN_GH_USER` -> its message; mode `fix` while the card's worker
  is alive (its newest `workers` row is `running` and has no `gone_since`) -> `the worker is
  still running on this branch; comment on the card instead`. Two writers never push to one
  branch: the queue holds one job per card, and a fix waits for the worker to end.
- Force replaces the card's job before submitting: a queued row is deleted; a running one gets
  `kill -TERM -- -<pid>` (its process group; a job re-attached after a restart is signalled only
  when its pid and `ps -o lstart=` still match), finishes with no exit code and is not counted
  (`runs - 1`). The card gets the comment `review: stopped the running review to start over` or
  `review: dropped the queued review to start over`, actor = the request's actor. The stopped
  run's checkout stays in its run dir, and a claude call it started (own session) may finish on
  its own; it cannot push.
- Mode `fix` writes the brief to `<runs dir>/<task_id>/fix-brief.md` before submitting; the
  runner moves it into its run dir as `fix-brief.md`, so it is never in argv of `kanbot review`
  and a later run never reuses it. A person's request gets a fresh run budget (A.2.2).
- Response: as A.2.1, with result `Review only started` / `Fix round started` (`Review
  started` for a forced merge), plus ` (replaced the running review)` or ` (replaced the queued
  review)` after a replacement; queued: the A.2.1 queue text.
- Job: `kanbot review <task_id> review|fix`; ctx `mode` `review`|`fix`; (Kanbot) ctx `reviewer`
  (the provider id) when the request had one, kept while the job waits in the queue and read
  again when it starts (A.2.11). A `fix` job lost at a
  restart is dropped, not queued again (its brief was taken; it may have pushed).
- Runner, both modes: no Testing check at start or before a push (the route decided), only
  archived: at start `review: card is archived, nothing to do`, before a push `review: card was
  archived, stopping`; no merge method is read; nothing waits for CI; the card is never moved:
  every reason A.2.3 would Block on is posted as a plain comment instead. A merged PR still
  moves a Testing card to Done (A.2.3 step 5).
- Mode `review`: one review (A.2.4) on the PR head, then the comment `🔍 review round 1: clean`
  or `🔍 review round 1:` + finding lines; exit 0. No fix round, no merge.
- Mode `fix`: no brief file (or a blank one) -> comment `review: no fix brief, nothing to do`,
  exit 0, before any checkout. Else one `_fix_round(brief)` (A.2.3: deps install, claude fix with
  the brief as its findings text, push, `🔧 fix round 1:` + commit subjects; the sensitive-file
  gate does not apply, nothing is rebased), exit 0. No review, no merge.

### A.2.11 Review providers (Kanbot)
Who reviews and who fixes a pull request. Defaults keep A.2.4 exactly: Claude for both.
- Settings, text rows of `settings`:

| Key | Values | Default |
|---|---|---|
| `review_provider` | `claude`, `codex`, `gemini`, `groq`, `nvidia` | `claude` |
| `review_model` | free text, up to 200 chars | empty: the provider's default |
| `fix_provider` | `claude`, `codex`, `gemini` | `claude` |
| `fix_model` | free text, up to 200 chars | empty |
| `review_fallback` | `stop`, `fixer` | `stop` |
| `worker_provider` | `claude`, `codex`, `gemini`: the agent CLI that runs workers (T-611) | `claude` |
| `worker_model` | free text, up to 200 chars, not starting with `-` and without whitespace or control characters (400 `worker_model must not start with - or contain spaces or control characters`, the filter of `KANBAN_WORKER_MODELS`) | empty: Claude's size table (A.1.8) for Claude, the CLI's default for the others |
| `review_followup_status` | `backlog`, `approved`: the column of a follow-up card (A.2.3, T-561) | `backlog` |
| `groq_api_key`, `nvidia_api_key` | write-only, up to 500 chars; empty clears | none |

  A stored row with an unknown value, or a fixer that is not `claude`, `codex` or `gemini`, is
  ignored when read. Default models: Groq `openai/gpt-oss-120b`, NVIDIA
  `meta/llama-3.3-70b-instruct`; Claude's is `KANBAN_REVIEW_MODEL` when set; the Codex and
  Gemini CLIs pick their own.
- `GET /api/settings/review` -> `{reviewer, reviewer_model, fixer, fixer_model, worker, worker_model, fallback,
  followup_status, keys: {groq: bool, nvidia: bool}, providers: [{id, name, kind: "agent"|"api", default_model,
  models: [str]}]}`; `providers` lists the five in the order claude, codex, gemini, groq, nvidia
  (`name`: Claude, Codex, Gemini, Groq, NVIDIA; `models` are suggestions, any name is accepted).
  In the Settings dialog, picking another Reviewer or Fixer clears its model field unless the
  model is one of the new provider's suggestions, so the old provider's model is not saved
  for the new one.
  A key is never returned: `keys.<p>` is true when the board stores one or the server's own
  `GROQ_API_KEY` / `NVIDIA_API_KEY` is set.
- `PATCH /api/settings/review`: any of `reviewer`, `reviewer_model`, `fixer`, `fixer_model`,
  `worker`, `worker_model`, `fallback`, `followup_status`, `groq_api_key`, `nvidia_api_key` (strings; unknown fields ->
  422); values are trimmed; one write, the response is the GET shape. 400: `reviewer must be
  claude, codex, gemini, groq or nvidia`; `fixer must be claude, codex or gemini`; `worker must be claude, codex or gemini`; `fallback
  must be stop or fixer`; `followup_status must be backlog or approved`; `model is longer than 200 characters`; `API key is longer than 500 characters`;
  `API key must not contain spaces, quotes or control characters` (a key is written into a curl
  config file, where a newline would add an option). Provider, fallback and follow-up values:
  any case. A `worker` that differs from the stored one clears `worker_model` unless the
  same request sets it; the same worker keeps it. The Settings dialog shows the follow-up column as `Findings still open at merge`:
  `File a follow-up card in Backlog` | `in Approved`. The board reads it when it files the card;
  no job variable carries it.
- The queue starts `kanbot review` with `KANBAN_REVIEWER` (this run's reviewer, else the setting),
  `KANBAN_FIXER` and `KANBAN_REVIEW_FALLBACK` always set; `KANBAN_REVIEWER_MODEL`,
  `KANBAN_FIXER_MODEL`, `GROQ_API_KEY` and `NVIDIA_API_KEY` only when the board stores a
  non-empty value (otherwise the job inherits the server's environment). The stored reviewer
  model belongs to the settings reviewer: when this run's reviewer is another provider,
  `KANBAN_REVIEWER_MODEL` is set to `""` (hiding the server's too), so that reviewer uses its
  default model. The runner reads them
  with `CODEX_BIN` and `GEMINI_BIN` (else `which codex` / `which gemini` on the tool PATH); an
  unset or unknown `KANBAN_REVIEWER`, `KANBAN_FIXER` (a non-agent counts as unknown) or
  `KANBAN_REVIEW_FALLBACK` means `claude`, `claude`, `stop`. Model of a provider: the setting,
  else (Claude) `KANBAN_REVIEW_MODEL`, else the default above.
- Child environment: every program `kanbot review` starts (`gh`, git, the dependency install,
  `curl`, Claude, Codex, Gemini) has `GH_TOKEN`, `GROQ_API_KEY` and `NVIDIA_API_KEY` removed
  from the environment it inherits, whether they came from the job or the server. A call sets
  one only explicitly: `gh` calls, git's `fetch origin` and `push origin` calls (A.2.3 step 7)
  and Claude's review call get `GH_TOKEN`; every other git call, the dependency installs,
  Claude's fix call, Codex and Gemini get none. A chat API key reaches `curl` only
  through its 0600 `-K` config file, never through an environment or a command line.
- Codex and Gemini get the runner's tool PATH and git identity but no `GH_TOKEN`: they cannot use
  `gh`, so the runner fetches the base branch, takes `git diff --no-color --no-ext-diff
  origin/<base>...HEAD`, writes it to `review-<n>.diff` in the run dir and the prompt points at it. Timeout 1800 s as for Claude (`review: <id> timed
  out`). In a re-review round (A.2.3 step 5) the diff is `git diff --no-color --no-ext-diff
  <old sha>..<new sha>` instead (no fetch), the fix only. Prompts are Claude's (A.2.4) minus
  `gh` (the re-review one: the same findings and range, `read that change (\`git diff
  <old>..<new>\`) in <diff file>`), with the severity rule (A.2.4) after their severity
  definition and `Answer with only a JSON object matching this schema: <VERDICT_SCHEMA>`; the reply's first JSON object is the verdict (none -> error,
  `result` = first 300 chars or `no output`). Raw output stays in the run dir
  (`review-<n>.json|.log`, `fix-<n>.json|.log`). The fallback reviewer of a round (below) uses
  `review-<n>-fallback` in place of `review-<n>` in every file name (`.diff`, `.out`, `.json`,
  `.log`, `.req`, `.headers`), so the first reviewer's files stay.
  - Codex review: `codex exec --skip-git-repo-check --sandbox read-only --output-schema
    <run dir>/verdict-schema.json -o <run dir>/review-<n>.out [-m <model>] -- <prompt>`. The file
    holds the strict form of the verdict schema (OpenAI strict structured outputs):
    `additionalProperties: false` on both objects, `required: [severity, file, line, summary]`
    on a finding, `severity` typed `string`.
  - Codex fix: `codex exec --skip-git-repo-check --sandbox workspace-write -c
    sandbox_workspace_write.network_access=true -o <run dir>/fix-<n>.out [-m <model>] --
    <prompt>`. The `--` keeps a prompt that starts with `-` (a markdown bullet) from being read
    as a flag.
  - Gemini review: `gemini --prompt=<prompt> --output-format json --approval-mode default
    --include-directories <run dir> [-m <model>]`; fix: `gemini --prompt=<prompt> --output-format
    json --approval-mode yolo [-m <model>]`. The prompt is one `--prompt=` argument, so a prompt
    that starts with `-` (a markdown bullet) is never read as flags. stdout is `{response,
    error}`; an `error` is a failure.
  - cwd = the checkout. A non-zero exit with no reply: `result` = last 300 chars of stderr.
  - A failed run (non-zero exit, or Gemini's `error`) is a limit when its own error says so
    (the usage-limit text, `RESOURCE_EXHAUSTED`, `quota exceeded` or a bare `429`, any case),
    read only in Gemini's `error` and in stderr's error lines: the CLI's own prefixes, Codex's
    `ERROR` or `FATAL` (upper case, after an optional `[timestamp]`) and Gemini's `[API Error`
    and `Error when talking to Gemini API`, and its last non-empty line. The rest of stderr and
    the reply are the agent's transcript, which may quote the diff or test logs: `error:` and
    `Error:` lines (compilers, test runners, Node's `Error: Request failed with status code
    429`) are never read.
- Fixer Codex or Gemini: the fix prompt is A.2.4's with `Do not commit: leave your changes in
  the working tree; the runner commits them.` in place of the commit instruction. After the call
  the runner first lists the unmerged paths (`git diff --name-only --diff-filter=U`); when `git
  diff --no-color --check -- <those paths>` reports a `leftover conflict marker` in any of them
  (its whitespace errors do not count), nothing is staged and the run ends like other git
  failures (`review: runner crashed: unresolved merge conflicts left in: <paths>`). Then it runs
  `git add -A` and, when `git status --porcelain` shows anything or a merge is in
  progress (`git rev-parse -q --verify MERGE_HEAD`), commits (message below; the git identity is
  already set); an unchanged HEAD is the usual `review: fix round <n> produced no commit`.
  Their sandbox cannot write the worktree's git dir, so in a merge round (A.2.3 loop step 2) the
  runner merges for them: after the deps install and before the call, `git fetch origin
  +refs/heads/<base>:refs/remotes/origin/<base>` then `git merge --no-edit origin/<base>` in the
  checkout. A failed merge that left `MERGE_HEAD` (conflicts) goes on; any other failure ends the
  run like other git failures (`review: runner crashed: git merge failed: <first 300 chars>`).
  Their brief is `This PR conflicts with <base>. A
  merge of origin/<base> into this checkout is in progress, its conflicts are in the working
  tree. Resolve every conflict: edit the conflicted files and remove all conflict markers. Do not
  run git: the runner concludes the merge.`
  Message: a subject by round kind, `merge: resolve conflicts with <base>, round <n> (<Name>)`
  (merge round), `fix: CI failures, round <n> (<Name>)` (CI), `fix: review findings, round <n>
  (<Name>)` (review findings) or `fix: requested fix, round <n> (<Name>)` (Fix now, A.2.10),
  + blank line + `Co-Authored-By: <value>`;
  Codex `Codex <noreply@openai.com>`, Gemini `Gemini <noreply@google.com>`. A Claude fixer keeps
  committing itself with `KANBAN_COAUTHOR`. Everything after the call (deps, push, rounds,
  budgets) is A.2.3.
- Groq and NVIDIA review only; they never fix. Request: POST to
  `https://api.groq.com/openai/v1/chat/completions` or
  `https://integrate.api.nvidia.com/v1/chat/completions` (OpenAI-compatible). No TLS crate:
  `curl -sS --max-time 300 -K <run dir>/curl-<n>.cfg -o <run dir>/review-<n>.json -D
  <run dir>/review-<n>.headers -w %{http_code} --data-binary @<run dir>/review-<n>.req <url>`
  through `src/ext/`, timeout 330 s (`review: <id> timed out`). The `-K` file holds
  `header = "Authorization: Bearer <key>"` and `header = "Content-Type: application/json"`,
  mode 0600, written before each call and removed after it, so the key is in no argv, log or
  run-dir leftover. The key is the one from the environment above (no key -> Rejected). The body
  (`review-<n>.req`) is `{model, messages: [{role: system, content: <review rules + severity rule (A.2.4) + schema>},
  {role: user, content: "Pull request <url>\n\n[Repository rules (CLAUDE.md):\n<first 4000
  chars of the checkout's CLAUDE.md, trimmed>\n\n]Diff:\n<diff>"}], response_format:
  {type: "json_object"}}`; the block in brackets is left out without a CLAUDE.md. In a
  re-review round (A.2.3 step 5) the diff is the fix's (`<old sha>..<new sha>`, as for Codex),
  the system message is the re-review rules + severity rule + schema, and `Findings to confirm fixed (previous
  review round, at commit <old sha>):\n<finding lines>\n\nDiff of the fix (<old sha>..<new
  sha>):\n<diff>` takes the place of `Diff:\n<diff>`. The verdict is
  the first JSON object of `choices[0].message.content`. Response files stay in the run dir.
  Status handling, in order:
  - 413, or a 4xx whose body contains `request too large`, `context_length_exceeded` or `maximum
    context length` (any case): too large, reason = the body's `error.message` (else the body)
    cut to 200 chars.
  - 200: the answer. 401, 403: rejected (`HTTP <code>`).
  - 429: `retry-after` (seconds, last header block) up to 120 -> sleep, call again, at most 3
    calls; longer, missing or the third 429 -> limit, reason `rate limited, retry in <s> s`
    (`s` rounded up), else `rate limited, <first x-ratelimit-reset-* header as name: value>`,
    else `rate limited`.
  - 400 whose body has `error.code == "json_validate_failed"` (Groq: the model wrote no valid
    JSON in `json_object` mode; T-674): when `error.failed_generation` holds a JSON object with
    a `findings` array (T-681: one cut off inside the array is not, even when a finding parses
    alone), it is the answer, read as a `content`. Otherwise call again at once (no sleep), at most 3
    calls; the third such 400 -> network error `<Name>: no valid JSON from the model after 3
    tries (json_validate_failed)`, so the review is retried by A.2.8 (capped, T-681) instead of
    blocking on an unreadable verdict.
  - 5xx, no HTTP status, a curl failure (stderr tail 200 chars, else `<Name>: curl failed`):
    network error. Any other status: `is_error` answer `HTTP <code>: <message>`.
- Failures of a non-Claude agent, in `kanbot review` (a Claude reviewer keeps A.2.3/A.2.4; its
  texts are the same shapes with `claude`):
  - CLI not found -> Block `review: <id> CLI not found`; timeout -> Block `review: <id> timed
    out` (retried by A.2.8 like Claude's); cannot start -> runner crash
    `<id> could not start: <e>`.
  - Rejected -> Block `review: <Name> rejected the request: <why>` (`<why>` is `HTTP 401`,
    `HTTP 403`, `no API key: set it in Settings or <GROQ_API_KEY|NVIDIA_API_KEY>` or `the API key
    has spaces, quotes or control characters: set it again in Settings`). Not retried.
  - Network (5xx, curl failure, no HTTP status, three `json_validate_failed`) -> Block
    `review: network error: <text>`, whatever the text, retried by A.2.8.
  - Limit or too large, as a reviewer: see the fallback. A non-Claude fixer's limit: comment
    `review: <Name> usage limit reached, click Review & merge to retry`, exit 75 (not counted).
    A reviewer that fails with `is_error` and a usage-limit text counts as a limit too.
- Fallback, only for a non-Claude reviewer that is limited, or whose diff is too large (a
  Claude reviewer's limit stays exit 75). `stop` (or the fixer is the same provider): Block
  `review: <Name> could not review: <why>. Pick another reviewer in the Review & merge menu to
  review it now.` `fixer`: comment `review: <Name> could not review (<why>); reviewing with
  <Fixer> instead`, one review by the fixer agent; if that one is limited or too large: Block
  with the same text naming the fixer. (Kanbot, T-683) Codex removes its `<stem>.out` before
  each call, so a retry with the same stem that writes no reply is read as the failure in its
  stderr, never as the previous reply.

## A.3 Agents, live updates and stats

### A.3.1 `GET /api/agents`
Read-only, no subprocess. Reads the `workers` table, the store and the job queue.
- `running_slots`: task id -> `{project_id,title,label,branch,worktree(basename),started}` for
  running workers whose card exists in THAT project and status not in {done, uat, cancelled}.
- Response: `{"workers":[{project_id,project_name,task_id,title,label,branch,worktree,started,agent:(task_agent_status dict|null),stale:bool,provider:claude|codex|gemini}], "jobs":[{project_id,task_id,title,rule,status:running|queued,started_at,position}], "counts":{workers,workers_by_project,jobs_running,jobs_queued,needs_me}, "hold":{load,max_load,resume_below,text}|null, "usage":{...}}`.
  `provider` (T-611) is the CLI the worker runs on, `claude` for a row without one.
  There is no `main` field. `hold` (Kanbot) is the load hold of A.1.6 as last seen, shown only
  when it was looked at in the last 150 s; `text` is the dispatcher's wording (`held: load 75.0 > 20`).
  `usage` (Kanbot) is the usage gate of A.1.6 as last read (never read here; the request marks
  the board as looking): `{"five_hour":{"pct","resets_at"}|null,"week":{"pct","resets_at"}|null,
  "hold":text|null,"cap":{"cap","of","projected","text"}|null,"forecast":{...}|null,"error":text|null,
  "checked_at":iso|null,"limits":{"hold_5h","hold_week","pace","auto"},
  "day":{"pct","resets_at"}|null,"provider":"claude"|"codex"|"gemini","providers":[...]}`; `pct` and `projected` have one
  decimal, `pct` is 0 once `resets_at` passed. `cap` is set only while the agent cap is below
  the ceiling (`max_workers_total`, or `auto_agents_max` while auto agents are on, when `cap` is
  always set and `of` is that ceiling); `projected` is the forecast at the reset of the window
  that sets it. `limits.pace` is true while auto agents are on; `limits.auto` (T-623) is
  `auto_agents`.
  `forecast` (T-531): `{"five_hour":O|null,"week":O|null,"day":O|null,"cap":n|null,"of":n,"bound":"5-hour"|"weekly"|"daily"|null,
  "target":n|null,"estimated":bool,"auto":bool,"readings":[{"at":iso,"pct"}]}` with `O = {"pct","burn","at_reset","resets_at","hold","hold_at":iso|null}`:
  `burn` in %/h (two decimals), `at_reset` (one decimal) the forecast at the reset, `hold` the
  target percent, `hold_at` when it is reached at this burn if before the reset; `cap` is the
  agent cap (null while `usage_pace` is off), `of` the ceiling, `bound` the window whose budget is below
  the ceiling (the tighter one: `5-hour`, `weekly` or `daily`), (T-647) `target` the agents the
  estimate allows (`floor(allowed)` of the tighter window, clamped to [1, `of`], null without an
  estimate), which `cap` steps toward one per read, `estimated` true once a per-agent rate is known, that is once a
  board agent has run (T-596; until then `cap` is `of` by default, not an estimate, or the start
  value with auto agents; `cap` may also fall back to that default right after a 5-hour reset,
  with `estimated` still true, when neither window has an estimate yet: the week window usually
  has one, and then sets the cap on that same read, T-622; with auto agents it keeps the cap from
  before the reset instead, at least the start value, also after a weekly reset, T-647),
  `auto` (T-623) true while auto agents are on, `readings` the kept readings of the current
  5-hour window. A reading older than 30 min shows `five_hour`, `week`, `hold`, `cap` and
  `forecast` as null; `error` (the last failed read, cleared by a good one) and `checked_at` (the last
  good read) stay.
  `usage` (T-611) is the gate of the worker agent: `provider` names it (`claude` by default),
  `day` is the daily window (Gemini; null for Claude and Codex), and `providers` lists the same
  object, each with its own `provider`, for every other CLI in use (the reviewer, the fixer, the
  CLIs of running workers); `[]` when only the worker agent's CLI is in use.
  - `stale` = agent status `updated_at` older than NEEDS_ME_STALE_SECONDS=300. `needs_me` = agent
    state in {question, approval}, or `idle` with a non-empty `detail` (a worker stopped on an
    error), and not stale. Workers sorted needs-me first, then `started`.
- `task_agent_status` table: `task_id PK, state (working|question|approval|idle|gone|unknown),
  detail, worktree, pr_url, pr_number, ci (none|pending|success|failure), source, updated_at`.
  Written by `PUT /api/tasks/{id}/agent-status` (ephemeral: no history row, no event; then
  publish live `agent` and `maybe_auto_review`); delete via `DELETE`. Per-project `needs_me`
  counts (state question/approval, card not archived, updated_at within 300 s) feed the project
  list.
- `GET /api/tasks/{id}` adds `worker` (from running_slots): `{started, branch, worktree,
  provider}` (T-611: `provider` is `claude`, `codex` or `gemini`; `claude` for a row without
  one). The board endpoint also attaches `agent` + `worker` per card. A card whose worker is
  not on Claude shows a `chip--cli` chip with the CLI name before its elapsed chip, and the
  card's Worker section a `CLI` row; a Claude worker's markup is unchanged.

### A.3.2 `GET /ws` WebSocket
- Push-only, no data in messages; clients reload via REST. First message `{"type":"hello"}`.
  Inbound ignored. Per-client queue max 200 (`QUEUE_MAX`); overflow drops the client; each send
  timeout 2 s (`SEND_TIMEOUT`). `publish(msg)` never raises and is a no-op without a bound loop.
- Origin check: no Origin ok; Origin host == request Host ok; else must be in the comma list
  `KANBAN_CORS_ORIGINS`; otherwise close code 1008.
- Message types: `{"type":"autopilot"}`, `{"type":"jobs","id":task_id}`, `{"type":"agent","id":task_id}`,
  `{"type":"task","id","project_id","action"}`, `{"type":"project","id"}`.

### A.3.3 `GET /api/stats?project=<id>&tz=<IANA>` (404 unknown project; bad tz -> UTC)
- Inputs: `moves` (task_id, project_id, ts, to_status of every history action 'move' by id),
  `merged` (history rows action in comment|move with comment LIKE '✅ merged #%'), `pr_cards`
  (distinct task ids with link type 'pr'), `moved_at`, `projects` (task->project); worker rows
  from `workers` for all projects including archived (every row, so restarted cards count once
  per start). Kanbot reads moves and merged rows through the B.1.2 indexes (no scan of the
  whole history), `moved_at` only for cards with an unended worker (the only ones it is used
  for), and matches workers to their card's project in SQL; each project's rows are parsed once
  for the per-project table.
- Metrics (keys in order): `cards_done` (distinct cards with a move to done, exact),
  `workers_started` (worker rows with a parseable `started`, exact), `agent_hours` (sum of
  intervals, 1 decimal), `prs_opened` (cards with a PR link dated at the first move to testing;
  inexact), `prs_merged` (cards with a merged comment, exact; cards with a PR that reached Done
  without the comment count at their first done time, inexact).
- Interval rules: worker `running` and card not finished (finished = last move in {uat, done,
  blocked, cancelled}, or testing with a PR link) -> (start, now), counts in `running`; else
  `ended` if present (exact); else end = first later move in {testing, uat, done, blocked,
  cancelled}, else card `moved_at` if > start else zero length; inexact.
- Zones are IANA names read from the system tz database (`$TZDIR`, else
  `/usr/share/zoneinfo`); a name that is not `Area/City` style or has no zone file is UTC.
- Periods `today` (local midnight of tz), `7d`, `30d` (rolling from now), `all`; `daily` last 30
  local days (`DAYS=30`) with plain values per metric; `projects` per-project table
  (non-archived; empty when filtered) with totals per period. A count in a range is exact only if
  all contributing times are exact; agent_hours also becomes inexact when a worker with an unknown
  end started in range. Each metric `{value, exact, note}` (two note texts: exact/estimate).
- Response: `{generated_at, tz, project, periods:[today,7d,30d,all], metrics:[{key,label,unit}], totals:{period:{metric:{value,exact,note}}}, projects:[{id,name,totals}], daily:[{date,<metric>:value...}], running}`.
  Labels: Cards finished/count, Workers started/count, Agent hours/hours, PRs opened/count, PRs
  merged/count.
- Stats depend on worker `started`/`ended` and the exact `✅ merged #N` comment text; both are
  kept.
- Kanbot: the response ends with `review_tokens: {since, cards:[{id, title, project_id, calls,
  input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, cost_usd}]}`: the
  `review_usage` rows with `ts >= since` (now − 24 h, stored format) summed per card, of the
  `project` when given; at most 10 cards, highest cost first (no cost counts as 0), then most
  tokens (all four counts), then card id. `cost_usd` is null when no call of the card reported
  one.

### A.3.4 `GET /api/tasks/{id}/worker/log?limit=<1..1000, default 200>` (Kanbot)
Read-only, no subprocess, no stored state.
- Worker: the card's current `workers` row (its newest). 404 `task {id} not found` for an
  unknown card, 404 `{id} has no worker` for a card that never had one; a `limit` out of range
  is a 422.
- Source: Claude Code writes each session to `<claude dir>/projects/<folder>/<session>.jsonl`,
  where `<claude dir>` is `CLAUDE_CONFIG_DIR` (home expanded), else `~/.claude`, and `<folder>`
  is the worktree's absolute path with every char that is not ASCII alphanumeric turned into
  `-`. Every `*.jsonl` file directly in that folder is read (a resumed worker has one session
  per agent); files last written before the worker's `started` are skipped, and so is a file
  that disappears while it is listed or before it is read. No folder, or a row without a
  worktree yet, gives an empty log.
- Bounded read: each file is read backwards from its end in 64 KiB chunks, the files last
  written first; a line over 2 MiB is skipped. Once 4 MiB have been read for the request, a file
  stops as soon as it has `limit` entries, and the read stops at 32 MiB whatever was found, so a
  log under 4 MiB is read and counted in full. A file that shrinks while it is read (truncated
  or rewritten) ends its read with the lines it still gave: no error. The kept entries are the
  newest `limit` by `timestamp`, not by line position.
- Entries: only `user` and `assistant` lines with a `timestamp`, not `isMeta` or `isSidechain`.
  A string content or a `text` block is a `text` entry; a `tool_use` block is a `tool_use` entry
  whose `tool` is the tool name and whose text is the first of the input's `command`,
  `file_path`, `notebook_path`, `pattern`, `url`, `query`, `description`, `prompt`, else the
  input as compact JSON; a `tool_result` block is a `tool_result` entry (its string, or its text
  blocks one per line). Thinking blocks, images and empty texts are skipped. Texts are cut at
  4000 chars, tool inputs at 300, tool results at 1000, with `… [N more chars]`.
- `at` is the line's timestamp in the stored format (B.0). Only entries at or after the worker's
  `started` count; they are sorted by `at` (stable), and the newest `limit` are kept.
- Response: `{task_id, worktree, started, sessions:[short id], entries:[{at, session, role:
  user|assistant, kind: text|tool_use|tool_result, tool, text}], total, truncated, partial}`.
  `session` is the first 8 chars of the session file name; `sessions` lists those with an entry,
  in order of their first entry; `total` counts entries before the limit and `truncated` is
  `total > entries.len()`. `partial` is true when a file was not read back to its start: `total`,
  `sessions` and their order then cover only the part read. The modal's summary then reads `last
  N entries shown, older ones not counted`.
- Other CLIs (T-611): for a worker whose row `provider` is `codex` or `gemini` the answer is 200
  with the same shape, no entries (`total` 0, `partial` false), and `"note": "The worker log is
  available for Claude Code workers only."`; no transcript is read. A Claude answer has no `note`.

## A.4 External command cheat sheet (exact)
- `se agents list --worktree <path> --output json` -> `response.agents[]` fields: `label`,
  `state`, `phase`, `provider_key` ("claude"), `stable_target_id`. Error: nonzero + stdout JSON
  `error{code,message}`; `code=="not_found"` = no workspace.
- `se agent read --worktree <wt> --to id:<id> --last 1 --output json` ->
  `response.targets[0].messages[-1].text`.
- `se agent send --worktree <wt> --to id:<id> --prompt <text> --output json`.
- `se workspace list --json` (walk the whole JSON): items with `id, project_id, path,
  is_primary, worktree, pr{state}, local{uncommitted, unpushed}`.
- `se worktree delete <id> --json`, `se worktree close <id> --json` (60 s timeout).
- `se worktree open <path> [--label <label>] --json` (60 s timeout): registers an existing
  worktree again after a close (files kept). Before a reused worktree is launched (A.1.8 step
  4, with the card label) and before a comment wake (A.1.8, comment wakes, for a row whose
  `worktree_cleanup` is `closed`; no label).
- `se workspace list --json` also gives, per `response.workspaces[].sections[].projects[]`
  entry: `project_id`, `blank_worktree_creation` and `items[]` (with `worktree`, `path`,
  `branch`); the workspace id is the `id` of the `workspaces[]` entry.
- `se worktree create --workspace <ws_id> --project <se_project_id> --label "<card> <title>" --worktree-name <name> --background --json` (exact blank mode, allowed from an external process).
- `se layout run tabs --worktree <path> --provider <provider> --label "<card> <title>" --prompt "<brief text>" --output json` (starts the agent in an existing worktree).
- gh: `gh auth token --user <u>` (review uses `-u`); `gh pr view <url> --json
  number,state,statusCheckRollup`; `gh pr view <url> --json state`; `gh pr list --head <branch>
  --json url --limit 1`; `gh pr checks <url> --json name,state,bucket,link`; `gh pr view <url> --json
  statusCheckRollup` (review, pending checks only); `gh run
  list/rerun/view --log-failed`; `gh api repos/<o/r>`; `gh api repos/<o/r>/actions/jobs/<id>`; `gh pr merge <url> --merge|--squash
  --match-head-commit <sha>`; `gh pr diff <n>` (inside claude).
- git: `symbolic-ref --short refs/remotes/origin/HEAD`, `fetch origin
  +refs/heads/H:refs/remotes/origin/H`, `worktree add --detach`, `rev-parse HEAD`, `rev-parse
  --abbrev-ref HEAD`, `log --first-parent --format=%s A..HEAD`, `push origin HEAD:H`, `checkout
  --detach origin/H`, `worktree remove --force`, `worktree prune`.
- osascript notifications (best effort, macOS).
- Sleep assertion (A.1.2): `caffeinate -i -w <pid>` (macOS), `systemd-inhibit
  --what=idle:sleep --who=kanbot --why=kanbot workers running --mode=block tail --pid=<pid> -f
  /dev/null` (Linux), ended with `kill -TERM <pid>`.
- Forced review replacement (A.2.10): `kill -TERM -- -<pid>` (the job's process group).
- Board REST used by the autopilot and review: the project list, settings, the board, `GET
  /api/tasks/{id}?history_limit=0`, `GET /api/tasks/{id}/history?limit=100`; `PUT|DELETE
  /api/tasks/{id}/agent-status`; `POST /api/tasks/{id}/comment|move|links`. Move body
  `{to_status, comment, expected_from}` (optimistic, 4xx if the card is not in the expected
  status).

Transient failures: every check of whether a failure is worth waiting out (the stopped-worker
resume, `gh` network retries, `se` hiccups, review and agent usage limits) asks the one
classifier in `domain/transient.rs`, which answers a class (network, API outage, usage limit,
permanent) and a kind. Permanent, never retried: authentication (401/403 without a rate limit,
bad credentials), a missing remote ref, a repository that is not found or denied, a bad request
(400, prompt too long), a content filter, a merge conflict, a failed build or test.
The strict form (`classify_strict`, for a worker's own words in a block comment) keeps only
the lines in a machine format: a line that starts (blanks aside), or has right after a `: `
or `; ` separator, `API Error`, `error connecting to`, `fatal: unable to access`, an HTTP 5xx
or 429 status, `429 Too Many Requests` or `could not resolve host` (so `error: RPC failed;
HTTP 503 ...` and `Error: API Error: 529 overloaded` count). A markdown prefix and a timestamp
may come before the marker, a tool's error code (`(6) `, `[6] `) only before `could not
resolve host` (`curl: (6) Could not resolve host: x`; `two issues: (1) HTTP 503 from
staging` is prose), and `could not resolve host` also counts right after a `(`. A line that
is just `429` counts, and so does one holding `could not configure socket` or `usage limit
reached`. The same words in the middle of a clause (`Blocked: repeated API errors from the
staging DB; needs a human`, `staging answered HTTP 503; needs a human`) are prose and do not
count. A known limit: prose that opens a clause with a marker right after a `: ` or `; `
(`Root cause: HTTP 503 from the staging DB; needs a human`, `Tried twice; API error from
staging (connection refused), ...`) has the shape of `error: RPC failed; HTTP 503` and counts.

## A.5 Logs

The log dir is `KANBAN_LOG_DIR`, else `<data dir>/logs`.

- **`kanbot.log`** is the stderr of `kanbot serve`. The service file sends stdout and stderr
  there (`StandardErrorPath` on launchd, `StandardError=append:` on systemd); run by hand, the
  same lines go to the terminal. One line per event:
  `<yyyy-mm-ddThh:mm:ssZ> <LEVEL> <message>`, with LEVEL one of `ERROR`, `WARN`, `INFO`, for
  example `2026-12-09T08:05:03Z INFO dispatch: T-12: claimed (approved -> analyst)`. Kanbot's
  own events are logged from INFO up, other crates' from WARN up. What is logged:
  - startup (`kanbot: board at http://<addr> (database <path>)`) and errors that stop it;
  - the dispatcher: `dispatch: <card>: claimed (approved -> analyst)`,
    `dispatch: <card>: worker started in worktree <name>`, skips, refusals, failed starts;
  - each autopilot pass's summary (`autopilot dispatch: ...`, `autopilot sync: ...`), only
    when it differs from the previous pass of the same kind;
  - sync: worker found or re-opened, worktree cleanup (`sync: <card>: worktree <name>
    <result>`), PR lookup failures (once an hour per card when the account cannot see the
    repository, for the sync and the merged-PR sweep alike);
  - reviews: `review: <card>: queued (<mode>)`, `started (<mode>, pid <n>)`,
    `finished (exit <code>)` (WARN when the code is not 0 or 75), the run budget refusal,
    `review retry: <card>: back to Testing, review submitted`;
  - phone access (B.7): `phone access: listening on http://<ip:port>`, `phone access: off`,
    `phone access: a phone paired`, `phone access: phones disconnected (new pairing code)`, and
    a start failure as a WARN (`phone access: cannot listen on <ip:port>: ...`); never the token;
  - log rotation and every warning or error of the loops.
- **`review.log`** is the stdout and stderr of every `kanbot review <card> <mode>` job,
  appended. Each line is `<yyyy-mm-ddThh:mm:ssZ> <card> <message>`; a run starts with
  `review: <mode> run started` and ends with `review: run ended (exit <code>)`. Each claude
  call that reported tokens adds a `usage: …` line (A.2.4). The run's own
  `runs/<card>/review-<stamp>/runner.log` keeps the bare messages.
- A message of several lines (a command's stderr, hook output) gets the prefix on every line.
- No secrets: before a line is written, GitHub tokens (`ghp_` `gho_` `ghu_` `ghs_` `ghr_`
  `github_pat_`), Anthropic keys (`sk-ant-`), bearer tokens, the credentials of a URL
  (`https://user:secret@host`) and `token=` / `kb_phone=` values (the phone-access pairing
  code, B.7) are replaced by `***`.
- **Size:** `kanbot serve` checks every `*.log` file of the log dir at start and every 60 s.
  A file over 5 MiB is copied to `<name>.1` (replacing the previous copy) and emptied in
  place, so each log takes at most about 10 MiB with its copy. Emptying in place keeps the
  writers that hold the file open in append mode (launchd, systemd, review jobs) writing to
  it. Other files of the dir, such as `*.log.1`, are left alone.

---

# Part B. Store, HTTP API, MCP, plan import and browser

## B.0 Scope notes
- The whole system is one SQLite file shared by the web server and N stdio MCP processes. WAL,
  `foreign_keys=ON`, busy timeout 15 s (`busy_timeout(15000)`), autocommit with explicit `BEGIN
  IMMEDIATE` for writes.
- Timestamps: ISO8601 UTC, 1 s resolution, `2026-12-08T10:11:12+00:00` (`+00:00` suffix, not
  `Z`). String comparisons are used in SQL (`updated_at >= cutoff`), so the exact format is part
  of the contract.

## B.1 Store

### B.1.1 Tables (final schema after v14)
`projects`: id TEXT PK (slug); name TEXT NN; color TEXT NN default '#F10D30'; icon TEXT NN default
''; sort_order INT NN 0; archived INT NN 0; path TEXT NULL; created_at TEXT NN; auto_merge INT NN
0 (v7); max_workers INT NULL (v8; NULL = default); description TEXT NN '' (v11); goal TEXT NN ''
(v11); priority TEXT NN 'normal' (v12; high|normal|low); Kanbot: auto_refill INT NN 0 and
refill_min INT NN 5 (added on every open when missing, version stays 14; A.1.8 step 3) and
launcher TEXT NN 'se' (added the same way; `se` or `orca`, an existing row becomes `se`) and
gh_user TEXT NULL (added the same way; a GitHub login, NULL = `KANBAN_GH_USER`, T-699). A legacy `high_priority` column (v10) is
dropped in v13 (the drop is skipped silently on SQLite < 3.35; the column may still exist and is
ignored).

`tasks`: id TEXT PK; title NN; status NN default 'backlog'; priority NN 'normal'; size NN 'M';
assignee TEXT NULL; description NN ''; acceptance NN ''; external_blocker TEXT NULL; created_at NN;
moved_at NN (last status change); column_order INT NN 0; project_id TEXT NN default 'default'
(soft FK, no REFERENCES); archived_at TEXT NULL (v5).
Indexes: idx_tasks_status(status, column_order); idx_tasks_assignee(assignee);
idx_tasks_project_status(project_id, status, column_order) (created by v2).

`task_links`(task_id FK CASCADE, type, value, PK(task_id,type,value)).
`task_attachments`(id TEXT PK random hex 16 chars = token_hex(8), task_id FK CASCADE, filename,
mime, size INT, created_at, actor); index (task_id, created_at).
`task_history`(id INTEGER PK AUTOINCREMENT, task_id FK CASCADE, ts, actor, action, from_status,
to_status, comment); index (task_id, ts).
`task_blockers`(task_id FK CASCADE, blocker_id FK CASCADE, PK both, CHECK task_id != blocker_id).
`project_sources`(project_id PK FK CASCADE, type 'plan_md', config TEXT JSON, last_sync_at NULL,
created_at). Rows of another type left by an existing database are ignored.
`rule_firings`(rule_key, task_id FK, anchor, fired_at, PK(rule_key,task_id,anchor)); used only
by the review auto-merge dedupe and (Kanbot) the CI watch (A.2.1) and the retry of ended auto
runs (A.2.8).
`command_runs`(rule_key, task_id FK, runs INT 0, last_started_at, last_rc, PK(rule_key,task_id));
(Kanbot) `last_reviewer` TEXT NULL (A.2.2).
`command_jobs`(rule_key, task_id FK, state queued|running, rule_name, ctx JSON, pid, proc_start
(`ps -o lstart=`), queued_at, started_at, PK(rule_key,task_id)). Both are used by the review job
(A.2.2).
`task_agent_status`(task_id PK FK CASCADE, state, detail, worktree, pr_url, pr_number INT, ci,
source, updated_at). Ephemeral worker status; never written to history.
`workers`, `worker_sync`, `recovery` (v14; see A.1.5).
`review_usage` (Kanbot, v14, additive): one row per review-runner claude call (A.2.4): id
INTEGER PK, task_id FK CASCADE, ts, kind review|fix|merge, round, model NULL, input_tokens,
output_tokens, cache_read_tokens, cache_creation_tokens (INT NN 0), cost_usd REAL NULL,
num_turns NULL; indexes (task_id), (ts).
`settings`(key PK, value TEXT: ints as text; Kanbot also keeps `phone_access_enabled` (0/1) and
`phone_access_token` (hex text) there, B.7). `meta`(key PK, value); Kanbot adds the key
`comment_cursor` (A.1.5).

### B.1.2 Version storage and migration chain
- Version lives in the `meta` row with key `schema_version` (TEXT int). Every open runs the
  idempotent table creation (all `CREATE ... IF NOT EXISTS`) and seeds `INSERT OR IGNORE
  meta('schema_version','4')` and `('next_id','1')`. Then migrations v2..v14 run in order, each
  idempotent and each checking `PRAGMA table_info` before `ALTER`. Version bumps use `UPDATE meta
  SET value=N` only if current < N. The snapshot reports a stale `schema_version` of 5; do not
  rely on it.
- v2: add tasks.project_id (default env KANBAN_DEFAULT_PROJECT_ID or 'default') if missing; create
  idx_tasks_project_status; seed a default project ONLY if `projects` is empty (id env
  KANBAN_DEFAULT_PROJECT_ID|default, name env _NAME|"Default", color env _COLOR|#F10D30, icon env
  _ICON | first letter uppercase, sort_order 0).
- v3: projects.path. v4: project_sources table (version bump only). v5: tasks.archived_at
  (+ rule_firings/command_* tables). v6: task_agent_status (bump only). v7: projects.auto_merge.
  v8: projects.max_workers + settings table. v9: task_attachments (bump only). v10: formerly
  high_priority, now bump only.
- v11: projects.description, goal (TEXT NN ''). v12 (BEGIN IMMEDIATE; keyed on stored version <
  12): add projects.priority, `UPDATE projects SET priority='high' WHERE high_priority != 0` if the
  old column exists, bump. v13 (BEGIN IMMEDIATE): drop projects.high_priority if present (ignore
  OperationalError), bump to 13.
- v14 (additive): `workers`, `worker_sync`, `settings` key `automation_paused`; later
  `worker_sync.resumed` (TEXT, added if missing on every open, version stays 14), and the same
  way `worker_sync.pr_denied`, `worker_sync.waiting` (TEXT NN '[]'), `worker_sync.waiting_note`,
  `workers.model`, `projects.auto_refill` (INT NN 0),
  `projects.refill_min` (INT NN 5) and `command_runs.last_reviewer` (TEXT NULL). Nullable or
  defaulted columns only: an older server ignores them. Also created on every open, version
  unchanged: the `recovery` table (A.1.5; created if missing, so a v14 file from an older
  kanbot gains it) and (Kanbot, for `GET /api/stats`, A.3.3): `idx_history_action` on
  `task_history(action, id)` and the partial `idx_history_merged` on `task_history(id) WHERE
  comment LIKE '✅ merged #%'`. An older server or agent-kanban simply maintains them.
- A v13 database opens in place and the chain is a no-op up to v14; the version is never lowered.
  v14 adds tables only, so an older server can still be started on the same file as a rollback.

### B.1.3 Task id allocation
`meta.next_id` counter (TEXT int). `_next_id()`: read n (default 1 if missing), write n+1, return
`f"T-{n:03d}"` (T-001 ... T-999, T-1000 widens). Called inside the create_task `BEGIN IMMEDIATE`.
create_task also accepts an explicit `task_id` (used by tests; no REST path exposes it). The
counter is global across projects.

### B.1.4 Constants
- STATUSES (UI order): backlog, approved, analyst, in_progress, testing, uat, done, blocked,
  cancelled.
- status_meta (owner): backlog user; approved agent; analyst agent; in_progress agent; testing
  agent; uat user; done user; blocked any; cancelled user. Kanbot: in a project with
  `auto_refill` on, the dispatcher also moves agent-ready cards Backlog -> Approved (A.1.8
  step 3); the owner JSON is unchanged. Titles: Backlog, Approved, Analyst, "In
  progress", Testing, UAT, Done, Blocked, Cancelled. JSON: `{"id","title","owner"}`.
- Status normalization (`normalize_status`): trim, lower, `-` and space to `_`; accept canonical;
  aliases: todo→backlog; analysis/analytics→analyst; inprogress/wip/doing→in_progress;
  review/qa→testing; acceptance→uat; closed→done; canceled→cancelled; Russian aliases (бэклог,
  согласовано, аналитика, в_работе, тестирование, приёмка/приемка, закрыто, заблокировано,
  отменено); also retried with underscores removed (so "in progress"/"InProgress" work). Else
  error `unknown status: {value!r}; valid: backlog, approved, ...`.
- PRIORITIES: critical, high, normal, low ("medium" → normal). SIZES: S, M, L, XL
  (case-insensitive, uppercased). Error texts `unknown priority: ...; valid: ...`.
  Kanbot: a blank size (after trimming) is stored as `""`: a card not sized yet, which its
  worker sizes during analysis (A.1.8 brief). The column stays `NOT NULL DEFAULT 'M'` and every
  default stays `M`; only an explicit blank size gives `""`.
- PROJECT_PRIORITIES: high, normal, low. LINK_TYPES: memory, file, pr, url, plan. (Kanbot,
  T-584) a `pr` link's value drops one trailing `/`, as the review runner accepts it; other
  links are stored as sent (trimmed).
  RESOLVED_STATUSES: done, cancelled.
- AGENT_STATES: working, question, approval, idle, gone, unknown. AGENT_CI: none, pending,
  success, failure. AGENT_DETAIL_MAX 2000. NEEDS_ME_STALE_SECONDS 300.
- ATTACHMENT_MAX_BYTES 10 MiB; ATTACHMENT_MAX_PER_TASK 20.
- SETTINGS_KEYS and defaults: max_workers_total=4, max_workers_per_project=2, max_reviewers=env
  KANBAN_REVIEW_MAX_CONCURRENT (junk→1, clamped 1..20, default 1), max_load=twice the CPU count
  (Kanbot), usage_hold_5h=90, usage_hold_week=98, usage_pace=1 (Kanbot), autopilot_enabled=0, plus
  `automation_paused`=0 (A.1.1), `auto_update`=0, `auto_agents`=0 and `auto_agents_max`=8
  (Kanbot). Stored as text ints; rows not in the table fall back to the
  defaults; update is an upsert.
- MACHINE_ACTORS = {automation, claude, codex, gemini, plan-import, maintenance, inbox, autopilot};
  `is_machine_actor`: lowercase-trim in the set OR startswith `agent:`, `claude`, `codex`, `gemini`.
  Kanbot `resets_review_budget` = not a machine actor OR lowercase-trim equals `claude` (A.2.2).

### B.1.5 Transition rules (there are NO enforced transition rules in the store)
- Any status may be moved to any status by any actor. The only guards: (a) agent-side human-only
  statuses (B.3.3), (b) the `expected_from` optimistic check, (c) the `pull_task` precondition.
- `move_task(id, to, actor, comment, column_order, expected_from)` in BEGIN IMMEDIATE:
  - unknown id → not found (404). `expected_from` is normalized; mismatch → StatusConflict
    message `task {id} is in '{cur}', not '{exp}' — someone else moved it; re-read the card before
    acting` (409 REST; `{ok:false,error}` MCP). Nothing changes.
  - from == to: NOT a status change. If column_order given → `_place_in_column`; if comment →
    history row action=comment (from/to NULL). `moved_at` untouched, no move row.
  - else: `UPDATE status, moved_at=now`; if column_order is None → column_order = max(column_order
    of that project+status excluding self, -1)+1; else `_place_in_column`. Insert history
    action=move with from/to/comment. If from=='blocked' and the actor resets the review budget
    (a non-machine actor, or (Kanbot) exactly `claude`, A.2.2) →
    `DELETE FROM command_runs WHERE task_id` (resets the max_runs budget).
  - Returns the task with history_limit=0.
- `_place_in_column(task, project, status, index)`: select other tasks of the same project+status
  with archived_at IS NULL ordered (column_order, id); clamp index to [0,len]; insert; renumber all
  0..n-1. column_order is per (project, status). Drag-drop sends a target index.
- `pull_task(id, assignee='claude')`: BEGIN IMMEDIATE; assignee must be NULL or equal; status must
  be 'approved' (error texts `task {id} already assigned to {x}` / `task {id} is in '{s}', not
  'approved'`); sets status='analyst', assignee, moved_at, column_order=max in the project's
  analyst+1; history action=move approved→analyst actor=assignee comment "pulled".
- create_task: normalizes status/priority/size; title strip, non-empty else "title must not be
  empty"; unknown project → `unknown project: {id} (known: a, b)`; column_order = last+1 per
  (project,status); assignee/external_blocker "" → NULL; links via normalize_links (accepts the
  `link_type` alias; errors `links[i].type must be one of [...]` / `links[i].value must be a
  non-empty string`; INSERT OR IGNORE); history action=create to_status=status. created_at =
  moved_at = now. Note: archived tasks still count in the MAX(column_order) of create/move.
- assign_task: trim, ""→NULL; no-op if unchanged; history action=assign comment `assignee →
  {name|—}`.
- add_comment: empty/whitespace → "comment text must not be empty"; history action=comment,
  comment=text (not stripped).
- edit_comment(id, history_id, text, actor) (Kanbot), in BEGIN IMMEDIATE: a person fixes their
  comment before a worker gets it. Checks in order: empty/whitespace text → "comment text must
  not be empty"; unknown card → not found; the row is not an `action=comment` row of that card →
  not found `comment {hid} not found on task {id}`; actor (empty = `user`) is not the row's
  actor → forbidden `only the comment's author can edit it`; posted more than 60 s ago (whole
  seconds, `now - ts > 60`) → conflict `the comment can only be edited within 60 s of posting`;
  already sent to a worker → conflict `the comment was already sent to the worker`. Sent means
  its id is in the card's `worker_sync.relayed`, or a later comment row of the card (id greater)
  by a machine actor reads exactly `↪ sent to the worker`, `↪ sent to the resumed worker (in
  its resume prompt)` or `▶ new worker started for your comment`, or a later comment or move
  row of a machine actor starts `↺ worker woken in ` and does not end `once it is idle` (A.1.8,
  comment wakes) (the memo's `relayed` is reset when a new question starts, so the row
  check covers a relay earlier in the minute). Then the row's comment is replaced; id, ts, actor
  are kept and no history row is written. Limit: a sync pass that read the comment and is
  sending it at that very moment delivers the text it read.
- update_fields: only non-None fields; title stripped, "" → error; priority/size normalized
  (Kanbot: size "" clears it to not sized, shown as `—` in the history note, e.g. `size: — → M`);
  external_blocker stripped, "" → NULL; only changed columns written; one history row
  action=update, comment = "; ".join of `priority: old → new`, `size: old → new`, or bare field
  names (title, description, acceptance, external_blocker). No change → nothing written.
- archive_task(archived, actor, comment): sets archived_at=now / NULL, status unchanged; no-op if
  already in the state; history action=archive|unarchive with comment.
- set_blockers(id, ids, actor): dedupe, trimmed, drop empties; unknown task → not found; self →
  "cannot block itself"; unknown ids → `unknown blocker task(s): ...`; cycle (DFS through existing
  edges) → `blockers would create a cycle: A → B → A`; unchanged set → no write; else replace all
  and history action=update comment `blockers: T-1, T-2` or `blockers: —`. Returns the list in the
  given order.
- add_link: validated; INSERT OR IGNORE; returns added bool (rowcount>0). No history row. Links
  sorted by (type,value) on read.
- Blocker effects on status: none enforced; blockers are informational.

### B.1.6 History
- Row: id, task_id, ts, actor (`actor or "user"`), action, from_status, to_status, comment.
- Actions written: create, move, comment, assign, update, archive, unarchive, attach
  (comment=filename), detach (comment=filename). The dispatcher writes moves and comments with
  actor `autopilot`.
- `get_task(id, history_limit)`: limit None = all ASC; N = newest N (ordered ASC); `history_total`
  = COUNT. Also attaches `agent` (task_agent_status as dict or null), links, blockers,
  attachments.
- `history(task_id, limit=100 clamp 1..1000, before_id)`: newest-first page returned
  oldest→newest; returns (items,total); unknown task → not found.
- `history_since(after_id, limit=500)` ASC; `max_history_id()`.
- Task public JSON: id,title,status,priority,size,assignee,description,acceptance,external_blocker,created_at,moved_at,column_order,project_id,archived_at,links[{type,value}],history[{id,task_id,ts,actor,action,from_status,to_status,comment}],history_total,blockers[ids],agent|null,attachments[{id,filename,mime,size,created_at,actor,url:"/api/tasks/{tid}/attachments/{aid}",path:<abs file path>}].
- Project public JSON: id,name,color,icon,sort_order,archived(bool),created_at,path,task_counts{status:n}
  (non-archived tasks only),total_tasks,needs_me,auto_merge(bool),max_workers,priority,description,goal,
  Kanbot: auto_refill,refill_min,launcher (`se` or `orca`, default `se`),gh_user (a GitHub
  login, null when the project uses `KANBAN_GH_USER`),
  and `problem` (the autopilot problem text, absent or null when there is none). `needs_me` =
  count of non-archived tasks with agent state in (question, approval), or `idle` with a
  non-empty `detail` while the card has a running worker (stopped on an error), and agent
  `updated_at >= now-300s`. List order: `sort_order, name`; archived hidden unless include_archived.
- Agent status JSON: task_id,state,detail,worktree,pr_url,pr_number,ci,source,updated_at.

### B.1.7 Archive semantics
- Task: `archived_at` timestamp; hidden from list_tasks/board unless include_archived; not counted
  in project counts; excluded from `_place_in_column` neighbours; status preserved. Project:
  `projects.archived` 0/1 (hidden from the default list; the default project cannot be archived via
  REST).

### B.1.8 Attachments
- Storage: `<attachments_dir>/<task_id>/<att_id>.<ext>`; `attachments_dir` = env
  KANBAN_ATTACHMENTS_DIR (home expanded) else `<data dir>/attachments`. An existing install keeps
  its files in place by pointing `KANBAN_ATTACHMENTS_DIR` at them. Written to `.part` then renamed,
  inside the DB transaction; on failure rollback and unlink. Delete: row then file.
- Type from magic bytes only: PNG `\x89PNG\r\n\x1a\n`→image/png (ext png); JPEG `ff d8 ff`→image/jpeg
  (jpg); `GIF87a|GIF89a`→image/gif (gif); `RIFF....WEBP` (len≥12)→image/webp (webp). No SVG. Else
  error "only PNG, JPEG, GIF or WebP images can be attached".
- Limits: >10 MiB → `image is {n} MB; the limit is 10 MB`; 20 per card → `a card holds at most
  20 images; remove one first`.
- Filename cleaning: take the part after the last `/` or `\`, strip control chars `\x00-\x1f\x7f`,
  trim, cut to 120; empty → `image.{ext}`. actor default "user".
- Attachments ordered by (created_at, rowid). `path` in JSON is absolute (resolved).

### B.1.9 Project operations
- create_project(id, name, color='#F10D30', icon='' → name[:1].upper(), sort_order None → max+1,
  path, description, goal).
- update_project (`launcher` is validated against se|orca like `priority`; Kanbot's `gh_user`
  must be a GitHub login (letters, digits, single inner dashes and inner underscores, as in
  Enterprise Managed User logins, at most 39), kept trimmed, and "" clears it to NULL, else
  `gh_user must be a GitHub login (letters, digits, single dashes and underscores, at most 39),
  got '<value>'`): `max_workers` distinguishes "absent" from null (null = clear to NULL); path ""
  → NULL; name/color/icon/sort_order/path/description/goal/priority set if present; auto_merge
  and auto_refill bool→0/1; refill_min stored as given (the API clamps it); priority validated against high|normal|low; unknown → not found; no fields → returns
  current.
- project_sources: one per project; upsert; `last_sync_at` set by `update_source_sync_time`. get
  returns `{project_id,type,config(dict),last_sync_at,created_at}`.
- Project binding: only `path` (project directory) + `auto_merge` + `max_workers` + `priority`
  (+ Kanbot's `auto_refill`, `refill_min`, `launcher` and `gh_user`) live in the DB. `gh_user`
  is the GitHub account the project's workers push as and the board reads, reviews and merges
  its PRs as (A.1.1, T-699). `launcher` names the
  program (`se` or `orca`) that starts and watches the project's workers (A.1.1, "Launcher
  routing", T-642). The repo / super.engineering binding is not a DB field: the autopilot resolves
  it at run time (A.1.6) and records workers by `project_id`.

### B.1.10 Snapshot
`snapshot()` = `{exported_at, schema_version, projects:[public], tasks:[public with full history]}`
including archived; saving writes `<data dir>/snapshots/YYYY-MM-DD.json` (indent 2, non-ASCII
kept as is) and returns the path.

### B.1.11 Maintenance (`kanbot doctor [--db P]`, `kanbot vacuum [--db P] [--prune-archived-days N]`)
- DB default: env KANBAN_DB (home expanded) else `<data dir>/tasks.db`. Opens through the store
  first (runs migrations); a missing file → exit "database not found".
- `doctor` (read-only) JSON: db, size_mb (db + -wal), schema_version,
  rows{projects,tasks,task_history,task_links,task_blockers}, largest_histories (top 5
  task_id→count), problems[{id,what,fix}], notes[]. Problem ids: `history-spam`,
  `done-as-cancelled`, `orphan-tasks`, `mcp-db-mismatch` (a project's `.mcp.json` with a Kanban
  MCP server whose env KANBAN_DB resolves elsewhere). The `fix` text is guidance; there are no
  automatic repair commands. Notes: project path missing; no .mcp.json in the project path.
- Stale autopilot and review state (Kanbot, `maintenance_stale.rs`), after those problems and
  in this order. Each `fix` starts with the built-in mechanism that should have cleared it
  (`should have been ...`), so the bug is easy to file. Each `what` names at most 10 cards,
  then `and N more`.
  - `worker-slot-held`: `workers` rows in `running` whose card is done, uat or cancelled, or
    (T-670) is in testing without a `pr` link while its agent is idle or gone (no status row)
    and the card moved there more than 12 min ago (the 10 min grace of A.1.6 plus 2 min); they
    count in the caps (A.1.6). Mechanism: the sync's auto-release (`release_finished`).
  - `review-job-gone`: `command_jobs` rows in `running` with no pid, or whose
    `ps -o lstart= -p <pid>` no longer equals `proc_start`. Mechanism: the review queue's
    watcher and restore (A.2.2).
  - `review-job-overdue`: a live running job whose `started_at` is more than
    `RUN_DEADLINE_SEC` (7200 s) ago. Mechanism: the runner's deadline (A.2.3).
  - `stale-worktree`: a worktree recorded on a released worker (newest row per worktree, no
    running row on it) that is still on disk while its card is done or archived, and whose
    `worktree_cleanup` is not `closed` (kept on purpose). Mechanism: worktree cleanup (A.1.7).
  - `idle-in-progress`: a card in `in_progress`, not archived, with no running worker and no
    move, history row or agent status for 24 h. Mechanism: the sync's re-open (A.1.6) or the
    gone-worker check (A.1.8 step 5).

  These checks only read the database and the file system. The one command they run is
  `ps`, read-only.
- `vacuum`: wal_checkpoint(TRUNCATE), VACUUM, checkpoint; prints before_mb/after_mb. Stop the
  server first.
- `vacuum --prune-archived-days N` (Kanbot, opt-in retention): first, in one transaction, for
  the cards whose `archived_at` is more than N days before now (compared as text; 0 = every
  archived card): deletes their `task_history` rows except moves and `✅ merged #` comments,
  their `workers` rows that are not running and whose worktree is absent, `deleted` or `gone`
  (a `closed` or `failed` one stays for the cleanup, A.1.7), and their `worker_sync` row unless
  the card has a running worker. Cards, moves and links stay: the card timeline and the stats'
  cards finished and PR counts are unchanged; workers started and agent hours lose those
  workers. The output then gains `pruned: {cards, history, workers, worker_sync}` (row counts;
  `cards` = cards past the cutoff). Without the option the output is unchanged.
  An N that reaches back past the earliest representable date (about 96 million days) is an
  error naming N, exit 1, before the database is opened.
- Output is JSON, indent 2, non-ASCII kept as is.

## B.2 HTTP API (default 127.0.0.1:7777)

### B.2.1 Cross-cutting
- Env: KANBAN_HOST (127.0.0.1), KANBAN_PORT (7777), KANBAN_DB, KANBAN_DATA_DIR, KANBAN_ACTOR
  (default actor "user"), KANBAN_CORS_ORIGINS (comma list; CORS only when set; allow methods and
  headers `*`, credentials False; also gates the WS Origin), KANBAN_DEFAULT_PROJECT_ID/NAME/COLOR/ICON,
  KANBAN_ATTACHMENTS_DIR, KANBAN_EVENTS_INTERVAL (1 s), KANBAN_EVENTS_QUIET_ACTORS
  (plan-import,maintenance), KANBAN_MCP_HUMAN_ONLY, CLAUDE_BIN, KANBAN_URL, KANBAN_LOG_DIR, plus the
  review and autopilot variables (KANBAN_REVIEW_MODEL, KANBAN_MERGE_METHOD, KANBAN_SE_BIN,
  KANBAN_AUTOPILOT_ROOT/EXCLUDE, KANBAN_GH_USER, KANBAN_GIT_NAME/EMAIL, KANBAN_COAUTHOR,
  KANBAN_RUNS_DIR, KANBAN_REVIEW_MAX_CONCURRENT, KANBAN_WORKER_MODELS, KANBAN_WORKER_MODEL).
  KANBAN_GH_USER, KANBAN_GIT_NAME and
  KANBAN_GIT_EMAIL have no default. Variables for features Kanbot does not include (rules file,
  webhooks file, inbox dir and intervals, rule loop limit, main-agent fresh start) are ignored.
- Host and Origin guard (Kanbot; every route, `/ws` and `/mcp` included, before the handler): the
  board has no auth, so a web page must not reach it.
  - A present `Host` must be a loopback name (`localhost`, `127.0.0.1`, `[::1]`, any port, case
    ignored) or a configured host: the listen host (KANBAN_HOST or `--host`) and the host of
    KANBAN_URL; on the phone-access LAN listener (B.7), also its LAN address. A wildcard listen
    host (`0.0.0.0`, `::`) accepts any `Host`. Otherwise 403
    `{"detail": "host not allowed: <Host>"}`. This stops DNS rebinding. No `Host` header passes.
  - On every method but GET/HEAD/OPTIONS, a present `Origin` must have the request's `Host` as its
    host:port (same origin) or be listed in KANBAN_CORS_ORIGINS (trailing slash ignored); otherwise
    403 `{"detail": "origin not allowed: <Origin>"}` (`null` included). This stops a cross-site
    `<form method=post>` or fetch. No `Origin` (agents, curl, `kanbot mcp`, MCP clients) passes.
    GET keeps its CORS-only behavior; `/ws` keeps its own Origin check (B.2.5).
- Actor resolution (`_actor`): header `X-Kanban-Actor` (trimmed; must match `^[\w.:@()\- ]{1,64}$`
  unicode else 400 "X-Kanban-Actor: 1-64 chars of letters, digits, . : @ ( ) - _ or space") → if
  header `X-Kanban-Via: mcp-http` then `agent:mcp-http` → env KANBAN_ACTOR → "user". The header is
  a label, not auth. Applies to: POST/PATCH /api/tasks*, move, assign, archive, comment, blockers,
  attachments POST/DELETE, PUT agent-status (source).
- HTTP-MCP guard: when `X-Kanban-Via: mcp-http`, create/move to a status in KANBAN_MCP_HUMAN_ONLY
  → 403 with the policy message (B.3.3).
- Request models: task/move/assign/archive/comment/link/blockers/pause/settings/agent-status/connect
  bodies reject unknown fields (422). Project create/update/source bodies do NOT reject extras.
  Validation errors are 422 `{"detail":[...]}`; other errors are `{"detail": "<msg>"}` with the
  status listed.
- Unknown task → 404 `task {id} not found`; unknown project → 404 `project {id} not found`.
- Live feed: see B.2.5. Writes call `_kick()` (wake the history tail now).
- `GET /openapi.json` serves an OpenAPI document generated from the code. `POST /api/_kick` wakes
  the history tail (sent by `kanbot mcp` after each write; best effort).

### B.2.2 Pages / static
- `GET /`, `GET /p/{project_id}`, `GET /p/{project_id}/t/{task_id}`, `GET /t/{task_id}` → the same
  index.html (text/html), each `<!-- include partials/NAME.html -->` line replaced by that
  embedded file (the dialogs' markup), so the page is one document. The SPA reads
  location.pathname.
- `GET /static/*` → the embedded static files (`index.html` references `/static/css/*.css` and the
  module entry under `/static/js/`; Sortable at `/static/vendor/Sortable.min.js`; Google Fonts
  load at runtime; an inline script before the body sets `data-theme`/`data-profile` from
  localStorage kb.theme/kb.profile or `?theme=`/`?profile=`). Modules are served as
  `text/javascript`. The Kanbot logo lives in `/static/img/` (`logo.svg` as the SVG tab icon,
  `favicon-32.png`, `apple-touch-icon.png`, `favicon.ico`), linked from the `index.html` head.
- `GET /favicon.ico` → the embedded `static/img/favicon.ico` (`image/x-icon`).

### B.2.3 Routes
Body shapes: Task = the task JSON in B.1.6.

| Method + path | Body / query | Response | Errors / side effects |
|---|---|---|---|
| GET /api/board | q: project (or project_id alias; default DEFAULT_PROJECT_ID), include_archived=false | `{columns:[status_meta], tasks:{status:[card]}, project:{public}, archived_count}`; card = id,title,status,priority,size,assignee,external_blocker,blockers[],created_at,moved_at,archived_at,project_id,running[rule names],queued[{rule,position}],agent{}\|null,worker{started,branch,worktree}\|null,attachments(count); cards in `blocked` also carry blocked_reason{comment,actor,ts}\|null (A.2.9); Kanbot: cards with a `pr` link also carry pr_url (the first one), and a Testing card with a PR carries auto_review:true while the board can still review it by itself (project Auto-merge on, automation not paused, a GitHub account for reviews, and the auto review of this stay in Testing not fired yet; no key otherwise) | 404 project. archived_count = archived tasks hidden (0 when include_archived). `running/queued` come from the review job queue, `worker` from the `workers` table |
| GET /api/projects | include_archived=false | `{projects:[public]}` | |
| POST /api/projects | `{id,name,color?,icon?,sort_order?,path?,description?(≤4000),goal?(≤2000)}` | 201 project | id regex `^[a-z][a-z0-9-]{1,31}$` else 400; duplicate 409 `project {id} already exists`; path normalized (`~` expand + absolute, "" → null, no existence check); description/goal stripped; live `{type:"project",id}` |
| PATCH /api/projects/{id} | any of name,color,icon,sort_order,path,auto_merge(bool),max_workers(int 1..20 or null=clear; "present in body" matters),priority(high\|normal\|low),description,goal; Kanbot: auto_refill(bool),refill_min(int, clamped to 1..50; null leaves it),launcher(`se` or `orca`; null or anything else is refused),gh_user(a GitHub login, trimmed; "" or null clears it) | project | 404; 422 a non-bool auto_refill, non-integer refill_min or a launcher other than `se` and `orca` (`loc` `["body","launcher"]`), or a gh_user that is not a GitHub login (`loc` `["body","gh_user"]`); path "" clears; turning auto_merge on triggers `maybe_auto_review` for every Testing card of the project; a change of max_workers, priority, auto_refill, refill_min or gh_user wakes the dispatcher; live project |
| POST /api/projects/{id}/archive | `{archived:true}` | project | 400 if default project and archived; 404; live project |
| GET /api/projects/{id}/plan-candidates | | `{items:[{file,size,modified,prio}],root}` or `{items:[],reason}` ("project has no path" / "path does not exist: ...") | 404 project |
| GET /api/system/list-md-files | q: path | same shape; `{items:[],reason:"directory not found"}` | scan, see B.2.4 |
| GET /api/projects/{id}/source | | `{project_id,type,config,last_sync_at,created_at}` | 404 `no source configured for {id}` |
| DELETE /api/projects/{id}/source | | `{ok:true}` | always ok |
| POST /api/projects/{id}/source/plan-new | none | 201 `{ok,plan_md,claude_md,source}` | 404; 400 no path; 400 dir missing. Creates `PLAN.md` (template, not overwritten if it exists) in the project dir; writes the CLAUDE.md block (plan_files ["PLAN.md"]; alias = detected or "agent-kanban"); source=plan_md `{file:"PLAN.md",absolute}` |
| POST /api/projects/{id}/source/plan-local | `{files:[rel...], file?:rel}` | 201 `{ok,imported:{created,skipped},per_file:[{file,created,skipped}],source}` | 404; 400 no path; 400 "specify at least one file in `files`"; 400 file name is claude.md/agents.md (case-insens) `{rel} holds agent instructions, not a plan — pick a plan/backlog file`; 400 outside the project dir `file must be inside project directory: {rel}`; 400 not exists `plan file does not exist: {rel}`. Leading `/` stripped. Imports tasks with actor `plan-import` (quiet actor), updates the CLAUDE.md block listing files, source=plan_md `{files,absolute:[...]}`, sets last_sync_at |
| POST /api/projects/{id}/connect | `{alias?,actor?}` | connect result (B.3.5): `{mcp_json,alias,db,project_id,dry_run:false,claude_md:[paths]}` | 404; 400 no path; 400 on a bad value or bad JSON (e.g. not a directory, unknown project) |
| GET /api/settings | | `{max_workers_total,max_workers_per_project,max_reviewers,max_load,usage_hold_5h,usage_hold_week,usage_pace(bool),autopilot_enabled(bool),auto_update(bool),auto_agents(bool),auto_agents_max}`; `max_load` (Kanbot) is the limit in force, the default when none is stored; the `usage_*` keys (Kanbot) are the usage gate of A.1.6; `auto_update` (Kanbot) turns on the update tick's automatic update (GET /api/system/update); `auto_agents` and `auto_agents_max` (Kanbot, T-623) are the auto agents of A.1.6 | |
| PATCH /api/settings | any of those, ints 1..20 strict (`max_load` 0..1000, 0 = off; `usage_hold_5h` and `usage_hold_week` 0..100, 0 = off; `auto_agents_max` 1..50), autopilot_enabled, usage_pace, auto_update and auto_agents strict bool | same as GET; 403 `only a person can update kanbot from the board` when the body has `auto_update` and the actor is not `KANBAN_ACTOR` (as POST /api/system/update), nothing saved | max_reviewers → apply the new reviewer limit to the queue; autopilot turned on, a cap, `max_load`, a `usage_*` or an `auto_agents*` key changed → run the dispatcher; a new `max_load` re-reads the load at once (A.1.6); a toggle, a `usage_*` or an `auto_agents*` change publishes `autopilot` |
| GET /api/settings/review, PATCH /api/settings/review | (Kanbot) see A.2.11 | | 400 texts in A.2.11 |
| GET /api/usage | | the usage gate (A.1.6) as `GET /api/agents` shows it in `usage` | Kanbot only; reads the usage first when the last read is 5 min old or more |
| GET /api/agents | | `{workers[...],jobs[],counts{...}}` (A.3.1) | |
| GET /api/stats | q: project?, tz? (IANA, bad → UTC) | stats body (A.3.3) | 404 project; read-only; computed from history + `workers` (Kanbot: + `review_usage`) |
| GET /api/tasks/{id}/worker/log | q: limit (1..1000, default 200) | worker log (A.3.4) | 404 card, 404 no worker; 422 limit; read-only |
| GET /api/autopilot/status | | `{enabled,paused,sync{...},dispatch{...}}` (A.1.2) | 503 `autopilot runner not started` |
| POST /api/autopilot/run | | `{result:str}` | 503; 409 busy/off |
| POST /api/tasks/{id}/start | | `{result:"start queued"}`; comment by the actor; wakes the dispatcher | 503; 404; 409 not Approved/archived, excluded project, project problem, running worker, off/paused (A.1.8, forced start) |
| GET /api/tasks/{id} | q: history_limit=200 (0..5000) | Task + `worker`; Kanbot: a card with review calls also carries `review_usage:{calls,input_tokens,output_tokens,cache_read_tokens,cache_creation_tokens,cost_usd}` (no key otherwise) | 404 |
| POST /api/tasks/{id}/review-followup | `{pr_url,findings:[{severity,file,line?,summary}]}` | 201 `{id,created:true}`; 200 `{id,created:false}` when filed before for that PR | Kanbot only (T-561); the review runner files the findings still open at merge as one card (A.2.3). 404 card; 400 `pr_url must be https://github.com/<owner>/<repo>/pull/<n>` (one trailing `/` allowed), `findings must not be empty`, `every finding needs a summary` (only when no finding has one); 422 missing field. Kanbot (T-584): a finding with a blank `file` is a PR-wide finding, listed as `(whole PR)`; a finding with a blank summary is left out and the others are filed. Status from `review_followup_status`; `_kick` |
| POST /api/tasks/{id}/review-usage | `{kind,round,model?,input_tokens,output_tokens,cache_read_tokens?=0,cache_creation_tokens?=0,cost_usd?,num_turns?}` | 201 `{ok:true}` | Kanbot only; the review runner's tokens per claude call (A.2.4). 404 card; 400 `kind must be one of review, fix, merge, got "<kind>"`, `round must be 1 or more`, `token counts and cost must not be negative`; 422 missing field. Live `{type:"task",id,project_id,action:"review_usage"}` |
| GET /api/tasks/{id}/history | q: limit=100 (1..1000), before_id | `{items,total,next_before_id}` where next_before_id=items[0].id iff len(items)==limit | 404 |
| POST /api/tasks | `{title,description?,acceptance?,status?=backlog,priority?=normal,size?=M,assignee?,external_blocker?,links?:[{type,value}],project_id?=default}` | 201 Task | 400 bad status/priority/size/title/link/unknown project (`unknown project: x`); 403 human-only (via mcp-http); `_kick` |
| PATCH /api/tasks/{id} | any of title,description,acceptance,priority,size,external_blocker ("" clears, null leaves; Kanbot: size "" means not sized yet, B.1.4) | Task | 404; 400 |
| POST /api/tasks/{id}/move | `{to_status,column_order?,comment?,expected_from?}` | Task | 404; 409 StatusConflict; 400 bad status; 403 human-only (mcp-http) |
| POST /api/tasks/{id}/assign | `{assignee: str\|null}` | Task | 404 |
| POST /api/tasks/{id}/archive | `{archived?=true,comment?}` | Task | 404 |
| POST /api/tasks/{id}/comment | `{text}` (alias `comment` accepted) | 201 `{ok:true}` | 404; 400 empty |
| PATCH /api/tasks/{id}/comment/{hid} | `{text}` (alias `comment` accepted) | 200 `{ok:true, comment:<history row>}`; live `{type:"task",id,project_id,action:"comment_edit"}` (Kanbot) | edit_comment (B.1.5): 400 empty; 404 card or comment; 403 not the author; 409 older than 60 s or sent to the worker |
| POST /api/tasks/{id}/links | `{type,value}` | 201 `{ok:true,added:bool}` | 404; 400 invalid. If added: live `{type:"task",id,project_id,action:"link"}`; if type=pr and the card is in testing: `maybe_auto_review` else `check_github_soon` |
| POST /api/tasks/{id}/blockers | `{blocker_ids:[..]}` | `{ok:true,blockers:[..]}` | 404; 400 unknown/self/cycle |
| PUT /api/tasks/{id}/agent-status | `{state,detail?,worktree?,pr_url?,pr_number?,ci?="none"}` | the agent status object | 404; 400 bad state/ci/detail>2000. source = actor. Publishes `{type:"agent",id}`; runs `maybe_auto_review`. No history row |
| DELETE /api/tasks/{id}/agent-status | | `{ok:true,deleted:bool}` | 404; publishes agent |
| POST /api/projects/{id}/recheck-blocked | none | `{checked,items:[{id,title,action,reason,note}]}` (A.2.9) | 404 project; 503 `review queue not started`; may move cards to done (actor = request actor) and restart reviews |
| POST /api/tasks/{id}/review | | `{ok:true,result:str,queued:{rule,position}\|null}` | 404; 409 with the refusal reason (archived / not in testing / no PR / already queued) |
| POST /api/tasks/{id}/attachments | raw body = image bytes (Content-Type ignored); q: filename (≤255) | 201 attachment JSON | 413 if Content-Length or streamed bytes >10 MiB (`image is over the 10 MB limit`); 400 not an image / 20 per card; 404 task. Live task action "attach" |
| GET /api/tasks/{id}/attachments/{att} | | file bytes, `Content-Type` = stored mime | headers `X-Content-Type-Options: nosniff`, `Cache-Control: private, max-age=31536000, immutable`, `Content-Disposition: inline`; 404 `image {att} not found on {task}` |
| DELETE /api/tasks/{id}/attachments/{att} | | `{ok:true}` | 404; live task action "detach" |
| POST /api/snapshot | | `{ok:true,path}` | writes `<data dir>/snapshots/YYYY-MM-DD.json` |
| GET /api/automation/status | | an object whose `rules.paused` is the pause flag (the only field the UI reads); also `paused` | |
| POST /api/automation/pause | `{paused?=true}` | `{ok:true,paused}` | stores `settings.automation_paused` (0/1) |
| GET /api/system/claude-auth-status | | `{available:false,reason:"claude binary not found"}` or `{available:true,loggedIn,authMethod,apiProvider,binary}`; on timeout `{available:true,loggedIn:false,reason:"timeout"}`; bad JSON `{..., reason:"unparseable", raw:<200 chars>}` | runs `<claude> auth status` (10 s timeout), parses the stdout JSON |
| POST /api/system/claude-auth-login | | `{ok,pid,log,note}` | 404 binary missing; spawns `<claude> auth login --claudeai`, stdout+stderr to `<data dir>/logs/claude-auth-login.log`, returns immediately |
| GET /api/system/update | | `{version,started_at,commit,method,source,behind,behind_checked_at,behind_error,auto_update,held,held_reason,state,exit_code,log,log_tail}` (Kanbot): commit = the commit the running binary was built from (`build.rs`, `git rev-parse HEAD`; null outside a git checkout); method `checkout` (source = the checkout path) or `release` (source `GitHub Releases`); started_at = when this server started; behind = how many commits the source checkout's `origin/main` has that `commit` has not (`git rev-list --count <commit>..<origin/main sha>`, counted again at most every 60 s, never fetching here), null for a release install or when it cannot be counted; behind_checked_at = when the update tick last tried `git fetch --quiet origin main` (null before the first); behind_error = why behind is null (`this build does not know its commit`, a git error) or why the last fetch failed (the count then uses the `origin/main` already there), else null; a git failure never fails the route; auto_update = the setting; held = the update tick will not start an update by itself until the checkout changes or a person clicks Update (the hold below), false when `auto_update` is off (the checkout is then not read) or for a release install; held_reason = `the last update failed and the checkout has not changed since` when held, else null; state `idle` (none started by this server) \| `running` \| `done` (exited 0 without a restart) \| `failed`; exit_code null while running or idle, or when a signal ended it; log_tail = last 20 lines of `<data dir>/logs/kanbot-update.log` | read-only |
| POST /api/system/update | none | `{ok,pid,log,method,source}` (Kanbot) | 403 `only a person can update kanbot from the board` when the actor is not `KANBAN_ACTOR` (an `X-Kanban-Actor` header, or the HTTP MCP bridge); 409 `an update is already running`; 409 `<dir> has no scripts/update.sh` or `cannot find the running kanbot binary`; 500 `cannot start the update: ...`. Truncates the log to an `update: started <ts> (<method>, <source>)` line (the update tick's own update ends that line with ` by itself`, and appends it to a log whose first line is a person's update instead of truncating it), then spawns `/bin/sh` in its own session (it outlives the restart), output appended to the log, with `KANBOT_INSTALL_DIR` = the running binary's directory and `PATH` widened with `~/.cargo/bin`, `/opt/homebrew/bin`, `/usr/local/bin`, `/usr/bin`, `/bin`. Source: `KANBOT_SOURCE_DIR` if set, else the checkout the binary was built from while it still has `.git` and `scripts/update.sh`: runs `scripts/update.sh` there (pull main, build, swap, restart the service); else runs `install.sh` from GitHub (`KANBOT_INSTALL_URL`) and restarts the launchd/systemd service when its file exists. Returns immediately. The update tick (`kanbot serve`, every 60 s, first after 60 s; checkout installs only) runs `git -C <checkout> fetch --quiet origin main` at most every 10 min (an attempt counts even when it fails; 20 s timeout), counts `behind` again after a fetch or once the count is 10 min old, then starts this same update by itself (no actor, nothing posted) when all hold: `auto_update` on; automation not paused (`automation_paused`, A.1.1); behind > 0; no update started by this server is running or ended `done` (installed, nothing restarted); no worker in state `running` and no command job (a review, and the merge inside it) in state `running`; 30 min since this server started or last started an update; and, checked only once all of these hold (it reads the checkout), no hold: the last update started by this server (by itself or by a person) did not fail, unless its failure was the network's (one of the failure lines among the last 20 lines after the log's last `update: started` header matches the network-error patterns of A.4 or git's and cargo's own: `spurious network error`, `Timeout was reached`, `Couldn't resolve host`, `Couldn't connect to server`, `Failed to connect to <host>`, `Connection closed by <host>`, `SSL connect error`, `Temporary failure in name resolution`, `nodename nor servname`; (T-579) the failure lines are those git, ssh, curl and cargo print about a failure, starting (leading blanks aside) `fatal:`, `error:`, `warning: spurious`, `ssh:`, `curl:`, a curl code `[<n>] `, or OpenSSH's unprefixed `kex_exchange_identification:`, `ssh_exchange_identification:` or `Connection reset by `/`Connection closed by `/`Connection timed out by `, and the line after each cargo `Caused by:`, never a compiler's source snippet (`  |`, `<n> |`), a note or a test's output; such a failure is tried again at the next tick where the rest holds, and an update a signal stopped is never the network's), or unless the source checkout's branch and commit (`git rev-parse --abbrev-ref HEAD`, `git rev-parse HEAD`, read at the first tick after the failure, before any refusal and whether `auto_update` is on or not, once per failure (again only while unreadable); the GET route reads it when nothing has yet; unreadable counts as unchanged) have changed since; merges on `origin/main` alone do not count, and any new start (a click on Update) clears the failure. A refusal is logged at debug level, once per reason until an update starts. The `behind` count kept for reuse is dropped when a fetch ends while it was being counted |
| POST /api/system/pick-folder | | `{path,cancelled:false}` / `{path:null,cancelled:true[,reason:"timeout"]}` | macOS: `osascript` choose folder (Finder activate); Linux: `zenity --file-selection --directory --title=...` else 501; other 501. 300 s timeout; trailing `/` or `\` trimmed |
| POST /api/system/pick-file | q: default_location | same shape | macOS only (osascript choose file, types md/markdown/txt, default location arg); else 501 "file picker currently works only on macOS — enter the path manually" |
| GET /api/phone-access | | `{enabled,url,listening_on,error}` (Kanbot, B.7): url = the pairing URL `http://<lan-ip>:<port>/pair?token=<t>` while the LAN listener runs, else null; listening_on = `<lan-ip>:<port>` or null; error = why phone access cannot run (non-loopback host, port 0), or the last start failure (no LAN address, bind failure), else null | `Cache-Control: no-store`. Loopback listener only: 404 on the LAN listener |
| GET /api/phone-access/qr.svg | | the pairing URL as an SVG QR code (`image/svg+xml`, `Cache-Control: no-store`) (Kanbot) | 409 `phone access is not listening`. Loopback only |
| PATCH /api/phone-access | `{enabled: bool}` (strict) | same as GET (Kanbot) | 403 `only a person can change phone access` when the actor is not `KANBAN_ACTOR`; 409 with the reason when the board does not listen on a loopback host with a fixed port (nothing stored). On: a new token (kept if already on), then the LAN listener; a missing address or a bind failure leaves it on with `error` set. Off: closes the LAN listener, ends its WebSocket clients, deletes the token. Loopback only |
| POST /api/phone-access/rotate | none | same as GET (Kanbot) | Disconnect phones: a new token, paired phones and their WebSocket clients cut off, the listener stays. 403 as PATCH; 409 `phone access is off`. Loopback only |
| GET /pair | q: token | 303 to `/` with `Set-Cookie: kb_phone=<t>; HttpOnly; SameSite=Lax; Path=/; Max-Age=31536000` (Kanbot, B.7) | LAN listener only (404 on loopback). A bad or missing token: 401 page "This pairing code is no longer valid. Scan the QR code in Kanbot › Settings again." |
| GET /ws | websocket | see B.2.5 | |
| /mcp | streamable HTTP | the 16 `kanban_*` tools | see B.2.6 |

- `_resolve_claude_bin()`: env CLAUDE_BIN if an executable file; else search `~/.local/bin`,
  `~/.npm-global/bin`, `/opt/homebrew/bin`, then PATH for `claude`; macOS fallback
  `~/Library/Application Support/Claude/claude-code/<version desc sorted>/claude.app/Contents/MacOS/claude`.

### B.2.4 Plan-candidate scan (`_scan_md_candidates`)
- Dirs searched (non-recursive): "", docs, notes, plans, .claude, tasks. Files `.md`/`.markdown`,
  not dotfiles. prio from the basename-no-ext regex (first match wins): `^(project[-_]?)?plan\b`=1;
  `^backlog\b`=2; `^tasks?\b`=3; `^todo\b`=3; `^roadmap\b`=4; contains word
  plan|backlog|task(s)|todo|roadmap=5; `^claude\b`=7; `^agents?\b`=8; `^readme\b`=9; none=50.
  Non-root dirs add +30 (none = 80). Sort (prio asc, mtime desc), cap 30. Item `{file: rel path,
  size, modified: mtime float, prio}`.

### B.2.5 Live updates (browser)
- Mechanism: WebSocket `/ws` (push-only; client messages ignored; no auth). Origin check: no Origin
  OK; Origin host equals the Host header OK; else must be in KANBAN_CORS_ORIGINS; else close code
  1008. A foreign `Host` is refused with 403 before the upgrade (B.2.1 guard).
- On accept the server sends `{"type":"hello"}`. Per-client queue max 200, send timeout 2 s; a
  stalled client is dropped.
- Messages carry no data; the page refetches by REST: `{type:"task",id,project_id,action}` (action
  is a history action or "link"/"attach"/"detach"/"comment_edit"), `{type:"agent",id}`, `{type:"jobs",id}`
  (review jobs), `{type:"project",id}`, `{type:"autopilot"}`.
- Sources: the history tail publishes one `task` message per distinct task per batch; the REST
  handlers publish agent/project/link/attach/detach/comment_edit/autopilot; the review queue publishes jobs.
- Client behavior: reconnect backoff step 1s·2^n capped 30 s, jittered to a random delay in the
  step's upper half; a `new WebSocket` that throws is retried the same way as a close; on hello
  refetch board/agents/open card; debounce 300 ms / max-wait 1000 ms; while disconnected poll
  board+projects+agents every 10 s, skipped while the tab is hidden (it catches up when shown);
  while connected a safety reload every 60 s, plus on visibilitychange/online. REST calls from the
  page time out after 30 s (not the native folder picker); a failing background refresh shows its
  error toast once per failure streak.
- History tail: the single source for `task` messages, so changes written by the MCP processes (a
  separate process writing the DB) reach browsers. It starts at max(task_history.id) at boot (no
  replay of downtime) and wakes every KANBAN_EVENTS_INTERVAL=1 s or on a kick, reading new rows
  only when `PRAGMA data_version` changed. Quiet actors (env KANBAN_EVENTS_QUIET_ACTORS, default
  plan-import,maintenance) are counted but never trigger `maybe_auto_review`. For a `move` into
  testing, and a `create` directly into testing, it calls `maybe_auto_review` (A.2.1). Action
  `attach`/`detach` produce no review trigger. A `comment` by the actor `user` (exactly, as the
  comment intake counts it, A.1.4) calls `wake_sync` (A.1.2), so the intake routes it, and the
  answer reaches a waiting worker, within about a second. (Kanbot, T-589: any card; before,
  only one whose agent status was `question` or `idle`.)
  A poll reads pages of 200 rows, at most 2000 rows. **Kanbot change:** when a page read fails
  (e.g. the database is busy), the rows already read are still dispatched (hooks and messages),
  the cursor moves only past them, and the poll is logged as failed; `data_version` is recorded
  only once every new row was read (not after a failed or capped read), so the next poll reads
  on without waiting for another commit.

### B.2.6 `/mcp`
- `/mcp` is a streamable HTTP MCP endpoint serving the same 16 `kanban_*` tools as stdio (B.3.4),
  with the same envelopes, strict arguments and human-only rule. Actor: `X-Kanban-Actor`, else
  `agent:mcp-http`. There is no `/sse` endpoint and no tool-per-REST-route bridge; MCP clients use
  the stdio tools (B.3).

## B.3 MCP (stdio; server name "agent-kanban")

### B.3.1 Env
KANBAN_DB (must exist; opened without creating; a missing file is reported as `{ok:false,error}`
on use), KANBAN_PROJECT_ID (default scope), KANBAN_ACTOR (default "claude"), KANBAN_MCP_HUMAN_ONLY
(default "done"; comma list; empty string allows all), KANBAN_URL (default http://localhost:7777;
card url = `{base}/t/{task_id}`; also the target of the best-effort `POST /api/_kick`),
KANBAN_DEFAULT_PROJECT_ID (via the store).

### B.3.2 Conventions
- Success: `{"ok":true,"data":<payload>}`; failure: `{"ok":false,"error":"<message>"}` (never
  raises; unknown id → `task {id} not found`).
- `_actor(explicit)` = explicit trimmed || env KANBAN_ACTOR || "claude". `_scope(project_id)`: "*"
  or "all" → no filter (None); given slug; else env KANBAN_PROJECT_ID; else None.
- Strict args: unknown argument names are rejected (JSON schema `additionalProperties:false`; error
  text `unknown argument 'x' (did you mean 'y'?); <tool> accepts: a, b, c`). Hint map:
  project→project_id; column→to_status/status; status→to_status; body→description/text;
  content→text/description; message→text/comment; comment→text; id→task_id; task→task_id;
  type→link_type; blockers→blocker_ids; limit→history_limit; else a close match by edit distance
  (n=1).
- `short task`: `{id,title,status,priority,size,assignee,external_blocker,moved_at,blockers,project_id,archived(bool),url}`.

### B.3.3 Human-only statuses rule
`check_agent_may_use(status)` (also in the HTTP guard and `/mcp`): if the normalized status ∈
human_only() → error `'{status}' is reserved for a human (KANBAN_MCP_HUMAN_ONLY=<sorted,comma>).
Move the card to 'testing' with a comment describing what was done and how it was verified; the
human closes it after review.` Applied by kanban_move and kanban_create. Not applied to
kanban_pull, kanban_update, assign, etc. Statuses are normalized before the check (aliases like
"closed" → done are caught).

### B.3.4 Tools (16, names must stay)
| Tool | Args (defaults) | Answer `data` |
|---|---|---|
| kanban_columns | none | `{columns:[status_meta], statuses:[9 ids]}` |
| kanban_projects | none | `{projects:[Project public]}` (non-archived; includes description/goal/task_counts/total_tasks/needs_me/priority/...) |
| kanban_board | project_id?, per_column=5 | `{project:{id,name,path,description,goal},total,by_status:{status:{count,first_5:[short]}}}` (only non-empty statuses; first_5 sliced by per_column, negative→0). Error `project_id is required (or set KANBAN_PROJECT_ID)` if no scope; `project {id} not found` |
| kanban_list | status?, assignee?, project_id?, include_archived=false | `{tasks:[short],count}`; status normalized (error on bad) |
| kanban_search | query, project_id? | `{tasks,count,query}`; query trimmed ≥2 chars else error `query must be at least 2 characters`; case-insensitive substring over title+description; non-archived only |
| kanban_my_active | assignee?, project_id? | `{tasks,count,assignee}`; assignee default = actor; statuses analyst, in_progress, testing |
| kanban_get | task_id, history_limit=30 | full Task public (B.1.6); history newest N (negative→0) |
| kanban_history | task_id, limit=50, before_id? | `{items,total,next_before_id}`; next_before_id = items[0].id when len(items)==clamp(limit,1..1000) (differs slightly from REST: no `id>0` check) |
| kanban_pull | task_id, assignee? (default actor) | full Task (history_limit=10) after approved→analyst; errors from the pull rules (already assigned / not approved) |
| kanban_move | task_id, to_status, comment?, expected_from?, actor? | short task; human-only check; StatusConflict message as error; no column_order arg (append to end) |
| kanban_assign | task_id, assignee (required, null/"" clears), actor? | short task |
| kanban_comment | task_id, text, actor? | `{task_id,comment_added:true}` |
| kanban_create | title, description="", acceptance="", status="backlog", priority="normal", size="M", external_blocker?, actor?, project_id? | short task; project = arg \|\| env KANBAN_PROJECT_ID \|\| DEFAULT_PROJECT_ID; unknown project is an error; no assignee/links args |
| kanban_link | task_id, link_type, value | `{task_id,link:{type,value},added}`; error `unknown link_type: x; valid: ['memory','file','pr','url','plan']` |
| kanban_blockers | task_id, blocker_ids[], actor? | `{task_id,blockers:[..]}` |
| kanban_update | task_id, title?, description?, acceptance?, priority?, size?, external_blocker?, actor? | short task; external_blocker "" clears |

Tool descriptions are what agents read; they are carried over verbatim from existing clients'
tool listings. Writes land in task_history; the history tail pushes them to browsers within about
1 s, and `kanbot mcp` also sends the best-effort kick (needs the server running to take effect
immediately).

### B.3.5 connect (`kanbot connect <dir> --project SLUG [--alias] [--actor] [--db] [--no-claude-md] [--dry-run]`; REST /connect calls the same function)
- Pre: dir must exist (`not a directory: ...`); opens the DB without creating; project must exist
  (`unknown project: x (known: ...)`).
- `.mcp.json` merge, `mcpServers.<alias>` (alias = --alias || an existing entry whose args mention
  `kanban_mcp` or whose command is the `kanbot` binary || "agent-kanban"). Fresh entry:
```
{"type":"stdio","command":"<abs path of kanbot>","args":["mcp"],
 "env":{"KANBAN_DB":"<abs db>","KANBAN_PROJECT_ID":"<slug>","KANBAN_ACTOR":"claude"}}
```
  Existing entry: rewrite only command, args, type (setdefault), env.KANBAN_DB/KANBAN_PROJECT_ID;
  KANBAN_ACTOR only if --actor given or absent; every other key (KANBAN_MCP_HUMAN_ONLY,
  KANBAN_URL, custom env) preserved. Entries written by agent-kanban (args mention `kanban_mcp`,
  with `cwd` and `PYTHONPATH`) are rewritten to the entry above, dropping `cwd` and
  `env.PYTHONPATH`. Other servers untouched. File written with indent 2 + newline, non-ASCII kept
  as is.
- `kanbot connect --all` reconnects every project with a path; `--user-config` also rewrites the
  `agent-kanban` entry in `~/.claude.json`; it prints a dry run first and needs `--apply` to
  write.
- CLAUDE.md: block between `<!-- KANBAN-BOARD-BLOCK -->` and `<!-- KANBAN-BOARD-BLOCK --> end`
  (marker + " end" + optional trailing "\n"), replaced if present, else appended (adds a blank line
  separator); file created if missing; also written to a sibling AGENTS.md if it exists. Block
  content is `templates/claude-md-block.md`, filled with `{project_name}`, `{board_url}` (from
  `KANBAN_URL`, default http://localhost:7777, plus `/p/{project_id}`) and `{alias}`: heading `##
  Kanban board ({project_name})`; line `Board: <url>/p/<id> · MCP server `<alias>` (tools
  `mcp__<alias>__kanban_*`, configured in `.mcp.json`; project `<id>`).`; "Agent workflow rules
  (strict)": six numbered rules (move to in_progress before editing; kanban_comment as you work;
  attach the PR with kanban_link(pr) then move to testing with a comment, never move to done;
  blocked with a comment; kanban_create for new work, read the goal via kanban_board; pass
  expected_from) plus a closing paragraph; optional plan note "`PLAN.md` was imported into the
  board once, when connected. Editing it does not update the board — create cards with
  `kanban_create`."
- Result JSON: `{mcp_json,alias,db,project_id,dry_run,claude_md:[paths]}`. CLI exit 2 on error;
  prints "Next: restart Claude Code ..." on stderr.

## B.4 Plan import

### B.4.1 Plan parser (loose)
- Headings: regex `^##+\s+(.+?)\s*$` (level 2+ only, `#` ignored). Normalization `_norm_heading`:
  lower, strip non-word/space chars (emoji, punctuation), trim. Map (exact): backlog/бэклог→backlog;
  approved/согласовано→approved; analyst/analytics/аналитика→analyst; "in
  progress"/wip/in_progress/"в работе"→in_progress; testing/qa/тестирование→testing;
  uat/acceptance/приёмка/приемка→uat; done/closed/закрыто→done; blocked/заблокировано→blocked;
  cancelled/canceled/отменено→cancelled. Unmapped headings are "loose sections": tasks go to
  backlog with `section_label` = the cleaned heading.
- Task line: `^\s*-\s*\[([ xX])\]\s+(.+?)\s*$` (dash bullets only; nested indent is accepted). Lines
  before the first `##` heading are ignored. Title cleaning: remove `**`, `__`, backticks; strip
  leading/trailing `*`/`_`/spaces; collapse whitespace. Skip empty titles and placeholders `(new
  tasks land here)`, `(новые задачи попадают сюда)`. ParsedTask: title, done, status,
  section_label, raw_title (the original text kept for dedupe).
- Import (`import_plan_md(store, project, file)`): MAX_TITLE=120: longer titles become
  `title[:119].rstrip()+"…"` and the full text goes to the description; dedupe: skip when any of
  {shortened, cleaned, raw_title} already equals a title of ANY task in the project (including
  archived); `[x]` → status done unless the section status is cancelled; description prefix
  `_From section:_ **<label>**\n\n` for loose sections; created via create_task actor
  `plan-import`, priority normal, size M. Returns `{created,skipped}`. One-shot: no later sync.
- Template (PLAN.md, `templates/plan.md`): `# {name} — Plan`, a blockquote with the board URL
  (`KANBAN_URL`, default `http://localhost:7777`, plus `/p/{id}`) and the import note, `##
  Backlog` + an html comment, `## In progress`, `## Done`.
- NOT_PLAN_FILES = {claude.md, agents.md} (rejected by plan-local).

## B.5 Browser

### B.5.1 UI features and API calls
| Area | Features | API |
|---|---|---|
| Boot/routing | URL `/p/{slug}`, card links `/p/{slug}/t/{id}`, `/t/{id}`; last project in localStorage `kb.lastProject`; popstate; title falls back to the first active project; initial load of a linked card sets the project and shows archived if the card is archived | GET /api/projects?include_archived=true; GET /api/tasks/{id}?history_limit=0 |
| Sidebar | Kanbot logo (a K of three cards; assembles once on load; its red card lifts in a loop while `counts.workers` or `counts.jobs_running` > 0; no animation under reduced motion), project list, per-project counts from `task_counts` (`◐ n` in progress = analyst + in_progress + testing + uat, `○ n` to do = backlog + approved; a tooltip lists the columns; zero counts hidden; done, blocked and cancelled not counted), running-worker badges, needs-me badges, an edit `⋯` button shown on hover in its own room (hovering hides no count or badge), autopilot problem warning (`⚠ autopilot: <problem>` from the project's `problem`), collapse (kb.sidebar), archive project toggle; drag-and-drop reorder of the active projects (SortableJS; the active list is renumbered 0..n-1 and only changed rows are sent; archived projects are not draggable) | GET /api/projects; (agents data); PATCH /api/projects/{id} `{sort_order}` per moved row |
| Board | 9 columns, cards (priority chip, size (none when not sized yet), assignee, age labels for approved/analyst/in_progress/testing/uat/blocked, agent chip with icon and word (working, question, approval, waiting = idle, stopped = idle with an error `detail`, gone, unknown; waiting/gone/unknown only while a worker runs), the question or error line under the title, stale 5 min, CI icons, working animation only while the agent works (or a review job runs, or a worker just started before the first sync), queued/running chips, attachments count, on blocked cards the first line of `blocked_reason` with the full text, actor and time as tooltip, a `👉 Next: …` line when the card waits on a person (Testing with a PR, green or no CI, no review running or queued, no worker working: "press Review & merge", hidden on a green or no-CI card whose `auto_review` is set (the board reviews a PR without checks after 10 minutes, A.2.1), so it shows in an Auto-merge project when the auto review already ran without merging, or while automation is paused; Testing with failing CI: "fix the failing CI (Fix now)"; Testing without a PR: "test it, then move it to Done"; UAT: "accept it and move it to Done"; none on archived cards or other columns)), Blocked column Recheck button (shown when the column has cards; toast with the counts of done/retried/left), column collapse/expand (kb.collapsedCols/kb.expandedCols), per-column scroll preserved, archived toggle (kb.archiveOpen) | GET /api/board?project=&include_archived=; POST /api/projects/{id}/recheck-blocked |
| Drag-drop | SortableJS; move across/within columns with a target index | POST /api/tasks/{id}/move `{to_status,column_order,expected_from?}` |
| Quick-add | per-column inline add (Kanbot: sends size "", not sized yet) | POST /api/tasks |
| Search + filter chips | client-side: text, `prio:*`, `blocked`, `assignee:*`; keys `/ ? n t p \ r Esc` | none |
| Task modal | status select listing the board's columns (Kanbot: the keyboard way to move a card; a pick with the pointer moves at once, a keyboard change (arrows, type-ahead) is held, outlined dashed, until Enter or leaving the control, and Escape puts the shown status back; a live refresh keeps a held choice, and leaves a focused select alone, while the server status is unchanged; a second commit before the dialog has reloaded (Enter then Tab, a second pick) is dropped and the control shows the card's real status again; the move is the human's move with `expected_from` = the shown status and keeps the dialog open; a 409 is the toast `T-n was moved meanwhile, not moved`); edit title/priority/size ("Not sized yet" option)/assignee/description/acceptance/external blocker; history (HISTORY_LIMIT 200, "older entries" notice); links add; comment; Edit on the browser's own (`user`) comments for their first minute unless a machine's `↪ sent to the…` row follows them (inline textarea, Enter or Save, Escape or Cancel; a refusal is a toast); blockers display; worker panel with a Show log button (the worker log above Activity: summary, Refresh, Hide, one line per entry with its local time to the second, a badge and the text; scrolled to the newest; hidden again when another card opens); Approve button; Start now button (Approved cards without a running worker); Review split button (Review & merge, Review only, Fix now… with a brief pre-filled from the last review's important findings or the failing CI, Force; shown for any open card with a PR, A.2.10) + auto-merge toggle; under it (Kanbot) the card's review tokens from `review_usage`, `Review tokens: 15 in · 3.1k out · 230.2k cache · $0.75 (2 calls)` (cache = reads + writes; no cost part when none was reported; hidden before the first call); archive/unarchive; copy card link; images (upload, paste, drop, delete) | GET /api/tasks/{id}?history_limit=200; GET /api/tasks/{id}/worker/log?limit=200; PATCH /api/tasks/{id}; POST …/assign; POST …/links; POST …/comment; PATCH …/comment/{hid}; POST …/archive; POST …/move (approve, status select `{to_status,expected_from}`); POST …/start; POST …/review; PATCH /api/projects/{id} `{auto_merge}`; POST …/attachments?filename= (raw bytes, via fetch not api()); DELETE attachment url |
| New task modal | all fields, links, pending images sent after create (Kanbot: size defaults to "Set during analysis", sent as size "") | POST /api/tasks; POST attachments |
| Dictation | a mic button next to the new-card Title and Description and the card dialog's Description; hidden without `SpeechRecognition`/`webkitSpeechRecognition` or outside a secure context. Click starts, click again stops, Esc cancels and restores the fields. Clicking another mic button while one listens (or is still stopping) keeps the text on screen, interim text included, and starts the new one. While it listens, the button pulses, the fields are read-only and the interim text shows live. The text goes in at the caret, after any selection, with spaces around it. The Title button does a quick capture: the first sentence (or the first recognised segment when the engine adds no punctuation), on one line, goes into the title and the rest into the description as a new line. Errors are toasts ("Microphone access was denied…" for a refused mic). Settings › Dictation language: Browser language (default, `navigator.language`), en-US, en-GB, fr-FR, de-DE, es-ES (kb.dictationLang, applies immediately); privacy note (Chrome sends the audio to Google, Safari can recognise on the device, Kanbot never receives audio); where the browser has `SpeechRecognition.available()`, the on-device status, a Download button for a downloadable language pack (`install()`), and `processLocally` once it is available | none (browser only) |
| Project modal | create/edit (id slug auto-fill from name, color swatches, icon, path with native picker, description, goal, priority, max_workers, auto-refill switch and its minimum (1..50, default 5; a new project sends them in the second PATCH only when not off/5), launcher select (super.engineering or Orca; sent in that PATCH only when Orca), GitHub account text field (placeholder `board default (KANBAN_GH_USER)`; checked as a login before any request; an edit always sends it, "" clearing it; a new project sends it in the second PATCH only when given), plan source wizard tabs: new / local plan files with candidate list, connect to MCP | POST/PATCH /api/projects; POST /api/system/pick-folder; GET /api/system/list-md-files; GET /api/projects/{id}/plan-candidates; GET/POST …/source…; POST …/connect |
| Settings modal | Kanbot: grouped in titled sections, Appearance (profile, dictation language), Agents, Workers (worker CLI select: `Claude Code`, `Codex`, `Gemini CLI`, whatever names the server sends; model input; a hint `New workers start on <CLI>. Running workers keep theirs.` and the line `Install the CLI, log in to it and turn it on in super.engineering first.`), Review (reviewer, fixer, fallback, API keys), Usage, Autopilot, Phone access and Maintenance (snapshot, update, auto_update); agent limits (max_workers_total, per_project, max_reviewers, max_load "Hold new work above load", 0..1000; Kanbot: usage_hold_5h "Hold new work at 5-hour usage (%)" and usage_hold_week "Hold new work at weekly usage (%)", 0..100, hint `0 = off`, a refused value is the toast `The usage limit must be a whole number from 0 to 100`; checkbox usage_pace "Pace the agents so the usage lands on the hold at the reset"; (T-623) the Agents section starts with the checkbox auto_agents "Auto agents: set the number of agents from the usage forecast" and, shown only while it is ticked, auto_agents_max "Agents at most (auto)" (1..50, a refused value is the toast `Auto agents: a whole number from 1 to 50`); while it is ticked the fields max_workers_total, max_workers_per_project and usage_pace are hidden, their values kept and still saved as they are; the switches are sent as booleans; under them the usage line from `GET /api/usage` when the modal opens, nothing on failure), autopilot toggle + status (sync and dispatch lines, polled every 5 s) + Run now, profile select, snapshot; Update Kanbot (Kanbot): a hint with the running version and the source, one click arms the button ("Click again to update", 5 s), a second click starts the update; the page then polls the status every 3 s, shows the last log line, and reloads once a server with another `started_at` answers ("Kanbot updated (vX). Reloading…"); a failure is an error toast with the last log line and the log path; `done` says to restart kanbot by hand; it stops watching after 20 min; under the hint `N merged change(s) not running` while `behind` > 0, and the checkbox auto_update "Update automatically when idle" (saved at once, a refused save puts it back with an error toast); Phone access (Kanbot, B.7): a switch "Open the board on a phone (home network only)" that applies at once; when it listens, the QR code (`qr.svg`), the pairing URL in a read-only field with Copy, "Listening on <ip:port>.", the note "Your phone must be on the same Wi-Fi. Anyone with this code gets full control of Kanbot, like this browser." plus the macOS firewall prompt, and Disconnect phones (one click arms it, "Click again to disconnect", 5 s; a second click rotates the token); `error` (or a refused PATCH) shows in the section; the section stays hidden when `GET /api/phone-access` fails, which is how it hides on a phone (404 on the LAN listener) | GET/PATCH /api/settings; GET /api/usage; GET /api/autopilot/status; POST /api/autopilot/run; POST /api/snapshot; GET/POST /api/system/update; GET/PATCH /api/phone-access, GET /api/phone-access/qr.svg, POST /api/phone-access/rotate |
| Agents panel | right drawer: workers, jobs; elapsed clock tick 60 s; row click opens the card. While `hold` is set (A.1.6) the Agents button says `· held` (dashed amber border, the reason as its title), the drawer opens with the reason and when work resumes, and a queued review's hint and chip say `held: load …`. Usage (Kanbot, `usage.js`, T-596): the drawer starts with one `<CLI> usage` section per CLI in use (the worker's CLI first, then the reviewer's and fixer's: `Claude usage`, `Codex usage`, `Gemini CLI usage`), each with one meter per window present (`5-hour window`, then `Week`; `Today` for Gemini CLI's daily window): a title row with `resets HH:MM` (local time; a reset more than 24 h away shows the weekday); a bar from 0 to 100 % with the used part, a hatched part from it to the forecast at the reset (`forecast.<window>.at_reset`, capped at 100 %; none without a forecast of that window) and, while that window's hold setting (`limits.hold_5h`, `limits.hold_week`) is on, a tick labelled `hold N%`; under it `32% now → 39% at reset` (`→ …` left out without a forecast) and a status with a colored dot: `held until HH:MM` (used >= the hold, red), `hits the hold at HH:MM` (`hold_at` set, amber), `stays under the hold` (green, with a forecast), none while the hold is off; (T-636, `usage-chart.js`) under the 5-hour meter, with two or more `forecast.readings` inside the window (its reset minus 5 h to its reset), a line chart of them (x: the window, whole local hours as `HH:00` ticks; y: 0 to 100 %) in the meter's color with a dot on the latest reading, and a dashed `Even pace` line from 0 % at the window start to the hold target at the reset (`forecast.five_hour.hold`, else `limits.hold_5h`, 100 while that hold is off); hovering a reading shows a crosshair and `HH:MM · N%`; under the meters the pacing line `Pacing: 3 of 4 agents may run · 5-hour burn 14%/h` (the burn whole from 10 %/h, else one decimal), `Pacing: no estimate yet (no board agent has run since Kanbot started)` while `forecast.estimated` is false, (T-623) `Auto: 6 of 8 agents may run` instead of `Pacing: …` while `forecast.auto` is true and an estimate exists, (T-647) either one followed by `, rising to N` while `forecast.target` N is above `cap` (the cap climbs one step per read), no pacing part while `usage_pace` is off (`cap` null), no burn part without a 5-hour forecast. With neither window the drawer shows `<CLI> usage unknown: <error>` instead (the Settings modal's usage line). While `usage.hold` is set the drawer shows `⏸ <hold>. New workers and queued reviews start after the reset; running ones go on.` and the Agents button says `· held` with the title `New workers and reviews wait: <hold>` (the load hold's text wins when both hold) | GET /api/agents |
| Statistics | modal with period (today/7d/30d/all; kb.statsPeriod), per-project table, daily SVG chart; browser tz via Intl; Kanbot: a "Review tokens by card, last 24 h" table from `review_tokens` (card id linking to `/t/{id}` and title, calls, in, out, cache, cost or `—`; `No review calls in the last 24 h` when empty), whatever the period | GET /api/stats?project=&tz= |
| Header | theme toggle (kb.theme), profile cycle standard/cyberpunk/horizon (kb.profile), Claude auth indicator (poll 60 s; click starts login), automation pause/resume banner (poll 30 s), live dot; Kanbot: a button `N merged change(s) not running — Update` while `behind` > 0 (read on load, then every 5 min; hidden when 0 or unknown), a click opens Settings | GET /api/system/claude-auth-status; POST …/claude-auth-login; GET /api/automation/status; POST /api/automation/pause; GET /api/system/update |
| Live | WebSocket /ws (B.2.5) | GET /ws |
| Keyboard (Kanbot) | cards are buttons (Tab, Enter or Space opens the card) and column titles too (Enter or Space collapses or expands, `aria-expanded`); a re-render keeps focus on the same card or column title; every dialog traps Tab and Shift+Tab inside it (the top one when two are open), takes focus on open and gives it back to what opened it on close | none |
| Misc | middle-click horizontal pan, toast, error format `HTTP {status}: {body text}` (the UI string-matches "HTTP 404") | |
- `api()` helper: `fetch(path,{method, headers:{Content-Type:application/json}, body: JSON})`; a
  non-OK response throws `Error("HTTP <status>: <body text>")`; 204 → null. The UI never sends
  `X-Kanban-Actor` (actor = server KANBAN_ACTOR = "user"). Error bodies stay readable as the
  `{"detail": ...}` form.
- localStorage keys: kb.sidebar, kb.collapsedCols, kb.expandedCols, kb.archiveOpen, kb.theme,
  kb.profile, kb.lastProject, kb.statsPeriod, kb.dictationLang.
- index.html: one inline script (theme/profile pre-apply), modal ids: modal, new-modal,
  stats-modal, agents-modal, settings-modal, proj-modal (their markup in `static/partials/`,
  inlined by the server); loads Sortable from
  `/static/vendor/Sortable.min.js` (global script) then the module entry (`<script
  type="module">`).

### B.5.2 ES-module split
Modules under `/static/js/`, entry `main.js`; Sortable stays a global script before it.
1. `core.js`: `$`, `$$`, `escapeHTML`, `api`, `toast`, constants (STATUS_TITLE, LS keys), the
   `state` object, localStorage helpers (`_loadJSON`, `saveCollapsed`), time helpers (`localTime`,
   `ageLabel`, `elapsed*`), `httpErrorMessage`, `safeUrl`, the dialogs' focus trap (`trapFocus`,
   `releaseFocus`), and a tiny event bus.
2. `router.js`: `parseRoute`, `parseTaskRoute`, `navigateTo`, popstate wiring.
3. `sidebar.js`: renderSidebar, project rows, needs-me and running badges, sidebar toggle,
   `loadProjects`.
4. `board.js`: render, cardEl, chips (agent/prio/queued), column collapse, scroll save/restore,
   task counts, loadBoard/catchUpBoard, Sortable drag-drop (`handleDrop`), quick-add, archived
   toggle. `board-keys.js`: keyboard activation of cards and column titles, focus kept across a
   re-render.
5. `filters.js`: search, filter chips, `matchesFilters`/`applyFilters`, keyboard shortcuts,
   middle-click pan.
6. `task-modal.js`: open/reload/close, section painting with fetch sequencing, save, links,
   comment, history render, archive, approve, copy link, worker panel, field fit.
   `worker-log.js`: the worker log section and its pure helpers (entry line, summary).
   `status-control.js`: the status select's pure helpers (options, what its events do, when a
   refresh leaves it alone, the move itself, one at a time).
7. `review.js`: review split button, auto-merge toggle, queued chips, `refreshOpenReview`;
   `review-menu.js`: its pure helpers (which actions are enabled, the request body, the fix
   brief pre-fill).
   `blocked.js`: the blocked reason line of a card and the Blocked column's Recheck button.
   `hold.js`: the load hold's texts (Agents button title, drawer notice, queued review hint).
   `next-step.js`: the `👉 Next: …` line of a card that waits on a person (pure helpers).
   `review-tokens.js`: the card's review-token line and the stats dialog's tokens table (pure).
8. `images.js`: upload/paste/drop, thumbnails, pending images for the new-task dialog.
9. `new-task.js`: new-task modal (`openNewModal`, `createTask`).
   `dictation.js`: pure dictation helpers (support check, title split, insert at the caret,
   transcript, language, messages); `mic.js`: the mic buttons and Settings › Dictation.
10. `project-modal.js`: project create/edit, source wizard (plan candidates, tabs), connect, folder
    picker; `project-form.js`: its pure helpers (form checks, the create-time settings patch, the
    id slug, source and import texts).
11. `settings.js`: settings modal, agent limits, autopilot status and Run now, snapshot, profile,
    theme toggle. `update.js`: Settings › Update (arm, start, watch) and its pure helpers.
    `phone.js`: Settings › Phone access (switch, QR code, Disconnect phones) and its pure helpers.
12. `agents.js`: agents panel + `loadAgents`/elapsed clock, merged with `stats.js` (statistics modal
    and SVG chart) and the header status bar (Claude auth indicator, automation pause banner,
    theme/profile apply) where it fits; `live.js`: WebSocket, debounce schedulers
    (`scheduleBoardReload`, `scheduleAgentsReload`, `scheduleStatsReload`), `onLiveMessage`, live
    dot, fallback polling, visibility/online hooks.
- Shared mutable `state` and the event bus (e.g. `emit("board:reload")`) live in `core.js`;
  handlers are registered in `main.js` instead of cross-importing, to avoid circular imports
  (board ↔ task-modal ↔ live).
- CSS lives in area files under `/static/css/`, linked from `index.html` in a fixed order.
  Kanbot: `dialogs.css`, linked last, gives every popup a dark surface in the theme style's
  colours in the dark theme (the light theme keeps white sheets) and lays out Settings.
- Serve index.html, CSS, JS modules and Sortable with the correct MIME types (`text/javascript`
  for modules); `?v=` query strings are cache-busters; Google Fonts load from the CDN at runtime.

## B.6 Compatibility checklist (must-keep)
- DB file opened in place; migrations v2..v14 semantics; `meta.schema_version`, `meta.next_id`.
- All REST paths above, status codes and `{"detail": ...}` error bodies, the 409 StatusConflict
  contract, `X-Kanban-Actor`/`X-Kanban-Via` handling and the 403 human-only guard; requests
  without `Origin` from a loopback `Host` behave as before the Host and Origin guard (B.2.1).
- 16 MCP tool names with `{ok,data|error}` envelopes, strict argument checking and the human-only
  rule, over stdio and `/mcp`.
- WebSocket `/ws` hello + message types; the DB-tail loop so MCP-process writes reach the
  browser.
- `.mcp.json` / CLAUDE.md block generator (command/args point at the `kanbot` binary; entries that
  mention `kanban_mcp` are still recognized for alias detection).
- Attachment storage layout and magic-byte sniffing; plan parser rules; `doctor` and `vacuum`.
- OS-specific bits ported or answered with 501: osascript/zenity pickers, `claude` binary
  discovery, `ps -o lstart=` process identity.

## B.7 Phone access (Kanbot)

Look at and steer the board from a phone on the home network, with nothing to install: turn
on Settings › Phone access on the Mac, scan the QR code with the phone camera, and the phone
browser opens the board, already paired. Home network only: no internet exposure, no TLS, no
user accounts, one shared token. Off by default.

- **Two listeners, auth by listener.** The loopback listener (`KANBAN_HOST`/`--host`, default
  `127.0.0.1:7777`) is unchanged and never asks for a token: the Mac browser, `kanbot mcp`
  (stdio, a separate process), workers, the review runner, scripts and curl work as before.
  While phone access is on, a second listener serves the same routes on this machine's LAN
  IPv4 address at the same port (for example `192.168.1.20:7777`), and every request on it
  must carry the token. The listener decides, not the peer address, so nothing can make a LAN
  request look local.
- **Hosts and ports.** Only a loopback board host counts (`127.0.0.1`, `localhost`, `::1`).
  Any other host (`0.0.0.0`, a LAN IP) or port 0 makes phone access refuse to turn on (409,
  with the reason in Settings and in `error`).
- **LAN address.** The source address the OS picks for the default route (a connected UDP
  socket, no packet sent), else for the private ranges; IPv4, not loopback, link-local,
  broadcast or multicast. It is read when phone access is turned on and when `kanbot serve`
  starts; a network change needs a toggle or a restart. None found: `error` = `no
  home-network (IPv4) address found: is this computer on Wi-Fi?`.
- **Token.** 32 bytes from the OS random generator, hex, stored as `settings.phone_access_token`
  with `settings.phone_access_enabled` = 1. A new token each time phone access is turned on;
  turning it off deletes it, so every phone has to scan again. Disconnect phones
  (`POST /api/phone-access/rotate`) replaces it without turning phone access off. A restart
  keeps the stored token. Accepted as the cookie `kb_phone` (set by `/pair`) or as
  `Authorization: Bearer <token>`, compared in constant time.
- **Pairing.** `GET /pair?token=<t>` on the LAN listener: a valid token sets
  `kb_phone=<t>; HttpOnly; SameSite=Lax; Path=/; Max-Age=31536000` and answers 303 to `/`
  (with `Cache-Control: no-store`, `Referrer-Policy: no-referrer`), so the token does not stay
  in the address bar. A bad or missing token answers the 401 page "This pairing code is no
  longer valid. Scan the QR code in Kanbot › Settings again."
  The cookie is `Lax`, not `Strict`: the camera app opens the scanned URL as a cross-site
  navigation, and a `Strict` cookie would be left off the redirect to `/`, so the first
  page would be the 401 page. Lax keeps it off cross-site subresources, frames and POSTs;
  the LAN GET routes only read, and the Host and Origin guard still covers writes.
- **Every other LAN request** without a valid token answers 401 (`WWW-Authenticate: Bearer
  realm="kanbot"`, `Cache-Control: no-store`): a request that accepts `text/html` gets that
  page, anything else `{"detail": "<the same text>"}`. `/ws` is checked before the upgrade.
  The Host and Origin guard (B.2.1) still runs, with the LAN address allowed as `Host`.
- **What a paired phone may do: everything the Mac browser can**, including Update Kanbot,
  the Claude login, project connect, source and plan import, `/mcp` and `/api/_kick`. It is the
  same person: requests without `X-Kanban-Actor` resolve to `KANBAN_ACTOR` (`user`), history
  rows say so, and human-only guards treat it as a person. The only routes the LAN listener
  refuses are `/api/phone-access*` (404), so the token and the QR code are never served over
  the network and a phone cannot turn phone access off or rotate the token.
- **Consequence:** a paired phone, or anyone holding its `kb_phone` cookie or the QR code, has
  the same power as the Mac browser, including updating and restarting Kanbot. The remedy is
  Disconnect phones or turning phone access off.
- **Turning it off** closes the LAN listener at once, ends its WebSocket clients and deletes
  the token; a connection the listener had already accepted is refused from then on, since no
  token is valid. Disconnect phones ends the LAN WebSocket clients too. (Kanbot, T-585) The
  gate takes the revoke signal before it checks the token, so a revoke that lands between the
  gate and the socket's handler still ends that socket at once. A LAN socket the gate did not
  hand that signal to still ends on the next revoke.
- **Start.** When `kanbot serve` starts with phone access on, the LAN listener starts with the
  stored token (a new one if none is stored). A failure (no address, bind error, non-loopback
  host) is logged and shown in Settings, never retried; the loopback board starts anyway.
- **Agents.** `PATCH /api/phone-access` and `POST /api/phone-access/rotate` answer 403 `only a
  person can change phone access` when the actor is not `KANBAN_ACTOR` (an `X-Kanban-Actor`
  header, or the HTTP MCP bridge), like Update Kanbot.
- **macOS firewall.** When the application firewall is on, macOS asks once whether `kanbot`
  may accept incoming network connections; the Settings note says to allow it.
- **Limits.** Plain `http://` on a LAN address is not a secure context, so dictation (B.5.1)
  does not work on the phone. The phone UI is the existing narrow layout (≤ 768 px).
