#!/usr/bin/env bash
# First run: start a heartbeat child that appends a line every 200ms, then
# block so the daemon is killed mid-step with the group still running. The
# resumed run records the heartbeat size it sees and returns at once.
DIR="$E2E_PROMPT_CAPTURE_DIR"
if [[ -f "$DIR/work.started" ]]; then
    wc -c < "$DIR/heartbeat" | tr -d ' ' > "$DIR/heartbeat.size-at-resume"
    touch resumed.txt
    exit 0
fi
exec >/dev/null 2>&1
( while :; do echo beat >> "$DIR/heartbeat"; sleep 0.2; done ) &
echo $! > "$DIR/heartbeat.pid"
touch "$DIR/work.started"
sleep 300
