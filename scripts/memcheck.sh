#!/bin/sh
# Memory footprint check (docs/ARCHITECTURE.md, goal 6): the idle board stays under
# 20 MB of resident memory and `kanbot mcp` under 8 MB.
#
#   scripts/memcheck.sh                 # builds a release binary, then measures
#   KANBOT_BIN=path/to/kanbot scripts/memcheck.sh
#
# IDLE_SECS (default 10), BOARD_MAX_KB (20480), MCP_MAX_KB (8192) override the defaults.
set -eu

IDLE_SECS=${IDLE_SECS:-10}
BOARD_MAX_KB=${BOARD_MAX_KB:-20480}
MCP_MAX_KB=${MCP_MAX_KB:-8192}

if [ -z "${KANBOT_BIN:-}" ]; then
  cargo build --release --quiet
  target_dir=$(cargo metadata --format-version 1 --no-deps |
    sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
  KANBOT_BIN="$target_dir/release/kanbot"
fi
[ -x "$KANBOT_BIN" ] || { echo "memcheck: $KANBOT_BIN is not executable" >&2; exit 2; }

tmp=$(mktemp -d)
board_pid=""
mcp_pid=""
cleanup() {
  exec 3>&- 2>/dev/null || true
  [ -n "$mcp_pid" ] && kill "$mcp_pid" 2>/dev/null || true
  [ -n "$board_pid" ] && kill "$board_pid" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT INT TERM

# A scratch board: own data dir and database, a port nobody uses by default.
port=$((20000 + $$ % 20000))
export KANBAN_DATA_DIR="$tmp/data"
export KANBAN_DB="$tmp/data/tasks.db"
export KANBAN_HOST=127.0.0.1
export KANBAN_PORT=$port
export KANBAN_URL="http://127.0.0.1:$port"

rss_kb() { ps -o rss= -p "$1" | tr -d ' '; }

# Where the memory of a process goes, on Linux: anonymous vs file-backed, and the biggest
# mappings. Printed when a limit is missed, so a CI failure says what grew.
breakdown() {
  [ -r "/proc/$1/smaps" ] || return 0
  echo "  $2:"
  grep -E '^(Rss|Pss_Anon|Pss_File|Anonymous|Private_Dirty|Shared_Clean|Private_Clean):' \
    "/proc/$1/smaps_rollup" | sed 's/^/    /'
  awk '/^[0-9a-f]+-[0-9a-f]+ /{name=$6; if (name=="") name="[anon]"; name=$2 " " name}
       /^Rss:/{rss[name]+=$2}
       END{for (n in rss) if (rss[n] > 0) printf "    %6d KB  %s\n", rss[n], n}' \
    "/proc/$1/smaps" | sort -rn | head -8
}

"$KANBOT_BIN" serve >"$tmp/serve.log" 2>&1 &
board_pid=$!

tries=0
until curl -fs "http://127.0.0.1:$port/api/settings" >/dev/null 2>&1; do
  tries=$((tries + 1))
  if [ "$tries" -gt 100 ] || ! kill -0 "$board_pid" 2>/dev/null; then
    echo "memcheck: the board did not start" >&2
    cat "$tmp/serve.log" >&2
    exit 2
  fi
  sleep 0.1
done
sleep "$IDLE_SECS"
board_kb=$(rss_kb "$board_pid")

# `kanbot mcp`: initialize, then tools/list, over a pipe that stays open while we measure.
mkfifo "$tmp/in"
"$KANBOT_BIN" mcp <"$tmp/in" >"$tmp/mcp.out" 2>"$tmp/mcp.err" &
mcp_pid=$!
exec 3>"$tmp/in"
sleep 0.5
mcp_start_kb=$(rss_kb "$mcp_pid")
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"memcheck","version":"0"}}}' >&3
sleep 1
mcp_init_kb=$(rss_kb "$mcp_pid")
printf '%s\n' '{"jsonrpc":"2.0","method":"notifications/initialized"}' >&3
printf '%s\n' '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' >&3
sleep 2
grep -q '"kanban_list"' "$tmp/mcp.out" || {
  echo "memcheck: tools/list got no answer" >&2
  cat "$tmp/mcp.out" "$tmp/mcp.err" >&2
  exit 2
}
mcp_kb=$(rss_kb "$mcp_pid")

echo "board idle (${IDLE_SECS}s): ${board_kb} KB (limit ${BOARD_MAX_KB} KB)"
echo "kanbot mcp:        ${mcp_kb} KB (limit ${MCP_MAX_KB} KB;" \
  "${mcp_start_kb} KB at start, ${mcp_init_kb} KB after initialize)"

status=0
[ "$board_kb" -le "$BOARD_MAX_KB" ] || { echo "memcheck: the board is over its limit" >&2; status=1; }
[ "$mcp_kb" -le "$MCP_MAX_KB" ] || { echo "memcheck: kanbot mcp is over its limit" >&2; status=1; }
if [ "$status" -ne 0 ] || [ -n "${MEMCHECK_VERBOSE:-}" ]; then
  breakdown "$board_pid" board
  breakdown "$mcp_pid" "kanbot mcp"
fi
exit $status
