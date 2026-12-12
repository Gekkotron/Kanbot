# Worker agents: Claude Code, Codex, Gemini CLI (T-611)

## Intent

The person picks their preferred AI CLI agent for the workers the autopilot starts: Claude Code
(today's only choice), Codex or Gemini CLI. The usage feature (the usage gate and its meters)
follows the CLI that does the work.

Review & merge already lets the person pick Claude, Codex or Gemini as reviewer and fixer (T-522,
[2026-12-10-review-providers-design.md](2026-12-10-review-providers-design.md)). This card adds
the same choice for workers, and gives Codex and Gemini a usage reading.

## Decisions from the card

- **Why:** "let the user select their preferred AI CLI agent".
- **Approach 1, one board-wide setting** (picked over a per-project override and over an ordered
  preference list that moves on to the next CLI when one runs out). Every new worker runs on the
  CLI the setting names. The other two can come later as separate cards.

## Goals

1. Defaults keep today's behavior exactly: no setting row means Claude Code, the size → model
   table, the same brief, the same `/api/agents` fields.
2. Settings dialog: a worker agent select (Claude Code, Codex, Gemini CLI) and a worker model
   field.
3. A new worker starts on the chosen CLI. A worker already running keeps its CLI when the
   setting changes: relay, resume, wake, reopen and release use the CLI the worker started
   with.
4. The usage gate reads the usage of every CLI the board uses (the worker agent, the reviewer, the
   fixer). Work that would run on a CLI over its hold waits. The Agents drawer shows one
   usage block per CLI it reads.

## Non-goals

- A per-project or per-card agent, and a fallback chain between CLIs (the approaches not picked).
- super.engineering providers other than these three (antigravity, opencode, cursor, ...).
- The worker log (`GET /api/tasks/{id}/worker/log`) for Codex and Gemini. It reads Claude Code
  session files. For another CLI it answers with an empty log and a note that the log is
  available for Claude Code workers only. Its own card can follow.
- Per-size model tables for Codex and Gemini. The size table stays Claude's.
- Any change to the review settings or the review runner.

## Anti-goals

- A running worker that stops being followed (relayed, resumed, released) because the setting
  changed under it.
- A login token in an argv, a log line or an error text (same rule as the Claude usage source).
- A Claude-only board that behaves differently after this change.

## Constraints

- Workers are started and driven only through `se` (`src/ext/se.rs`), and every process goes
  through `Cmd`. `se layout capabilities` lists `codex` (chat UI, structured read) and `gemini`
  (**terminal only**: `terminal_chat_compatible: false`, `structured_read: false`). A provider
  the workspace has not enabled is refused with
  `provider 'gemini' is not enabled for this workspace (validation_failed)`.
- Neither `codex` nor `gemini` is installed on the dev Mac. Tests use fakes, and output
  formats come from each CLI's docs and source. The person checks the real CLIs at
  acceptance (see Verification).
- Schema: additive only. The precedent is `add_column(&tx, "workers", "model", "TEXT")` in the
  v14 step.
- `docs/BEHAVIOR.md` is the compatibility contract: new fields are additions, and existing
  field meanings stay.
- Files stay under about 400 lines. `src/usage.rs` (338) and `src/ext/usage.rs` will need to
  split.

## Approaches considered

1. **One board-wide setting (picked).** The smallest change. A worker row records its CLI, so a
   later per-project override only changes how the CLI is chosen at launch.
2. **Board-wide plus a per-project override.** Each repo can use its own CLI. Needs a project
   field, UI in the project modal, and usage per project. About 1.5× the work.
3. **An ordered preference list with fallback.** Keeps the board running when one plan runs out.
   About as large as option 2, and it changes what the usage hold means.

## Design

### Settings

| key (table `settings`, text) | values | default |
|---|---|---|
| `worker_provider` | claude, codex, gemini | claude (no row) |
| `worker_model` | free text; empty = Claude's size table, the CLI's default otherwise | empty |

A PATCH that changes `worker` without giving `worker_model` clears `worker_model`, so a model meant
for one CLI is never sent to another (one key, not one per CLI).

They are served on the existing Kanbot-only `GET/PATCH /api/settings/review` as `worker` and
`worker_model`, next to `reviewer` and `fixer`, with the same validation style. agent-kanban
ignores unknown setting keys. (Builder's call: a separate `/api/settings/worker` route is also
fine if it keeps the code smaller.)

`domain/provider.rs` already has `Provider::{Claude, Codex, Gemini, ...}`. Workers accept the
three CLI providers only, the same set as the fixer.

### Worker rows

`workers.provider TEXT` is added with `add_column`. NULL means claude, so the rows an older
server wrote still read as Claude. It is set at launch. Everything that later drives a worker
reads the row's provider, never the setting:
- `se_agent::pick_agent` and `pick_launched` filter on the row's provider key instead of
  `"claude"`;
- relay, resume, wake, reopen and the recover paths;
- the actor prefix the recover paths match (`<row provider>:<id>`): the row wins over the
  setting. There is no backfill: NULL rows are Claude, which they are;
- the agent count per provider (Usage below).

### Launch

`Se::layout_run_tabs` takes the provider: `--provider <claude|codex|gemini>`.
- **Claude:** unchanged. The size table, then `model_id::resolve` against
  `se chat providers --json` for `claude`.
- **Codex / Gemini:** `worker_model` when it is set, resolved against that provider's catalog
  when `se chat providers` lists one (else passed as is). Otherwise no `--model`.
- A worker model that is set also applies to Claude, ahead of the size table. This matches
  `KANBAN_WORKER_MODEL` for unsized cards; the env still wins where it does today.
- A refusal like `provider '<p>' is not enabled` (or the CLI missing) is not retried as a
  transient start failure. The dispatcher reports it as a project problem: `<CLI name> is not
  enabled in super.engineering: install it and turn it on there, or pick another worker agent
  in Settings`. That card's start backs off the way a failed start does now.

### Brief (`templates/worker-brief.md`)

- `X-Kanban-Actor: <provider>:<card id>`. `gemini` joins `MACHINE_ACTORS` and the
  `is_machine_actor` prefixes (`codex` is already there). `recover_worker`, which matches
  `claude:{id}` today, accepts the prefix of the worker's row provider.
- "Read the repo's CLAUDE.md" becomes "the repo's CLAUDE.md or AGENTS.md". `kanbot connect`
  already writes both, and both are plain files any CLI can read.
- The PR body footer and the `Co-Authored-By` trailer name the CLI. Claude's stay as they are.
  Codex and Gemini get no trailer, since neither publishes a co-author address, and the PR
  footer names the CLI. `KANBAN_COAUTHOR` still overrides.
- For Gemini (no structured read; see the next section) the brief also asks the worker to post
  its `QUESTION FOR HUMAN:` as a card comment before it ends its turn. Builder's call, but only
  if reading the terminal tail cannot be made to work.

### Sending to a worker (relay, resume, wake)

Codex is a chat agent in `se`, so `se agent send` works as it does for Claude. For Gemini
(terminal only), the builder first checks with fakes and `se`'s help whether `se agent send`
accepts a terminal agent. If it does not, `Se::send` uses `se terminal input --to id:<id> --text
<one line> --submit` for a terminal-only provider. Multi-line prompts are joined into one line,
because terminal input takes one line per call. Both paths stay behind `Se::send`, so the
callers do not change.

### Reading a worker (questions, stop errors)

`Se::last_text` uses `se agent read --last 1`, which works for Claude and Codex. For a
terminal-only provider (Gemini) the builder first checks what `se agent read` returns. If it
returns nothing, `last_text` reads the terminal's tail with `se layout read` and returns its
last screenful of text. `extract_question` and `stop_error` already scan text. They are checked
with a fixture of a Gemini screen. The plain `terminal` provider, available on this Mac, can be
used to capture the real JSON shape of `se layout read` without Gemini installed.

`domain/stopped.rs` `USAGE_LINES` and the `domain/transient.rs` classifier gain the usage-limit
and quota lines of Codex (`You've hit your usage limit…`, already matched by `You've hit your`)
and Gemini (`Quota exceeded…`, `RESOURCE_EXHAUSTED`, `You have exhausted your daily quota…`).
The exact texts are taken from each CLI's source and kept as fixtures.

### Usage

Today one `UsageGate` holds one source (Claude), and the dispatcher and review queue ask it.

- **Per provider:** a `UsageGates` set holds one gate per CLI provider, each with its own source,
  readings and forecaster. A gate reads only while its provider is in use (the worker agent,
  reviewer or fixer setting, or a running worker row) and a rule is on or the board is looking,
  as today.
- **Who waits on what:**
  - The dispatcher asks the worker agent's gate: its hold stops new workers, and its cap limits
    workers.
  - The review queue asks the gate of the job's reviewer and fixer providers: either one's hold
    stops a new review.
- **Agents counted:** each gate's forecaster samples the agents running on its provider: workers
  by their row's provider, and reviews by their job's reviewer.
- **The cap:** the worker gate's pace cap limits the workers that run on the worker agent's
  CLI. Workers still running on a CLI chosen earlier count toward `max_workers_total` as
  always, but not toward this gate's cap.
- **Unconfirmed sources:** if a source's endpoint cannot be confirmed, its gate reads nothing,
  shows the error and holds nothing.
- **Settings:** hold, pace and auto-agent settings stay board-wide and apply to every gate. A
  Gemini day window uses `usage_hold_5h` (builder's call, below).
- **Readings:** `Reading` gains a third window kind, `day`, next to `five_hour` and `week`.
  `hold`, the burn rate and the forecast treat it as a short window that ends at its own reset.
  Claude and Codex fill `five_hour` and `week`. Gemini fills `day`.

**Codex source** (`src/ext/usage_codex.rs`):
- **Login:** `$CODEX_HOME/auth.json`, else `~/.codex/auth.json`. Kanbot reads the ChatGPT
  token and account id from it, and never refreshes them.
- **Read:** `curl` the ChatGPT usage endpoint Codex itself uses for `/status`, with the bearer
  token and account header in a 0600 header file, as `ClaudeUsage` does. The 5-hour (primary)
  window maps to `five_hour`; the weekly (secondary) window maps to `week`.
- **Fallback:** without that answer, read the newest `~/.codex/sessions/**/rollout-*.jsonl`
  `token_count` event's `rate_limits` (no network). Such a reading counts as stale after 30 min,
  as today.
- **API-key login:** no plan usage, so the gate reports
  `Codex uses an API key: no plan usage to read` and holds nothing.
- **To check before building:** the builder confirms the endpoint, its headers and the JSON
  shape against the openai/codex source (backend client and the `RateLimitSnapshot` protocol
  type), and records them in `BEHAVIOR.md`.

**Gemini source** (`src/ext/usage_gemini.rs`):
- **Login:** `~/.gemini/oauth_creds.json` (`access_token`, `expiry_date` in ms). It is never
  refreshed; an expired token gives `the Gemini login has expired; it renews the next time gemini
  runs`.
- **Read:** the Code Assist quota call Gemini CLI makes for its own quota display
  (`retrieveUserQuota`), with the project from `loadCodeAssist` or `GOOGLE_CLOUD_PROJECT`.
- **Window:** `day` is the bucket of the worker model (the CLI's default when none is set):
  `pct = 100 × (1 − remainingFraction)`, with `resets_at` taken from `resetTime`.
- **API-key login:** like Codex, `Gemini uses an API key: no quota to read`, and no hold.
- **To check before building:** the builder confirms the calls and their shape against the
  google-gemini/gemini-cli source (`packages/core/src/code_assist`).

**API (`/api/agents` `usage`, A.3.1).** The existing object stays exactly as it is, but it is
now the worker agent's gate. Two fields are added to it:
- `"provider"`, the worker agent's provider;
- `"providers"`, one entry per other gate being read, of the same shape with `"provider"` and
  `"day": {"pct","resets_at"}|null` added beside `five_hour` and `week` (Gemini's entry has `day`
  set and the other two null; the worker object gains `day` the same way).

Old clients keep reading the worker's usage.

### UI

- **Settings dialog:** a "Workers" fieldset above "Reviewer":
  - an agent select (`Claude Code`, `Codex`, `Gemini CLI`);
  - a model input (placeholder `size table` for Claude, `CLI default` otherwise), with a datalist
    from `se chat providers` when one is served, or a fixed list otherwise;
  - one line under them: `New workers start on <CLI>. Running workers keep theirs.`
- **Agents drawer:** the usage heading reads `<CLI> usage` and is repeated per gate. Claude and
  Codex show the two meters of T-596. Gemini shows one `Today` meter, with the same hatched
  forecast, hold tick and status line.
- **Worker rows** in the drawer and on the card show the CLI name next to the model.

### Docs

- `BEHAVIOR.md`: the settings, the `workers.provider` column, the launch (A.2), the actor prefix,
  the stop texts, the usage gate per provider (A.1.6) and the `usage` fields (A.3.1).
- `ARCHITECTURE.md`: layout lines for the new files.
- `README` and Settings help: how to enable Codex and Gemini in super.engineering.

## Verification

- Unit tests:
  - parsing each source's answer from fixtures;
  - the hold and forecast with a `day` window;
  - `pick_agent` per provider;
  - the launch args per provider and model;
  - the problem text on a provider refusal;
  - the stop and question lines from Codex and Gemini fixtures;
  - the settings validation.
- API tests on a throwaway database:
  - `/api/settings/review` with `worker` and `worker_model`;
  - `/api/agents` `usage.provider` and `providers`.
- Lifecycle test: one card through the loop with a Codex worker on fakes, and a setting change
  while it runs (the worker keeps its CLI).
- JS tests for the Settings fieldset and the per-provider usage blocks.
- Acceptance by the person, on a Mac with the CLIs installed and enabled in super.engineering:
  - a Codex worker and a Gemini worker each take a card to Testing;
  - a question from each reaches the card;
  - the usage blocks show real readings.

## Acceptance criteria

1. With no `worker_provider` row, workers, briefs, `/api/agents` and the drawer are unchanged
   (existing tests pass untouched).
2. Picking Codex or Gemini in Settings makes the next worker start with `--provider codex` or
   `--provider gemini`. A worker already running keeps its CLI.
3. A provider super.engineering refuses shows as a project problem with the text above, and does
   not loop.
4. The drawer shows a usage block per CLI in use, with real readings for Codex (5-hour and week)
   and Gemini (today) when logged in, and a clear error when not.
5. A worker's new start waits while its CLI is over the hold, and a review waits while its
   reviewer's or fixer's CLI is.
6. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and the JS
   tests pass, and memcheck stays within its limits.

## Left to the builder

- `day` uses `usage_hold_5h` (a short window). Adding a separate `usage_hold_day` setting is not
  needed for this card.
- Splitting `src/usage.rs` and `src/ext/usage.rs` by provider.
- Whether the worker fields share `/api/settings/review` or get their own route.
- The fixed model suggestions for Codex and Gemini when `se` serves no catalog.
- Delivery: one PR for this card, built as three commit phases: (1) setting, worker rows, launch,
  brief and stop texts; (2) per-provider gates and the Codex source; (3) the Gemini source and UI
  meters. If the diff passes about 2,500 lines, phase 3 moves to a follow-up card.
