#!/bin/sh
# Footprint check (docs/ARCHITECTURE.md, goal 6), on a throwaway board:
#   - the idle board stays under 20 MB of resident memory and under 1% of one core on
#     average over the idle window (its CPU time across IDLE_SECS, nothing asking it
#     anything);
#   - `kanbot mcp` stays under 8 MB after initialize and tools/list;
#   - the review runner (`kanbot review <card> button`) stays under 10 MB at its peak, from
#     its start until it waits on `claude`. It reviews a Testing card of a scratch project
#     (a local git repo) with stub `gh` and `claude` scripts: the stub `claude` sleeps, and
#     only the runner is measured. Linux reads the kernel's high-water mark (VmHWM); macOS
#     has none, so the runner's RSS is sampled every 0.1 s over the run and the maximum kept.
#
#   scripts/memcheck.sh                 # builds a release binary, then measures
#   KANBOT_BIN=path/to/kanbot scripts/memcheck.sh
#
# Overrides: IDLE_SECS (default 10), BOARD_MAX_KB (20480), BOARD_MAX_CPU_PCT (1, decimals
# allowed), MCP_MAX_KB (8192), REVIEW_MAX_KB (10240). MEMCHECK_VERBOSE=1 prints the memory
# breakdown (Linux) even when every limit holds.
set -eu

IDLE_SECS=${IDLE_SECS:-10}
BOARD_MAX_KB=${BOARD_MAX_KB:-20480}
BOARD_MAX_CPU_PCT=${BOARD_MAX_CPU_PCT:-1}
MCP_MAX_KB=${MCP_MAX_KB:-8192}
REVIEW_MAX_KB=${REVIEW_MAX_KB:-10240}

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
review_pid=""
# shellcheck disable=SC2329 # run by the trap below
cleanup() {
  exec 3>&- 2>/dev/null || true
  [ -n "$mcp_pid" ] && kill "$mcp_pid" 2>/dev/null || true
  # The runner first: with its `claude` gone it would go on and block the card.
  [ -n "$review_pid" ] && kill "$review_pid" 2>/dev/null || true
  [ -s "$tmp/claude.pid" ] && kill "$(cat "$tmp/claude.pid")" 2>/dev/null || true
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

# Peak resident memory of a process since it started, in KB, on Linux (VmHWM); empty
# elsewhere.
hwm_kb() {
  [ -r "/proc/$1/status" ] || return 0
  awk '/^VmHWM:/ { print $2 }' "/proc/$1/status"
}

# CPU time (user + system) of a process so far, in hundredths of a second. Linux: from
# /proc (clock ticks; `ps -o time` only has whole seconds there). macOS: `ps -o time`,
# `[[dd-]hh:]mm:ss.cc`.
cpu_cs() {
  if [ -r "/proc/$1/stat" ]; then
    # Fields 14 and 15 (utime, stime); after "pid (comm) " they are $12 and $13.
    sed 's/^.*) //' "/proc/$1/stat" |
      awk -v hz="$(getconf CLK_TCK)" '{ printf "%d\n", ($12 + $13) * 100 / hz }'
  else
    ps -o time= -p "$1" | awk '{
      t = $1; d = 0
      if (index(t, "-")) { split(t, a, "-"); d = a[1]; t = a[2] }
      n = split(t, p, ":"); s = 0
      for (i = 1; i <= n; i++) s = s * 60 + p[i]
      printf "%d\n", (s + d * 86400) * 100 + 0.5
    }'
  fi
}

# POST a JSON body to the scratch board; the response on stdout.
post() {
  curl -fsS -X POST -H 'Content-Type: application/json' -H 'X-Kanban-Actor: memcheck' \
    --data "$2" "http://127.0.0.1:$port$1"
}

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
board_cpu0=$(cpu_cs "$board_pid")
sleep "$IDLE_SECS"
board_cpu_cs=$(($(cpu_cs "$board_pid") - board_cpu0))
board_kb=$(rss_kb "$board_pid")
# Average CPU over the idle window, in percent of one core.
board_cpu_pct=$(awk -v cs="$board_cpu_cs" -v s="$IDLE_SECS" 'BEGIN { printf "%.2f", cs / s }')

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

# The review runner: a scratch project whose origin is itself, with a `feat` branch, and a
# Testing card with a PR on it. The stub `gh` reports that PR open, mergeable and green, so
# the runner checks the branch out and starts the review: the stub `claude` then records
# its pid and sleeps until we are done.
repo="$tmp/repo"
git init -q "$repo"
git -C "$repo" -c user.name=memcheck -c user.email=memcheck@example.invalid \
  commit -q --allow-empty -m memcheck
git -C "$repo" branch feat
git -C "$repo" remote add origin "$repo"
head_sha=$(git -C "$repo" rev-parse feat)
pr_url="https://github.com/memcheck/repo/pull/1"

