<p align="center"><img src="../static/img/logo.svg" alt="Kanbot logo" width="80" height="80" /></p>

<h1 align="center">Kanbot datasheet</h1>

<p align="center">
  A local-first kanban board that AI coding agents drive.<br />
  Everything on one page: what it does, how agents talk to it, its limits and its footprint.
</p>

![The Kanbot board in dark mode](img/board-dark.png)

## At a glance

| | |
|---|---|
| **What** | A kanban board where coding agents pick up, work on and report on cards, and an autopilot that starts them |
| **Shape** | One binary, `kanbot`, with the web UI embedded; no runtime dependency to install |
| **Storage** | One SQLite file (WAL), shared by the board and every agent process |
| **Interfaces** | Web board · REST API with OpenAPI · WebSocket live feed · MCP over stdio and streamable HTTP |
| **Agent tools** | 16 `kanban_*` MCP tools with strict arguments |
| **Platforms** | macOS (arm64, x86_64) · Linux (x86_64, arm64) |
| **Footprint** | Idle board under 20 MB RSS · `kanbot mcp` under 8 MB · checked in CI |
| **Accounts** | None: no login, no telemetry; the board listens on 127.0.0.1 by default |
| **License** | MIT |
| **Compatibility** | Opens existing agent-kanban databases in place; same REST paths and MCP tool names |

## The board

Nine columns. Each column has an owner: the person, the agent, or either.

| Column | Owner | Meaning |
|---|---|---|
| Backlog | you | Written, not yet approved |
| Approved | agent | Ready: the autopilot starts a worker on it |
| Analyst | agent | The agent reads the code and posts a plan |
| In progress | agent | The agent implements, tests first |
| Testing | agent | A pull request is open; review & merge can run |
| UAT | you | Try it yourself before closing |
| Done | you | Closed by a person; agents may not move cards here by default |
| Blocked | anyone | Stuck, with the reason shown on the card |
| Cancelled | you | Dropped |

| Card field | Values |
|---|---|
| Priority | critical · high · normal · low |
| Size | S · M · L · XL |
| Links | `pr` · `url` · `file` · `plan` · `memory` |
| Images | up to 20 per card, 10 MB each (upload, paste or drop) |
| Blockers | other cards; cycles are refused |
| History | every move, comment and edit, with its actor and time |

What a card shows at a glance: priority, size, assignee, time in column, the agent's state
(**working**, **question**, **approval**, **waiting**, **stopped**), the agent's question or
error under the title, the pull request number with its CI state (pending, green, failing),
and review jobs running or queued.

![A card with its description, acceptance criteria, worker state, PR and history](img/card-detail.png)

## Agent interfaces

### MCP: 16 tools

Served over stdio (`kanbot mcp`, for Claude Code and other MCP clients) and over
streamable HTTP at `/mcp`. Unknown arguments are rejected with a hint
(`unknown argument 'column' (did you mean 'to_status'?)`), and every answer has the same
`{"ok": true, "data": ...}` or `{"ok": false, "error": ...}` shape.

| Read | Write |
|---|---|
| `kanban_columns` · `kanban_projects` · `kanban_board` · `kanban_list` · `kanban_search` · `kanban_my_active` · `kanban_get` · `kanban_history` | `kanban_pull` · `kanban_move` · `kanban_assign` · `kanban_comment` · `kanban_create` · `kanban_link` · `kanban_blockers` · `kanban_update` |

`kanbot connect <dir> --project <id>` writes the MCP entry and a short CLAUDE.md block into a
repository, so its agents find the board.

### REST and live updates

- A JSON API under `/api/` for projects, cards, moves, comments, links, blockers, images,
  settings, the autopilot, agents and statistics. The schema is served at `/openapi.json`.
- `X-Kanban-Actor: <name>` on a write records who made it; agent writes show up as such in
  the card history.
- Moves can carry `expected_from`, so two agents cannot move the same card from under each
  other.
- `/ws` tells open browsers to refresh within about a second of any write, including writes
  that other processes make to the same database file.

## Autopilot

| | |
|---|---|
| Starts | One worker per Approved card, in its own git worktree, through super.engineering |
| Limits | Workers in total (default 4) and per project (default 2), each 1 to 20; a project can override its own |
| Order | Project priority (high, normal, low), then card priority, then the oldest card first |
| Follows | The agent's state, its questions (relayed to the card), its PR and the PR's CI |
| Cleans up | Once the card is done, blocked or cancelled: deletes the worktree when its PR is merged and nothing is left unpushed, closes it otherwise |
| Controls | On/off switch, pause, **Run now**, **Start now** on a card, a per-project exclude list |
| Claude usage | Reads the 5-hour and weekly usage with Claude Code's login; new workers and reviews wait at a hold (default 90 % and 98 %); the forecast to the reset caps the running agents, or with **Auto agents** sets their number (up to 8 by default) |

