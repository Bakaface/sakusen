#!/usr/bin/env bash
# Checks run.sh's and stress.sh's Sakusen-step refusals and run.sh's machine-wide
# lock. Builds nothing and runs no conformance test: every run.sh call stops at
# the missing SAKUSEN_CONFORMANCE_BIN, just past the lock.
set -uo pipefail
suite="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
lock=/tmp/conformance-run.lock
failures=0

fail() { echo "FAIL $1"; failures=$((failures + 1)); }
pass() { echo "ok   $1"; }

# expect NAME RC STDERR_SUBSTRING COMMAND...
expect() {
  local name="$1" want_rc="$2" want="$3" err rc
  shift 3
  err="$("$@" 2>&1 >/dev/null)"
  rc=$?
  if [[ "$rc" == "$want_rc" && "$err" == *"$want"* ]]; then pass "$name"; else fail "$name: rc=$rc stderr=$err"; fi
}

# run.sh outside a step, at full speed, with no binary to test.
local_run() { env -u SAKUSEN_TASK_ID -u CI -u SAKUSEN_CONFORMANCE_BIN CONF_FOREGROUND=1 "$suite/run.sh" "$@"; }
step() { env -u CI -u SAKUSEN_CONFORMANCE_BIN SAKUSEN_TASK_ID=selftest CONF_FOREGROUND=1 "$@"; }

expect "step refuses a full run" 2 "a full run is CI-only" step "$suite/run.sh"
expect "step refuses --shard" 2 "--shard is CI-only" step "$suite/run.sh" --run x --shard 1/8
expect "step refuses --merge" 2 "--merge only merges" step "$suite/run.sh" --merge 8
expect "step refuses stress.sh" 2 "refused inside a Sakusen step" step "$suite/stress.sh"

if [[ -e "$lock" ]]; then
  echo "skip lock checks: $lock exists, a conformance run may be in progress"
  exit $((failures > 0))
fi

holder=""
# Removes only a lock this script planted, never one a real run has taken since.
cleanup() {
  [[ -n "$holder" && "$(cat "$lock/pid" 2>/dev/null)" == "$holder" ]] && rm -rf "$lock"
  [[ -n "$holder" ]] && kill "$holder" 2>/dev/null
  return 0
}
trap cleanup EXIT

sleep 0 &
dead=$!
wait "$dead"
mkdir "$lock" && echo "$dead" > "$lock/pid"
expect "removes a lock whose owner is gone" 2 "removing stale lock of PID $dead" local_run --run x
[[ -e "$lock" ]] && fail "lock left behind after an early exit" || pass "releases the lock on an early exit"

mkdir "$lock"
python3 -c 'import os, sys, time; t = time.time() - 60; os.utime(sys.argv[1], (t, t))' "$lock"
expect "removes an old lock without a PID" 2 "removing stale lock of PID unknown" local_run --run x

sleep 60 &
holder=$!
mkdir "$lock" && echo "$holder" > "$lock/pid"
expect "CI skips the lock" 2 "SAKUSEN_CONFORMANCE_BIN is unset" env -u SAKUSEN_TASK_ID -u SAKUSEN_CONFORMANCE_BIN CI=1 CONF_FOREGROUND=1 "$suite/run.sh" --run x
out="$(mktemp)"
local_run --run x 2>"$out" &
waiter=$!
sleep 3
if kill -0 "$waiter" 2>/dev/null && grep -q "waiting for conformance run PID $holder" "$out"; then
  pass "waits for a live owner"
else
  fail "waits for a live owner: $(cat "$out")"
fi
kill "$holder" 2>/dev/null
wait "$holder" 2>/dev/null
holder=""
wait "$waiter"
rc=$?
if [[ "$rc" == 2 ]] && grep -q "SAKUSEN_CONFORMANCE_BIN is unset" "$out"; then
  pass "proceeds once the owner ends"
else
  fail "proceeds once the owner ends: rc=$rc $(cat "$out")"
fi
rm -f "$out"

echo "guard self-test: $failures failure(s)"
exit $((failures > 0))
