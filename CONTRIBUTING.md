# Contributing to Kanbot

## Checks

Every change must pass, locally and in CI (Linux and macOS):

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Browser code (once it lands under `static/js/`) is tested with `node --test static/js`.
Node is a development tool only: users never need it.

Contract tests compare Kanbot with answers recorded from the Python board
(`tests/contract/`); `scripts/record_contract.py` re-records them. `scripts/memcheck.sh`
checks the memory targets (idle board under 20 MB, `kanbot mcp` under 8 MB); CI runs it
on Linux and macOS, and `MEMCHECK_VERBOSE=1` prints where the memory goes (Linux).

## Screenshots

The images in `docs/img/` (used by the README and [docs/DATASHEET.md](docs/DATASHEET.md))
come from `scripts/screenshots.sh`. It starts a demo board on a throwaway database and
port, fills it with made-up cards and captures it with headless Chrome or Chromium (set
`CHROME` if it is not found). Run it again after a visible UI change and commit the new
images.

## Releasing

Push a tag `vX.Y.Z` (a pre-release when it contains `-`, e.g. `v0.1.0-rc.1`): the release
workflow builds the four targets and publishes the archives and their `.sha256` files.

## Conventions

- **Tests first.** Write the failing test, then the code. Every module with logic has
  unit tests; HTTP routes and MCP tools have tests on a throwaway database.
- **Small files.** No source file over about 400 lines. Split by responsibility.
- **One place for each thing.** One parser per domain value (status, priority, size,
  link type), one error type mapped to HTTP, one `now_iso()`.
- **External tools** (`se`, `gh`, `git`, `claude`) are only ever called through the
  `ext/` module and its `Cmd` trait, so tests can replace them.
- **Compatibility is a contract.** Anything in [docs/BEHAVIOR.md](docs/BEHAVIOR.md)
  (paths, JSON shapes, status codes, message texts) changes only on purpose, with the
  document updated in the same change.
- **No personal data in the repo**: no home-directory paths, no personal names or
  emails in code, docs or test fixtures.
- **No Docker** is needed to build or test.

## Pull requests

One topic per pull request, with a description of what changed and how it was
verified. Pull requests are merged by maintainers.
