#!/usr/bin/env bash
# Stub headless agent whose first run hangs silently (until the step's idle
# or wall-clock timeout stops it) and every later run succeeds. Logs each
# call to $SAKUSEN_E2E_LOG in stub-agent.sh's format (SAKUSEN_*/E2E_* env pairs included) and captures
# each prompt as prompt-<task>-<step>.txt (latest) and
# prompt-<task>-<step>-<n>.txt (per call). Runs are counted under
# $E2E_COUNTER_DIR.
set -euo pipefail
TIMESTAMP=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
PURPOSE="${SAKUSEN_PURPOSE:-step}"
STEP="${SAKUSEN_STEP:-}"
TASK="${SAKUSEN_TASK_ID:-0}"
if [[ -n "${SAKUSEN_E2E_LOG:-}" ]]; then
    ENV_PAIRS=""
    for var in $(env | grep -E '^(SAKUSEN|E2E)_' | cut -d= -f1); do
        val="${!var:-}"
        val="${val//$'\n'/ }"
        ENV_PAIRS="${ENV_PAIRS}${var}=${val}|"
    done
    printf '%s\t%s\t%s\t%s\t%s\n' "$TIMESTAMP" "$PURPOSE" "$(pwd)" "$STEP" "${ENV_PAIRS%|}" >> "$SAKUSEN_E2E_LOG"
fi

COUNTER="$E2E_COUNTER_DIR/count-$TASK"
COUNT=0
if [[ -f "$COUNTER" ]]; then
    COUNT=$(cat "$COUNTER")
fi
echo $((COUNT + 1)) > "$COUNTER"

if [[ -n "${E2E_PROMPT_CAPTURE_DIR:-}" && -f "${SAKUSEN_PROMPT_FILE:-}" ]]; then
    cp "$SAKUSEN_PROMPT_FILE" "$E2E_PROMPT_CAPTURE_DIR/prompt-$TASK-$STEP.txt"
    cp "$SAKUSEN_PROMPT_FILE" "$E2E_PROMPT_CAPTURE_DIR/prompt-$TASK-$STEP-$((COUNT + 1)).txt"
fi

if [[ "$COUNT" -eq 0 ]]; then
    exec >/dev/null 2>&1
    sleep 60
    exit 0
fi

echo "done $COUNT" > "$SAKUSEN_RESULT_FILE"
echo "done $COUNT"
