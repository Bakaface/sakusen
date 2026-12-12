#!/usr/bin/env bash
# Builds a throwaway sandbox under /tmp/sakusen-demo (HOME, tmux dir, git repo
# with a fake-agent .sakusen.yml), starts a demo daemon in it and seeds tasks.
#
#   SAKUSEN_DEMO_BIN=/abs/path/to/sakusen demo/setup.sh
#   demo/setup.sh --teardown
#
# Nothing touches the real HOME, config, daemon or tmux server.

set -euo pipefail

# Short and fixed: macOS caps a Unix socket path at 104 bytes, and the tapes
# source $ROOT/env.sh by this path.
ROOT=/tmp/sakusen-demo
DEMO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
AGENT="$DEMO_DIR/agents/fake-agent.sh"

teardown() {
    [[ -f "$ROOT/env.sh" ]] || return 0
    (
        set +e
        # shellcheck source=/dev/null
        source "$ROOT/env.sh"
        cd "$ROOT/repo" 2>/dev/null || cd "$ROOT"
        pidfile="$XDG_CONFIG_HOME/sakusen/daemon.pid"
        pid=$(cat "$pidfile" 2>/dev/null)
        sakusen daemon stop >/dev/null 2>&1
        for _ in $(seq 1 50); do
            [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null || break
            sleep 0.1
        done
        if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
            kill -9 "$pid" 2>/dev/null
        fi
        pkill -f "$AGENT" 2>/dev/null
    ) || true
}

if [[ "${1:-}" == "--teardown" ]]; then
    teardown
    exit 0
fi

: "${SAKUSEN_DEMO_BIN:?set SAKUSEN_DEMO_BIN to the absolute path of the sakusen binary}"
[[ -x "$SAKUSEN_DEMO_BIN" ]] || { echo "not executable: $SAKUSEN_DEMO_BIN" >&2; exit 1; }
case "$SAKUSEN_DEMO_BIN" in /*) ;; *) echo "SAKUSEN_DEMO_BIN must be absolute" >&2; exit 1 ;; esac

teardown
rm -rf "$ROOT"
mkdir -p "$ROOT/home/.config" "$ROOT/tmux" "$ROOT/bin"
ln -s "$SAKUSEN_DEMO_BIN" "$ROOT/bin/sakusen"

git_dir="$(dirname "$(command -v git)")"
tmux_dir="$(dirname "$(command -v tmux 2>/dev/null || echo /usr/bin/tmux)")"
cat > "$ROOT/env.sh" <<EOF
export HOME=$ROOT/home
export XDG_CONFIG_HOME=$ROOT/home/.config
export TMUX_TMPDIR=$ROOT/tmux
export PATH=$ROOT/bin:/usr/bin:/bin:$git_dir:$tmux_dir
export GIT_CONFIG_NOSYSTEM=1
export COLORTERM=truecolor
export COLORFGBG='15;0'
export PS1='\$ '
unset NO_COLOR TMUX TMUX_PANE
for v in \$(env | grep -o '^SAKUSEN_[A-Za-z0-9_]*'); do unset "\$v"; done
# demo_wait <task-id> <status-and-step regex>: blocks until \`sakusen tasks\`
# shows that task in that state, then prints the marker the tapes wait for.
demo_wait() {
    until sakusen tasks 2>/dev/null | grep -Eq "^#\$1 +\$2"; do sleep 0.5; done
    clear
    echo '[demo ready]'
}
EOF

# shellcheck source=/dev/null
source "$ROOT/env.sh"

repo="$ROOT/repo"
git init -q -b main "$repo"
cd "$repo"
git config user.name "Demo User"
git config user.email "demo@example.com"
mkdir -p src/client src/config
printf '.sakusen/\n.sakusen-output.log\n' > .gitignore
printf '# demo-service\n\nA small HTTP service used to demo Sakusen.\n' > README.md
printf 'pub fn get(url: &str) -> String {\n    url.to_string()\n}\n' > src/client/http.rs
printf 'pub fn load() {}\n' > src/config/loader.rs
sed "s|__AGENT__|$AGENT|" "$DEMO_DIR/sakusen.yml" > .sakusen.yml
git add -A
git commit -q -m "Initial commit"

sakusen validate --file-only >/dev/null

nohup sakusen daemon start </dev/null >"$ROOT/daemon.log" 2>&1 &
daemon_pid=$!

ready=0
for _ in $(seq 1 100); do
    # Captured rather than piped: grep -q exits early and pipefail would then
    # see sakusen die of SIGPIPE.
    status_out="$(sakusen daemon status 2>/dev/null || true)"
    tracks_err="$(sakusen tracks list 2>&1 >/dev/null || true)"
    if [[ "$status_out" == *"Daemon is running"* && "$tracks_err" != *[Cc]onnect* ]]; then
        ready=1
        break
    fi
    sleep 0.1
done
if [[ $ready -ne 1 ]]; then
    echo "demo daemon not ready after 10s; log:" >&2
    cat "$ROOT/daemon.log" >&2
    kill "$daemon_pid" 2>/dev/null || true
    wait "$daemon_pid" 2>/dev/null || true
    teardown
    exit 1
fi

sakusen create -w feature "Add retry budget to the HTTP client" >/dev/null
sakusen create -w feature "Cache resolved config per project" >/dev/null
sakusen create -w gated "Bump MSRV to 1.85" >/dev/null
sakusen create -w split "Split storage into schema, api and cli" >/dev/null
sakusen create -w feature "Migrate config loader to v2"$'\n'"fail-at: implementing" >/dev/null

echo "$ROOT"
