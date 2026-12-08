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

## Building from source

```bash
cargo build --release
./target/release/kanbot --help
```

Prebuilt binaries for macOS and Linux and a one-line installer come with the first
release.

## License

[MIT](LICENSE)
