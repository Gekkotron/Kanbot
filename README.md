<p align="center"><img src="static/img/logo.svg" alt="Kanbot logo" width="112" height="112" /></p>

<h1 align="center">Kanbot</h1>

<p align="center">
  <b>A local-first kanban board that AI coding agents drive.</b><br />
  One binary, one SQLite file, no cloud.
</p>

<p align="center">
  <a href="https://github.com/Gekkotron/Kanbot/actions/workflows/ci.yml"><img src="https://github.com/Gekkotron/Kanbot/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT license" /></a>
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Linux-lightgrey.svg" alt="macOS and Linux" />
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="docs/DATASHEET.md">Datasheet</a> ·
  <a href="docs/ARCHITECTURE.md">Architecture</a> ·
  <a href="docs/SWITCH.md">Coming from agent-kanban</a>
</p>

![The Kanbot board: cards move from Backlog to Done while agents work on them](docs/img/board-light.png)

Kanbot is a self-hosted board built for agent workflows: you drag a card to
**Approved**, Kanbot starts a coding agent on it in its own worktree, relays the
agent's questions to the card, follows its pull request and CI, and can review and
merge the PR once CI is green.

- **One binary**, `kanbot`: the web board, a REST API, live updates over WebSocket,
  and an MCP server (stdio and streamable HTTP) for Claude Code and other MCP clients.
- **Local-first**: one SQLite file on your disk, no account, no telemetry.
- **Agent-friendly**: 16 `kanban_*` MCP tools with strict arguments, a REST API with
  an OpenAPI schema, and an `X-Kanban-Actor` header so every change is attributed.
- **Autopilot**: starts workers on Approved cards within per-project and global
  limits, and cleans up their worktrees when cards are done.
- **Review & merge**: a headless review of the PR, up to two fix rounds, and a merge
  that never rebases and never touches sensitive files on its own.

The [datasheet](docs/DATASHEET.md) has the full specification on one page: interfaces,
columns, limits, footprint and configuration.

## How it works

```text
 Backlog ──▶ Approved ──▶ Analyst ──▶ In progress ──▶ Testing ──▶ UAT ──▶ Done
 you write   you approve  agent plans agent builds    agent's PR  you try  you close
                 │                                       │
                 └─ autopilot starts a worker            └─ review & merge once CI is green
                    in its own git worktree
```

1. **You write the card** on the board, through MCP or REST, or import it from a plan file.
2. **You approve it.** The autopilot starts one worker per Approved card, within the
   limits you set per project and in total.
3. **The agent works through the board.** It posts its plan, moves the card, and asks its
   questions on the card; the card shows **question** and the sidebar counts it under
   *Needs me* until you answer.
4. **The pull request is tracked.** The card shows the PR and its CI state; a green PR in
   Testing can be reviewed, fixed and merged for you.
5. **You close it.** Done stays a human decision; the worker's worktree is cleaned up.

**Choosing who reviews.** In Settings, pick the reviewer (Claude, Codex, Gemini, Groq or NVIDIA)
and the fixer (Claude, Codex or Gemini). Groq and NVIDIA only read the diff, so they review but
never fix; paste their API key in Settings (or set `GROQ_API_KEY` / `NVIDIA_API_KEY`); it is never
shown again. Both have a free tier, but Groq's is about 8K tokens per minute, so a large diff
follows the "When Codex, Gemini, Groq or NVIDIA cannot review" setting (a Claude limit still waits, as before): stop and say why, or review with the fixer.
The Review & merge menu on a card can pick another reviewer for one run.