mkdir "$tmp/bin"
cat >"$tmp/bin/gh" <<EOF
#!/bin/sh
case "\$1 \$2" in
  "auth token") echo memcheck-token ;;
  "pr view") echo '{"number":1,"state":"OPEN","isDraft":false,"headRefName":"feat","headRefOid":"$head_sha","baseRefName":"main","mergeable":"MERGEABLE","url":"$pr_url","files":[],"changedFiles":0}' ;;
  "pr checks") echo '[{"name":"ci","state":"SUCCESS","bucket":"pass"}]' ;;
  api\ *) echo '{"allow_merge_commit":true,"allow_squash_merge":true}' ;;
  *) echo "memcheck stub gh: unexpected: \$*" >&2; exit 1 ;;
esac
EOF
cat >"$tmp/bin/claude" <<EOF
#!/bin/sh
echo \$\$ >"$tmp/claude.pid"
exec sleep 600
EOF
chmod +x "$tmp/bin/gh" "$tmp/bin/claude"

post /api/projects "{\"id\":\"memcheck\",\"name\":\"memcheck\",\"path\":\"$repo\"}" >/dev/null
card=$(post /api/tasks "{\"title\":\"memcheck\",\"status\":\"testing\",\"project_id\":\"memcheck\",\"links\":[{\"type\":\"pr\",\"value\":\"$pr_url\"}]}" |
  sed -n 's/^{"id":"\([^"]*\)".*/\1/p')
[ -n "$card" ] || { echo "memcheck: could not create the review card" >&2; exit 2; }

# The runner's fetch and push allow no `file` transport (docs/BEHAVIOR.md, A.2.3 step 7);
# GIT_ALLOW_PROTOCOL, which repo config cannot set, lets them reach this local origin.
PATH="$tmp/bin:$PATH" CLAUDE_BIN="$tmp/bin/claude" KANBAN_GH_USER=memcheck \
  GIT_ALLOW_PROTOCOL=file KANBAN_GIT_NAME=memcheck KANBAN_GIT_EMAIL=memcheck@example.invalid \
  "$KANBOT_BIN" review "$card" button >"$tmp/review.log" 2>&1 &
review_pid=$!

# Where there is no VmHWM: the largest RSS sampled so far, and how many samples.
review_max_kb=0
review_samples=0
sample_review() {
  kb=$(rss_kb "$review_pid")
  [ -n "$kb" ] || return 0
  review_samples=$((review_samples + 1))
  [ "$kb" -le "$review_max_kb" ] || review_max_kb=$kb
}

tries=0
until [ -s "$tmp/claude.pid" ]; do
  sample_review
  tries=$((tries + 1))
  if [ "$tries" -gt 300 ] || ! kill -0 "$review_pid" 2>/dev/null; then
    echo "memcheck: the review runner did not reach claude" >&2
    cat "$tmp/review.log" >&2
    find "$KANBAN_DATA_DIR/runs" -name runner.log -exec cat {} + >&2 2>/dev/null || true
    curl -fsS "http://127.0.0.1:$port/api/tasks/$card" >&2 || true
    exit 2
  fi
  sleep 0.1
done
# One more second, in case the runner still grows while it waits.
i=0
while [ "$i" -lt 10 ]; do
  sample_review
  sleep 0.1
  i=$((i + 1))
done
kill -0 "$review_pid" 2>/dev/null || {
  echo "memcheck: the review runner exited while it should wait on claude" >&2
  cat "$tmp/review.log" >&2
  exit 2
}
# Read just before the runner is stopped (cleanup), so the peak covers the whole run.
review_kb=$(hwm_kb "$review_pid")
if [ -n "$review_kb" ]; then
  review_how="peak (VmHWM) up to waiting on claude"
else
  review_kb=$review_max_kb
  review_how="largest of $review_samples samples up to waiting on claude"
fi

echo "board idle (${IDLE_SECS}s): ${board_kb} KB (limit ${BOARD_MAX_KB} KB)," \
  "CPU ${board_cpu_pct}% (limit ${BOARD_MAX_CPU_PCT}%; ${board_cpu_cs} cs)"
echo "kanbot mcp:        ${mcp_kb} KB (limit ${MCP_MAX_KB} KB;" \
  "${mcp_start_kb} KB at start, ${mcp_init_kb} KB after initialize)"
echo "review runner:     ${review_kb} KB (limit ${REVIEW_MAX_KB} KB; ${review_how})"

status=0
[ "$board_kb" -le "$BOARD_MAX_KB" ] || { echo "memcheck: the board is over its limit" >&2; status=1; }
awk -v p="$board_cpu_pct" -v m="$BOARD_MAX_CPU_PCT" 'BEGIN { exit !(p <= m) }' ||
  { echo "memcheck: the idle board uses too much CPU" >&2; status=1; }
[ "$mcp_kb" -le "$MCP_MAX_KB" ] || { echo "memcheck: kanbot mcp is over its limit" >&2; status=1; }
[ "$review_kb" -le "$REVIEW_MAX_KB" ] ||
  { echo "memcheck: the review runner is over its limit" >&2; status=1; }
if [ "$status" -ne 0 ] || [ -n "${MEMCHECK_VERBOSE:-}" ]; then
  breakdown "$board_pid" board
  breakdown "$mcp_pid" "kanbot mcp"
  breakdown "$review_pid" "review runner"
fi
exit $status
