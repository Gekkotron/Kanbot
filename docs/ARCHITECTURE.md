# Kanbot architecture

Kanbot is a kanban board for people who work with coding agents. Cards move through nine
columns, agents read and write them through MCP or REST, and an autopilot starts one worker
per approved card in its own git worktree, tracks its pull request and CI, and cleans up
afterwards. A review runner can check, fix and merge a pull request.

Kanbot is one Rust program. It opens existing agent-kanban databases (schema v13) in place
and serves the same REST paths and MCP tool names, so agents and clients that already talk
to an agent-kanban board keep working.

This document describes how the code is organized and why. For the exact behavior of the
compatibility surface (commands, constants, JSON shapes, message texts), see
[BEHAVIOR.md](BEHAVIOR.md).

## Goals

1. **One binary, `kanbot`**, with no runtime dependency to install. Subcommands:
   - `kanbot serve`: board, REST, WebSocket, `/mcp`, autopilot
   - `kanbot mcp`: stdio MCP server for Claude Code
   - `kanbot review <card> <mode>`: the review runner, started by the server
   - `kanbot connect`
   - `kanbot doctor`, `kanbot vacuum`
   - `kanbot service install|uninstall|status`

   The browser files are embedded in the binary.
2. **Compatible with existing data and clients.** The existing `tasks.db` opens in place.
   Every REST path, status code and `{"detail": ...}` error body that agents use is kept,
   as are the 16 `kanban_*` MCP tool names and arguments, the `X-Kanban-Actor` header and
   the `/ws` messages. Workers and reviewers that are already running keep working across
   a migration.
