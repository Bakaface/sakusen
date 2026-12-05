#!/usr/bin/env bash
# Runs the conformance suite.
#   tests/conformance/run.sh [--run REGEX] [--binaries a,b] [--shard I/N] [--merge N] [--tui-layout]
# The binary under test is $SAKUSEN_CONFORMANCE_BIN, built with:
#   cargo build -p sakusen
# CONF_JOBS overrides the default parallelism of 2. CONF_RESULTS_DIR (absolute)
# gives a run its own results and JUnit files; CONF_NEXTEST_PROFILE overrides the
# nextest profile. On macOS the run is confined to efficiency cores with low I/O
# priority, so the machine stays usable; CONF_FOREGROUND=1 runs it at full speed.
# Inside a Sakusen step ($SAKUSEN_TASK_ID set) only a targeted selection (--run,
# --binaries or --tui-layout) of at most TASK_SELECTION_CAP tests may run.
# Outside CI, one run at a time holds a machine-wide lock; others wait for it.
set -euo pipefail
# Max tests a Sakusen step may select.
TASK_SELECTION_CAP=40
if [[ -z "${CONF_FOREGROUND:-}" && -z "${CONF_BACKGROUNDED:-}" ]] && command -v taskpolicy >/dev/null 2>&1; then
  export CONF_BACKGROUNDED=1
  exec taskpolicy -b "$0" "$@"
fi
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
suite="$root/tests/conformance"
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
export CARGO_TARGET_DIR="$suite/target"

