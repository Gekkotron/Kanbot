#!/bin/sh
# Rebuild the screenshots in docs/img/ from a demo board.
#
# Starts `kanbot serve` on a throwaway database and port, fills it with made-up projects and
# cards through the REST API, and captures the pages with headless Chrome. It never opens
# your own board or database. Nothing outside the demo is touched: autopilot stays off and
# skips the demo projects, PATH holds only the system directories so `gh` and `se` are not
# found, and `claude` is a stub that only answers `claude auth status` as logged in. The
# Agents drawer shot (scripts/shot-agents.mjs, which needs Node 22 or later) also shows
# made-up workers and Claude usage, put over the demo's GET /api/agents in the page.
#
#   scripts/screenshots.sh                     # builds a release binary, then captures
#   KANBOT_BIN=path/to/kanbot scripts/screenshots.sh
#
# Environment:
#   KANBOT_BIN   the kanbot binary to run (default: a release build of this checkout)
#   CHROME       a Chrome or Chromium binary (default: the usual macOS and Linux names)
#   DEMO_PORT    the port of the demo board (default 7790)
#   OUT_DIR      where the PNG files go (default docs/img)
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT_DIR=${OUT_DIR:-$ROOT/docs/img}
DEMO_PORT=${DEMO_PORT:-7790}
URL="http://127.0.0.1:$DEMO_PORT"

die() { echo "screenshots: $*" >&2; exit 1; }

