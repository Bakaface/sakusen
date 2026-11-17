# internal/merge — Per-Repo Merge Serialization

The deep module that owns the "all merges into the same repo must serialize, and Sakusen never
discards changes or switches branches in the main checkout" invariant. Consolidates logic that
previously lived across the daemon, the workflow engine, and `internal/git`.

## Critical Invariants

- **All merges go through `Coordinator.Finalize()`** — the public surface is intentionally tiny.
  Workflow engine calls `e.coord.Finalize(ctx, t, baseBranch, action, logFn)` and nothing else.
- **Per-repo serialization via a shared `*Lock`** — the daemon owns a `*Locks` registry
  (`Locks.For(repoRoot)` returns a stable per-repo Lock). Multiple Coordinators (e.g., after
  config reload) that point at the same repo share the same Lock so serialization survives.
- **Never touch user state in the main checkout** — Sakusen never discards changes or switches
  branches in the main checkout; if main is dirty or on another branch the merge waits in
  merge-blocked. Readiness (clean, including untracked files, outside `Config.IgnorePaths`, and on
  `baseBranch`) is checked before the merge and re-checked under the lock; a failed re-check
  re-enters the wait without consuming a merge attempt. The merge is `--ff-only` and conflicts are
  resolved in the task worktree, so nothing is ever left half-applied in main.
