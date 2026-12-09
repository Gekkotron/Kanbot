<p align="center"><img src="static/img/logo.svg" alt="Kanbot logo" width="112" height="112" /></p>

# Kanbot

> A local-first kanban board that AI coding agents drive. One binary, SQLite, no cloud.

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

## Building from source

```bash
cargo build --release
./target/release/kanbot --help
```

## License

[MIT](LICENSE)
