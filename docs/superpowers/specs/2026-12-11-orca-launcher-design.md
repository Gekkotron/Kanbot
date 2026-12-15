# Orca as a worker launcher (T-610)

## Intent

The autopilot starts, watches, wakes and cleans up its workers through super.engineering
(`se`). [Orca](https://orca.dev) (stablyai/orca, MIT, Electron, macOS, Windows and Linux) does
the same job: coding agents in git worktrees, driven by an `orca` CLI with `--json` output.
The user wants Kanbot to drive workers in Orca as well.

## Decisions (from the card)

- **Scope:** a full second launcher. For a project bound to Orca, the autopilot starts, syncs,
  wakes and cleans up workers through Orca, the way it does through `se` today.
- **Choice:** per project. super.engineering stays the default. Existing projects and
  databases keep today's behavior.
- **Phasing:** the first PR extracts a launcher abstraction and changes no behavior. The Orca
  backend comes in follow-up cards, written test-first against fakes of the documented CLI.

## Goals

1. Projects bound to super.engineering (all of them by default) see no change: the same
   command lines, messages, timeouts and retries.
2. The autopilot calls one `Launcher` trait (`src/ext/launcher.rs`) and no longer reads `se`
   JSON itself. Each backend turns its own answers into the shared types (`Inventory`,
   `WorktreeItem`, `Agent`).
3. An Orca backend implements the same trait. A project's `launcher` setting picks the
   backend.

## Non-goals

- No HTTP or socket client for Orca. Its CLI is the documented interface, and the CLI runs
  through `src/ext` (`Cmd`) like every other external program.
- No Orca orchestration features (`orca orchestration …`, which is experimental). Kanbot stays
  the orchestrator.
- No Windows support for the autopilot (docs/ARCHITECTURE.md, non-goals), even though Orca runs
  there.

## The trait (PR 1)

`Launcher` covers exactly what the autopilot asks of `se` today:

| Operation | super.engineering | Orca (follow-up, from the docs) |
|---|---|---|
| `probe`, `still_down` | `se agents list --worktree <root>` | `orca status --json` |
| `inventory` (projects, primary checkouts, worktrees) | `se workspace list --json` | `orca worktree list --json` plus the repo list (not documented yet) |
| `worktree_create` (blank) | `se worktree create … --background` | `orca worktree create --repo id:<r> --name <n> --branch <n> --setup skip --json` |
| `launch` (agent with the brief) | `se layout run tabs … --prompt` | `orca agent launch --agent claude [--model] --prompt … --json` in that worktree |
| `agents`, `agent` | `se agents list` | `orca agent list --json` |
| `last_text` | `se agent read --last 1` | `orca agent read orca_session_id:<id> --limit 1 --json` |
| `send` | `se agent send` | `orca agent send orca_session_id:<id> <text> --json` (chat agents only; `false` for a terminal agent, so the caller relaunches, as it already does when the workspace is gone) |
| `worktree_delete[_force]` | `se worktree delete <id> [--force]` | `orca worktree rm --worktree id:<id> [--force] --json` |
| `worktree_close` | `se worktree close <id>` | `orca terminal close --worktree id:<id> --all --json` (the CLI cannot sleep a workspace) |
| `worktree_open` | `se worktree open <path>` | nothing to do: Orca keeps the worktree registered |

The shared types:

- `Inventory`: the primary checkouts (path → project id), the per-project metadata
  (`ProjectMeta`: workspace id, `blank_worktree_creation`), the worktree items for the
  cleanup, and a lookup of a worktree by project and name.
- `WorktreeItem`: id, project id, path, worktree name, branch, whether it is the primary
  checkout, the uncommitted and unpushed counts, and the PR state. The cleanup decisions
  (`cleanup::decide`, `find_item`, `is_clean`) read these fields instead of raw JSON.
- `Agent`: the former `SeAgent` (state, target id, provider, label).
- `Created`: the worktree path and agent target a create or launch answer gives.

The error texts stay the backend's own (`se worktree create failed (3): …`). The
classifiers (`is_refusal`, `is_transient`, `is_unreachable`, `is_timeout`) read those texts.
An Orca backend must write its errors so the same classifiers work, or the trait grows a
classifier per backend; the Orca card decides which.

`Ctx::launcher()` returns the backend. In PR 1 it is always `Se`.

## Follow-up cards

1. **Per-project launcher setting.** A `launcher` column on `projects` (`se` by default,
   `orca`), added by an idempotent migration, plus the REST field, the project settings UI
   and BEHAVIOR.md. `KANBAN_ORCA_BIN` (default `orca` on the tool `PATH`; `orca-ide` on Linux).
2. **Orca backend.** `src/ext/orca.rs` implements `Launcher`, test-first with `FakeCmd`
   answers taken from the documented CLI, and from a real Orca once the human allows
   installing it. It settles the open points below.
3. **Per-project routing.** `Ctx::launcher(project)`. The dispatcher reads one inventory per
   launcher in use, the sync probes each launcher that has workers, and the messages name the
   launcher (`skip: Orca not reachable (…)`).

## Open points for the Orca backend

- The JSON schemas of `orca worktree list`, `orca worktree create`, `orca agent list` and
  `orca agent launch` are not documented. They must be captured from a running Orca.
- How a repo's id is found from its path (`--repo id:<repoId>`): the repo listing command is
  not in the CLI reference.
- `orca agent send` refuses terminal agents. If Claude Code runs as a terminal agent in Orca,
  a comment wake becomes a relaunch in the same worktree. That needs the running agent
  stopped first, or two workers would share the worktree.
- Whether `orca agent launch` takes a worktree selector or only works on the active one.

## How the Orca backend settled them (T-641)

Read from Orca 1.4.305: its `--help` texts, its CLI and runtime code, and two answers
captured with the app closed. The test fixtures (`src/ext/testdata/orca/`) are built from
those field names until live captures replace them.

- **Repo id:** `orca repo list --json` lists `result.repos[]` (`id`, `path`, `kind`). Each git
  repo is a project; its id is the project id and stands for the workspace too. A worktree is
  created with `--repo id:<id> --name <n> --branch <n> --comment <label> --setup skip
  --no-parent`, and its path is read from `result.worktree.path`.
- **Worktree selection:** `orca agent launch`, `orca agent list` and `orca terminal close`
  take `--worktree path:<abs path>`; removal and close of a listed item use
  `--worktree id:<repo-id>::<path>` (`orca worktree list` row `id`).
- **Terminal agents:** `orca agent send` answers `agent_terminal_unsupported` for them, so
  `send` returns `false` (and kills nothing: the relay also gets `false` and tries later). A
  comment wake then launches in the same worktree, and `launch` first closes the terminal of
  each terminal Claude agent `orca agent list` shows there, so two workers never share it: the
  leaf of its `paneKey` (`<tabId>:<leafId>`) names its row in `orca terminal list --worktree
  path:<p> --limit 1000` (by `leafId`, or by the leaf of `recordedPaneKey`: an orphaned PTY is
  listed with `leafId: "pty:<ptyId>"`), closed with `orca terminal close --terminal <handle>`
  (`terminal_not_found`, `terminal_handle_stale` and `terminal_gone` count as closed). `--all`
  only as the fail-safe, since it also stops a person's shells and other agents in the
  worktree (T-659): when an agent has no leaf or its leaf matches no row while other rows are
  listed, and when Orca refuses a pinned tab (`terminal_tab_pinned`; `terminal.close` has no
  force, `terminal.closeAll` forces). A chat launch gives its session id (`outcome.sessionId`); a terminal
  agent has none until it reports, and the sync finds it by provider.
- **States:** `done` reads as `idle`, `blocked` and `waiting` as an approval wait.
- **Errors:** every failure is `orca <a> <b> failed (<exit>): [<code>] <message>`, plus
  ` (sent)` or ` (not sent)` from `error.data.requestSent`. The shared classifiers hand texts
  starting with `orca ` to `src/ext/orca_errors.rs`, which decides on the code:
  `runtime_unavailable`, `runtime_timeout`, `remote_runtime_unavailable` and
  `invalid_runtime_response` are unreachable (and transient); `runtime_access_denied`,
  `incompatible_runtime`, `authentication_required` and the like are refusals (some of these
  codes are raised by the CLI process, `app.asar.unpacked/out/cli`, not by the runtime); a lost reply
  (`runtime_timeout`, `operation_unknown` unless not sent) is a timeout, so a launch is never
  simply run again. Only `orca agent launch` can lose a launch: a timeout of the `agent list`
  or the `terminal list` and `terminal close` that `launch` runs first becomes `orca launch failed (not launched):
  [launch_not_started] <the failure>`, Kanbot's own code, which is transient and never a
  timeout (and unreachable when the wrapped failure is).
- **Gaps left:** `orca worktree list` has no uncommitted or unpushed counts and no PR state,
  so the cleanup closes an Orca worktree but never deletes it. Orca has no tab label, so
  after a launch whose reply was lost the dispatcher cannot adopt the agent by label and the
  start fails instead of launching twice.
