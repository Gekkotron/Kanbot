#!/bin/sh
# CLAUDE.md: no source file over about 400 lines. Fails when a Rust file under src/, or a
# script, page, partial or stylesheet under static/ (vendored code aside) is longer than
# LINECOUNT_MAX (420 by default).
set -eu

max="${LINECOUNT_MAX:-420}"
cd "$(dirname "$0")/.."

over=$(find src static -type f \( -name '*.rs' -o -name '*.js' -o -name '*.html' -o -name '*.css' \) \
    ! -path 'static/vendor/*' -exec wc -l {} + |
    awk -v max="$max" '$2 != "total" && $1 > max { print "  " $2 ": " $1 " lines" }')

if [ -n "$over" ]; then
    echo "Files over $max lines; split them by responsibility:"
    echo "$over"
    exit 1
fi
echo "No source file over $max lines."
