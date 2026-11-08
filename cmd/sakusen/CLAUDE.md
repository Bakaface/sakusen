# cmd/sakusen — CLI Entry Points

Cobra-based CLI. Every subcommand is registered in an `init()` in its own file; `sakusen --help` is the authoritative list of commands and flags.

## Critical Invariants

- **Config required for non-exempt commands** — `PersistentPreRunE` enforces a `.sakusen.yml` exists in cwd or any ancestor up to the git toplevel (`config.FindProjectRoot`, shared with the TUI and the MCP server); only daemon subcommands, `projects` and its subcommands, `tui`, completion, and every command acting on an existing task by ID (`tasks`, `edit`, `delete`, `start`, `stop`, `retry`, `retry-merge`, `revert`, `continue`, `logs`, `cleanup`, `attach`, `detach`, `attach-branch`, `step-context`, `publish-items`, `wait`, `wait-for-tasks`, `depends-on *`) are exempt (the `noProjectRequired` map, keyed by command name, plus `isSubcommandOf` for whole command trees), so task-id commands work from inside a task worktree where the gitignored `.sakusen.yml` is absent. `create`, `agents`/`list`, `tracks *` and `routines *` keep the check. `main_test.go`'s `projectFreeCommands` must give every command an explicit decision; a new command without an entry fails the test
- **Task IDs are `int64`** — parsed from positional args, not strings
- **`--no-worktree` defaults to false** — tasks get isolated worktrees by default

## File Map

| File | Contents |
|------|----------|
| `main.go` | Root command, `PersistentPreRunE`, `noProjectRequired` map |
| `action_runner.go` | `runAction`: opens a client, builds an `action.Ctx`, invokes the verb from `internal/action`, prints the result. Daemon-free verbs (e.g. `validate`) call `action.Run<Verb>` directly |
| `daemon.go` | `daemon start/stop/status/install/uninstall`; install/uninstall/status's `Service:` line go through `internal/service` |
| `tui.go` | `tui`, `resolveProjectMode()` — global / marker-owned project / git-toplevel name filter, via `config.FindProjectRoot` |
| `init.go` | `init` — scaffolds `.sakusen.yml` and agent scripts under `.sakusen/agents/` from the embedded `scaffold/` FS; never overwrites |
| `validate.go` | `validate [path]` — surfaces config errors itself (pre-run suppresses the generic load error for this command); `--workflow <file>` dry-runs a dynamic workflow against the project's merged config |
| `mcp.go` | `mcp` — MCP server over stdio (`internal/mcp`) |
| `task_crud.go` | `create`, `edit`, `delete` |
| `tasks.go` | `tasks`, `start`, `stop`, `agents`/`list`, `retry`, `revert`, `continue`, `logs`, `cleanup`, `attach`, `detach`, `attach-branch` |
| `tasks_step_context.go` | `tasks step-context` — raw stored text with `--step` (pipe-safe, byte-exact), JSON map with `--all` |
| `wait_for_tasks.go` | `wait-for-tasks` — CLI/test-only surface for the `MsgWaitForTasks` RPC; agents use the MCP tools instead |
| `wait.go` | `wait <task_id>...` — blocks until any task reaches a target status (`--status`, `--timeout`), prints `client.WaitResult` JSON; exit 0 matched / 2 timed out / 1 error; project-independent |
| `depends_on.go` | `depends-on add/rm/list` |
| `tracks.go` | `tracks create/list/show/set-context` |
| `routines.go` | `routines list/show/pause/resume/runs/run` — all by routine name |
| `projects.go` | `projects list`, `projects remove <path\|id> [-y] [--missing]` — the daemon's project registry; the ref resolves client-side (all-digit = id, else path as given or symlink-resolved) |
| `backfill_context.go` | `backfill-context` for older tasks |
| `helpers.go` | Task table printing, truncation, shell completion for task IDs |
| `version.go` | `version` |

## Conventions

- `PersistentPreRunE` loads config into the package-level `cfg`, then requires `.sakusen.yml` (in cwd or an ancestor below the git toplevel) unless the command is in `noProjectRequired`.
- Most commands talk to the daemon through `client.Client`; `cleanup` and `tui` open the DB directly, and `tasks` falls back to the DB when the daemon is down.
- `create`: `--target` overrides `git.base_branch`; `--checkout` reuses an existing branch and is mutually exclusive with `--branch`; `--not-before <RFC3339>` keeps the task pending until that time (parsed by `task.ParseNotBefore`, stored UTC).