run_regex=""
binaries=""
shard=""
merge=""
tui_layout=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --run)
      [[ $# -ge 2 ]] || { echo "conformance: --run needs a regex" >&2; exit 2; }
      run_regex="$2"
      shift 2
      ;;
    --binaries)
      [[ $# -ge 2 && "$2" =~ ^[a-z0-9_]+(,[a-z0-9_]+)*$ ]] || { echo "conformance: --binaries needs comma-separated test binary names" >&2; exit 2; }
      binaries="$2"
      shift 2
      ;;
    --shard)
      [[ $# -ge 2 && "$2" =~ ^[0-9]+/[0-9]+$ ]] || { echo "conformance: --shard needs I/N" >&2; exit 2; }
      shard="$2"
      shift 2
      ;;
    --merge)
      [[ $# -ge 2 && "$2" =~ ^[0-9]+$ ]] || { echo "conformance: --merge needs N" >&2; exit 2; }
      merge="$2"
      shift 2
      ;;
    --tui-layout)
      tui_layout=1
      shift
      ;;
    *)
      echo "usage: tests/conformance/run.sh [--run REGEX] [--binaries a,b] [--shard I/N] [--merge N] [--tui-layout]" >&2
      exit 2
      ;;
  esac
done

if [[ -n "${SAKUSEN_TASK_ID:-}" ]]; then
  if [[ -n "$shard" ]]; then
    echo 'conformance: --shard is CI-only; inside a Sakusen step run a targeted selection (--run or --binaries); see CLAUDE.md "Conformance trigger discipline"' >&2
    exit 2
  fi
  if [[ -n "$merge" ]]; then
    echo "conformance: --merge only merges a human's local shards; inside a Sakusen step run a targeted selection (--run or --binaries); see CLAUDE.md \"Conformance trigger discipline\"" >&2
    exit 2
  fi
  if [[ -z "$run_regex" && -z "$binaries" && -z "$tui_layout" ]]; then
    echo 'conformance: a full run is CI-only; inside a Sakusen step pass --run REGEX or --binaries a,b; see CLAUDE.md "Conformance trigger discipline"' >&2
    exit 2
  fi
fi

manifest="$suite/Cargo.toml"
results="${CONF_RESULTS_DIR:-$suite/.results}"
[[ "$results" == /* ]] || { echo "conformance: CONF_RESULTS_DIR must be absolute" >&2; exit 2; }
profile="${CONF_NEXTEST_PROFILE:-conformance}"
report="$CARGO_TARGET_DIR/debug/report"

if [[ -n "$merge" ]]; then
  cargo build --manifest-path "$manifest" --quiet --bin report
  exec "$report" --merge "$merge" --dir "$results" --out "$results/latest.json"
fi

# /tmp, not $TMPDIR: on macOS $TMPDIR is per-user, so it would not be machine-wide.
lock=/tmp/conformance-run.lock
lock_mtime() {
  stat -c %Y "$lock" 2>/dev/null || stat -f %m "$lock" 2>/dev/null || date +%s
}
release_lock() {
  [[ "$(cat "$lock/pid" 2>/dev/null)" == "$$" ]] && rm -rf "$lock"
  return 0
}
# A stale lock is removed only while it still holds what was judged stale, which
# narrows, but does not close, the window in which two waiters both judge it
# stale and one removes the lock the other has just taken.
take_lock() {
  local waiting="" owner stale mtime
  while true; do
    if mkdir "$lock" 2>/dev/null; then
      echo "$$" > "$lock/pid"
      trap release_lock EXIT
      trap 'exit 130' INT
      trap 'exit 143' TERM
      return
    fi
    owner="$(cat "$lock/pid" 2>/dev/null || true)"
    if [[ -n "$owner" ]]; then
      # ps, not kill -0: kill -0 fails on a live process of another user.
      ps -p "$owner" >/dev/null 2>&1 && stale="" || stale=1
    else
      # No PID: a crash between mkdir and the write, once the lock is old enough.
      mtime="$(lock_mtime)"
      (( $(date +%s) - mtime > 10 )) && stale=1 || stale=""
    fi
    if [[ -n "$stale" ]]; then
      if [[ "$(cat "$lock/pid" 2>/dev/null || true)" == "$owner" ]] \
        && [[ -n "$owner" || "$(lock_mtime)" == "$mtime" ]]; then
        echo "conformance: removing stale lock of PID ${owner:-unknown} ($lock)" >&2
        rm -rf "$lock"
      fi
      continue
    fi
    if [[ -z "$waiting" ]]; then
      echo "conformance: waiting for conformance run PID ${owner:-unknown} to finish (lock $lock)" >&2
      waiting=1
    fi
    sleep 2
  done
}
[[ -n "${CI:-}" ]] || take_lock

if ! command -v cargo-nextest >/dev/null 2>&1; then
  echo "conformance: cargo-nextest not found; run: cargo install cargo-nextest --locked" >&2
  exit 2
fi

bin="${SAKUSEN_CONFORMANCE_BIN:-}"
if [[ -z "$bin" ]]; then
  echo "conformance: SAKUSEN_CONFORMANCE_BIN is unset; build the binary with: cargo build -p sakusen" >&2
  echo "then set SAKUSEN_CONFORMANCE_BIN=$root/target/debug/sakusen" >&2
  exit 2
fi
if [[ ! -x "$bin" ]]; then
  echo "conformance: binary not found or not executable: $bin" >&2
  exit 2
fi
bin="$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")"
export SAKUSEN_CONFORMANCE_BIN="$bin"

run_id="$(printf '%04x%02x' "$RANDOM" "$((RANDOM % 256))")"
export CONF_RUN_ID="$run_id"

# Local runs share the machine with the developer, so they default to 2
# parallel tests; CI sets CONF_JOBS for its runners.
jobs="${CONF_JOBS:-2}"

# One expression: nextest ORs several -E flags, which would undo the exclusion.
# nextest rejects a filter naming a binary that does not exist.
filter="all()"
[[ -f "$suite/tests/tui_layout.rs" ]] && filter="not binary(tui_layout)"
out="$results/latest.json"
report_args=(--binary "$bin")
if [[ -n "$tui_layout" ]]; then
  [[ -f "$suite/tests/tui_layout.rs" ]] || { echo "conformance: tests/tui_layout.rs does not exist" >&2; exit 2; }
  filter="binary(tui_layout)"
  out="$results/tui-layout.json"
  report_args+=(--partial)
fi
if [[ -n "$run_regex" ]]; then
  filter="($filter) and test(/${run_regex//\//\\/}/)"
  report_args+=(--partial)
fi
if [[ -n "$binaries" ]]; then
  [[ -z "$tui_layout" ]] || { echo "conformance: --binaries cannot be combined with --tui-layout" >&2; exit 2; }
  binary_set="binary(${binaries//,/) | binary(})"
  filter="($filter) and ($binary_set)"
  report_args+=(--partial)
fi
selection=(--profile "$profile" --test '*' -E "$filter")
if [[ -n "$shard" ]]; then
  [[ -z "$tui_layout" ]] || { echo "conformance: --tui-layout cannot be combined with --shard" >&2; exit 2; }
  selection+=(--partition "hash:$shard")
  out="$results/shard-${shard%/*}-of-${shard#*/}.json"
  report_args+=(--partial)
fi

mkdir -p "$results"
junit="$CARGO_TARGET_DIR/nextest/$profile/junit.xml"
if [[ -n "${CONF_RESULTS_DIR:-}" ]]; then
  # A store dir of its own keeps this run's JUnit from colliding with other runs.
  { printf '[store]\ndir = "%s/nextest"\n\n' "$results"; cat "$suite/.config/nextest.toml"; } > "$results/nextest.toml"
  selection+=(--config-file "$results/nextest.toml")
  junit="$results/nextest/$profile/junit.xml"
fi
cargo build --manifest-path "$manifest" --quiet --bins --tests
expected="$results/expected-$run_id.json"
cargo nextest list --manifest-path "$manifest" "${selection[@]}" --message-format json > "$expected"
if [[ -n "${SAKUSEN_TASK_ID:-}" ]]; then
  count="$("$report" --count-expected "$expected")"
  if ((count > TASK_SELECTION_CAP)); then
    rm -f "$expected"
    echo "conformance: selection holds $count tests, over the cap of $TASK_SELECTION_CAP for a Sakusen step; narrow --run/--binaries (CLAUDE.md \"Conformance trigger discipline\")" >&2
    exit 2
  fi
fi

rm -f "$junit"
# A failing test makes nextest exit nonzero; the report decides the verdict.
set +e
cargo nextest run --manifest-path "$manifest" "${selection[@]}" \
  --test-threads "$jobs" --no-tests=pass
"$report" --junit "$junit" --expected "$expected" --out "$out" "${report_args[@]}"
verdict=$?
set -e
rm -f "$expected"

# Roots and tmux sockets of this run embed its id, so sibling runs are untouched.
leaked="$(ps -axww -o pid=,command= | grep -E "/tmp/c${run_id}-|confc${run_id}-" | grep -v 'grep -E' || true)"
if [[ -n "$leaked" ]]; then
  echo "conformance: leaked processes:" >&2
  echo "$leaked" >&2
  awk '{print $1}' <<<"$leaked" | xargs kill -9 2>/dev/null || true
  exit 1
fi

# A reaper may still be removing the root of a test that was killed.
if [[ "${CONF_KEEP:-}" != "1" ]]; then
  for _ in {1..100}; do
    compgen -G "/tmp/c${run_id}-*" >/dev/null || break
    sleep 0.1
  done
  if roots="$(compgen -G "/tmp/c${run_id}-*")"; then
    echo "conformance: leaked test roots:" >&2
    echo "$roots" >&2
    xargs rm -rf <<<"$roots"
    exit 1
  fi
fi
exit "$verdict"
