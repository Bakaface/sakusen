#!/usr/bin/env bash
# Stub agent command that fails with an API overload error for task
# $E2E_FLAKY_FAIL_TASK and succeeds for every other task.
#   E2E_FLAKY_MODE=once    fail only the first run, then succeed
#   E2E_FLAKY_MODE=always  fail every run
# With E2E_FLAKY_WRITE set, a failing run first writes interrupted.txt and a
# succeeding run records the worktree's HEAD subject and status under
# $E2E_COUNTER_DIR (observed-head / observed-status).
# Runs are counted per task under $E2E_COUNTER_DIR.
set -euo pipefail
TIMESTAMP=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
PURPOSE="${SAKUSEN_PURPOSE:-step}"
STEP="${SAKUSEN_STEP:-}"
if [[ -n "${SAKUSEN_E2E_LOG:-}" ]]; then
    printf '%s\t%s\t%s\t%s\t\n' "$TIMESTAMP" "$PURPOSE" "$(pwd)" "$STEP" >> "$SAKUSEN_E2E_LOG"
fi

COUNTER="$E2E_COUNTER_DIR/count-$SAKUSEN_TASK_ID"
COUNT=0
if [[ -f "$COUNTER" ]]; then
    COUNT=$(cat "$COUNTER")
fi
echo $((COUNT + 1)) > "$COUNTER"

FAIL=0
if [[ "$SAKUSEN_TASK_ID" == "${E2E_FLAKY_FAIL_TASK:-}" ]]; then
    case "${E2E_FLAKY_MODE:-}" in
        once) [[ "$COUNT" -eq 0 ]] && FAIL=1 ;;
        always) FAIL=1 ;;
    esac
fi

if [[ -n "${E2E_FLAKY_WRITE:-}" ]]; then
    if [[ "$FAIL" -eq 1 ]]; then
        echo interrupted > "$SAKUSEN_WORKTREE/interrupted.txt"
    else
        git -C "$SAKUSEN_WORKTREE" log -1 --format=%s > "$E2E_COUNTER_DIR/observed-head"
        git -C "$SAKUSEN_WORKTREE" status --porcelain > "$E2E_COUNTER_DIR/observed-status"
    fi
fi

if [[ "$FAIL" -eq 1 ]]; then
    ERR='API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}'
    echo "$ERR"
    echo "$ERR" >&2
    exit 1
fi

echo "done $COUNT" > "$SAKUSEN_RESULT_FILE"
echo "done $COUNT"
