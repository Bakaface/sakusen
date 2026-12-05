#!/usr/bin/env bash
# Load proof: runs the TestHarness_ smoke tests repeatedly while CPU burners and
# a second concurrent harness run hold the machine. Exits 0 only with zero
# failures and zero leaks over at least MIN_ITERATIONS iterations.
set -uo pipefail
if [[ -n "${SAKUSEN_TASK_ID:-}" ]]; then
  echo 'stress: stress.sh runs only by hand; it is refused inside a Sakusen step (CLAUDE.md "Conformance trigger discipline")' >&2
  exit 2
fi
suite="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$suite/../.." && pwd)"
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
export CARGO_TARGET_DIR="$suite/target"
manifest="$suite/Cargo.toml"

ITERATIONS="${STRESS_ITERATIONS:-12}"
MIN_ITERATIONS=10
BUDGET_SECONDS=530
ncpu="$(getconf _NPROCESSORS_ONLN)"
jobs=$((ncpu - 2))
((jobs > 16)) && jobs=16
((jobs < 1)) && jobs=1
jobs="${CONF_JOBS:-$jobs}"

bin="${SAKUSEN_CONFORMANCE_BIN:-}"
if [[ -z "$bin" ]]; then
  echo "stress: SAKUSEN_CONFORMANCE_BIN is unset; build the binary with: cargo build -p sakusen" >&2
  echo "then set SAKUSEN_CONFORMANCE_BIN=$root/target/debug/sakusen" >&2
  exit 2
fi
export SAKUSEN_CONFORMANCE_BIN="$bin"

main_id="s$(printf '%04x' "$RANDOM")"
load_id="l$(printf '%04x' "$RANDOM")"
stop_file="$(mktemp /tmp/stress-stop.XXXXXX)"
rm -f "$stop_file"

cargo build --manifest-path "$manifest" --quiet --bins --tests || exit 2

burners=()
for ((i = 0; i < ncpu; i++)); do
  yes >/dev/null &
  burners+=("$!")
done

(
  while [[ ! -e "$stop_file" ]]; do
    CONF_RUN_ID="$load_id" cargo nextest run --manifest-path "$manifest" \
      --profile stress-load --test harness --test-threads "$jobs" \
      -E 'test(/^TestHarness_/)' >/dev/null 2>&1
  done
) &
load_pid=$!

cleanup() {
  touch "$stop_file"
  ((${#burners[@]})) && kill "${burners[@]}" 2>/dev/null
  wait "$load_pid" 2>/dev/null
  rm -f "$stop_file"
}
trap cleanup EXIT

passed=0
failures=0
for ((iter = 1; iter <= ITERATIONS; iter++)); do
  if ((SECONDS > BUDGET_SECONDS)); then
    echo "stress: time budget reached after $((iter - 1)) iteration(s)"
    break
  fi
  output="$(CONF_RUN_ID="$main_id" cargo nextest run --manifest-path "$manifest" \
    --profile stress --test harness --test-threads "$jobs" \
    -E 'test(/^TestHarness_/)' 2>&1)"
  rc=$?
  if [[ "$rc" -eq 0 ]]; then
    passed=$((passed + 1))
    tail -3 <<<"$output"
  else
    failures=$((failures + 1))
    echo "$output"
    echo "stress: iteration $iter failed (rc=$rc)"
  fi
done

cleanup
trap - EXIT

leaks="$(ps -axww -o pid=,command= | grep -E "/tmp/c(${main_id}|${load_id})-|confc(${main_id}|${load_id})-" | grep -v 'grep -E')"
leak_count=0
if [[ -n "$leaks" ]]; then
  leak_count="$(wc -l <<<"$leaks" | tr -d ' ')"
  echo "stress: leaked processes:" >&2
  echo "$leaks" >&2
  awk '{print $1}' <<<"$leaks" | xargs kill -9 2>/dev/null
fi

# A reaper may still be removing the root of a test that was killed.
if [[ "${CONF_KEEP:-}" != "1" ]]; then
  for _ in {1..100}; do
    { compgen -G "/tmp/c${main_id}-*" || compgen -G "/tmp/c${load_id}-*"; } >/dev/null || break
    sleep 0.1
  done
  roots="$(compgen -G "/tmp/c${main_id}-*"; compgen -G "/tmp/c${load_id}-*")"
  if [[ -n "$roots" ]]; then
    echo "stress: leaked test roots:" >&2
    echo "$roots" >&2
    xargs rm -rf <<<"$roots"
    leak_count=$((leak_count + $(wc -l <<<"$roots")))
  fi
fi

echo "stress: iterations=$((passed + failures)) passed=$passed failures=$failures leaks=$leak_count jobs=$jobs cpus=$ncpu"
if ((failures > 0 || leak_count > 0 || passed + failures < MIN_ITERATIONS)); then
  exit 1
fi
exit 0