A project that cannot start workers (no repository path, repository unknown to
super.engineering, no GitHub user set) shows the reason under its name in the sidebar.

![The Agents panel: 5-hour and weekly Claude usage meters, the 5-hour chart against an even pace, the pacing line, workers and a queued review](img/agents-usage.png)

## Review & merge

Triggered from a card in Testing (**Review & merge**), or automatically when a project's
**Auto-merge** toggle is on and CI is green.

1. Resolve conflicts with the base branch, if any, and again when another PR merges first
   between the review and the merge.
2. Wait for CI; on failure, run a fix round.
3. Review the diff headlessly; blocking findings start a fix round.
4. Merge once clean. After two code-fix rounds (CI and review findings) that are still not
   clean, or three rounds of merging the base branch that still conflict, the card goes to
   Blocked with what remains and which budget ran out.

The merge never rebases. Automatic merges stop for a person when the PR touches sensitive
files: migrations, `.github/`, lock files, `.env*`, keys and secrets.

## Footprint

Measured by `scripts/memcheck.sh` in CI on macOS and Linux, for every pull request and every push to `main`.

| Process | Target |
|---|---|
| `kanbot serve`, idle | under 20 MB resident memory, CPU near 0 |
| `kanbot mcp` | under 8 MB resident memory |
| `kanbot review` | under 10 MB at its peak, not counting the `claude` process it starts |

The board checks the database for changes once a second with a single `PRAGMA
data_version`, which costs nothing when no other process wrote.

## Install and run

```bash
curl -fsSL https://raw.githubusercontent.com/Gekkotron/Kanbot/main/install.sh | sh
kanbot serve                  # http://127.0.0.1:7777
kanbot service install        # launchd on macOS, a systemd user unit on Linux
```

| Command | Purpose |
|---|---|
| `kanbot serve` | Board, REST, WebSocket, `/mcp` and the autopilot |
| `kanbot mcp` | MCP server over stdio, for one agent |
| `kanbot connect` | Wire a repository's agents to the board |
| `kanbot review <card> <mode>` | The review runner (started by the board) |
| `kanbot doctor` · `kanbot vacuum [--prune-archived-days N]` | Check and compact the database; optionally drop old archived cards' comments and worker rows |
| `kanbot service install\|uninstall\|status` | Run the board at login |

## Configuration

Everything is set with environment variables; the most used ones:

| Variable | Default | Purpose |
|---|---|---|
| `KANBAN_HOST` · `KANBAN_PORT` | `127.0.0.1` · `7777` | Where the board listens |
| `KANBAN_DB` | `<data dir>/tasks.db` | The SQLite file |
| `KANBAN_DATA_DIR` | the OS data dir | Database, images, logs and runs |
| `KANBAN_MCP_HUMAN_ONLY` | `done` | Columns agents may not move cards to |
| `KANBAN_GH_USER` | none | GitHub account for pull requests; required by autopilot and review |
| `KANBAN_GIT_NAME` · `KANBAN_GIT_EMAIL` | none | Commit identity given to workers |
| `KANBAN_AUTOPILOT_EXCLUDE` | none | Projects the autopilot leaves alone |
| `KANBAN_REVIEW_MAX_CONCURRENT` | `1` | Reviews running at once |
| `KANBAN_WORKER_MODELS` | `S=haiku,M=sonnet,L=opus,XL=opus` | Worker model per card size (`off`: provider default) |
| `KANBAN_WORKER_MODEL` | none | Worker model for a card not sized yet |

The full list, with every default, is in [BEHAVIOR.md](BEHAVIOR.md) (B.2.1 and A.1.1).

## In the browser

- Light and dark themes, and three styles: Standard, Horizon and Cyberpunk.
- Search and filter chips (priority, blockers, agents, *Needs me*, unassigned).
- Keyboard: `/` search, `n` new card, `t` theme, `p` next style, `\` sidebar, `r` reload, `Esc` close.
- Drag and drop between and within columns, quick-add per column, collapsible columns.
- Statistics per project and period, an agents panel, and links to any card.

| | |
|---|---|
| ![The Horizon style](img/board-horizon.png) | ![The Cyberpunk style](img/board-cyberpunk.png) |

## Not included

Kanbot stays a board for one machine: no user accounts or authentication, no Postgres, no
webhooks, no Windows support. The full list and the reasons are in
[ARCHITECTURE.md](ARCHITECTURE.md#what-is-not-included).

---

[README](../README.md) · [Architecture](ARCHITECTURE.md) · [Behavior contract](BEHAVIOR.md) ·
[Coming from agent-kanban](SWITCH.md)
