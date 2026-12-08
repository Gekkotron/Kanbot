# Switching from agent-kanban to Kanbot

Kanbot opens an agent-kanban database in place (schema v14 is additive), serves the same
REST paths and MCP tool names, and keeps the same environment variables. The switch is
five steps, with a rollback. Replace every `<...>` placeholder with your own value.

## 1. Install

```bash
curl -fsSL https://raw.githubusercontent.com/Gekkotron/Kanbot/main/install.sh | sh
kanbot --version
```

## 2. Check on a copy of the database

Run Kanbot against a copy first, on another port, with the autopilot off:

```bash
cp <path to tasks.db> /tmp/kanbot-check.db
KANBAN_DB=/tmp/kanbot-check.db KANBAN_DATA_DIR=/tmp/kanbot-check kanbot doctor
KANBAN_DB=/tmp/kanbot-check.db KANBAN_DATA_DIR=/tmp/kanbot-check kanbot serve --port 7790
```

Open `http://127.0.0.1:7790` and look at your projects and cards. Stop it with Ctrl-C.
The repository's contract fixtures (`tests/contract/`) record the answers of the Python
board; `cargo test contract` compares Kanbot with them.

## 3. Turn off the old autopilot, back up

1. In the old board's Settings, turn **Run the autopilot** off, so nothing writes the JSON
   worker files after the import.
2. Stop the old server.
3. Back up the database while it is stopped: `cp <path to tasks.db> <backup path>`.

## 4. Install the service

```bash
kanbot service install \
  --env KANBAN_DB=<path to tasks.db> \
  --env KANBAN_DATA_DIR=<path to the data dir> \
  --env KANBAN_GH_USER=<github login> \
  --env KANBAN_GIT_NAME=<commit author name> \
  --env KANBAN_GIT_EMAIL=<commit author email>
kanbot service status
```

This writes a launchd agent (`dev.kanbot.serve`, macOS) or a systemd user unit
(`kanbot.service`, Linux), starts it, and logs to `<data dir>/logs/kanbot.log`. The first
start imports the JSON worker files. The `PATH` of your shell is recorded too, so the
service finds `git`, `gh` and `se`.

Without `KANBAN_GH_USER` the autopilot reports a project problem and review & merge
refuses to run: there is no built-in identity.

## 5. Point Claude at Kanbot

```bash
kanbot connect --all --user-config            # shows what would change
kanbot connect --all --user-config --apply    # writes it
```

Open Claude sessions pick up the new MCP command at their next start; old MCP processes
keep working against the same database until then.

## Verify the first dispatch

Kanbot starts a worker in two steps, because `se` only lets an external process (the
service) create a blank worktree:

1. `se worktree create --workspace <id> --project <id> --label "<card> <title>"
   --worktree-name kb-<card>-<slug> --background --json`
2. `se layout run tabs --worktree <path> --provider claude --label "<card> <title>"
   --prompt "<brief text>" --output json`

The answer of step 1 is not documented: `src/ext/se.rs` (`parse_created`) looks for the
worktree path under `worktree_path`, `path` or `worktree`, and otherwise the path is read
from `se workspace list --json` (`src/ext/se_workspace.rs`). After the first real dispatch,
open the card and check that:

- the worktree is named `kb-<card>-...` and is the one stored on the card;
- an agent tab started in it with the brief.

Failures are visible on the card and in `GET /api/autopilot/status` (`dispatch.last_error`):

- `forbidden` from `se`: it refused the service. The pass stops and no card moves; fix the
  `se` access, then use **Run now**.
- `could not start a worker: ...`: the card is back in Approved and is retried after 10
  minutes; the third failure in a row blocks it.
- `worktree <path> was created but the worker did not start`: the card is blocked and the
  pass stops. Fix the cause, then move the card back to Approved: its worktree is reused.

If a worktree is created but the agent never starts, or the stored worktree is wrong,
stop the autopilot and report it.

## Rollback

Stop `kanbot` (`kanbot service uninstall`) and start the old server again: schema v14 is
additive, so it runs on the same file. Known limits:

- workers started by `kanbot` in the meantime are missing from the old JSON worker files,
  so release them by hand
- a pause set in `kanbot` is not seen by the old server

## Known differences

- `/api/agents` has no `main` entry; `/api/autopilot/status` has `sync` and `dispatch`
  instead of `tick`, `check` and `main`.
- `/api/automation/status` reports the pause flag and the version only (no inbox, rule
  engine, event feed or webhooks).
- A tool called with a bad argument returns `{"ok":false,"error":...}` instead of a
  protocol-level error; the text is the same.
