#!/usr/bin/env bash
# Scaffolded by `sakusen init` — user-owned; edit freely (sakusen never
# overwrites it).
#
# Headless Claude Code agent: reads the resolved step prompt from
# $SAKUSEN_PROMPT_FILE, runs claude in one-shot stream-json mode, and pipes the
# NDJSON through claude-stream-format.sh, which prints readable log lines and
# writes the final result text to $SAKUSEN_RESULT_FILE.
#
# When sakusen assigns the step a session ($SAKUSEN_SESSION_ID), a normal run
# starts claude under that id (--session-id) and a run invoked with `--resume`
# as its first argument (the agent's resume_command) continues it (--resume).
# Without the variable neither flag is passed.
set -euo pipefail

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

resume=false
if [[ "${1:-}" == "--resume" ]]; then
  resume=true
  shift
fi

args=(--dangerously-skip-permissions --verbose --output-format stream-json)
# A headless step ends when claude exits; scheduling tools keep it alive waiting for a wakeup.
args+=(--disallowedTools "ScheduleWakeup,CronCreate,CronDelete,RemoteTrigger")
if [[ -n "${SAKUSEN_SESSION_ID:-}" ]]; then
  if $resume; then
    args+=(--resume "$SAKUSEN_SESSION_ID")
  else
    args+=(--session-id "$SAKUSEN_SESSION_ID")
  fi
fi

claude "${args[@]}" -p "$(cat "$SAKUSEN_PROMPT_FILE")" \
  | "$DIR/claude-stream-format.sh"
