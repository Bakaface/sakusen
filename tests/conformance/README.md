# Conformance suite

Black-box end-to-end suite for Sakusen. It runs against a build of the `sakusen` binary.

## Running

```
cargo install cargo-nextest --locked
cargo build -p sakusen
export SAKUSEN_CONFORMANCE_BIN=$PWD/target/debug/sakusen
tests/conformance/run.sh [--run REGEX] [--binaries a,b] [--shard I/N] [--merge N] [--tui-layout]
cargo test --manifest-path tests/conformance/Cargo.toml --lib --bins
CONF_FOREGROUND=1 tests/conformance/stress.sh
```

The second `cargo test` runs the harness's own unit tests, not the conformance tests. `stress.sh` is for a human only (see "Load proof").

| Variable | Effect |
|---|---|
| `SAKUSEN_CONFORMANCE_BIN` | Binary under test, required. Unset: the scripts exit 2 with the build command. |
| `CONF_JOBS` | Test parallelism. Default: 2, so a local run leaves the machine usable. CI sets its own. |
| `CONF_FOREGROUND=1` | Run at full speed, without `taskpolicy`. It also marks a human's explicit full local run, which the project hook lets through. |
| `SAKUSEN_TASK_ID` | Set in every Sakusen step. It turns on run.sh's refusals and 40-test cap, and makes `stress.sh` refuse to run. |
| `CONF_KEEP=1` | Keep each test's root under `/tmp`. |
| `CONF_RESULTS_DIR` | Absolute directory for this run's results and JUnit, so parallel runs do not collide. Unset: `.results/`. |
| `CONF_NEXTEST_PROFILE` | Nextest profile. Default: `conformance`, with a 9-minute global timeout. CI uses `ci`, with 40 minutes per shard. |
| `CONF_UPDATE_GOLDENS=1` | Record goldens from the binary under test. The TUI layout snapshots under `goldens/tui/` are the only goldens so far. |

Results are in `.results/latest.json`, or `.results/shard-I-of-N.json` with `--shard`, or `.results/tui-layout.json` with `--tui-layout`. `--run`, `--binaries`, `--shard` and `--tui-layout` mark the run partial; `--binaries` selects whole test binaries and cannot be combined with `--tui-layout`. Default runs exclude the `tui_layout` binary; `--tui-layout` runs only it and cannot be combined with `--shard`. `--merge N` combines the N shard files into `latest.json` as a full run. The report decides the verdict: any failing test fails the run.

## Where it runs

CI runs the full suite on every pull request that touches code (`crates/`, `tests/conformance/`, `Cargo.toml`, `Cargo.lock`, `mise.toml`, the workflow itself) and on every push to `main` (`.github/workflows/conformance.yml`): 8 shards on Linux runners plus `--tui-layout`, each uploading its JSON and JUnit as an artifact.

Agents run only targeted selections (`--run` or `--binaries`, or `--tui-layout` for a layout change), under the trigger discipline in the repository's `CLAUDE.md`. Two guards hold them to it:

- Inside a Sakusen step (`$SAKUSEN_TASK_ID` set), run.sh refuses a run without a selection, refuses `--shard` and `--merge`, and refuses a selection of more than 40 tests. `stress.sh` refuses to run. Most binaries hold more than 40 tests (`mcp`, `merge` and `worktrees` over 100), so `--run` with a narrow regex is the usual form; `--binaries` fits only small binaries such as `tui_layout` or `harness`. The cap is checked after the build and `nextest list`.
- In Claude sessions, the project hook `.claude/hooks/guard-conformance.py` denies the same commands, and `cargo test`/`nextest`/`bench`/`run` aimed at this crate, except `cargo test` limited to `--lib`, `--bins` or `--bin`. Outside a Sakusen step a command whose leading assignments include `CONF_FOREGROUND=1` passes; inside one nothing does. `python3 .claude/hooks/guard-conformance.py --self-test` checks its decisions, and `tests/conformance/guard-selftest.sh` checks run.sh's refusals and lock without building or running a test.

Every local run takes a machine-wide lock, `/tmp/conformance-run.lock`, holding the owner's PID, so only one run uses the machine at a time. A second run prints that it is waiting and starts when the first ends; a lock whose owner is gone is removed. CI skips the lock.

## What belongs here

A conformance test pins a held-contract behaviour (CLI, MCP tools, `.sakusen.yml`, agent environment) end to end. Cover a feature's main paths here and its edge cases and internal logic (parsing, validation, computation, formatting) with unit tests in the crate. Each test here starts a daemon, a tmux server and git repositories, so add one only when a unit test cannot check the behaviour.

## Dependencies

| Crate | Purpose |
|---|---|
| `serde_json` | JSON from the CLI, MCP and result files |
| `regex` | Golden normalization |
| `quick-xml` | Reading nextest's JUnit report |

Everything else, including process spawning and killing, uses `std`. Each test is its own process under `cargo-nextest`.

## Writing tests

Use `conformance::prelude::*`. Every test has its own root, HOME, XDG directory, tmux server and PATH through `H`. Do not start the binary, `git` or `tmux` yourself, and do not rely on where the daemon keeps its socket or database.

`h.must_*` helpers fail with `CONFORMANCE-SETUP-FAILURE`. `errorf!` and `fatalf!` fail as assertions with `CONFORMANCE-ASSERTION-FAILURE`. An unmarked panic prints `CONFORMANCE-PANIC`.

