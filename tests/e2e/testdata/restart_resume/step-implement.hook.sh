#!/usr/bin/env bash
# First run: signal the test, then block until it releases us (or ~30s pass)
# so the daemon is stopped or killed mid-step. Later runs return at once.
STARTED="$E2E_PROMPT_CAPTURE_DIR/implement.started"
if [[ -f "$STARTED" ]]; then
    touch resumed.txt
    exit 0
fi
# Let go of the agent's stdout so a cancelled stub is reaped promptly.
exec >/dev/null 2>&1
echo $$ > "$E2E_PROMPT_CAPTURE_DIR/implement.pid"
touch "$STARTED"
for _ in $(seq 150); do
    [[ -f "$E2E_PROMPT_CAPTURE_DIR/release" ]] && exit 0
    sleep 0.2
done