3. **The board starts workers itself.** A deterministic dispatcher does it; no LLM main
   agent is involved (see [Dispatcher](#dispatcher)).
4. **Small and tested.** No source file over about 400 lines, unit tests for every module
   with logic, and API and MCP tests on a throwaway database.
5. **Easy install.** Prebuilt binaries for macOS (arm64, x86_64) and Linux (x86_64, arm64)
   on GitHub Releases, a one-line install script, and `cargo install kanbot`.
   `kanbot service install` sets up launchd (macOS) or a systemd user unit (Linux).
6. **Small footprint**, measured by `scripts/memcheck.sh` in CI (Linux and macOS):
   - board idle RSS under 20 MB and idle CPU near 0: under 1% of one core on average over
     the idle window (`BOARD_MAX_KB`, `BOARD_MAX_CPU_PCT`, `IDLE_SECS`)
   - `kanbot mcp` RSS under 8 MB (`MCP_MAX_KB`)
   - review runner under 10 MB at its peak, from its start until it waits on `claude`,
     not counting the `claude` process it starts (`REVIEW_MAX_KB`; a stub `claude` and
     `gh` stand in; VmHWM on Linux, the largest of RSS samples every 0.1 s on macOS)

### Constraints

- **The database is shared.** The board and every `kanbot mcp` process open the same SQLite
  file. WAL, `foreign_keys=ON`, busy timeout 15 s, and every write in `BEGIN IMMEDIATE`.
- **Timestamps** keep the exact format `2026-12-08T10:11:12+00:00` (1 s resolution,
  `+00:00`), because SQL compares them as strings. The one exception is the `started` and
  `ended` fields of imported JSON worker files, which used `Z`; they are normalized on
  import.
- **Schema:** the code runs the idempotent v2..v13 chain, so a v13 database is a no-op.
  New tables come in v14 and are additive only, so an older server can still be started on
  the same file as a rollback.
- **License:** MIT. See `LICENSE`.
- **External tools** (`se`, `orca`, `gh`, `git`, `claude`, `codex`, `gemini`) are called as
  subprocesses, never linked, and always go through one `Cmd` trait so that tests can fake
  them. Nothing else spawns processes. The autopilot reaches the app that runs its workers
  only through the `Launcher` trait (`src/ext/launcher.rs`), with two backends:
  super.engineering (`src/ext/se*.rs`, the default) and Orca (`src/ext/orca*.rs`). Each
  project's `launcher` setting picks one: `Ctx::launcher_of(project)` (docs/superpowers/specs/
  2026-12-11-orca-launcher-design.md).
- No Docker anywhere, and CI runs no emulators.

## What is not included

Kanbot's scope is the board, the agent interfaces, the autopilot and the review runner. These
are out of scope and will not be added:

- A user-defined rules engine (idle timers, WIP limits, custom commands on triggers).
  The review job queue is built-in code and does not depend on one.
- Outbound webhooks.
- An inbox folder watcher. Cards come from the UI, REST, MCP and plan import.
- A tool per REST route at `/mcp`. `/mcp` serves the same 16 `kanban_*` tools as stdio.
  There is no `/sse` endpoint.
- An LLM "main agent" that wakes on a timer. The dispatcher does that work.
- Git issue import (`/source/git`).
- One-off repair commands for the maintenance tool. `doctor` and `vacuum` are provided.
- Windows support. The autopilot depends on super.engineering, which targets macOS and Linux.
- A rewrite of the browser code in Rust/WASM. It stays plain JavaScript (ES modules, no build
  step, no Node for users).
- Postgres, multi-user accounts, authentication, or any new product feature beyond the
  dispatcher and the cleanups described here. One exception: dictation in the card forms.
  It runs only in the browser (Web Speech API, `static/js/dictation.js` and `mic.js`),
  with no server route and no new dependency. A local speech model run through `src/ext/`
  is not included. A second one: **Update Kanbot** in Settings (`src/selfupdate/`,
  `/api/system/update`, `static/js/update.js`). It runs the same steps as
  `scripts/update.sh` from a checkout (or `install.sh` from GitHub Releases), detached
  through `Cmd`, and adds no dependency. The only background check is for a checkout
  install: `git fetch origin main` at most every 10 min, to say how many merged changes
  the running build lacks and, when the `auto_update` setting is on, to run the same
  update once nothing runs and automation is not paused (`selfupdate/behind.rs`,
  `selfupdate/auto.rs`); a failed update waits for the checkout to change or a click
  (`selfupdate/hold.rs`, shown in Settings), unless the network failed: that one is
  tried again. The tick notes the checkout once per failure, at its first pass after
  it; the hold reads it again only once every cheaper check passes.
  A release install checks nothing.
  A third: **Phone access** in Settings (`src/phone/`, `/api/phone-access*`, `/pair`,
  `static/js/phone.js`; see [Listeners](#listeners)). Its one shared token is the only
  authentication Kanbot has, and only on the LAN listener; there are still no user accounts.

## Layout

One crate with a library and a binary (`src/main.rs` only parses the CLI). The modules mirror
the areas, one file per concern (one line per file):

```
src/
  main.rs                 the binary: runs the parsed command (serve, mcp, review, ...)
  cli.rs                  clap: serve | mcp | review | connect | doctor | vacuum | service
  lib.rs                  the library root: declares the modules below
  config.rs               env + defaults + data dir
  serve.rs                `kanbot serve`: open the database, start the tail, serve the board
  hooks.rs                the seam where review, autopilot and GitHub polling react to writes
  load.rs                 the load hold: no new worker or review while the machine is overloaded
  usage.rs                the usage gate of one CLI: readings, hold, cap
  usage_gates.rs          one usage gate per CLI: which are in use, who waits on which
  phone/                  phone access: the LAN listener and its token (BEHAVIOR.md B.7)
    mod.rs                module root
    control.rs            `PhoneAccess`: the switch, the token, the LAN listener's lifecycle
    token.rs              token: OS random, hex, constant-time compare, cookie and bearer
    addr.rs               loopback check, the LAN IPv4 address (default-route source)
    qr.rs                 the pairing URL as an SVG QR code
  logging/                kanbot.log and review.log (BEHAVIOR.md A.5)
    mod.rs                install the logger for `serve` or `review <card>`
    line.rs               line format: time, level or card, per-line prefix, token masking
    subscriber.rs         the `tracing` subscriber: one line per event
    rotate.rs             copy to `.1` and empty a log over 5 MiB
  stats.rs                pure computation; store/stats_rows.rs reads the facts
  stats_parts.rs          stats rows parsed once, whole and per project
  maintenance.rs          doctor
  maintenance_vacuum.rs   vacuum, and its --prune-archived-days retention
  maintenance_stale.rs    doctor: stale autopilot and review state
  domain/                 pure, no I/O
    mod.rs                one `parse_*` per value, shared by REST and MCP
    status.rs             the nine columns, owners, normalize, aliases
    priority.rs           card priority and size, project priority, dispatcher ranks
    ids.rs                card ids `T-001` ... `T-1000`
    actor.rs              people versus software (`is_machine_actor`)
    agent.rs              worker agent status constants
    links.rs              card links `[{"type", "value"}]`
    ci.rs                 `ci_state` from both inputs, jobs that never got a runner
    glob.rs               sensitive-file globs of the auto-merge gate
    policy.rs             guard rails for AI agents, whatever the transport
    question.rs           QUESTION FOR HUMAN and the relayed answer
    comment_route.rs      where a person's comment goes, and the texts that say so
    stopped.rs            API error stops, transient kinds
    transient.rs          one classifier of failure text: network, API outage, usage limit, permanent
    retry.rs              retry count and delays
    runner.rs             Actions jobs that compete for the same runner OS
    settings.rs           board-wide settings: ints stored as text
    provider.rs           review providers (claude, codex, gemini, groq, nvidia), fallback
    review_settings.rs    reviewer, fixer, fallback, follow-up column and API keys: text rows of `settings`
    worker_settings.rs    the worker agent setting: CLI and model
    time.rs               `now_iso()` and the timestamp format
    worker.rs             worker rows: one per worker start
    zone.rs               IANA time zones read from the system tz database
    usage.rs              usage gate rules: hold, the agent cap's text, the usage answer parsed
    review_usage.rs       the tokens of one review-runner claude call: checks, log line
    followup.rs           the follow-up card of findings open at merge: request, title, text
    gh_account.rs         a project's GitHub account: login check, project-or-board account
    usage_forecast.rs     usage forecast: burn rate, forecast at the reset, the agent cap controller
    usage_parse.rs        Codex and Gemini usage answers parsed
    pyrepr.rs             Python `repr()` of strings and JSON values
  store/                  rusqlite, one file shared by the board and every `kanbot mcp`
    mod.rs                pool, `BEGIN IMMEDIATE` tx helper
    schema.sql            base schema, idempotent, run on every open
    migrate.rs            schema creation and the v2..v14 chain
    meta.rs               `meta`: schema version and the card id counter
    tasks.rs              cards: public JSON and reads
    task_ops.rs           card writes, on the caller's connection
    claim.rs              claiming a card: Approved to Analyst
    comment_edit.rs       editing a comment in its first minute
    history.rs            `task_history`: one row per change
    projects.rs           projects
    sources.rs            a project's plan source, read-only
    attachments.rs        card images
    blockers.rs           `task_blockers`, informational only
    settings.rs           `settings`, with range checks
    snapshot.rs           board snapshots
    phone.rs              phone access rows in `settings`: switch and token
    agent_status.rs       `task_agent_status`: live worker state, ephemeral
    workers.rs            `workers`: reads, a card's current worker
    worker_ops.rs         autopilot writes to `workers` (launch, release, gone)
    worker_sync.rs        `worker_sync`: the sync pass's memo per card
    slots.rs              running workers as the board shows them
    jobs.rs               review job queue (`command_jobs`), reads
    command_ops.rs        review job queue and dedupe tables, writes
    import.rs             one-time import of the JSON worker files
    stats_rows.rs         raw facts for the statistics page
    review_usage.rs       `review_usage`: tokens per review call, card sums, top cards
    followup.rs           files the follow-up card of a merged PR, once per PR
  api/                    axum routers
    mod.rs                `AppState`, router assembly
    errors.rs             one error type -> status + `{"detail": ...}`
    actor.rs              `X-Kanban-Actor` and the HTTP-MCP guard
    guard.rs              Host and Origin check (DNS rebinding, cross-site POST)
    ws_route.rs           `GET /ws`: the upgrade, its Origin check, LAN clients' end
    lan.rs                the LAN listener's router: token gate, `/pair`, 401 page
    phone_access.rs       `/api/phone-access*`: status, QR code, switch, rotate (loopback only)
    board.rs              board, snapshots, tail kick
    tasks.rs              card routes: read, create, patch, move, comment, ...
    task_extras.rs        links, blockers, agent status
    projects.rs           list, create, patch, archive
    connect.rs            `POST /api/projects/{id}/connect`
    sources.rs            plan sources and the candidate scan
    attachments.rs        card image attachments
    settings.rs           settings and the automation pause flag
    autopilot.rs          sync and dispatcher status, manual run
    agents.rs             `GET /api/agents`: worker slots and board jobs
    review.rs             `POST /api/tasks/{id}/review`
    review_usage.rs       `POST /api/tasks/{id}/review-usage`: the runner's tokens per call
    review_followup.rs    `POST /api/tasks/{id}/review-followup`: findings open at merge
    settings_review.rs    `GET/PATCH /api/settings/review`: providers, write-only keys
    stats.rs              `GET /api/stats`
    usage.rs              `GET /api/usage`: the usage gate
    system.rs             `/api/system/*`: claude login helpers, native pickers
    system_update.rs      `/api/system/update`: start the self-update, report it and the
                          behind count; the update tick (`auto_tick`)
    worker_log.rs         `GET /api/tasks/{id}/worker/log`
    pages.rs              `index.html` (partials inlined) for every page path, static files
    openapi.rs            `GET /openapi.json` (utoipa)
  live/                   live updates
    mod.rs                module root: `Hub`, `Tail`
    ws.rs                 `/ws` hub, origin check
    tail.rs               history tail -> `task` messages
  mcp/                    the 16 `kanban_*` tools
    mod.rs                `Core`: shared by stdio and `/mcp`
    tools.json            tool definitions
    args.rs               strict args + hints
    tools.rs              read tools and the dispatcher
    tools_write.rs        write tools
    handler.rs            the rmcp server handler
    stdio.rs              `kanbot mcp`
    http.rs               `/mcp`, streamable HTTP
    kick.rs               `POST /api/_kick` after a write, plain socket
    connect.rs            `.mcp.json` + CLAUDE.md block for one directory
    connect_all.rs        `kanbot connect` command line
    claude_md.rs          the CLAUDE.md (and AGENTS.md) block text
  autopilot/              the 60 s sync, cleanup and the dispatcher
    mod.rs                shared context (`Ctx`, `SeCache`), path helpers
    runner.rs             loops, hooks
    pass_log.rs           a pass's log line, only when its outcome changed
    config.rs             settings from the environment
    sync.rs               the sync pass
    sync_route.rs         the sync's launchers: which ones it probes, per-launcher outages
    plan.rs               pure core of the sync: worker state, plan per card
    pr.rs                 the one pr_url resolver
    pr_lookup.rs          the sync's PR + CI lookup, hourly on a repo the account cannot see
                          (the denial record the merged-PR sweep shares)
    intake.rs             routes each new human comment once: queued, or noted
    relay.rs              answers, comments or a resume to a waiting worker
    release.rs            auto-release of finished workers
    reopen.rs             a released worker back when its card returns to work
    reconcile.rs          cancelled cards, dead workers
    resume.rs             gone workers get a new agent
    cleanup.rs            pure `decide` for a released worktree
    cleanup_run.rs        runs the cleanup (git counts when the launcher lists none)
    cleanup_retry.rs      quiet back-off for transient se failures
    dispatch.rs           the dispatcher
    launchers.rs          launchers in use, one inventory each
    discover.rs           projects, problems
    caps.rs               caps, pick order, hold rule
    refill.rs             auto-refill: agent-ready Backlog cards up to Approved
    forced.rs             forced start requests
    wake.rs               comment wakes: a released worker back, or a new one, for a comment
    wake_deliver.rs       the comment to the woken worker (send, or a new session)
    start.rs              claim, brief, create
    launch.rs             the two-step worker start
    model.rs              the worker's model from the card's size
    brief.rs              `templates/worker-brief.md`, filled
    backoff.rs            back-off after a failed start
    awake.rs              sleep assertion while workers run
  review/                 Review & merge
    mod.rs                `Mode`, pending brief path
    queue.rs              jobs: one per card, FIFO, cap, load hold
    queue_gates.rs        a review waits on its reviewer's and fixer's usage gates
    queue_spawn.rs        a job's process: spawn, follow by pid and start time
    start.rs              first phase: which card, which PR
    serve.rs              queue loop, checkout, merged-PR and CI sweeps
    checkout_sweep.rs     remove the review checkouts of runners that died
    hooks.rs              the review's half of the board's hooks
    auto.rs               auto-review triggers, refusal reasons, rule_firings dedupe
    account.rs            the GitHub account of a card's project, for the review's sweeps
    waiting.rs            a Testing card whose PR is not green: conflict or no CI is reviewed,
                          long pending says so
    red_ci.rs             a Testing card whose PR CI stays red says so, once per head; a
                          moved base is merged into it, once per base commit
    described.rs          a Testing/UAT card whose PR is only in its description gets a pr link
    requeue.rs            restart: re-attach, a review lost at a restart queued again
    retry.rs              transient blocks retried
    again.rs              auto runs that ended exit 75 or crashed in Testing tried again
    recheck.rs            Recheck button: blocked cards with a merged PR to Done
    merged.rs             Testing/UAT cards whose PR a person merged on GitHub to Done
    manual.rs             Review button modes besides Review & merge
    ondemand.rs           Review only, Fix now, Force
    cli.rs                `kanbot review <card> <button|auto>`
    core.rs               pure: prompts, verdict, comment texts
    reviewer.rs           review step with any reviewer: limits, fallback, stop texts
    flow.rs               green CI, review, fix rounds, merge or block
    rereview.rs           which review a round runs: full, or only the fix since the last round
    clock.rs              time for the runner, faked in tests
    ci.rs                 waiting for CI, re-running jobs that never got a runner
    fix.rs                fix rounds
    usage_log.rs          each claude call's tokens: a log line and a board row
    merge.rs              merge step and auto-merge gate
    followup.rs           findings open at merge: kept per round, filed as one card
    deps.rs               dependency install in the PR checkout
    board.rs              REST client, as `agent:review`
    config.rs             settings from the environment
  plan/                   plan files
    mod.rs                module root
    parse.rs              the loose Markdown parser
    import.rs             one-shot import into a project
    scan.rs               plan-file candidates
    setup.rs              PLAN.md, CLAUDE.md
  worklog/                a worker's log from its Claude Code session files
    mod.rs                folder, merge, limit, read caps
    parse.rs              one transcript line, pure
    tail.rs               a file's lines from its end, newest first
  ext/                    every external program; nothing else spawns processes
    mod.rs                module root
    cmd.rs                `Cmd` trait + real impl
    no_secrets.rs         a `Cmd` whose children never inherit `GH_TOKEN` or a chat API key
    fake.rs               scripted `Cmd` for tests
    launcher.rs           `Launcher`: the app that runs the workers, and its types
    se.rs                 `se`: typed calls
    se_launcher.rs        super.engineering as a `Launcher`
    orca.rs               `orca`: typed calls and their failure texts
    orca_parse.rs         readers of the `orca … --json` results
    orca_errors.rs        what an `orca` failure means (the shared classifiers ask it)
    orca_launcher.rs      Orca as a `Launcher`
    se_agent.rs           which of a worktree's agents is the worker
    se_launch.rs          se: start an agent in a worktree, the model catalog, provider refusals
    se_workspace.rs       readers of `se workspace list --json`
    gh.rs                 `gh` for the autopilot
    gh_actions.rs         the repo's running Actions jobs, for the review runner
    gh_pr.rs              `gh` for the review runner
    gh_net.rs             network-class `gh` failures, retried by the review runner
    git.rs                `git` for the autopilot
    load.rs               the 1-minute load average and the CPU count (no process; faked in tests)
    usage.rs              Claude usage: the login token (keychain or file), then `curl` the usage endpoint
    usage_codex.rs        Codex plan usage: the ChatGPT login, then `curl` the usage endpoint
    usage_gemini.rs       Gemini CLI quota: the Google login, then `curl` Code Assist
    checkout.rs           `git` for the review runner: detached PR checkout
    checkout_remove.rs    remove and prune a review checkout
    claude.rs             `claude` for the review runner
    claude_usage.rs       the token usage in claude's JSON answer
    claude_auth.rs        binary lookup, auth
    agent.rs              `Agent` trait, `AgentOut`/`AgentError`, shared prompts
    codex.rs              `codex exec` for the review runner
    gemini.rs             `gemini --prompt=` for the review runner
    chat_api.rs           Groq and NVIDIA chat completions through `curl`, review only
    chat_api_http.rs      status, `retry-after` and error classes of a `curl` call
    picker.rs             osascript, zenity
    awake.rs              caffeinate, systemd-inhibit
  selfupdate/             Settings › Update: source (checkout or release), command, log tail
    behind.rs             how far the build is behind origin/main; the fetch throttle
    auto.rs               when the board updates by itself (idle, behind, 30 min apart)
  service/                `kanbot service install|uninstall|status`
    mod.rs                install, uninstall, status
    render.rs             launchd plist / systemd unit text
static/                   index.html, partials/*.html (dialogs), css/*.css, js/*.js,
                          vendor/Sortable.min.js, img/ (logo, icons)
templates/                worker-brief.md, claude-md-block.md, plan.md
```

Tests sit next to the code they test (`*_tests.rs`, `tests_*.rs`, `tests.rs`, `testutil.rs`,
fixtures) and are not listed. Two test-only trees: `src/contract_tests/` (contract fixtures)
and `src/autopilot/lifecycle/` (one card through the whole loop).

Main dependencies (versions and minor choices are up to the implementation):
- tokio, axum (with `ws`)
- rusqlite (bundled SQLite) with r2d2/r2d2_sqlite
- serde/serde_json, clap, tracing
- rmcp (stdio and streamable HTTP; needs Rust 1.88, the crate's minimum)
- rust-embed, utoipa, chrono, tz-rs, regex, sha1/sha2, directories; `qrcode` (svg feature only,
  no dependencies) and `getrandom` (already in the tree through rmcp) for phone access. The stdio MCP's kick
  is a hand-written HTTP/1.1 POST over a plain socket (no HTTP client crate, no TLS), which
  keeps `kanbot mcp` small; it only supports `http://` URLs.
- Footprint rules (goal 6, `scripts/memcheck.sh` in CI on Linux and macOS):
  - No dependency that links CoreFoundation on macOS (about 4 MB per process): chrono
    uses the `now` feature, not `clock`.
  - No large static tables with pointers: on Linux each pointer is a relocation, and
    the pages holding them are dirtied at start-up in every process. Time zones are read
    from the system tz database (`$TZDIR`, else `/usr/share/zoneinfo`) when asked for,
    not compiled in (`src/domain/zone.rs`).
  - `build.rs` packs relative relocations (DT_RELR) for native glibc builds on glibc
    2.36 or later.
  - The release profile is built with `opt-level = "s"`. The code pages a process
    touches are most of the resident memory of `kanbot mcp`, and a smaller binary has
    fewer of them. Of the three settings measured (`3`, `"s"`, `"z"`), `"s"` uses the
    least resident memory, for the board as well.
  - `kanbot mcp` on Linux gives its executable file mappings back (`madvise(MADV_DONTNEED)`,
    `src/mcp/trim.rs`) once the server has been quiet for 250 ms: once after start-up,
    then once after each burst of requests. Between bursts the task waits for the next
    request without a timer, and it is not started on other systems. The kernel maps code in
    64 KB windows around every fault, so start-up leaves about 4 MB of never-run-again code
    counted as resident; the pages stay in the page cache and fault back in when needed.
    Measured on ubuntu CI: 7.9 MB before, 3.4 MB after.

### Conventions

- **Validation:** one `parse_*` function per domain value (status, priority, size, link type,
  project priority), used by REST and MCP alike. No duplicated error texts.
- **Errors:** one error enum mapped to an HTTP status plus `{"detail": msg}` in one place.
- **Time:** one `now_iso()`.
- **Machine actors:** one `is_machine_actor`, also used by stats; `resets_review_budget` next
  to it says whose move out of Blocked resets the review's run budget.
- **External commands** go through `ext/` and nothing else spawns processes.
- **OpenAPI** is generated from the code (`utoipa`) and served at `/openapi.json`.

## Data and configuration

- **Data dir:** `KANBAN_DATA_DIR`, else the OS data dir (`~/Library/Application
  Support/kanbot` on macOS, `$XDG_DATA_HOME/kanbot` on Linux). It holds `tasks.db` (unless
  `KANBAN_DB` is set), `attachments/` (unless `KANBAN_ATTACHMENTS_DIR` is set), `logs/` and
  `runs/`.
- Every environment variable documented in [BEHAVIOR.md](BEHAVIOR.md) for a supported
  feature keeps its name and meaning. Variables for features that are not included are
  ignored.
- An existing install points `KANBAN_DB` and `KANBAN_DATA_DIR` at its current paths, so
  nothing moves. `kanbot service install --env KEY=VALUE ...` records them in the service
  file.
- **Identity** is never hardcoded. `KANBAN_GH_USER`, `KANBAN_GIT_NAME` and `KANBAN_GIT_EMAIL`
  have no default. Without them:
  - The autopilot reports "set KANBAN_GH_USER ..." as a project problem.
  - Review & merge refuses with that reason.
  - The worker brief omits the commit-identity line.

  A project may name its own GitHub account (`projects.gh_user`, T-699): it replaces
  `KANBAN_GH_USER` for that project's cards everywhere the board talks to GitHub
  (`domain::gh_account::effective`). A pass keeps one `Gh` and switches account per card with
  `Gh::as_user`, which shares the token cache, so each account's token is read once. The
  review runner gets the account as `KANBAN_GH_USER` in its environment (`queue_spawn`).

  The `Co-Authored-By` line in the brief and the fix prompt comes from `KANBAN_COAUTHOR`
  (default `Claude <noreply@anthropic.com>`).

## Schema v14

Additive only.

- `workers`:
  - key: `id` INTEGER PK; `task_id` FK cascade, indexed
  - `project_id`, `label`, `worktree` (abs path), `branch`, `target` (se stable id), `pr`
  - `state`: running|done|blocked|cancelled
  - times: `started`, `ended`
  - `released_by`, `worktree_cleanup`, `cleanup_checked`
  - `gone_since`: first sync pass that found no worker, NULL otherwise

  One row **per start**: a card started again gets a new row, and its current worker is its
  newest row. Stats count every row, so restarted cards are counted correctly.
- `worker_sync`: `task_id` PK, `pushed`, `pushed_at`, `q_key`, `q_at`, `relayed` (JSON
  array), `delivered`, `last_state`, `pr_url`, `pr_number`, `ci`, `resumed`, `pr_denied`,
  `waiting` (JSON array: human comments not yet handed to a worker), `waiting_note`. This is
  the per-card sync memo. The `meta` key `comment_cursor` is where the comment intake stopped.
- `review_usage` (Kanbot, added to v14 later, `CREATE TABLE IF NOT EXISTS`): one row per
  claude call of the review runner: `id` INTEGER PK, `task_id` FK cascade (indexed), `ts`
  (indexed), `kind` (review|fix|merge), `round`, `model`, `input_tokens`, `output_tokens`,
  `cache_read_tokens`, `cache_creation_tokens`, `cost_usd` (NULL when not reported),
  `num_turns`. The version stays 14: an older server ignores the table, and its card delete
  still removes the rows.
- `settings` gains `automation_paused` (0/1).
- **One-time import** at the first `serve`: if `workers` is empty and
  `<data dir>/*-main-agent-state.json` files exist (the JSON worker files of an existing
  agent-kanban install), every entry with a `worktree` is inserted. The card id is the key
  and the project comes from the card. Then `sync-state.json` is imported into
  `worker_sync`. The JSON files are left untouched, which keeps rollback possible. The
  import is logged and idempotent.
- Stats read `workers`; everything else in stats is unchanged.

## Dispatcher

The dispatcher starts workers for Approved cards.

**When it runs:**
- when a card's status changes to `approved` (seen by the history tail), unless a machine
  actor moved it: the autopilot's own move back after a failed start must not wake it, or
  it would retry in a tight loop
- after every sync pass (60 s)
- when settings or project caps change
- when a worker is released
- on `POST /api/autopilot/run`

It never runs while the autopilot is off or paused. Runs never overlap: if a run is due while
one is active, it runs once more after it.

**One run:**
1. **Projects.** Take projects that are not archived and not in `KANBAN_AUTOPILOT_EXCLUDE`.
   The run reads one inventory per launcher those projects use (`autopilot/launchers.rs`:
   `se workspace list --json`, or `orca repo list` and `orca worktree list`). Each project
   gets its repo path, its launcher's project id and workspace id (primary items) and target
   branch (`git symbolic-ref`, fallback `main`). It may also get a `problem`:
   - no path
   - repo not in its launcher (`repo not registered in Orca`)
   - its launcher did not answer this run (`Orca not reachable`); the other projects go on
   - missing gh user
   - `blank_worktree_creation` present and not `available` in the workspace list

   A project with a problem shows a warning (`⚠ autopilot: <problem>`) on its project row in
   the UI, from the `problem` field in `GET /api/projects`. It gets no card comment, and its
   cards are skipped.
2. **Reconcile.** Release every running worker whose card went back to `approved` or
   `backlog` as `cancelled`.
3. **Auto-refill, then queue** (`autopilot/refill.rs`). A project with `auto_refill` on
   (off by default) and no `problem` that holds fewer than `refill_min` (default 5, 1..50)
   Approved cards gets the gap filled from its Backlog: agent-ready cards only (acceptance
   criteria, a size, not assigned to `user`, no external blocker, no blocker card that is
   neither done nor cancelled, not archived), by card priority then oldest `moved_at`. Each
   moves `backlog → approved` (`expected_from: backlog`, actor `autopilot`, comment
   `autopilot: auto-refill (Approved below <n>)`); a refused move is skipped. This is
   deterministic code reading the card's fields, not an LLM grooming the Backlog. It changes
   who owns Backlog → Approved: with the switch on, the dispatcher promotes agent-ready cards,
   and a person keeps a card out by assigning it to `user` or giving it an external blocker.
   Machine moves into Approved wake no run, so after a refill the run reads the projects
   again and the queue sees the promoted cards. The status line starts with
   `refilled <n> (<project> <n>, ...)`.

   Then the **queue**. Take Approved cards in pick order: project priority, then card priority, then
   oldest `moved_at`. For each card, claim it if the caps and the hold rule allow
   (BEHAVIOR.md, A.1.6). While the machine's load is above `max_load` (the load hold,
   `src/load.rs`, shared with the review queue) no card is claimed and the status line says
   why; the same while the Claude usage is over a hold (the usage gate, `src/usage.rs`).
   The usage gate also keeps its readings in memory and forecasts the burn rate
   (`domain/usage_forecast.rs`): the agent cap it derives (workers + reviews that fit in the
   budget left before the reset, one step per read) lowers the total cap of the run, and the
   review queue waits while it is full. With the optional auto agents (`auto_agents`,
   `Settings::agent_ceiling` / `agent_start` / `project_default_cap`) the same cap may also
   rise, up to `auto_agents_max`, and the board's per-project default no longer limits it.
   Otherwise skip the rest of that project, or stop at the total cap.
   Cards a person forced with `POST /api/tasks/{id}/start` (the **Start now** button) go
   first and skip the caps, the hold rule and the back-off; the requests live in memory in
   `autopilot/forced.rs` (BEHAVIOR.md, A.1.8, forced start).
4. **Start one card:**
   - **Claim.** Insert a `workers` row in `running` (in the same transaction as the cap
     check). Then move the card `approved → analyst` (`expected_from: approved`, actor
     `autopilot`, comment `autopilot: claimed, starting a worktree`). If the move is
     refused, delete the row and skip the card.
   - **Brief.** Render `templates/worker-brief.md` from the card, the project and the target
     branch. Write it to `<data dir>/briefs/<card>.md`.
   - **Create.** `se worktree create --workspace <se_workspace> --project <se_project>
     --label "<card> <short title>" --worktree-name kb-<card>-<slug> --background --json`.
     `se` refuses the task-bearing form (`--from-file`, `--provider`) from a process that
     super.engineering did not launch, so the worktree is created blank first. Short title:
     first 40 chars of the title, cut at a word.
   - **Locate.** The worktree path from the answer, else from `se workspace list --json`
     (the project's item with `worktree == <name>`, read up to 3 times, 1 s apart), which
     also gives the branch.
   - **Launch.** `se layout run tabs --worktree <path> --provider claude [--model <model>]
     --label "<label>" --prompt "<brief text>" --output json` (its `--from-file` takes a
     JSON-lines layout, not a prompt). The model follows the card's size, to spend fewer
     tokens on small cards (`autopilot/model.rs`, `KANBAN_WORKER_MODELS`: S haiku, M sonnet,
     L and XL opus); a card not sized yet gets `KANBAN_WORKER_MODEL`, else the provider's
     default. The row keeps the model, and a resumed worker gets the same one. A worktree of that name left by an earlier attempt is reused. A transient
     `se` error launches again in the same worktree after 5, 10 and 20 s, unless the card left
     `analyst` or the autopilot stopped meanwhile. A launch that timed out is never run again
     (it may have started the agent): the agent `se agents list` shows there is kept, else the
     launch failed. A launch failure
     that remains blocks the card and stops the pass: the launch is the same for every card.
   - **On success:** store the worktree path, the target (`stable_target_id`) and the branch
     (from the list, else `git -C <worktree> rev-parse --abbrev-ref HEAD`, which the sync
     needs for `gh pr list --head`). Comment `autopilot: worker started in worktree
     <basename> (label "<label>")`.
   - **On failure before a worktree exists:** move the card `analyst → approved` with
     `autopilot: could not start a worker: <error>`, delete the row, record the error in
     `/api/autopilot/status.last_error` and skip the card for 10 minutes (in-memory
     back-off, `autopilot/backoff.rs`). The third failure in a row blocks the card instead.
   - **On failure after the worktree exists:** block the card with a comment naming the
     worktree and release the row `blocked`; a half-started worker needs a human.
   - **If `se` refuses** (`forbidden`, `permission`, `unavailable` in its error; not exit 3
     alone, which `se` also uses for a name conflict): stop the pass,
     set `last_error`, and put the claimed card back to `approved` without a comment. The
     claim happens before the create so that the cap check and the row stay atomic; the cost
     is two history rows per pass while `se` refuses.
5. **Gone workers** (`autopilot/resume.rs`). The sync sets `gone_since` when it finds no
   worker and clears it when it finds one. A running worker whose card is still in `analyst`
   or `in_progress` and whose agent is gone is handled as follows:
   - **Resume.** If its worktree is still on disk, a new agent is launched in it (`se layout
     run tabs`, with a resume prompt and the original brief), up to **5 times** per start,
     with growing waits so that a failing card does not flood the board: gone for 15, 15, 20,
     40, then 60 minutes. The schedule lives in `domain/retry.rs`. A question the lost
     agent asked and that never reached it goes in the resume prompt, with the human's
     answer when there is one (`domain/question.rs`, `pending_question`).
   - **Block.** After that, or without a worktree on disk, a worker gone for **15 minutes**
     blocks its card (`autopilot: the worker is gone (no agent in <worktree> for 15 min)`) and
     its row is released `blocked`.

   15 minutes covers a super.engineering restart, after which the sync re-finds workers.
   A gone worker keeps its question episode in the sync memo, so a conversation that comes
   back still asking gets the answer given meanwhile. A sleeping terminal conversation cannot
   be sent to from the CLI, so the resume is how the answer reaches a worker se never
   restored.

Worker questions go to the card (relay in BEHAVIOR.md, A.1.4). Nothing answers them except
the person who owns the board.

A person's comment always reaches a worker (BEHAVIOR.md, A.1.4 and A.1.8, comment wakes): the
sync's intake queues it on the card's memo; the relay hands it to a running worker at its next
idle; the dispatcher wakes a released worker in its worktree (moving the card back to In
progress) or starts a new one whose brief holds the comments, within the caps and holds.
Cards in Backlog, Done, Cancelled, archived or excluded get a note instead.

**Writes and status:**
- Dispatcher writes use the actor `autopilot`; sync writes use `agent:kanban-sync`.
  `autopilot` joins the machine actors.
- `GET /api/autopilot/status` returns
  `{enabled, paused, sync:{last_at,last_result,last_error,running}, dispatch:{...same}}`.
- The Settings dialog shows the two lines and a **Run now** button.

## Sync, cleanup, review

Each keeps the behavior in BEHAVIOR.md (A.1.3, A.1.7, A.2), with these properties:
- **State lives in the v14 tables**, and every read-modify-write is one SQLite transaction.
- **One shared helper each** for `pr_url` and `ci_state`.
  - `pr_url` order: worker row `pr`, card `pr` link, agent status `pr_url`, then
    `gh pr list --head <branch>`.
  - `ci_state` stays two functions over two inputs (`statusCheckRollup` and `gh pr checks`
    buckets) in one module, with tests for both.
- **The review job** is `kanbot review <card> <button|auto|review|fix>`, started by the server
  in its own session, with these queue semantics: one per card, FIFO, cap `max_reviewers`,
  `max_runs=3`, exit 75 not counted, re-attach by pid and start time after a restart. A job
  whose process died while the server was down is queued again once (a `fix` job is dropped).
  `review` and `fix` are on-demand runs a person asks for (BEHAVIOR.md, A.2.10): one review or
  one fix round, never a merge or a card move; Force replaces the card's job.
- **Review providers** (`domain/provider.rs`, `review/reviewer.rs`; BEHAVIOR.md, A.2.11): the
  runner calls a reviewer and a fixer through the `Agent` trait (`ext/agent.rs`). Claude, Codex and
  Gemini are CLIs run through `Cmd`; Groq and NVIDIA are chat APIs that only read a diff, so
  they review and never fix. HTTPS goes through `curl` (`ext/chat_api.rs`, key in a 0600 `-K`
  file removed after the call): no TLS crate and no HTTP client crate. `kanbot review` runs
  every child through `ext/no_secrets.rs`, so none inherits the GitHub token or an API key;
  `gh` and git's fetch and push are handed the token explicitly.
  Limits and a too large diff follow the `review_fallback` setting; Claude's own behavior is
  unchanged.
- **Transient review blocks** (`claude timed out`, a failed checkout, a GitHub network error
  that outlasted the runner's `gh` retries) are retried by the 60 s
  sweep, up to 5 times with the same growing delays (`review/retry.rs`; BEHAVIOR.md, A.2.8). It uses the
  `command_jobs` and `command_runs` tables under the key `builtin:review`, so a review queued
  before a migration survives it.
- **Auto runs that end in Testing** (`review/again.rs`; BEHAVIOR.md, A.2.8): an `auto` run
  that ends "try again later" (exit 75) or crashes without blocking leaves its card in
  Testing, which the retry above never looks at. The job's finish notes it in `rule_firings`
  (`builtin:review-again-due`), and the 60 s sweep queues the auto review again after 10, 20,
  then 40 minutes. That is at most 3 times per stay in Testing, then one comment asks for a
  click. A card that left Testing, a new PR head or Auto-merge turned off drops the retry.
- **Recheck of blocked cards** (`review/recheck.rs`; BEHAVIOR.md, A.2.9) runs only when a person
  clicks Recheck on the Blocked column: a card whose PR is merged goes to Done, a transient
  review block is retried at once instead of after its delay, and the rest stay blocked. The
  board shows each blocked card's reason (its latest move into Blocked).
- **Merged on GitHub** (`review/merged.rs`; BEHAVIOR.md, A.2.1): a review only finishes a card
  whose PR it merges or finds merged, so a PR a person merges after `needs your merge` would
  leave its card in Testing. The 60 s sweep reads the project PR of every Testing and UAT card
  with no review job and moves the merged ones to Done; the sync's worktree cleanup follows.
  A repository the GitHub account cannot see is read hourly, sharing the sync's memo
  `pr_denied` (`autopilot/pr_lookup.rs`).
- **Auto-merge dedupe** keeps `rule_firings` (`builtin:review-auto`, anchor `moved_at`).
- **CI watch** (`review/waiting.rs`, `review/red_ci.rs`; BEHAVIOR.md, A.2.1): the auto review
  waits for green CI and the CI fix round only runs inside a review, so a PR that is not green
  would sit in Testing silently. For each swept card no review started for, the 60 s sweep
  reads the PR head: a conflicting PR (GitHub runs no checks on it) is auto-reviewed at once,
  and the run merges the base; a head with no checks for 10 minutes (a repo without CI) is
  auto-reviewed too, and the runner then merges `none` in auto mode. A head red for 10
  minutes or pending for 30 gets one comment saying so. Each wait is a `rule_firings` row
  (`builtin:review-ci-none|pending|red`, anchor = head sha); a push or another state starts it
  over. While a head waits red, each new commit of the PR's base branch is merged into it once
  (`gh pr update-branch`, `builtin:review-ci-red-base`), because a fix on `main` would never
  reach the old checks.
- **PR in the description** (`review/described.rs`; BEHAVIOR.md, A.2.1): cards written by hand
  or imported as a record of a PR name it only in their description, and every sweep reads the
  agent status and the `pr` links, so they would stay in Testing for good. Before the merged-PR
  and CI sweeps, on every project, the 60 s sweep links the one PR of the project repo such a
  description names; those sweeps and the review then handle the card as usual. Only record
  cards get it (no agent status, no worker row, never in a column other than Testing or UAT):
  a card someone worked on may cite a PR as context, and linking that one would let the
  merged-PR sweep close the card.
- **Event-driven:** the history tail calls `maybe_auto_review` on moves to testing. A 60 s
  GitHub CI sweep stays as a fallback.

## Listeners

`kanbot serve` binds one listener on `KANBAN_HOST:KANBAN_PORT` (loopback by default), where
nothing asks for a token. With Settings › Phone access on, `PhoneAccess` (`src/phone/`) binds
a second one on the machine's LAN IPv4 address at the same port, serving `api::lan_router`:
the same routes minus `/api/phone-access*`, plus `/pair`, behind a token gate
(`api/lan.rs`). Authentication is decided by the listener a request arrived on, never by
its peer address. Phone access refuses to start unless the board's own host is loopback with
a fixed port, so the two listeners never overlap.

- **State.** The switch and token live in `settings` (`store/phone.rs`) and in memory in
  `PhoneAccess`, which the gate reads on every LAN request. Changes (on, off, rotate) are
  serialized by one lock and run on a blocking thread, like store calls.
- **Lifecycle.** On: bind (`SO_REUSEADDR`), then `axum::serve` in a task. Off: abort that task
  and wait for its socket to close, delete the token, and bump a `watch` epoch that ends every
  LAN WebSocket client; connections already accepted fail the gate, since no token is valid.
  Rotate bumps the epoch too. A bind failure is stored as the status `error` and logged, never
  retried. The LAN address is read on each start, not followed.
- **Why not one listener on `0.0.0.0` with a peer-address check:** the local agents, MCP
  bridge and scripts would then share a socket with the network, and one mistake in the
  check would expose them; two listeners keep loopback exactly as it was.

## Live updates

- `/ws` sends `hello`, then data-free messages; the browser refetches over REST.
- **History tail:** `serve` checks `PRAGMA data_version` every second, a cheap check that does
  nothing when no other process wrote. It reads new history rows only when that value
  changes.
- `kanbot mcp` also sends a best-effort `POST /api/_kick` to `KANBAN_URL` after each write, so
  agent changes show up at once. The tail is the fallback.

## MCP

- **The 16 tools** keep their names, arguments, defaults, `{ok,data|error}` envelope,
  strict-argument errors with hints, and the human-only rule (BEHAVIOR.md, B.3). Tool
  descriptions are carried over verbatim: `src/mcp/tools.json` holds the 16 definitions
  (name, description, input schema with `additionalProperties:false`, output schema) as the
  existing listing shows them, and the argument checks are derived from those schemas. Tools
  are dispatched by hand on rmcp's `ServerHandler`, not with its macros. A reply is the
  envelope as indented JSON text plus the same value as structured content; an unknown tool
  name is a protocol error, everything else an envelope.
- **`/mcp`** serves the same tools over streamable HTTP, stateless (one JSON answer per
  request, no sessions, no Host check). Actor: `X-Kanban-Actor`, else `agent:mcp-http`.
- **`kanbot connect <dir> --project <id>`** (and `POST /api/projects/{id}/connect`) writes the
  entry with `command: <abs path of kanbot>`, `args: ["mcp"]` and the same env keys. It
  recognizes and rewrites entries from agent-kanban whose args mention `kanban_mcp`, so
  moving a project over is one `connect`. The CLAUDE.md block is rendered from
  `templates/claude-md-block.md`; its board URL comes from `KANBAN_URL`.
- **`kanbot connect --all`** reconnects every project with a path, and `--user-config` also
  rewrites the `agent-kanban` entry in `~/.claude.json`. It shows a dry run first, then needs
  `--apply`.

## Browser

Plain JavaScript, embedded in the binary, no build step.
- **ES modules** under `static/js/` (about 20; the split is in BEHAVIOR.md, B.5.2). Shared
  `state` and a tiny event bus live in `core.js` to avoid import cycles.
- **CSS** is split into area files under `static/css/`, loaded by `index.html` with `<link>`
  tags in a fixed order so the cascade is stable.
- **Dialog markup** lives in `static/partials/*.html`. `index.html` names each one with a
  `<!-- include partials/NAME.html -->` line, and the server puts the file there before it
  sends the page, so the browser gets one document with every dialog in it, as before.
  `scripts/linecount.sh` keeps Rust, JS, HTML and CSS files under the size limit.
- **Autopilot UI:** a project-row warning for autopilot problems, **Run now**, and a
  **Start now** button on Approved cards.
- **Pure helpers** (route parsing, filters, age labels, error formatting) have unit tests with
  `node --test` in CI only. Users never need Node.

## Testing

- **Unit tests** in every module with logic. They must cover:
  - status normalization and aliases
  - column placement
  - id allocation
  - human-only rule and strict-argument hints
  - plan parser
  - sensitive-file glob (including `*` crossing `/`)
  - `ci_state` (both inputs)
  - `extract_question` and relay answer selection
  - caps, pick order and hold rule
  - cleanup `decide`
  - dispatcher steps with a fake `Cmd`
  - review flow with fake `gh`/`git`/`claude` (each Block path, fix rounds, usage limit, head
    moved, auto-merge gate)
  - one card through the whole autopilot loop (`src/autopilot/lifecycle/`): Approved, worker
    start, question and answer across a restart, PR, re-open, green CI, review merge, Done and
    worktree cleanup, with a fake se/gh/git/claude world; each step guards a past
    worker-lifecycle fix. The same card on a project set to Orca, against a fake Orca
    (`lifecycle/orca.rs`): start with the brief, sync, comment wake, cleanup after the merge
  - stats intervals and exactness
- **Store tests** on a temp database, including the migration from a v13 fixture to v14 and
  the JSON worker import.
- **API tests** with axum `oneshot` on a temp database, one per route: status code and body
  shape.
- **MCP tests** for every tool, through the rmcp in-process client.
- **Contract fixtures.** Response bodies recorded from an agent-kanban instance on a fixture
  database, for every read route and MCP tool. They are committed, and tests compare
  Kanbot's responses field by field (keys and types; values where deterministic). Fields
  Kanbot adds on purpose (a project's `problem`, `auto_refill`, `refill_min`, ...) are listed
  with their reason in `ALLOW` (`src/contract_tests/allow.rs`) instead of in the recordings. A
  coverage test fails, naming the item, when a GET route of the OpenAPI document or a tool
  of `tools.json` has no fixture; a route that cannot have one is listed with its reason
  in `src/contract_tests/coverage.rs`. Since the OpenAPI document is a hand-kept list,
  another test reads every `.route(...)` under `src/` (`src/contract_tests/routes.rs`) and
  fails when the router serves a GET route that is neither in the document nor in
  `NON_API_GET_ROUTES` (pages, static files, `/ws`, `/mcp`), or the document has a GET route
  the router does not serve.
- **CI** (GitHub Actions, ubuntu and macos):
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
  - `node --test static/js`
  - release builds on tags

## Delivery

Work lands as phased pull requests:

1. **Scaffold:** Cargo project, CI, LICENSE, README, CONTRIBUTING, `docs/ARCHITECTURE.md` and
   `docs/BEHAVIOR.md`.
2. **Domain + store + migrations (v14) + worker import**, plus `doctor`/`vacuum`.
3. **REST API + `/ws` + history tail + embedded static files**, with the browser carried over
   unchanged. Usable on a copy of the database.
4. **Browser split** into modules and CSS files, the autopilot UI changes, and JS tests.
5. **MCP** stdio + `/mcp` + `connect`.
6. **Autopilot:** sync, relay, cleanup, dispatcher.
7. **Review & merge:** job queue, flow, GitHub CI sweep.
8. **Plan import, stats, system routes**, if not already landed with phase 3.
9. **Packaging and migration tooling:** release workflow (cargo-dist or plain matrix builds),
   install script, `service install`, contract-fixture comparison, migration guide.

## Migrating an existing agent-kanban install

1. Install `kanbot` and run it against a copy of your `tasks.db` first if you want to check
   it. Compare read routes against the contract fixtures.
2. Turn **Run the autopilot** off in the old server so nothing writes the JSON worker files
   after the import. Back up `tasks.db` (the SQLite backup API, or copy the file while the
   old server is stopped).
3. Stop the old server, then `kanbot service install --env KEY=VALUE ...` (at least
   `KANBAN_DB`, `KANBAN_DATA_DIR`, `KANBAN_GH_USER`, `KANBAN_GIT_NAME`, `KANBAN_GIT_EMAIL`)
   and start it. The first start imports the JSON worker files.
4. Run `kanbot connect --all --user-config --apply`. Open Claude sessions pick up the new MCP
   command on their next start; old MCP processes keep working against the same database
   until then.
5. **Rollback:** stop `kanbot` and restart the old server. Schema v14 is additive, so the old
   server runs on the same file. Known limits:
   - workers started by `kanbot` in the meantime are missing from the old JSON worker files,
     so release them by hand
   - a pause set in `kanbot` is not seen by the old server
