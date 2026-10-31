# internal/runner — Agent Command Spawning

Headless `Process`, `RunSync`, `RunAgentSync` and tmux wrapper scripts. Load `/claude-process` skill before making
substantial changes.

## Critical Invariants

- **Every spawn runs in its own process group** — `Process.Start` sets `Setpgid`, and `RunSync`/`RunAgentSync` go through `runInOwnGroup` (`Setpgid`, a `Cancel` that SIGKILLs the group, `WaitDelay = drainWaitDelay`), so stopping an agent takes everything it spawned with it. Both call `runOwnGroup`, which treats `exec.ErrWaitDelay` (exit 0, but a survivor held the output past the drain bound) as success, and the `Cancel` maps a group already gone to `os.ErrProcessDone`, so neither turns a completed command into a failure.
- **Group signals go only through `GroupSignalTarget`** — it refuses a PGID of 0 or 1 and the daemon's own group (`syscall.Getpgrp()`), which would signal sakusen itself or every process; on refusal the leader PID alone is signalled, with a warning. The daemon's startup orphan reaper uses the same guard through `TerminateGroups`, which TERMs every group, waits one shared stop grace and KILLs the survivors.
- **`Stop` escalates TERM → 5s grace → KILL on the group** — `stopGracePollAttempts * stopPollInterval`. Only one of `Stop` and the exit reaper runs the sequence (`claimTermination`); the other waits for it.
- **The group is reaped after every leader exit** — `waitForExit` runs `reapGroup` (TERM → grace → KILL on members that outlived the leader) concurrently with the drain, which waits at most `drainWaitDelay` (5s) from leader exit for stdout/stderr before closing pipes a survivor still holds. `exited` turns true only after both finish, so `ResultText` and the stdout tail are complete, no group member is left, and exit lags the leader by at most about one grace period.
- **`ActivityFunc` fires on every stdout line (blank ones included) and every stderr write** — it is the idle-timeout watchdog's input; output never reaching `OutputFunc` (blank lines) still counts.
- **`ProcessStartTime` is a package-variable seam** (`ps -o lstart= -p <pid>`, bounded by `processStartTimeout` 5s so a wedged `ps` cannot stall a step or daemon startup) — the start time recorded in `agent_processes` and compared by the orphan reaper; tests replace it.
