#!/bin/sh
# Update an installed kanbot from this checkout: pull main, build, swap the binary,
# restart the background service and wait for the board to answer.
#
#   scripts/update.sh               pull main, build, install, restart
#   scripts/update.sh --no-pull     build the current checkout as it is
#   scripts/update.sh --no-restart  install the binary, leave the service alone
#   scripts/update.sh --rollback    put back the previous binary and restart
#
# KANBOT_INSTALL_DIR  where kanbot is installed (default: the directory of the kanbot
#                     on PATH, else $HOME/.local/bin)
# KANBOT_PORT         port of the board for the health check (default: 7777)
set -eu

say() { printf 'update: %s\n' "$*"; }
die() {
  printf 'update: %s\n' "$*" >&2
  exit 1
}

pull=1
restart=1
rollback=0
for arg in "$@"; do
  case "$arg" in
    --no-pull) pull=0 ;;
    --no-restart) restart=0 ;;
    --rollback) rollback=1 ;;
    -h | --help)
      sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *) die "unknown option: $arg (see --help)" ;;
  esac
done

install_dir() {
  if [ -n "${KANBOT_INSTALL_DIR:-}" ]; then
    printf '%s' "$KANBOT_INSTALL_DIR"
  elif found=$(command -v kanbot 2>/dev/null) && [ -n "$found" ]; then
    dirname "$found"
  else
    printf '%s/.local/bin' "$HOME"
  fi
}

# Restart the service if it is installed: launchd on macOS, a systemd user unit on Linux.
restart_service() {
  case "$(uname -s)" in
    Darwin)
      plist="$HOME/Library/LaunchAgents/dev.kanbot.serve.plist"
      [ -f "$plist" ] || {
        say "no service installed ($plist); start the new binary yourself"
        return 1
      }
      launchctl kickstart -k "gui/$(id -u)/dev.kanbot.serve"
      ;;
    Linux)
      unit="$HOME/.config/systemd/user/kanbot.service"
      [ -f "$unit" ] || {
        say "no service installed ($unit); start the new binary yourself"
        return 1
      }
      systemctl --user restart kanbot.service
      ;;
    *) die "unsupported OS: $(uname -s)" ;;
  esac
}

# Wait up to 20 s for the board to answer.
wait_for_board() {
  url="http://127.0.0.1:${KANBOT_PORT:-7777}/api/autopilot/status"
  i=0
  while [ "$i" -lt 20 ]; do
    if curl -fsS -o /dev/null "$url" 2>/dev/null; then
      say "board answers at http://127.0.0.1:${KANBOT_PORT:-7777}"
      return 0
    fi
    sleep 1
    i=$((i + 1))
  done
  die "the board does not answer at $url; see the service logs (kanbot service status)"
}

finish() {
  if [ "$restart" -eq 1 ]; then
    if restart_service; then
      wait_for_board
    fi
  else
    say "service not restarted (--no-restart)"
  fi
}

dest=$(install_dir)
bin="$dest/kanbot"

if [ "$rollback" -eq 1 ]; then
  [ -x "$bin.prev" ] || die "no previous binary at $bin.prev"
  cp "$bin.prev" "$bin.new"
  mv -f "$bin.new" "$bin"
  say "rolled back $bin to the previous build"
  finish
  exit 0
fi

command -v cargo >/dev/null 2>&1 || die "cargo is required"
command -v git >/dev/null 2>&1 || die "git is required"
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel) || die "run this from a kanbot checkout"
cd "$root"

# A wrapper (sccache) set in a shell profile but not on this PATH makes cargo fail.
if [ -n "${RUSTC_WRAPPER:-}" ] && ! command -v "$RUSTC_WRAPPER" >/dev/null 2>&1; then
  say "RUSTC_WRAPPER=$RUSTC_WRAPPER is not on PATH; building without it"
  unset RUSTC_WRAPPER
fi

if [ "$pull" -eq 1 ]; then
  branch=$(git rev-parse --abbrev-ref HEAD)
  [ "$branch" = "main" ] || die "on branch $branch, not main: switch to main or pass --no-pull"
  git pull --ff-only --quiet || die "git pull failed: the checkout has diverged from origin/main"
fi
rev=$(git rev-parse --short HEAD)

# Build in a target directory of its own: a shared CARGO_TARGET_DIR is also used by the
# worktrees of agents working on kanbot, and cargo would take their build for this one.
shared=$(cargo metadata --no-deps --format-version 1 |
  sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
[ -n "$shared" ] || die "cargo metadata gave no target directory"
CARGO_TARGET_DIR="$shared/kanbot-update"
export CARGO_TARGET_DIR
say "building $rev"
cargo build --release --locked --quiet
built="$CARGO_TARGET_DIR/release/kanbot"
[ -x "$built" ] || die "no binary at $built after the build"

mkdir -p "$dest"
if [ -x "$bin" ]; then
  cp "$bin" "$bin.prev"
fi
# Copy next to the target, then rename: a running kanbot (a review, an MCP server) keeps
# its old file instead of being overwritten in place.
cp "$built" "$bin.new"
chmod 755 "$bin.new"
mv -f "$bin.new" "$bin"
say "installed $rev at $bin (previous build kept as $bin.prev)"

finish
