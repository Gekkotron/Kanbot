# Kanbot — notes for coding agents

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first, and
[docs/BEHAVIOR.md](docs/BEHAVIOR.md) for any route, MCP tool, table or message text
you touch: it is the compatibility contract with existing databases and clients.

## Before every commit

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Rules

- Tests first (TDD). Unit tests for every module with logic; API and MCP tests run
  on a throwaway SQLite file, never on a real board database.
- No source file over about 400 lines; split by responsibility.
- Spawn external commands only through `src/ext/` (`Cmd` trait); tests use fakes.
- Never write home-directory paths (`/Users/...`, `/home/...`) or personal names into
  code, docs, fixtures or commit messages; use placeholders.
- Never run Docker, never boot an emulator or simulator.
- Work through pull requests: never push to `main`, never force-push, never merge.
