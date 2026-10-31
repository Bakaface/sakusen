# Sakusen

A daemon that orchestrates user-configured coding agents to work through tasks in parallel.
Each task runs in an isolated git worktree through a configurable multi-step workflow.

## Architecture

```
cmd/sakusen/          CLI entry points (daemon, tui, task CRUD)
internal/
  config/            .sakusen.yml parsing, project type detection
  daemon/            Background daemon that schedules and runs tasks, and fires routines
  workflow/          Task execution engine, template resolution, step context capture
  runner/            Generic agent command spawning: headless Process (SAKUSEN_PROMPT_FILE/
                     SAKUSEN_RESULT_FILE contract), RunSync (bare summarizer command) and
                     RunAgentSync (summarizer agents, same file contract),
                     BuildWrapperScript for tmux wrapper scripts
  tui/               BubbleTea terminal UI for monitoring and approval
  db/                SQLite persistence for tasks and projects
  git/               Git worktree operations
  merge/             Per-repo merge serialization (Coordinator/Locks/Lock)
  agent/             Agent state management
  task/              Task lifecycle and state transitions
  tmux/              Tmux session management for interactive tasks
  mcp/               MCP server exposing sakusen tools (create_task, create_tasks_and_wait
                     (idempotent per parent step: repeats reuse existing children),
                     wait_for_tasks, wait_for_task_status, get_task, list_tasks,
                     list_workflows, retry_task, retry_merge, advance_task, stop_task,
                     continue_task, update_task,
                     update_step_context, publish_items, create_track, get_track, update_track,
                     list_tracks, list_routines, run_routine)
  notify/            Notification support
  service/           launchd LaunchAgent / systemd --user unit generation and install
                     for `sakusen daemon install`
  client/            Client for daemon communication
tests/e2e/           End-to-end tests (build tag `e2e`; see tests/e2e/README.md)
claude-code-plugin/  Claude Code plugin `sakusen`: the Sakusen MCP server only
claude-code-skills-plugin/
                     Claude Code plugin `sakusen-skills`: sakusen-configurer,
                     worktree-parity-audit and wayfinder-sakusen skills
```

## Key Concepts

