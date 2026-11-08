# internal/db — SQLite Persistence

SQLite with WAL mode, single writer (`MaxOpenConns=1`), foreign keys on. `schema.sql` is the canonical schema for fresh databases; existing ones are upgraded by the `migrations` ladder in `db.go`.

## Critical Invariants

- **A schema change is a migration AND a `schema.sql` edit in the same change** — append `migrateVN` to the `migrations` ladder (`migrations[0]` upgrades 1 → 2, so `latestSchemaVersion` is derived as `1 + len(migrations)`, never hardcoded) and mirror the change in `schema.sql`; handle NULL defaults for existing rows
- **`ClaimTask(id)` is atomic: pending → running with `started_at`** — returns false if not pending; prevents duplicate execution
- **Every status write except the `ResetTaskFor*` force paths goes through `writeStatus`** (`ResetTaskForResume` also uses it, with an explicit running/summarizing_step from-list) — one `UPDATE ... WHERE id = ? AND status IN (...)` so the transition check (`task.CanTransition`) and the write are atomic; a rejected write logs task id/from/to and returns `*task.TransitionError`, a missing task is a silent no-op
- **`started_at` is write-once** — `ClaimTask` sets the real start; `UpdateTaskStatus(StatusRunning)` uses `COALESCE(started_at, ?)` because a task re-enters "running" many times per run (`markSummarizingStep` restores it after every per-step summarization), and an unconditional write reported the duration of the last summarizer round trip instead of the run. The retry paths `NULL` the column to re-arm it
- **`GetClaimableTasks(now)` filters blocked dependencies and tasks whose `not_before` is after `now`, orders by priority desc then `created_at` asc** — ordering matters for fairness; `not_before` and `now` are both UTC (the DSN stores every bound time as UTC; the explicit `.UTC()` calls are redundant but harmless) so the DATETIME text comparison is consistent
- **Timestamps are stored as UTC `YYYY-MM-DD HH:MM:SS[.f]+00:00`** via the DSN options `_time_format=sqlite&_timezone=UTC` in `Open` — bind `time.Time` values, never pre-format them; scanned times come back in UTC, so display code calls `.Local()`. `CURRENT_TIMESTAMP` defaults stay in SQLite's plain UTC `YYYY-MM-DD HH:MM:SS` form. Legacy `time.Time.String()` rows (local offset + `m=` suffix) were rewritten by `migrateV28` and the driver still parses them; any raw `sql.Open` on this DB (tests) that binds `time.Time` must use the same DSN options
- **Parameterized queries only (`?` placeholders)** — never use string interpolation in SQL
- **`taskColumns` and `scanTaskRow`'s Scan arg list must change in lockstep** (now including `track_id`) — a drift silently mis-scans every task row
- **Track slug uniqueness is per-scope via partial unique indexes** (`idx_tracks_project_slug` / `idx_tracks_global_slug`) — a plain `UNIQUE(project_id, slug)` would NOT cover global tracks because SQLite treats NULLs as distinct
- **Track slugs cannot be empty or purely numeric** — numeric refs resolve as track IDs everywhere (`resolveTrackRef`, `--track`, `--parent`), so a numeric slug would be unreachable; rejected in `CreateTrack`
- **Track parent scope rule + depth cap (10) are enforced in `CreateTrack`** — parents must be same-or-broader scope (project child → global parent OK, never the reverse, never cross-project); creation-time depth check is the only cycle guard because tracks cannot be re-parented
- **Fanout identity is written in the child's INSERT** (`CreateFanoutChildTask`), never patched on afterwards, and is unique on `(fanout_parent_id, fanout_step, fanout_item)` via the partial index `idx_tasks_fanout_item`
- **`create_tasks_and_wait` child identity is written in the child's INSERT** (`CreateSpawnedChildTask`), unique on `(spawn_parent_id, spawn_step, spawn_key)` via the partial index `idx_tasks_spawn_key` (`migrateV32`); `GetSpawnedChild` looks a child up by it (nil when absent) and `ReleaseSpawnKey` clears it so a failed child's key can spawn again. The columns are not in `taskColumns`; `spawn_parent_id` is `ON DELETE SET NULL`
- **`DeleteProject` is one transaction that refuses (`*ActiveTasksError`) while any of the project's tasks is non-terminal** — it nulls `periodic_definitions.last_task_id` (no ON DELETE action) before deleting each task through `deleteTaskRows` (the body of `DeleteTask`), then the routine rows, tracks (detaching other projects' tasks from them) and the project row
- **`agent_processes` is keyed `(task_id, step_name)` and cascades on task delete** (`ON DELETE CASCADE`) — it stores process identity only (pid, pgid, start time, `recorded_at`), never a command, env or prompt
- **`verify_note` / `verify_fix_for` (`migrateV34`) are plain task columns in `taskColumns`** — `verify_fix_for` holds the merged task's id with no foreign key, so deleting that task keeps the fix-task marker; `GetOpenVerifyFixTask` returns the project's oldest fix task not `completed`/`failed` (nil when none), and `AppendTaskInput` is a single `input = input || ?` statement
- **`dynamic_workflows` is written with its task in one transaction** (`CreateDynamicWorkflowTask`, which sets `workflow = dynamic:<id>`) and cascades on task and project delete; `GetTask` runs after commit because `MaxOpenConns=1` would deadlock inside it. `DynamicWorkflowGeneration` is an in-memory per-project counter, needing no persistence since it only invalidates the daemon's context cache. `ReplacePendingDynamicWorkflow` is one conditional `UPDATE` (pending, step 0, still `dynamic:<id>`, no `task_steps` rows) holding `dynamicGenMu` across the write and the bump, so no caller may wait on that mutex while holding the single connection. `ReplaceStartedDynamicWorkflow` (conditional on status and cursor) and `EnterDynamicStep` (cursor write conditional on the stored YAML) are single statements that linearize an edit against a step boundary
- **Track context append is a single SQL statement** (`context = CASE ... context || char(10) || char(10) || ?`) — no read-modify-write race under concurrent agents

