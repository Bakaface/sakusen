#!/usr/bin/env bash
# Renders the TUI demo GIFs: a fresh sandbox per tape, then vhs.
#
#   SAKUSEN_DEMO_BIN=/abs/path/to/sakusen demo/run.sh [tape...]

set -euo pipefail

cd "$(dirname "$0")/.."

: "${SAKUSEN_DEMO_BIN:?set SAKUSEN_DEMO_BIN to the absolute path of the sakusen binary}"
command -v vhs >/dev/null || { echo "vhs not found: brew install vhs" >&2; exit 1; }

tapes=("$@")
[[ ${#tapes[@]} -gt 0 ]] || tapes=(tour radar task-list task-info submit)

trap 'demo/setup.sh --teardown' EXIT INT TERM

mkdir -p docs/public/demo
status=0
for name in "${tapes[@]}"; do
    tape="demo/tapes/$name.tape"
    [[ -f "$tape" ]] || { echo "no such tape: $tape" >&2; exit 1; }
    gif="docs/public/demo/$name.gif"

    echo "==> $name"
    rm -f "$gif"
    demo/setup.sh >/dev/null
    vhs -q "$tape"
    demo/setup.sh --teardown
    [[ -s "$gif" ]] || { echo "vhs produced no $gif" >&2; exit 1; }

    if command -v gifsicle >/dev/null; then
        gifsicle -O3 --lossy=80 -b "$gif"
    fi
    bytes=$(wc -c < "$gif" | tr -d ' ')
    echo "$gif: $((bytes / 1024)) KB"
    if ((bytes > 3 * 1024 * 1024)); then
        echo "error: $gif is over 3 MB; shorten the clip" >&2
        status=1
    elif ((bytes > 1536 * 1024)); then
        echo "warning: $gif is over 1.5 MB" >&2
    fi
done
exit "$status"