**Pacing on your Claude usage.** The Agents panel shows your Claude subscription usage, read
with Claude Code's own login: one meter for the 5-hour window and one for the week, each with
its forecast at the reset, and a chart of the 5-hour readings against an even pace. New
workers and reviews wait once a window reaches its hold (90 % and 98 % by default), and the
forecast caps how many agents run so the usage lasts until the reset; running agents are
never stopped. With **Auto agents** on, the forecast also raises the number of agents when
there is room.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/img/card-detail.png" alt="A card with its description, acceptance criteria, worker state, PR and activity" /></td>
    <td width="50%"><img src="docs/img/board-dark.png" alt="The board in dark mode" /></td>
  </tr>
  <tr>
    <td align="center"><b>Card detail</b>: description, acceptance, worker, PR and CI, and the full history</td>
    <td align="center"><b>Dark mode</b>: one key (<code>t</code>) toggles it</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/img/board-horizon.png" alt="The board with the Horizon style" /></td>
    <td width="50%"><img src="docs/img/board-cyberpunk.png" alt="The board with the Cyberpunk style" /></td>
  </tr>
  <tr>
    <td align="center"><b>Horizon</b> style</td>
    <td align="center"><b>Cyberpunk</b> style</td>
  </tr>
  <tr>
    <td colspan="2" align="center"><img src="docs/img/agents-usage.png" width="70%" alt="The Agents panel: 5-hour and weekly Claude usage meters with their forecast at the reset, a chart of the 5-hour readings against an even pace, the pacing line, the running workers and a queued review" /></td>
  </tr>
  <tr>
    <td colspan="2" align="center"><b>Agents panel</b>: Claude usage now and at the reset, the 5-hour chart, and what runs</td>
  </tr>
</table>

The screenshots show made-up data. `scripts/screenshots.sh` rebuilds them from a demo board
on a throwaway database (it needs Chrome or Chromium, and Node 22 or later for the
Agents panel).

## Status

**Under construction.** The architecture and the delivery phases are in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md); the exact behavior Kanbot keeps for
existing databases and clients is in [docs/BEHAVIOR.md](docs/BEHAVIOR.md).

Kanbot opens existing agent-kanban databases in place and serves the same REST paths
and MCP tool names, so an existing install can move over without losing cards.

## Install

One line (macOS and Linux, arm64 and x86_64):

```bash
curl -fsSL https://raw.githubusercontent.com/Gekkotron/Kanbot/main/install.sh | sh
```

It downloads the latest release from GitHub, checks its SHA-256 and installs `kanbot`
to `~/.local/bin`. Set `KANBOT_VERSION=v0.1.0` to pick a release and
`KANBOT_INSTALL_DIR` to pick the directory.

Or with Rust:

```bash
cargo install kanbot
```

Then run the board, or keep it running in the background (launchd on macOS, a systemd
user unit on Linux):

```bash
kanbot serve                  # http://127.0.0.1:7777
kanbot service install        # start at login; add --env KEY=VALUE as needed
kanbot service status
```

Coming from agent-kanban? See [docs/SWITCH.md](docs/SWITCH.md).

## Worker agent

Workers run on Claude Code by default. To run them on Codex or Gemini CLI instead:

1. Install the CLI and log in with it.
2. Turn it on in super.engineering's provider settings.
3. In Kanbot, pick it in Settings › Workers. The model is optional: empty uses Claude's
   size table for Claude, or the CLI's default.

The Agents drawer shows the usage of each CLI in use. Codex shows its 5-hour and weekly
windows; Gemini CLI shows a daily quota.

## Updating

From a checkout of this repository, one command pulls `main`, builds it, swaps the
installed binary and restarts the service:

```bash
scripts/update.sh               # pull main, build, install, restart, wait for the board
scripts/update.sh --no-pull     # build the checkout as it is
scripts/update.sh --no-restart  # install only
scripts/update.sh --rollback    # put back the previous build and restart
```

It installs next to the `kanbot` on your `PATH` (or `KANBOT_INSTALL_DIR`) and keeps the
previous build as `kanbot.prev`. The new binary is copied beside the old one and renamed
over it, so a review or MCP server that is running keeps its file. From a release instead,
run the install one-liner above again, then restart the service.

Or from the board: **Settings › Update Kanbot** (click twice) does the same in the
background and reloads the page when the new version answers. It builds from the checkout
the binary was built from (or `KANBOT_SOURCE_DIR`), else installs the latest release. The
output goes to `logs/kanbot-update.log` in the data directory.

## Building from source

```bash
cargo build --release
./target/release/kanbot --help
```

## License

[MIT](LICENSE)