The stub agent answers from `h.respond`, `h.respond_default` and `h.respond_purpose`; a seeded default response keeps agents succeeding when a test sets none. `h.hook(step, script)` runs in the worktree before the response. In tmux mode the stub writes the turn-end sentinel and stays alive; a hook replaces both, so a hook that should finish a turn writes the sentinel itself and keeps the session open with `exec sleep 120`. Hooks reach the CLI as `sakusen` on `PATH` or `$CONF_BIN`.

`H` is `Sync`, so `std::thread::scope` works for concurrent observation. `subtests` runs up to four cases at a time, each normally with its own `H`, and reports every case that fails.

A test process that dies without running `H`'s teardown (a nextest timeout or SIGKILL) is cleaned up by `conformance-reaper`, which watches a lifeline pipe and sweeps the test's root.

The harness puts a `git` shim on the sandbox `PATH` that serializes, within one test, `git worktree` and the commands that scan worktrees or move branches (`branch`, `checkout`, `switch`, `merge`, `rebase`, `fetch`, `pull`, `gc`, `pack-refs`), including when launched as `git -C <dir>`. When several tasks start at once the daemon may run these concurrently, and git then intermittently fails with `failed to read .git/worktrees/<name>/commondir`. The suite therefore does not detect a missing serialization of those commands in the binary under test.

## Writing TUI tests

`h.tui()` runs `sakusen tui` in a pane of a private outer tmux server (`conf<base>-tui`) and tests observe it through `capture-pane`. `tui.keys` takes tmux key names, `tui.text` types literally, and the `tui.wait_*` helpers fail as assertions after `TUI_WAIT` (20 s), printing the last screen. Tests wait on the screen and never on a refresh cadence. After `Escape`, wait for a screen change before the next key, or the terminal can merge them into an Alt sequence.

`tests/tui_support` seeds tasks in each state through the CLI and stub. `h.fake_editor(body)` makes a script for `TuiOpts::env("EDITOR", path)`. `pbcopy`, `xclip`, `xsel` and `wl-copy` on the sandbox `PATH` are shims, read back with `h.clipboard()`. `tui.golden(name)` compares a normalized screen with `goldens/tui/<W>x<H>/<name>.txt`.

Put each area's tests in its own `tests/tui_<area>.rs`, and seed state only through `h.write_config`, the CLI, MCP and the stub agent. Assert visible text, key behaviour and state reactions, not column offsets, padding or whole screens, and check colour or style only where it is part of the behaviour. A clause nothing on screen can show stays out of the test, with a code comment saying why. If a whole behaviour has no visible effect, even through `h.clipboard()`, a fake editor or the resulting task state, leave it untested.

Whole-screen comparison belongs only in `tests/tui_layout.rs`. Its tests run only with `tests/conformance/run.sh --tui-layout`, at 120x40 and 80x24, and `CONF_UPDATE_GOLDENS=1 tests/conformance/run.sh --tui-layout` records them. Normalization masks IDs, sandbox paths, timestamps, durations and spinner frames.

Attach paths, pinned by `TestTUIHarness_Attach*`:

| `$TMUX` | `tmux_nested_attach_behavior` | Result | How to observe |
|---|---|---|---|
| unset | any | `attach-session` takes over the pane; `C-b d` returns to the list | `h.tui()`, session text appears in the TUI pane |
| set | `nest` | nested `attach-session` takes over the pane; `C-b d` returns to the list | `TuiOpts::inside_tmux()`, same as above |
| set | `switch` or unset | the client switches and the TUI keeps running | `TuiOpts::inside_tmux()`, read `h.tmux(&["list-clients", "-F", "#{client_session}"])` |

`inside_tmux` adds a session `tui-viewer` with an attached client on the inner server, because `switch-client` needs a client to move. It appears in `h.tmux_sessions()`.

## Load proof

For a human only. `CONF_FOREGROUND=1 tests/conformance/stress.sh` runs the `TestHarness_` smoke tests repeatedly while one CPU burner per core and a second concurrent harness run hold the machine.

Measured on an 18-core Apple Silicon Mac (macOS, darwin 25.6) at `jobs=16`:

```
stress: iterations=12 passed=12 failures=0 leaks=0 jobs=16 cpus=18   (1m14s)
```

Default parallelism stays at `min(16, ncpu-2)`. Twelve iterations under that load had no failures or leaks, so there was no evidence to justify a lower value. Per-test wait limits are 45 s (`DEFAULT_WAIT`), 40 s for daemon readiness and 60 s per command, and nextest hard-kills a test at 120 s (240 s for `TestROUT_`).

## Full run

For a human only; agents leave the full suite to CI. A full run does not fit the 9-minute `global-timeout`. Do not raise the limit. Run the shards as separate commands and merge them:

```
CONF_FOREGROUND=1 tests/conformance/run.sh --shard 1/6
...
CONF_FOREGROUND=1 tests/conformance/run.sh --shard 6/6
CONF_FOREGROUND=1 tests/conformance/run.sh --merge 6
```

`--merge 6` writes the combined result to `.results/latest.json` and its exit status is the verdict. The layout tests are not part of this run, so run `CONF_FOREGROUND=1 tests/conformance/run.sh --tui-layout` as well.
