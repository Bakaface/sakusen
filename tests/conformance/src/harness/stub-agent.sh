#!/usr/bin/env bash
# Stub agent for conformance tests, wired in as agent and summarizer command.
# Sakusen's env contract drives it; argv is ignored.
#
# Responses live under $CONF_RESPONSES_DIR:
#   step spawns    step-<step>.txt, else default.txt
#   other purposes <purpose>.txt, else default.txt
# An executable step-<step>.hook.sh runs before the response is produced. In
# tmux mode a hook takes over the sentinel and the session's lifetime.
#
# Every call appends a TSV line to $CONF_LOG:
#   <RFC3339>\t<purpose>\t<cwd>\t<step>\t<SAKUSEN_*/CONF_* pairs joined by |>
# and copies the step prompt to $CONF_PROMPT_CAPTURE_DIR/prompt-<task>-<step>.txt.

set -euo pipefail

TIMESTAMP=$(date -u +"%Y-%m-%dT%H:%M:%S.%NZ")
# BSD date has no %N and prints it literally.
if [[ "$TIMESTAMP" == *N* ]]; then
    TIMESTAMP=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
fi
PURPOSE="${SAKUSEN_PURPOSE:-step}"
STEP_NAME="${SAKUSEN_STEP:-}"
CWD="$(pwd)"
RDIR="${CONF_RESPONSES_DIR:-}"

if [[ -n "${CONF_LOG:-}" ]]; then
    ENV_PAIRS=""
    for var in $(env | grep -E '^(SAKUSEN|CONF)_' | cut -d= -f1); do
        val="${!var:-}"
        val="${val//$'\n'/ }"
        ENV_PAIRS="${ENV_PAIRS}${var}=${val}|"
    done
    printf '%s\t%s\t%s\t%s\t%s\n' \
        "$TIMESTAMP" "$PURPOSE" "$CWD" "$STEP_NAME" "${ENV_PAIRS%|}" \
        >> "$CONF_LOG"
fi

if [[ -n "${CONF_PROMPT_CAPTURE_DIR:-}" && -n "${SAKUSEN_PROMPT_FILE:-}" && -f "${SAKUSEN_PROMPT_FILE:-}" ]]; then
    # Renamed into place: captured_prompt reads as soon as the file exists.
    capture="$CONF_PROMPT_CAPTURE_DIR/prompt-${SAKUSEN_TASK_ID:-0}-${STEP_NAME:-none}.txt"
    cp "$SAKUSEN_PROMPT_FILE" "$capture.$$"
    mv "$capture.$$" "$capture"
fi

emit_file() {
    if [[ ! -f "$1" ]]; then
        echo "stub-agent.sh: response file not found: $1" >&2
        exit 1
    fi
    cat "$1"
}

stay_alive() {
    local end=$((SECONDS + 120))
    while ((SECONDS < end)); do
        sleep 1
    done
}

case "$PURPOSE" in
    step|merge_conflict)
        STEP_FILE=""
        if [[ -n "$STEP_NAME" ]]; then
            STEP_FILE="${RDIR}/step-${STEP_NAME}.txt"
        fi
        if [[ -z "$STEP_FILE" || ! -f "$STEP_FILE" ]]; then
            STEP_FILE="${RDIR}/default.txt"
        fi

        HOOK=""
        if [[ -n "$STEP_NAME" && -x "${RDIR}/step-${STEP_NAME}.hook.sh" ]]; then
            HOOK="${RDIR}/step-${STEP_NAME}.hook.sh"
            "$HOOK"
        fi

        if [[ -n "${SAKUSEN_DONE_DIR:-}" ]]; then
            if [[ -n "$HOOK" ]]; then
                exit 0
            fi
            emit_file "$STEP_FILE"
            mkdir -p "$SAKUSEN_DONE_DIR"
            SENTINEL="$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s)$RANDOM.json"
            printf '{}\n' > "$SAKUSEN_DONE_DIR/.tmp-$$"
            mv "$SAKUSEN_DONE_DIR/.tmp-$$" "$SENTINEL"
            stay_alive
            exit 0
        fi

        # stdout carries a decoy so a regression to reading the stdout tail
        # instead of the result file fails every step-context assertion.
        if [[ -n "${SAKUSEN_RESULT_FILE:-}" ]]; then
            emit_file "$STEP_FILE" > "$SAKUSEN_RESULT_FILE"
            echo "stub-stdout-decoy"
        else
            emit_file "$STEP_FILE"
        fi
        exit 0
        ;;
    *)
        cat > /dev/null || true
        if [[ -f "${RDIR}/${PURPOSE}.txt" ]]; then
            emit_file "${RDIR}/${PURPOSE}.txt"
        elif [[ -f "${RDIR}/default.txt" ]]; then
            emit_file "${RDIR}/default.txt"
        else
            echo "stub-agent.sh: no response for purpose=${PURPOSE}" >&2
            exit 1
        fi
        exit 0
        ;;
esac
