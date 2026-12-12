#!/usr/bin/env bash
# Fake headless agent for the demo recordings: prints plausible work at an
# uneven rate so the TUI's spinners and activity sparklines have something to
# show. Makes no model calls, no network calls and no git writes.
#
# A task input line `fail-at: <step>` makes that step fail partway through.

set -u

PURPOSE="${SAKUSEN_PURPOSE:-step}"
STEP="${SAKUSEN_STEP:-}"

finish() {
    if [[ -n "${SAKUSEN_RESULT_FILE:-}" ]]; then
        printf '%s\n' "$1" > "$SAKUSEN_RESULT_FILE"
    fi
    printf '%s\n' "$1"
    exit 0
}

if [[ "$PURPOSE" != "step" ]]; then
    finish "Done."
fi

case "$STEP" in
    planning) min=6 spread=4 ;;
    implementing) min=25 spread=16 ;;
    review-*) min=12 spread=7 ;;
    *) min=8 spread=5 ;;
esac
duration=$((min + RANDOM % spread))

fail_after=-1
if [[ -n "${SAKUSEN_PROMPT_FILE:-}" && -f "$SAKUSEN_PROMPT_FILE" ]] \
    && grep -qx "fail-at: $STEP" "$SAKUSEN_PROMPT_FILE"; then
    fail_after=$((duration * 2 / 5))
fi

files=(
    src/client/http.rs src/client/retry.rs src/config/loader.rs
    src/config/cache.rs src/storage/schema.rs src/storage/api.rs
    src/cli/main.rs src/lib.rs tests/retry.rs tests/config.rs
)
verbs=(reading searching editing "checking types in" "running tests for" "formatting")

line() {
    local f=${files[RANDOM % ${#files[@]}]}
    local v=${verbs[RANDOM % ${#verbs[@]}]}
    printf '[%s] %s %s\n' "$STEP" "$v" "$f"
}

start=$SECONDS
while (( SECONDS - start < duration )); do
    if (( fail_after >= 0 && SECONDS - start >= fail_after )); then
        printf '[%s] error: cargo test failed: 3 tests panicked in tests/config.rs\n' "$STEP"
        exit 1
    fi
    case $((RANDOM % 4)) in
        0)  # burst
            for _ in 1 2 3 4 5 6; do
                line
                sleep 0.1
            done
            ;;
        1)  # quiet stretch, kept well under the idle timeout
            sleep $((2 + RANDOM % 3))
            ;;
        *)
            line
            sleep "0.$((3 + RANDOM % 7))"
            ;;
    esac
done

finish "[$STEP] finished: all checks pass."