## File Map

| File | Purpose |
|------|---------|
| `db.go` | `DB` wrapper, open/close, `migrations` ladder, version stamping |
| `schema.sql` | Canonical table definitions applied to fresh databases |
| `project.go` | Project upsert/lookup by path, name, id; default worktree flag; per-project task counts; `DeleteProject` |
| `task.go` | Task create/claim/query/update/reset/delete, commit tracking, dependency edges (`task_dependencies`, BFS cycle check) |
| `task_steps.go` | Per-step results (`task_steps`): create/complete/fail/context read+overwrite/delete |
| `task_waits_on.go` | Parent → child suspension edges (`task_waits_on`) |
| `fanout.go` | Fanout children by parent/step, fanout depth (bounded recursive CTE over `fanout_parent_id`), attempt counter |
| `published_items.go` | Item lists a task's step published for a fanout step (`task_published_items`, one row per task+step, replaced on re-publish) |
| `track.go` | Tracks: create (slug/scope/depth validation), lookup by slug with project-shadows-global, chain, context/description updates |
| `chat.go` | `chats` rows linking task steps to agent chat sessions (used for resume); `headless_restarts` tombstones |
| `agent_process.go` | `agent_processes` rows: the live agent process group (pid, pgid, OS start time) per running task step; upsert/delete/list |
| `dynamic_workflow.go` | `dynamic_workflows` rows: atomic create with the task, get, list active, conditional pre-start and started replace, conditional cursor write; in-memory per-project generation counter |
| `periodic.go` | Routine rows (`periodic_definitions`) and their run history; an empty `cadence` marks an after:-triggered or on-demand routine, excluded from the due-query and the claim; `after_name`/`after_last_task_id` drive `after:` routines (`ListAfterPeriodics`, `ClaimAfterFire`) |

## Conventions

- `task_steps.status` has THREE values: `running`, `completed`, and `failed`. `failed` (`FailTaskStep`) is written only for PARALLEL BRANCH rows, where the join has to tell "ran and lost" from "never started". An ordinary step that fails still leaves its row at `running` — retry-from-step and the TUI key off that, and changing it would be a behavior change well beyond parallel groups.
- Reset variants differ in what they keep: `ResetTaskForRetry` clears step index; `ResetTaskForRetryFromStep` keeps it; `ResetTaskForContinue` also swaps workflow and input; `ResetTaskForResume` keeps step index, current step, `loop_iteration` and all `task_steps` and `chats`, and only resets a running/summarizing_step task. All except `ResetTaskForResume` delete `task_steps`. The `ResetTaskForRetry*`/`ResetTaskForContinue` paths zero `step_attempts` and `last_failure_class` and clear `not_before` (an explicit retry runs now, not at a pending automatic retry's time); `ResetTaskForResume` does NOT reset `step_attempts` (a shutdown-interrupted retry keeps its count), and `ScheduleStepRetry` and `IncrementTmuxStepAttempts` (tmux-status tasks only) are its only incrementing writers. `timeout_attempts` follows the same reset/keep rules (zeroed wherever `step_attempts` is, including `ResetStepAttempts`; kept by `ResetTaskForResume`) and is incremented only by `ScheduleTimeoutRetry`, which records class `timeout` and leaves `step_attempts` alone. Before deleting chats, the `ResetTaskForRetry*`/`ResetTaskForContinue` paths insert a `headless_restarts` tombstone per deleted `kind='headless'` row (`ResetTaskForRetryAtStepResume` only for the later steps it deletes); `ConsumeHeadlessRestart` deletes it once, and `RecordHeadlessSession` and `deleteTaskRows` clear it.
- Images and commit hashes are JSON arrays in TEXT columns; nullable fields scan through `sql.NullString` / `sql.NullInt64` / `sql.NullTime`.
- `blocked_by` is computed from `task_dependencies`, never stored on the task row.
- Tests open a real file with `Open(filepath.Join(t.TempDir(), "test.db"))`.
