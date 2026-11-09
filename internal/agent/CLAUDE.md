# internal/agent — Agent State Management

Agent state machine and concurrent agent manager. Load `/claude-process` skill before making
substantial changes (also covers `internal/runner/`).

## Critical Invariants

- **Manager enforces `maxConcurrent` limit** — excess agents queued, not dropped.
- **State transitions route through Manager methods**, never direct field assignment.
- **OnStateChange callback fires outside the mutex** (deadlock prevention).
- **Parallel-branch slots count against `maxConcurrent`** — a task's first branch slot borrows its own slot, each further one costs a unit, and waiting branches are served before pending tasks.
- **`StopAgentAndWait` is for callers about to reset the task** — it marks the run superseded, so its terminal transition never fires (state stays `Stopped`), and returns only after the run has unwound; a run that already ended keeps its outcome and its callback has returned first. Plain `StopAgent` still ends `Stopped → Failed`/`Completed`.
