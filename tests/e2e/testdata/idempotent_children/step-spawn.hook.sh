#!/usr/bin/env bash
# step-spawn.hook.sh — calls create_tasks_and_wait through `sakusen mcp` with
# the SAME child spec on every run of the spawn step. The first call creates
# the child and suspends the parent; the call on the resume run must return
# that (now completed) child as reused, so the parent does not suspend again.
set -euo pipefail

CAPTURE="$E2E_PROMPT_CAPTURE_DIR"
N=1
while [[ -e "$CAPTURE/call-$N.json" ]]; do
    N=$((N + 1))
done
OUT="$CAPTURE/call-$N.json"
: > "$OUT"

cd "$SAKUSEN_PROJECT_PATH"
{
    printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"e2e","version":"0"}}}'
    printf '%s\n' '{"jsonrpc":"2.0","method":"notifications/initialized"}'
    printf '%s\n' '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_tasks_and_wait","arguments":{"tasks":[{"title":"the child","input":"child task","workflow":"child"}]}}}'
    # Keep stdin open until the tool call has answered.
    for _ in $(seq 100); do
        grep -q '"id":2' "$OUT" && break
        sleep 0.1
    done
} | "$SAKUSEN_E2E_BIN" mcp > "$OUT"

if ! grep -q '"id":2' "$OUT"; then
    echo "step-spawn.hook.sh: no create_tasks_and_wait response" >&2
    exit 1
fi
echo "run $N" >> "$SAKUSEN_WORKTREE/spawn-runs.txt"