- **The merge target may be a task worktree** — when the main checkout is not on `baseBranch`,
  `targetCheckout` asks the engine-wired `TargetWorktreeLister` (`SetTargetWorktrees`; the
  engine lists the project's worktree tasks whose branch is `baseBranch`) for the task worktree
  that has it checked out, and fast-forwards THERE (a child merging into its parent's branch).
  Same lock, same invariants: never discard or switch, readiness = clean outside
  `Config.IgnorePaths` and on `baseBranch`, re-checked under the lock; verify, rebase and
  conflict resolution run in the merging task's worktree exactly as for main. The owning task
  must be idle (`acceptsMerges`: awaiting-children, awaiting-approval or terminal) — a running,
  tmux, finalizing (etc.) owner is a merge-blocked blocker, never touched. With no lister, or no
  task worktree on the branch, only the main checkout can take the merge (today's blocker).
- **`Config.SkipVerifyParentMerges` skips verify for merges into a parent task's branch** — `skipVerifyForParentMerge` is true when `baseBranch` is checked out in another task's worktree (the `TargetWorktreeLister` result), covering both the pre-merge verify and the post-rebase re-verify; the skip is logged once. The parent's own merge into the base is unaffected.
- **`merge-blocked` means "waiting, nothing touched on main"** — the wait sets it with the
  blocker (wrong branch, or the blocking paths) as the status detail (`error_message`), and on
  success restores the prior `t.Status` with an empty detail. `Config.CleanTargetTimeout` (0 =
  forever) fails the wait with `ErrTargetDirtyTimeout`.
- **Conflict resolver is engine-supplied** — `ConflictResolver` is wired by the workflow engine
  (typically spawns a Claude agent to fix conflicts and stage). A nil resolver means conflicts
  abort the merge — never silently succeed.
- **Only a verified tip is fast-forwarded, unless `Config.MergeOnVerifyFailure`** — when `Config.VerifyCommand` is set, `merge()` runs it
  (`sh -c` in the worktree root, own process group, `Config.VerifyTimeout`) after the worktree commit
  and again after every `refreshFromBase` that moved the task tip. Failure or timeout returns a wrapped
  `ErrVerifyFailed` before any merge attempt; the daemon records it as `merge-failed`, worktree kept.
  A failure (never a timeout or cancellation) is re-run up to `Config.VerifyRetries` more times on
  the same tip, each attempt with its own timeout. Every attempt's full output (capped at
  `maxVerifyOutputBytes`) is appended to `verify.log` in `Config.TaskLogsDir(t.ID)` (nil/"" disables
  it; a write failure only logs a warning); task.log gets the 16 KB tail plus a pointer line, and the
  error leads with `salientVerifyLines` (`--- FAIL:` + assertion lines, `panic:`, races, `FAIL\t<pkg>`;
  `[task] ` line prefixes from mise-style runners are tolerated)
  ahead of a 2 KB tail.
  With `MergeOnVerifyFailure` (git.verify_on_failure `ignore`/`fix_task`) the same failure logs
  `merging anyway (non-blocking verify)` and the merge proceeds, at all three verify points; a
  cancellation is still an error in every mode. `merge()` keeps the latest verify outcome of the
  CURRENT tip (a re-verify replaces it, a refresh that did not move the tip keeps it, a skipped
  verify has none), and after a successful ff calls the engine-wired `VerifyReporter`
  (`SetVerifyReporter`, outside the lock) once when that outcome failed or passed only after a failed
  attempt (flaky, any mode), with the target checkout's HEAD and `ParentMerge` from
  `mergesIntoTaskBranch`. A failure superseded by a passing re-verify is not reported.
- **Base moving after a successful rebase is progress, not a failed attempt** — once a
  `refreshAndReverify` in the current `merge()` call has succeeded, a fast-forward failure where
  `IsAncestor(baseBranch, t.Branch)` is false takes another refresh without consuming an attempt
  (also on the last attempt), logged as `Merge attempt k/N not counted: <base> moved during rebase;
  retrying without consuming an attempt (round r/R)`. Bounded by `Config.MaxRebaseRounds` (default
  10, one counter per `merge()` call); a divergence after that fails at once with a wrapped
  `ErrBaseKeptMoving` (merge-failed). Still counted (`Merge attempt k/N failed (counted)`): attempt
  1's ff failure, any ff error where base is still an ancestor or the ancestry check errors, and
  an error from the under-lock readiness check (`lockedMerge` returns an empty target).
  Refresh, resolver and (in block mode) verify failures still end the merge at once. Rebase and conflict
  resolution stay outside the lock on purpose: verify must run on a rebased tip before the ff, so
  the rebase cannot move under the lock.
- **The commit message command never blocks a commit** — both worktree commits (`commit()` and the
  one at the top of `merge()`) take their message from `commitMessage`. With
  `Config.CommitMessageCommand` set it stages, then runs the command via `bash -c` in the worktree
  root (own process group, `Config.CommitMessageTimeout`, default 2m) with the staged diff on stdin
  (capped at `maxCommitDiffBytes`) and `SAKUSEN_TASK_ID`/`SAKUSEN_TASK_TITLE`/`SAKUSEN_WORKTREE`/
  `SAKUSEN_PROJECT_PATH`/`SAKUSEN_PURPOSE=commit_message` (+ `SAKUSEN_TRACK_ID`); the first
  non-empty stdout line is the message. Any failure, timeout or empty output logs the reason and
  falls back to `gitpkg.ConventionalCommitFromTitle`; nothing staged skips the command.
- **Finalize squashes the task's trailing checkpoint commits first** — `commit()` and `merge()` (after the empty-branch guard) call `squashCheckpoints` → `SquashTrailingCheckpoints(worktree, t.ID)`, which `reset --soft`s past the contiguous first-parent run of single-parent commits whose subject starts with `gitpkg.CheckpointPrefix(t.ID)` (`wip(sakusen): <id> `), BEFORE `commitMessage`, so the message command sees the combined diff staged and the final commit, verify, rebase and recorded hash cover the whole task as without checkpoints. Any other commit (agent, `merge_into_parent` child, merge, another task's checkpoint) ends the run and is never rewritten. A squash error fails `merge` with `checkpoint squash failed` (merge-failed) before verify; the squash is idempotent, so a retried finalize commits the staged result. The engine also squashes before a tmux step starts, so finalize may find nothing to squash
- **Non-worktree mode short-circuits** — when `task.Worktree == false`, `Finalize` skips every
  action (commit and merge): nothing is committed or merged and only a log line is written.
- **`Coordinator.Plan` is the side-effect-free description of `Finalize`** — it shares
  `mergesIntoTaskBranch` with `skipVerifyForParentMerge`, so templates (`{{task.finalize}}`,
  `{{git.verify_applies}}`) and the merge cannot disagree about parent merges or verify. It takes
  no lock and is evaluated live.

## File Map

| File | Purpose |
|------|---------|
| `coordinator.go` | `Coordinator`, `Config`, `Lock`, `Locks`, the `Finalize` pipeline, conflict-retry, `waitForReadyTarget`, `targetCheckout` / `targetWorktree` (target resolution), commit-recorder hooks, `VerifyReport` / `VerifyReporter` / `reportVerify` |
| `verify.go` | Pre-merge verify command: `verify` (attempt loop, returns the tip's `verifyOutcome`), `runVerifyCommand` (capped capture), `writeVerifyLog`, `salientVerifyLines`, `verifyFailureDetail`, `ErrVerifyFailed`, output tail capping |
| `commitmsg.go` | Commit message command: `commitMessage` (with fallback), `runCommitMessageCommand`, diff capping |
| `commitmsg_test.go` | Unset/used/fallback (failure, timeout, empty)/stdin/env, merge path, diff capping |
| `coordinator_test.go` | Unit tests for the pipeline + locking |
| `verify_test.go` | Verify pass/fail/timeout, re-verify after rebase, salient-line extraction, verify.log, retries |
| `verify_on_failure_test.go` | `MergeOnVerifyFailure` and the `VerifyReporter`: merge anyway on failure/timeout/post-rebase failure and parent merges, superseded failure not reported, flaky pass reported in both modes, nothing reported on a clean/unset/skipped verify, interruption still fails |
| `task_worktree_target_test.go` | Merges into a branch checked out in a task worktree: ff, dirty/busy blocking, sibling sequence |
| `rebase_rounds_test.go` | Uncounted rebase rounds: base moving before the last attempt's ff (clean and resolver paths), `MaxRebaseRounds` bound / `ErrBaseKeptMoving`, verify failure inside a round ends the merge (block mode) and decides the reported outcome (non-block mode), non-divergence ff failures and ancestry/readiness-check errors still counted |
| `plan_test.go` | `Coordinator.Plan`: parent vs. base merge, verify skip, no-worktree, empty action |

## Patterns

- `Finalize(ctx, t, baseBranch, action, logFn)` is the only entrypoint callers should use. The
  `action` ("commit"/"merge"/"none") is resolved per-task by the caller (workflow-level override
  falling back to the project-level `on_complete`), not stored on the Coordinator.
- `NewCoordinator(repoRoot, lock, cfg, resolveConflicts, setStatus, recordCommit,
  setStatusDetail, onBlocked)` zero-fills sensible defaults (`MaxAttempts = 3`,
  `MaxRebaseRounds = 10`, `BlockedPollInterval = 10s`, empty Lock if nil). Every callback is nil-safe.
  `setStatusDetail` (wired to `UpdateTaskStatusError`) writes the merge-blocked detail;
  `onBlocked` fires once per entry into merge-blocked (the engine posts a desktop notification).
- `Config.CleanTargetTimeout` (0 = wait forever) turns a long merge-blocked wait into a wrapped
  `ErrTargetDirtyTimeout`, which the daemon records as `merge-failed` with the worktree kept.
  `Config.IgnorePaths` are git glob pathspecs excluded from the dirtiness check
  (`git.Repo.ChangedPaths`).
- Status writes happen **outside** the per-repo lock via the `StatusSetter` callback so they
  can take DB mutexes without inversion.
