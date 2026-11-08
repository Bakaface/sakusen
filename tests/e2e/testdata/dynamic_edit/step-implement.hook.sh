#!/usr/bin/env bash
# Holds the step until the test releases this task, recording the agent's PID.
D="$E2E_PROMPT_CAPTURE_DIR"
T="$SAKUSEN_TASK_ID"
echo $$ >> "$D/implement-$T.pid"
touch "$D/implement-$T.started" "edited-$T-$$.txt"
exec >/dev/null 2>&1
for _ in $(seq 600); do
    [[ -f "$D/release-$T" ]] && exit 0
    sleep 0.05
done
