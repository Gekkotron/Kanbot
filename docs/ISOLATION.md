# Isolating a worker's worktree in a microVM (evaluation, T-373)

Status: desk evaluation. Nothing was run: Docker is forbidden on the dev Mac, `sbx` is not
installed there, and no VM was booted. Claims below come from the projects' public docs
(read 2026-12-14) and are marked **unverified** where a live test is still needed.

## What we want

A worker (a `claude` session launched by `se` or Orca in `<worktree>`) can today write anywhere
the user can. The goal is to confine every file it changes to its worktree, so a bad run
cannot touch the main checkout, `~/.ssh`, other worktrees or the live `tasks.db`.

What a worker needs from outside its worktree, and so what any sandbox must still allow:

| Need | Today |
|---|---|
| Board API and MCP | `http://127.0.0.1:7777` (host loopback) |
| Git push, `gh` | per-command `GH_TOKEN`, SSH alias |
| Claude auth and usage | host login |
| Build cache | shared `$CARGO_TARGET_DIR` under `~/dev-scratch` |
| Reading the repo | the worktree, plus the main repo's `.git` (worktree link) |

## Option A: Rust microVM crates

crates.io has no single "microvm" crate to adopt. What exists:

- `libkrun` (containers/libkrun, C API; KVM on Linux, Hypervisor.framework on Apple Silicon,
  macOS 14+). The base of the Rust wrappers below.
- `msb_krun`: builder-style Rust API over libkrun.
- `kumoba`: local microVM sandbox daemon with a Rust library.
- `vmrunner`, `krunvm`: test harness and CLI over libkrun.

Findings:

- It is a library, not a product. We would build the guest image, the file sharing (virtio-fs
  of the worktree), the network (gvproxy), credential injection and the lifecycle ourselves.
- The binary calling libkrun must be codesigned with `com.apple.security.hypervisor`; that
  breaks the "`cargo install`, one binary" goal in docs/ARCHITECTURE.md.
- The wrappers are young, single-maintainer crates; the dependency risk is high for a
  binary that promises easy install and low memory.
- Linux guests only: a worker building macOS-specific code would not be tested in it.

Verdict: **no-go** as a built-in feature. Revisit only if `sbx` fails.

## Option B: Docker Sandboxes (`sbx` CLI)

Standalone CLI (Docker Desktop not required). `sbx run claude` starts the agent in a
dedicated microVM with its own kernel and private Docker daemon, syncs a workspace
directory, and routes network through a policy proxy. `sbx mcp` enables MCP servers per
sandbox from a catalog, with credentials in the `sbx` secret store. The older
`docker sandbox` commands are deprecated in its favour.

Fit with Kanbot:

- It maps onto the `Launcher` boundary (`src/ext/launcher.rs`): a third backend,
  `src/ext/sbx_launcher.rs`, spawning `sbx` only through the `Cmd` trait, tested with fakes.
- It runs a VM, not Docker on the host, but it ships with Docker's runtime: whether it
  needs the Docker daemon on the Mac is **unverified**. The repo rule "never run Docker"
  means this must be tested on the GEEKOM mini PC, not here.
- Open questions to settle by a live test: does the sandbox reach the host board at
  `127.0.0.1:7777` (probably only through a gateway name or an allow rule); can it use the
  shared cargo target (probably not: a per-sandbox cache means cold builds); how `git push`
  and `GH_TOKEN` get in; whether the `.git` link of a worktree resolves inside the VM
  (a worktree's `.git` file points to the main repo, which would be outside the sync).
- Workspace "sync" semantics (copy vs mount) decide whether the worker's edits land back
  on the host worktree. Unverified.

Verdict: **conditional go**, as an opt-in per-project launcher after a live spike.

## Recommendation

1. Do not embed a microVM in Kanbot (Option A).
2. Run a live spike of `sbx` on the GEEKOM (Linux) with one throwaway repo, answering the
   five open questions above. This is the follow-up card; it cannot be done on the Mac.
3. If the spike passes, add an `sbx` launcher backend (design spec first, like
   docs/superpowers/specs/2026-12-11-orca-launcher-design.md). If the board's loopback is
   unreachable, expose the API through an allow-listed host name.
4. Meanwhile, the cheap isolation we already have stands: one git worktree per card,
   `no_secrets.rs`, and the PR-only rules in CLAUDE.md.

## Sources

- https://docs.docker.com/ai/sandboxes/ and https://docs.docker.com/reference/cli/sbx/
- https://www.docker.com/blog/why-microvms-the-architecture-behind-docker-sandboxes/
- https://github.com/containers/libkrun