if [ -z "${KANBOT_BIN:-}" ]; then
  (cd "$ROOT" && cargo build --release --quiet)
  target_dir=$(cd "$ROOT" && cargo metadata --format-version 1 --no-deps |
    sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
  KANBOT_BIN="$target_dir/release/kanbot"
fi
[ -x "$KANBOT_BIN" ] || die "$KANBOT_BIN is not executable: set KANBOT_BIN"
case $KANBOT_BIN in /*) ;; *) KANBOT_BIN=$(pwd)/$KANBOT_BIN ;; esac

find_chrome() {
  for c in "${CHROME:-}" \
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "/Applications/Chromium.app/Contents/MacOS/Chromium" \
    google-chrome google-chrome-stable chromium chromium-browser; do
    [ -n "$c" ] || continue
    if [ -x "$c" ]; then echo "$c"; return; fi
    if command -v "$c" >/dev/null 2>&1; then command -v "$c"; return; fi
  done
}
CHROME_BIN=$(find_chrome)
[ -n "$CHROME_BIN" ] || die "Chrome not found: set CHROME"
command -v node >/dev/null 2>&1 || die "node not found: the Agents drawer shot needs Node 22 or later"

if curl -s -o /dev/null "$URL/"; then die "port $DEMO_PORT is busy: set DEMO_PORT"; fi

TMP=$(mktemp -d)
SERVER_PID=
cleanup() {
  [ -n "$SERVER_PID" ] && kill "$SERVER_PID" 2>/dev/null || true
  rm -rf "$TMP"
}
trap cleanup EXIT INT TERM

mkdir -p "$TMP/home" "$TMP/data" "$OUT_DIR"
printf '#!/bin/sh\necho %s\n' "'{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}'" >"$TMP/claude"
chmod +x "$TMP/claude"
env -i HOME="$TMP/home" PATH=/usr/bin:/bin CLAUDE_BIN="$TMP/claude" \
  KANBAN_AUTOPILOT_EXCLUDE=webshop,mobile-app,docs-site \
  KANBAN_DB="$TMP/tasks.db" KANBAN_DATA_DIR="$TMP/data" KANBAN_PORT="$DEMO_PORT" \
  KANBAN_DEFAULT_PROJECT_ID=webshop KANBAN_DEFAULT_PROJECT_NAME=Webshop \
  KANBAN_DEFAULT_PROJECT_COLOR="#2F6FEB" \
  "$KANBOT_BIN" serve >"$TMP/serve.log" 2>&1 &
SERVER_PID=$!

i=0
until curl -fs -o /dev/null "$URL/api/projects"; do
  i=$((i + 1))
  [ "$i" -lt 100 ] || { cat "$TMP/serve.log" >&2; die "the demo board did not start"; }
  sleep 0.1
done

# --- seed --------------------------------------------------------------------------------

# call METHOD PATH [JSON] [ACTOR]
call() {
  curl -fsS -o /dev/null -X "$1" "$URL$2" \
    -H "Content-Type: application/json" -H "X-Kanban-Actor: ${4:-user}" \
    ${3:+--data "$3"} || die "$1 $2 failed"
}

# Ids are T-001, T-002 ... in creation order (one counter for every project).
N=0
LAST=
# card PROJECT TITLE PRIORITY SIZE [ASSIGNEE] [EXTRA_JSON]
card() {
  N=$((N + 1))
  LAST=$(printf 'T-%03d' "$N")
  who=null
  [ -z "${5:-}" ] || who="\"$5\""
  call POST /api/tasks "{\"project_id\":\"$1\",\"title\":\"$2\",\"priority\":\"$3\",\"size\":\"$4\",\"assignee\":$who${6:+,$6}}"
}
# move STATUS [COMMENT] [ACTOR]
move() { call POST "/api/tasks/$LAST/move" "{\"to_status\":\"$1\"${2:+,\"comment\":\"$2\"}}" "${3:-user}"; }
comment() { call POST "/api/tasks/$LAST/comment" "{\"text\":\"$1\"}" "${2:-user}"; }
# agent STATE CI [PR_NUMBER] [DETAIL]
agent() {
  call PUT "/api/tasks/$LAST/agent-status" "{\"state\":\"$1\",\"ci\":\"$2\",\"worktree\":\"kb-$(echo "$LAST" | tr '[:upper:]' '[:lower:]')\"${3:+,\"pr_number\":$3,\"pr_url\":\"https://github.com/example/webshop/pull/$3\"}${4:+,\"detail\":\"$4\"}}" "claude:$LAST"
}

call PATCH /api/projects/webshop '{"description":"Storefront, checkout and admin for a small online shop.","goal":"Ship one-click checkout before the holiday sale.","max_workers":3}'
call POST /api/projects '{"id":"mobile-app","name":"Mobile app","color":"#E8590C"}'
call POST /api/projects '{"id":"docs-site","name":"Docs site","color":"#2B8A3E"}'

DOUBLE_CHARGE_DESC='A customer is charged twice when the payment provider times out and the checkout retries.\n\n- Send an idempotency key with every charge request.\n- Reuse the key when the checkout retries the same order.'
DOUBLE_CHARGE_ACC='- A retried payment for one order creates one charge.\n- A test covers the timeout and retry path.\n- The order page shows one payment line.'

card webshop "Dark mode for the checkout page" low S
card webshop "Export orders as CSV from the admin" normal M
card webshop "Rate-limit the public search API" high M
card webshop "Add Apple Pay to the checkout" high L
move approved
card webshop "Cache product thumbnails on the CDN" normal M
move approved
card webshop "Split the orders service out of the monolith" normal XL claude
move analyst "Reading the order code paths before writing a plan." "claude:$LAST"
agent working none
card webshop "Fix double charge on retried payments" critical M claude \
  "\"description\":\"$DOUBLE_CHARGE_DESC\",\"acceptance\":\"$DOUBLE_CHARGE_ACC\",\"links\":[{\"type\":\"pr\",\"value\":\"https://github.com/example/webshop/pull/128\"}]"
DOUBLE_CHARGE=$LAST
move approved
move analyst "Plan: add an idempotency key to the charge call, store it on the order, reuse it on retry." "claude:$LAST"
move in_progress "Tests first: a timeout followed by a retry must create one charge." "claude:$LAST"
comment "Pushed the fix and opened PR #128; CI is running." "claude:$LAST"
agent working pending 128
card webshop "Paginate the admin order list" normal S claude
move in_progress "" "claude:$LAST"
agent question none "" "Should a page show 25 or 50 orders?"
card webshop "Shareable wishlist links" normal M claude
move testing "PR #121 is green: ready for review." "claude:$LAST"
agent idle success 121
card webshop "Send order emails in German" low S codex
move testing "PR #124 opened." "codex:$LAST"
agent idle failure 124
card webshop "New onboarding tour" normal M design
move uat "Ready to try on staging."
card webshop "Upgrade the database to Postgres 17" high L claude
move "done" "Merged PR #117 after review."
card webshop "Password reset emails land in spam" high S claude
move "done" "Merged PR #119."
card webshop "Send invoices to the accounting tool" normal M claude \
  '"external_blocker":"Waiting for API keys from accounting"'
move blocked "The accounting sandbox is down until Monday; the API keys are still missing." "claude:$LAST"
card webshop "Import coupons from the old shop" low M
move cancelled "The old coupons expire before the launch."

card mobile-app "Push notification when an order ships" high M claude
move in_progress "" "claude:$LAST"
agent working pending 42
card mobile-app "Offline cart" normal L
card mobile-app "App Store screenshots" low S design
move approved
card docs-site "Document the checkout API" normal M
card docs-site "Search box on every page" low S
move "done"

# --- capture -----------------------------------------------------------------------------

shot() { # FILE WIDTH HEIGHT PATH
  "$CHROME_BIN" --headless=new --disable-gpu --hide-scrollbars --no-first-run \
    --no-default-browser-check --user-data-dir="$TMP/chrome" \
    --force-device-scale-factor=2 --window-size="$2,$3" --virtual-time-budget=8000 \
    --screenshot="$OUT_DIR/$1" "$URL$4" >/dev/null 2>&1 || die "capture of $1 failed"
  echo "wrote $OUT_DIR/$1"
}

shot board-light.png 1920 760 "/p/webshop?theme=light&profile=standard"
shot board-dark.png 1920 760 "/p/webshop?theme=dark&profile=standard"
shot card-detail.png 1600 1000 "/p/webshop/t/$DOUBLE_CHARGE?theme=light&profile=standard"
shot board-horizon.png 1600 640 "/p/webshop?theme=dark&profile=horizon"
shot board-cyberpunk.png 1600 640 "/p/webshop?theme=dark&profile=cyberpunk"
node "$ROOT/scripts/shot-agents.mjs" "$CHROME_BIN" "$URL/p/webshop?theme=light&profile=standard" \
  "$OUT_DIR/agents-usage.png" 1200 880 "$TMP/chrome-agents" || die "capture of agents-usage.png failed"