- **Workflow steps** are defined in `.sakusen.yml` with templated prompts (`{{task.id}}`, `{{task.title}}`, etc.)
- **User-defined agents**: the top-level `agents:` map (slug → record with `mode`, `command`, `resume_command`, `chat_log_command`, `env`) declares what runs a step; workflows and steps select one via `agent: <slug>` with the cascade step → workflow → `default_agent:` → `"claude"` (`Config.StepAgent`). Execution mode (`headless` | `tmux`) lives on the agent record, not the step. `resume_command` is valid on headless agents too: such an agent gets a Sakusen-assigned UUID `SAKUSEN_SESSION_ID`, recorded in `chats` (`kind='headless'`) before launch; `chat_log_command` stays tmux-only. An agent may declare `variants:` (name → partial record inheriting every parent field, `env` merged per-key), expanded at load time into flat `<parent>:<variant>` registry entries referenceable like any slug. A ref may stack several of a parent's variants as modifiers in any order (`claude:opus:with-plugins`); only composed refs that actually appear in the config are expanded (under a canonical, alphabetically-sorted key), and two modifiers setting the same env key or field to different values is a load error. The top-level `agent_aliases:` map (alias → agent, variant, or composed ref) adds stable semantic names resolved into ordinary registry entries. The two system roles pick their runner from the same registry: `summarizer:` (`agent:` or bare `command:`, plus `slug_agent:`/`slug_command:`, prompts, `max_prompt_bytes`) and `merge_conflicts:` (`agent:`, `timeout:`, `prompt:`); both require headless agents and merge wholesale across tiers.
- **Routines** (`routines:`) are workflow INVOCATION BINDINGS, the orthogonal axis to `workflows:` (definitions). An entry names a workflow, supplies pins (`input`, `worktree`, `branch`/`checkout`, `target`, `workdir`) that override the workflow's own per field — branch/checkout as a pair — plus an optional trigger (`cadence`, or `after: <routine>` to fire when that routine's run completes), `priority`, `paused` and `notifications`. A routine never defines steps. With a trigger it fires automatically; without one it is on-demand (`:RunRoutine`, `sakusen routines run <name>`, MCP `run_routine`). Kind is emergent: workflow alone → the `n` picker; workflow + routine → the routine palette; + cadence → scheduled. A routine whose workflow references `{{task.input}}` without an effective input REQUIRES an input argument at run time (and cannot carry a trigger). Every routine, cadenced or not, gets a `periodic_definitions` row for uniform run history
- **Template resolution** (`internal/workflow/template.go`) interpolates task variables and prior step contexts into prompts. Placeholder names accept hyphens, so kebab-case step names (`{{steps.final-planning.context}}`) resolve. `{{prompt.<name>}}` additionally inlines a shared passage from `<project>/.sakusen/prompts/<name>.md`, falling back to `~/.sakusen/prompts/<name>.md`; the include is expanded first and the combined text resolved in the same pass (so an include may use `{{task.id}}`), includes are one level deep, and a missing file / bad name / nested include is a load-time error (`sakusen validate`) as well as a step failure at runtime
- **Parallel groups** (`internal/workflow/parallel.go`): a `steps:` entry carrying `parallel: {require, branches}` instead of `prompt:` is a GROUP — one cursor slot, whose branches run concurrently as headless agents on the SAME worktree (so in a shared group branches must be read-only; not enforced). `require` is the join policy: `all` (default, fails fast and cancels siblings), `any`, or an integer `1..len(branches)`; a SHARED `require: N`/`any` group never cancels a branch (not on success, not once N is unreachable), so every branch runs to completion and the aggregate includes all of them — N only sets how many failures are tolerated. `parallel.isolation: worktree` instead gives each branch its own throwaway worktree `<task worktree>-<name>` on git branch `<task branch>-<name>`, created from the task branch's HEAD (uncommitted task-worktree changes are not carried over); a successful branch is auto-committed (`sakusen: task #N branch <name>`, skipped on a clean tree, failed branches left uncommitted), and later steps locate it via `{{branches.<name>.branch}}` / `{{branches.<name>.worktree}}` (`""` for unknown names and shared-group branches). Branch worktrees are removed with the task worktree (after merge, on delete/cleanup/no-change fast-track); their git branches are deleted only when the task has no `CheckoutBranch`. Each task's first isolated branch borrows the task's own `max_workers` slot, further ones count against the limit. An isolated `require: N`/`any` group never cancels on success and fails as soon as N becomes unreachable; `require: all` stays fail-fast. Branch names share the workflow's step namespace (each gets its own `task_steps` row and `{{steps.<branch>.context}}`); the group's own row holds the fixed-format AGGREGATE `{{steps.<group>.context}}` — every branch's context under a `## <branch> (<agent>)` header, with failures marked `(failed: <reason>)` and empty ones `(no context)`. Branch prompts also see `{{branch.name}}` / `{{branch.agent}}`. Branches default to `summarization_strategy: last_message` (not the global step default). Each branch streams to its own `branch-<name>.log`; `task.log` gets only the two `=== parallel <group>: ... ===` marker lines. A COMPLETED branch row is never re-run, which is what makes retrying a group re-run only its losers. The TUI renders a group as one numbered row with a `K/N` badge plus indented branch sub-rows
- **Fan-out steps** (`internal/workflow/fanout.go`): a `steps:` entry carrying `fanout: {from, workflow, input, merge, require, retries}` instead of `prompt:` runs NO agent — it spawns one child task per item the `from:` step published (via the `publish_items` MCP tool / `sakusen publish-items`, stored in the DB), suspends the parent in `awaiting-children`, and on the join retries failed children up to `retries`, applies `require` (`all` default | `any` | N) and (with `allow_empty: true` a `from:` step publishing nothing is not an error: nothing spawns and it advances) advances to the NEXT step with a compact one-line-per-item aggregate in `{{steps.<fanout>.context}}`. `input:` defaults to `{{item.input}}` and also sees `{{item.slug}}`/`{{item.title}}`/`{{item.index}}`; `merge: parent` lands children on the parent's branch (`base` default). Children are recorded by `(fanout_parent_id, fanout_step, fanout_item)`, so spawning is idempotent and a parent retry reuses completed children. Child workflows must be headless with no human gate; nesting is capped at `config.MaxFanoutDepth` (3)
- **Supervised daemon**: `sakusen daemon install` writes and loads a user service (`internal/service`): a LaunchAgent `com.bakaface.sakusen.daemon` (KeepAlive, RunAtLoad, ThrottleInterval 10) via `launchctl bootstrap/bootout gui/<uid>` on macOS, a `systemd --user` `sakusen.service` (`Restart=always`, `KillMode=process`) on Linux. `uninstall` removes it, `daemon status` adds a `Service:` line. Output goes to `Config.DaemonLogPath` (`<global data dir>/daemon.log`); only PATH, HOME and XDG_CONFIG_HOME are captured, never secrets. The stop timeout (`ExitTimeOut`/`TimeoutStopSec` 60s) must stay above the daemon's 30s agent grace period so graceful shutdown completes. `Server.Start` refuses with `ErrAlreadyRunning` while a live daemon holds the socket and removes a stale socket left by a crash (package `daemon.Start` runs the same guard before opening the DB). At startup the daemon reaps agent process groups a crashed predecessor left running (see Process supervision). The service runs from `$HOME`, so only global-tier `max_workers`/`poll_interval`/`tmux:` reach it
- **Git worktrees** isolate each task so parallel agents don't conflict
- **Pre-merge verify**: `git.verify_command` (shell command, run in the task worktree root) and `git.verify_timeout` (default `15m`, `0` = no limit; `git.verify_parent_merges: false` skips it for merges into a parent task's branch) gate `on_complete: merge` — run after the final commit and again whenever a rebase onto a moved base changes the tip; a failure or timeout leaves the task `merge-failed` with the worktree and branch kept (`internal/merge/verify.go`). `git.verify_retries` (default `0`) re-runs a failed (not timed-out) verify up to N more times on the same tip first. The full output of every attempt is appended to `.sakusen/logs/<task id>/verify.log`; task.log gets the tail plus a pointer, and the error lists the `--- FAIL:`/`panic:`/race/`FAIL\t<pkg>` lines ahead of the tail. Unset means no verification
- **Checkpoint commits** (`git.checkpoint_commits`, default `true`, global/project tiers; `internal/workflow/checkpoint.go`, `internal/git/checkpoint.go`): on a worktree task, a successful headless step (shared parallel groups included, after loop evaluation so an `exit_condition.command` still sees the step's changes uncommitted; not on waits-on suspend or a failed check) that left at least one dirty path besides `.sakusen-output.log` is committed as `wip(sakusen): <task-id> <step>`; before the step at `step_index` re-runs after an interruption (its `task_steps` row still `running`, or an open headless session row), a dirty worktree is committed as `wip(sakusen): <task-id> <step> interrupted`. Tmux steps are never checkpointed. Finalize (`on_complete: commit`/`merge`) first soft-resets the task's TRAILING contiguous checkpoint run (`SquashTrailingCheckpoints`), so the final commit, its message (`commit_message_command` sees the combined diff), verify and recorded hash are as before; a checkpoint followed by an agent, child or merge commit stays in history, and `on_complete: none` keeps them all. A fanout source's published list is kept (not cleared) when the step is about to resume its recorded headless session
- **Step failure classification and retry** (`internal/workflow/failure.go`, `rawstream.go`, `internal/daemon/retry.go`): a failed headless step is classified `transient` (API/network error), `quota` (usage limit) or `permanent` (`ClassifyFailure`, from the exit code, output tail, result text and the last `"type":"result"` line of the optional per-step `$SAKUSEN_RAW_STREAM` file `raw-<step>.jsonl`); an exit-0 run whose result is an error fails the step instead of becoming its context. The engine persists `last_failure_class`; the daemon's `StateFailed` path then calls `ScheduleStepRetry`, which requeues the task to `pending` at the same step with `not_before`, with no error write, notification or dependent cascade. Transient retries back off exponentially with ±20% jitter and count toward `max_attempts`; quota retries wait for the parsed reset +1m (cap 24h) or `quota_wait` and do not count. The `retry:` block (`max_attempts` 5, `backoff_min` 30s, `backoff_max` 15m, `quota_wait` 30m, `0` = quota is permanent; `max_resumes` 3, headless session resumes per session; `max_timeouts` 1, see Process supervision) resolves per field step > workflow > project > global (`Config.StepRetry`). `step_attempts` resets on step success and on manual retry/continue (not on `ResetTaskForResume`). Tmux steps are not retried: a turn ending on an API error blocks auto-advance (session restores are covered under Process supervision). A headless step on a resumable agent resumes its recorded session only when the row is open (`completed_at` NULL), its id is a valid UUID and `resume_count < max_resumes`: it then runs `resume_command` with a fixed continuation prompt; otherwise it starts fresh, and the task log gives the reason (`explicit restart` after a reset that deleted the row, via a one-shot `headless_restarts` tombstone). A resume failing with session-not-found falls back once to a fresh run. `ResetTaskForResume` and `ScheduleStepRetry` keep the row; full retry, retry-from-step, continue and restart delete it; `retry_task --resume` (stopped-at headless step only, no group or fanout) keeps it. Tmux chat lookups ignore headless rows. A loop `exit_condition.command` that exits non-0/1 or times out is retried in-process up to 3 times with the step's backoff
- **Process supervision** (`internal/runner/process.go`, `internal/workflow/clock.go`, `internal/daemon/orphan_reap.go`, `internal/daemon/tmux_supervise.go`): every `runner.Process`, `RunSync` and `RunAgentSync` child runs in its own process group (`Setpgid`), and a group is signalled only through `runner.GroupSignalTarget` (PGID > 1 and not the daemon's own group, else the leader PID alone). `Stop` sends SIGTERM to the group, waits a 5s grace, then SIGKILLs it; the group is also reaped after every leader exit (stragglers get the same TERM → grace → KILL), and draining stdout/stderr after exit is capped at 5s (`drainWaitDelay`). A headless step records its group in `agent_processes` (pid, pgid, OS start time from `ps -o lstart=`) right after `Start` and deletes the row on every return path; a failed write is only logged. At startup `recoverOrphanedTasks` first calls `reapOrphanedAgentProcesses`, before any reset or tmux restore: a recorded group is TERM/KILLed only when its PID is alive and its start time and PGID still match (all verified groups share one TERM → 5s grace → KILL pass, `runner.TerminateGroups`), otherwise nothing is signalled (`not running` / `pid reused` / `cannot verify`); every row is deleted either way. `idle_timeout` (duration, default `DefaultIdleTimeout` 15m, `0` disables) resolves step > workflow > project > global (`Config.StepIdleTimeout`; a parallel branch inherits its group's); activity is any stdout line (blank ones included), any stderr write, or growth of `raw-<step>.jsonl` or the result file. An idle headless step is stopped with `ErrIdleTimeout`, classified `transient` (counts toward `max_attempts`, resumes its session when resumable). The wall-clock `timeout:` (headless only) maps to class `timeout`: `scheduleTimeoutRetry` requeues it while `tasks.timeout_attempts` < `retry.max_timeouts` (default 1, `0` = permanent; never touches `step_attempts`), else the task fails with `; timed out`. Autonomous tmux steps (`tmuxAutoEligible`: status `tmux` on a workflow tmux step that is not `human`, not `advance: explicit`, not hibernated, not mid-advance; ad-hoc sessions never) are auto-restored: a vanished session is recreated by `maybeRestoreVanishedTmux`, each restore bumping `step_attempts` (`IncrementTmuxStepAttempts`) and spaced by in-memory `NextRetryDelay` backoff, failing the task (`giving up after N restore attempts`) at `max_attempts`, resuming only a step-scoped chat (otherwise starting fresh with the step prompt); an idle session (no WIP activity, sentinel or restart for `idle_timeout`) is killed and restored only when `resolveTmuxResume` finds a step-scoped resumable chat, otherwise one `no resumable session; leaving it running` log line per idle period; a step parked on an error turn (`last_failure_class` set) is never idle-restarted. Both counters reset when a tmux step advances (`resetTmuxStepAttempts`). Sleep guard: a wall-minus-mono gap or a single mono tick gap over 60s (`DetectClockJump`) resets the idle timer, logged as `detected clock jump of <d> (sleep?)`; durations are measured on monotonic time only, so the headless deadline moves back only by a mono tick gap (monotonic time already excludes a wall-clock sleep). Clock seams: `workflow.Clock` (engine) and the daemon's `supervisionClock`
- **Tracks** (`tracks` table in the global DB) are named, hierarchical context containers; tasks attach at create time and step prompts opt in via `{{track.context}}` / `{{track.own_context}}`; track workflows live under `.sakusen/tracks/<slug>/workflows/` (project) and `~/.sakusen/tracks/<slug>/workflows/` (global) as hidden `<slug>:<name>` entries

## Development

All shortcuts are in `mise.toml` — prefer `mise run <task>` over raw `go` commands.

| Task | Command | Notes |
|------|---------|-------|
| Build everything (no install) | `go build ./...` | Compiles every package. |
| Build the `sakusen` binary | `mise run build` (alias `b`) | Installs to `~/bin/sakusen`. |
| Unit tests | `mise run test` → `go test -race ./...` | Race detector on. Excludes `integration`- and `e2e`-tagged files. |
| Integration tests | `mise run test:integration` (alias `ti`) → `go test -tags integration ./...` | Only `internal/runner/process_test.go` is tagged today. |
| End-to-end tests | `mise run test:e2e` → `go test -tags=e2e ./tests/e2e/...` | **Not picked up by `go test ./...`** — the build tag gates compilation. See [tests/e2e/README.md](tests/e2e/README.md). |
| Lint | `mise run lint` → `golangci-lint run ./...` + `gofmt -l .` check | Linters in `.golangci.yml` (govet, staticcheck, nilerr, nilnil, exhaustive, contextcheck, bodyclose, errcheck; errcheck skips `_test.go`); `golangci-lint` is pinned in `mise.toml` `[tools]`; its cache is per checkout (`GOLANGCI_LINT_CACHE` under `git rev-parse --absolute-git-dir`), so a deleted worktree's entries can't leak into another's results. Silence a deliberate finding with `//nolint:<linter> // reason`. |
| Pre-merge gate | `mise run check` | Runs `lint` + `test`. |

### Canonical "what to run after a change" rule

Before reporting work complete:

1. **Always** run `mise run test`.
2. If you touched `internal/runner/`, also run `mise run ti` (covers the `integration` build tag).
3. If you touched `internal/workflow/`, `internal/daemon/`, `internal/merge/`, `cmd/sakusen/`, or anything that affects task execution end-to-end, also run `mise run test:e2e`.
4. Run `mise run lint` for any non-trivial code change.

If a test command fails or hangs, surface the failure — never silently skip a layer.

> **Do not invent commands.** There is no `make test`, no `Makefile`, no `justfile`. The full set of test/build/lint commands is the table above.

## Domain Context

Each package directory contains a `CLAUDE.md` with critical invariants and a pointer to the
corresponding domain skill. These auto-load when you read/edit files in that directory.

For substantial changes, load the full domain skill (referenced in each subdirectory's `CLAUDE.md`)
to get file maps, struct definitions, protocol details, and deeper conventions.

## Verifying Non-Interactive Output

The TUI cannot be run interactively from this harness. When modifying any `View()` method or layout code, you MUST verify rendering correctness programmatically — do not rely on reasoning about the math alone.

Write a standalone Go program (or test) that:
1. Constructs the component with realistic data
2. Calls `View()` or the relevant render function
3. Splits the output into lines and checks `lipgloss.Width()` on each line
4. Asserts structural properties (uniform width, border alignment, expected content)

Run this program via Bash to confirm correctness before telling the user it's fixed.

## Code Style

- Follow existing patterns in the codebase
- Keep changes minimal and focused
- For TUI code, follow the patterns documented in the `/tui` skill (BubbleTea/Lip Gloss)
