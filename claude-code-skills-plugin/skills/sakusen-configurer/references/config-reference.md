# Sakusen Configuration Complete Reference

## Contents

- [Agents Section](#agents-section)
- [Summarizer Section](#summarizer-section)
- [Merge Conflicts Section](#merge-conflicts-section)
- [Git Section](#git-section)
- [Finalization (`on_complete`)](#finalization-on_complete)
- [Merge Section (clean-target wait)](#merge-section-clean-target-wait)
- [Retry Section](#retry-section)
- [Poll Interval](#poll-interval)
- [Options (TUI Display)](#options-tui-display)
- [Notifications Section](#notifications-section)
- [Worktree Sync Paths](#worktree-sync-paths)
- [Worktree Setup Commands](#worktree-setup-commands)
- [Tmux Setup Command](#tmux-setup-command)
- [Tmux Session Hibernation](#tmux-session-hibernation)
- [Prompt Includes (`.sakusen/prompts/`)](#prompt-includes-sakusenprompts)
- [Step Configuration, Loops, Cross-Task References](#step-configuration-loops-cross-task-references) — moved to [workflow-building.md](workflow-building.md)
- [Task States](#task-states)
- [Task Priorities](#task-priorities)
- [Continue Workflow](#continue-workflow)
- [Legacy Config Formats (Removed)](#legacy-config-formats-removed)
- [Complete Example](#complete-example)

## Agents Section

```yaml
default_agent: claude          # slug steps fall back to; defaults to "claude" when unset

agents:
  claude:
    mode: headless             # "headless" (default) or "tmux"
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
  claude-tmux:
    mode: tmux
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-tmux.sh"'
    resume_command: 'claude --dangerously-skip-permissions --resume "$SAKUSEN_SESSION_ID"'
    chat_log_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-chat-log.sh"'
    env:
      MY_VAR: value            # extra env for every spawn of this agent
```

Every workflow step runs one of these shell commands (via `sh -c`, in the task workdir). See SKILL.md → Agents for the full field table, the selection cascade (step `agent:` → workflow `agent:` → `default_agent:` → `"claude"`), the `SAKUSEN_*` environment contract, the tmux turn-end sentinel convention, and v1 limitations.

`agents:` and `default_agent:` may also be set in the global `~/.sakusen.yml`; project-tier records override global ones **per slug, wholesale** (records are not field-merged, and a redefinition replaces the record's `variants:` too).

An agent may declare `variants:` (variant name → partial record): each variant inherits every parent field, overrides what it redefines (`env` merges per-key, variant wins), and becomes an ordinary agent named `<parent>:<variant>` usable anywhere a slug is accepted. A ref may stack several of a parent's variants as modifiers in any order (`claude-tmux:sonnet:with-plugins` ≡ `claude-tmux:with-plugins:sonnet`); two modifiers setting the same env key or field to different values is a load error. Variants cannot nest and cannot unset a parent field. The top-level `agent_aliases:` map (alias → agent, variant, or composed ref) adds stable semantic names, merged per-key across tiers (more-local wins, so a project can re-point a global alias):

```yaml
agents:
  claude:
    command: >-
      claude -p "$(cat "$SAKUSEN_PROMPT_FILE")" --model "$SAKUSEN_MODEL"
      $([ "$SAKUSEN_PLUGINS" = true ] && echo --plugin-dir=./plugins)
      --verbose --output-format stream-json
      | "$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-stream-format.sh"
    env:
      SAKUSEN_MODEL: default
      SAKUSEN_PLUGINS: "false"
    variants:
      opus:
        env:
          SAKUSEN_MODEL: claude-opus-4-1   # env-override pattern: parent command reads "$SAKUSEN_MODEL"
      with-plugins:
        env:
          SAKUSEN_PLUGINS: "true"

agent_aliases:
  headless-implementer: claude:opus                 # swap the role's implementation in one place
  smart-conversationist: claude:opus:with-plugins   # composed ref: one modifier per dimension
```

See SKILL.md → Variants / Agent aliases for the full rules (inheritance semantics, composition and the conflict rule, validation errors, cross-tier behavior).

`sakusen init` scaffolds the two records above plus the user-owned scripts under `.sakusen/agents/` (they require `claude` and `jq` on PATH; steps reference them via `$SAKUSEN_PROJECT_PATH` so worktrees share the project-root copies). Swap the commands to use any other tool.

There is no system-prompt injection: the fully-resolved step prompt is delivered via `$SAKUSEN_PROMPT_FILE`, and attached images are appended to the step prompt itself. To customize system-level behavior, bake flags into the agent's `command` (e.g. `claude --append-system-prompt "..."`).

---

## Summarizer Section

```yaml
summarizer:
  agent: claude:haiku          # headless slug from `agents:` (variants/aliases work)
  max_prompt_bytes: 380000     # optional; >0 enables map-reduce chunking of huge chats
  title_prompt: "..."          # optional; overrides the built-in AI title prompt
  slug_prompt: "..."           # optional; overrides the built-in AI slug prompt
  slug_agent: "..."            # optional; runs the slug call on its own agent
```

The utility LLM used for `summarize_chat` step context, the final task summary, and AI task titles and slugs. `SAKUSEN_PURPOSE` identifies the call site (`summarize`, `summarize_chat`, `summarize_chat_chunk`, `title`, `slug`). Title and slug calls run with the task's project root as working directory (summarize calls use the task's worktree), so context-loading commands like `claude -p` pick up that project's instructions rather than the daemon's cwd.

The runner:

- `agent: <slug>` — a **headless** agent from the `agents:` registry, invoked through the file contract: the prompt is written to a scratch `$SAKUSEN_PROMPT_FILE` (never the task worktree — titles run before one exists), the answer is read from `$SAKUSEN_RESULT_FILE` (falling back to the tail of stdout), and `$SAKUSEN_PROJECT_PATH` plus the agent's `env:` are exported. Unknown or tmux-mode slugs are load errors.

There is no bare-command runner: `summarizer.command` and `slug_command` are not keys (`sakusen validate` reports them as unknown).

`title_prompt` / `slug_prompt` replace the built-in prompts for the title and slug calls; `{{input}}` is substituted with the task input (a prompt without the placeholder gets the input appended). `slug_agent` runs the slug call on a different agent (model or tool) than the rest of the summarizer work; it falls back to `agent` when unset, and setting one alone enables AI slugs without enabling AI titles or summaries.

The slug answer is used **verbatim** (surrounding whitespace aside) — it is never shortened, re-cased or re-shaped, so its full wording reaches the branch name and worktree path. An answer that isn't a single token of letters, digits, dashes, underscores or dots is rejected and the slug falls back to the slugified title.

When the block is omitted, everything degrades gracefully: titles fall back to a truncated task input, slugs to the slugified title, summarize passes are skipped with a warning (or fail the task when a step sets `require_context: true`).

`summarizer:` merges **wholesale** across config tiers: a project block replaces the global one entirely rather than merging field by field.

---

## Merge Conflicts Section

```yaml
merge_conflicts:
  agent: codex                 # optional; omit → workflow agent → default_agent → "claude"
  timeout: 10m                 # optional; 10m is the default
  prompt: |                    # optional; replaces the built-in prompt body entirely
    Resolve the conflict markers left by merging `{{git.base_branch}}` into `{{task.branch}}`:

    {{conflict.files}}

    Stage each resolved file with `git add`. Do not commit.
```

Configures the agent-driven merge-conflict resolver (`SAKUSEN_PURPOSE=merge_conflict`). Like the summarizer, the role block holds the role's knobs while `agent:` picks a **headless** runner from the registry (variants and aliases are valid targets). An explicit `agent:` must resolve and be headless — both are load errors otherwise; with no explicit agent the cascade is workflow `agent:` → `default_agent:` → `"claude"`, and a tmux-mode result falls back to a headless `"claude"` record. `timeout` is a duration string (`30m`, `1h30m`, `200ms`), validated at load.

`prompt` replaces the built-in body wholesale (it is not a preamble). `{{conflict.files}}` renders the conflicted files as one `` - `path` `` line each; task and git variables resolve as usual, while step, loop and track variables resolve empty because no step ran. The block merges wholesale across tiers.

---

## Git Section

```yaml
git:
  base_branch: main                              # Base branch for worktrees (default: system default)
  branch_template: "sakusen/{{task_id}}-{{task_slug}}"  # Branch naming template
  verify_command: mise run check                 # Run before an on_complete: merge (default: none)
  verify_timeout: 15m                            # Limit per verify run (default: 15m; "0" = no limit)
  verify_parent_merges: true                     # false = skip verify for merges into a parent task's branch (default: true)
  verify_retries: 0                              # Extra runs after a failure (not a timeout), same tip (default: 0; must not be negative)
  verify_on_failure: block                       # block | ignore | fix_task (default: block)
  verify_fix_workflow: ""                        # Workflow of fix tasks (default: project default workflow; must exist)
  verify_fix_priority: high                      # Priority of fix tasks: low|medium|high|urgent (default: high)
  checkpoint_commits: true                       # wip(sakusen) checkpoint commits per headless step (default: true)
  push_after_merge: true                         # Push the target branch to origin after a merge, if origin exists (default: true)
  commit_message_command: ./bin/commit-msg       # Writes the daemon's commit messages (default: none)
  commit_message_timeout: 2m                     # Limit per message run (default: 2m; must be positive)
```

> **Note:** `on_complete` is a **top-level** key (see "Finalization" below), not part of the `git:` section. The legacy `git.on_complete` location was removed — configs that still use it produce a migration error.

### Checkpoint Commits

`checkpoint_commits` (bool, default `true`, later tier wins) applies to worktree tasks. After each
successful headless step that changed the tree (a dirty path other than `.sakusen-output.log`),
Sakusen commits the worktree as `wip(sakusen): <task-id> <step>`; a shared parallel group is one
checkpoint named after the group. Before a step is re-run after an interruption (automatic retry,
crash/shutdown recovery, `sakusen retry --resume`), a dirty worktree is committed as
`wip(sakusen): <task-id> <step> interrupted`, and a resumed agent is told to check `git log` for it.
Tmux steps are never checkpointed. Before a tmux step starts, the task's trailing checkpoint
commits are folded back into staged changes, so the interactive agent finds a dirty tree and commits
it with a real message rather than pushing `wip(sakusen)` commits. `on_complete: commit`/`merge`
likewise folds them into the final commit, so the merged history and commit message are what they
would be without checkpoints. Both fold only the contiguous run at `HEAD`: a checkpoint followed by
another commit (an agent's own commit, a fanout child merged with `merge: parent`) stays in history, as do
checkpoints with `on_complete: none` when no tmux step follows them. Set it to `false` to keep
everything uncommitted until finalize.

### Branch Template Variables

| Variable | Description |
|---|---|
| `{{task_id}}` | Numeric task ID |
| `{{task_slug}}` | URL-safe slug from title |
| `{{task.id}}` | Same as `{{task_id}}` |
| `{{task.title}}` | Raw task title |
| `{{task.slug}}` | Same as `{{task_slug}}` |

### Verify Command

When `verify_command` is set, an `on_complete: merge` runs it via `sh -c` in the task worktree
root after the final commit and before the merge. If the merge has to rebase the task branch onto
a base branch that moved (including after merge-conflict resolution), it runs again on the new
tip, so the code that lands is the code that was verified. With the default
`verify_on_failure: block`, a non-zero exit or a timeout cancels the merge: the task becomes `merge-failed` with the worktree and branch kept, the output tail is
written to the task log with a pointer to the full output, and `error_message` names the failure.
The full output of every attempt (passing ones too) is appended to
`.sakusen/logs/<task id>/verify.log`, each under a header with the attempt number, timestamp, tip
and command. After the outcome and the verify.log path, `error_message` lists the lines that
identify the failure (`--- FAIL:` with its assertion lines, `panic:`, `WARNING: DATA RACE`,
`FAIL\t<pkg>`; deduplicated and capped) ahead of a short output tail, staying around 4 KB. Fix the cause
and `retry_merge` (TUI `M`, CLI `sakusen retry-merge <id>`) to re-run only finalization, with no
agent step re-run. `on_complete: commit`/`none` never run it.

`push_after_merge` (bool, default `true`, later tier wins): after an `on_complete: merge` lands in the
project checkout and the repository has an `origin` remote, Sakusen runs
`git push origin <target>:<target>` there without prompting for credentials. A follow-up's merge
into its origin's unmerged branch is also pushed when that branch already exists on `origin` (it has
an `origin/<branch>` remote-tracking ref or a same-named upstream on `origin`), whether it landed in a
checkout or by fast-forwarding the ref. A local-only branch is never pushed for the first time, and
any other merge into a task's branch (a parent's, or another task's named with `--target`) is never
pushed. The push is never forced: a rejected non-fast-forward push, like any failed push, logs
`Warning: push to origin failed: …` in the task log, leaves the remote alone, and the task still
completes, since the merge has landed.

`verify_parent_merges` (bool, default `true`) controls merges whose target is a parent task's
branch (fanout children with `merge: parent`). Set it to `false` to skip `verify_command` for those and log a line in
the task log; the parent's own merge into the base branch is always verified.

`verify_retries` (int, default `0`) re-runs a failed verify up to N more times on the same tip
before declaring `merge-failed`, so one flaky failure does not strand dependent tasks. A timeout
is never retried. Each attempt gets its own full `verify_timeout` and is logged in the task log.

`verify_on_failure` makes a failing verify non-blocking: an autonomous task never gets stuck on
tests. `block` (default) is the behavior above. `ignore` and `fix_task` merge anyway after the last
failed or timed-out attempt, at every verify point (before the merge, after a rebase, and for
merges into a parent task's branch); a daemon shutdown that interrupts verify still stops the
merge. The task completes, so tasks `blocked_by` it proceed, and the failure is recorded as a
`Verify note:` (command, outcome, merged commit, verify.log path, failing lines) in the task's
`verify_note` field (`get_task`, `sakusen tasks <id>`) and appended to its context. A verify that
passed only on a retry gets a flaky note in every mode and never a fix task.

`fix_task` also starts a fix task in the same project, targeting the same branch, with workflow
`verify_fix_workflow` (default: the project's default workflow; an unknown name is a load error)
and priority `verify_fix_priority` (default `high`). Its input names the verify command, the
failing lines, the verify.log path and the merged task's id, title and commit, says whether the
failure reproduces on the base branch (`unknown (not checked)`), and asks to fix the tests or the
code so the command passes, making a flaky test deterministic rather than deleting it. Only one
fix task is open (not completed or failed) per project at a time: a later failure is appended to
the open fix task's input, unless the same failing lines (or, when none are recognised, the
same result line) are already there. A fix task whose own
verify fails merges per the mode but never spawns another, and neither does a merge into a parent
task's branch (the parent's own merge is verified).

All verify keys merge per key across tiers like the other `git:` keys (`~/.sakusen.yml`, then the
project); an explicit `verify_retries: 0` overrides a lower tier. An unparseable or negative
`verify_timeout`, a negative `verify_retries`, or an unknown `verify_on_failure` /
`verify_fix_priority` value, is a hard load error.

### Commit Message Command

When the daemon commits a task worktree (`on_complete: commit`, and the final commit before an
`on_complete: merge`), the message is derived from the task title by default: the leading verb
picks the type, giving `<type>: <lowercased title>` with no scope. Set `commit_message_command`
to have a command write it from the actual change instead. After staging, the daemon runs it via
`bash -c` in the task worktree root with:

- **stdin**: the staged diff (`git diff --cached`), capped at 128 KiB with a truncation note.
- **env**: the daemon's environment plus `SAKUSEN_TASK_ID`, `SAKUSEN_TASK_TITLE`,
  `SAKUSEN_WORKTREE`, `SAKUSEN_PROJECT_PATH`, `SAKUSEN_PURPOSE=commit_message` and, when the task
  is on a track, `SAKUSEN_TRACK_ID`.

The first non-empty line of stdout is the commit message. If the command exits non-zero, runs past
`commit_message_timeout` (default `2m`), or prints nothing, the daemon logs the reason to the task
log and falls back to the title-derived message: the command never blocks a commit. It is not run
when there is nothing to commit.

Pipe the diff to a headless agent CLI for one-line `<type>(<scope>): <subject>` messages:

```yaml
git:
  commit_message_command: >-
    claude -p --model haiku "Write a one-line conventional commit message, <type>(<scope>): <subject>, for the staged diff on stdin. Print only the message."
```

Both keys merge per key across tiers like the other `git:` keys, so this usually lives in
`~/.sakusen.yml`. An unparseable, zero or negative `commit_message_timeout` is a hard load error.

---

## Finalization (`on_complete`)

```yaml
on_complete: commit    # top-level: "commit", "merge", or "none" (default: "commit")
```

Controls what Sakusen does after a task's workflow finishes:

- `"commit"` — Commits changes in the worktree (default)
- `"merge"` — Merges the task branch into base branch
- `"none"` — Leaves changes in the worktree branch without action

It can be overridden per-workflow via a workflow-level `on_complete:` key.
Resolution is **most-specific-wins**:

1. The workflow's own `on_complete`, wherever the workflow was defined (project
   **or** global)
2. The project `.sakusen.yml` top-level `on_complete`
3. The global `~/.sakusen.yml` top-level `on_complete`, or the built-in default
   `commit`

`on_complete` is a property of the workflow's shape — whether its last step is a
human gate — so an explicit workflow value is authoritative in every project that
adopts it. To use a different value for a global workflow, shadow it by name in
the project and set `on_complete` there.

> Moved here from the former `git.on_complete`. The old location now errors.

---

## Merge Section (clean-target wait)

Before an `on_complete: merge` lands, Sakusen waits until the target repo's main checkout has no
uncommitted changes (`git status --porcelain`, so untracked files count). While it waits the task
is `merge-blocked` and its `error_message` (get_task / list_tasks, the TUI `Error:` line) lists the
blocking paths; it is cleared when the wait ends. The wait never resets or cleans the main
checkout. A fanout child with `merge: parent` lands on its parent's branch, so it waits on the
parent's worktree instead (same rules — see workflow-building.md → Fan-out Steps).

Where a merge lands, first match winning:
- the main checkout, when it is on the target branch;
- a fanout parent's worktree (or another task's worktree) with the target checked out;
- any other git worktree (`git worktree add`) with the target checked out — the same clean wait,
  with `error_message` naming that worktree's path (`worktree <path> has uncommitted changes: …`);
- when the target is checked out nowhere and is not `git.base_branch`, the branch ref itself: a
  direct fast-forward (compare-and-swap `git update-ref`, rebasing first if the branch moved) with
  no wait and no checkout touched.

The base branch never lands on its ref: some checkout must hold it (the main checkout, a task
worktree or another git worktree); otherwise the task is `merge-blocked` with
`main checkout is on branch X instead of <base>`. The top-level `merge:` block tunes the wait:

```yaml
merge:
  clean_target_timeout: 30m  # fail the merge after this long blocked; empty/"0" waits forever (default)
  ignore_paths:              # git glob pathspecs, relative to the repo root, that do not count as dirty
    - "scratch/**"
    - "**/*.tmp"               # `*` does not cross `/`; "*.tmp" matches only top-level files
```

When `clean_target_timeout` elapses with the target still dirty, the task becomes `merge-failed`
with the worktree and branch kept and an error naming the blocking paths. The timeout is checked
at each 10s poll, so it may fire up to one poll late. Both keys merge per field across tiers: an
empty `clean_target_timeout` inherits, a non-empty `ignore_paths` replaces the inherited list. An
unparseable or negative duration, or an empty ignore pattern, is a hard load error.
`ignore_paths` affects only this wait. Set `notifications.on_merge_blocked` for a desktop
notification each time a merge becomes blocked.

---

## Retry Section

```yaml
retry:
  max_attempts: 2      # retries of a failed step after its first run (default 2; 0 = never retry)
  backoff_min: 30s     # delay before the first retry (default 30s)
  backoff_max: 15m     # backoff cap (default 15m)
  quota_wait: 30m      # wait after a quota failure with no parsed reset (default 30m; 0 = retry with backoff)
  max_resumes: 3       # resumes of one headless agent session (default 3; 0 = never resume)
```

A failed headless step (including a parallel group whose branches failed) returns to `pending` at the same step and is retried up to `max_attempts` times, after `backoff_min` doubled per retry, capped at `backoff_max`, with ±20% jitter. Once the retries are spent the task fails with `; giving up after N attempts`, N being the total runs (`max_attempts + 1`); log and error lines show `attempt n/N`. `max_attempts: 0` disables retries of counted failures; a quota failure still waits for its reset or `quota_wait` without counting, so stopping it promptly also needs `quota_wait: 0`. The failure is classified from its result and output tail, and the class is recorded in `last_failure_class`:

- **transient** (API error, overload, network, idle timeout): retried within `max_attempts`.
- **permanent** (any other error): retried within `max_attempts`.
- **timeout** (the step's wall-clock `timeout:` expired): retried within `max_attempts`.
- **quota** (usage limit reached): waits until a minute after the parsed reset time (capped at 24h), else for `quota_wait`, without counting toward `max_attempts`. With `quota_wait: 0` and no parsed reset, it is retried with the backoff and counted like any other failure.

Dependent tasks are cascade-failed only on the final failure. The attempt counter resets when the step succeeds and on a manual retry.

`retry:` is accepted at the global, project, workflow and step level (including parallel branches). Each field resolves independently: step > workflow > project > global > defaults. Validation (hard load error, also reported by `sakusen validate`): `max_attempts ≥ 0`; `max_resumes ≥ 0` (negative values are rejected); durations must parse as duration strings (`30m`, `1h30m`, `200ms`; units `ns`, `us`, `ms`, `s`, `m`, `h`) and be non-negative; the resolved `backoff_max` must be ≥ `backoff_min`; unknown keys inside `retry:` are rejected.

Retries apply to headless steps only. A tmux turn that ends on an API error or usage-limit message blocks auto-advance instead; the task stays in `tmux` for the user. Loop `exit_condition.command` gates use the step's backoff for their own in-process retries (3 attempts).

### Idle Timeout

```yaml
idle_timeout: 15m      # default 15m; 0 disables
```

Stops an agent that has produced no output for this long. Accepted at the global, project, workflow and step level (a parallel branch falls back to its group's value); the first tier that sets it wins, step > workflow > project > global > `15m`, so an explicit `0` beats an inherited value. An unparseable or negative value is a hard load error, also reported by `sakusen validate`.

- **Headless steps and parallel branches:** activity is any stdout line (blank lines count), any stderr output, or growth of the step's raw event stream (`$SAKUSEN_RAW_STREAM`) or of `$SAKUSEN_RESULT_FILE`. An idle agent is stopped and the step fails as **transient**, so it retries within `retry.max_attempts` and resumes its session when the agent has a `resume_command`. An agent that redirects all its output into `$SAKUSEN_RESULT_FILE` and writes it only on exit (e.g. `claude -p ... > "$SAKUSEN_RESULT_FILE" 2>&1`) shows no activity while it works: give it `idle_timeout: 0`, or one longer than its longest step.
- **Autonomous tmux steps** (not `human: true`, not `advance: explicit`): activity is the pane working, a turn-end sentinel, or a session (re)start. An idle session is killed and restored on its resumed conversation only when the step has a resumable chat; otherwise the daemon logs once and leaves it running. Each restore counts toward `retry.max_attempts`. A tmux session that vanishes is restored the same way.
- **Sleep guard:** when the machine sleeps (wall time jumps more than 60s past monotonic time, or more than 60s pass between two supervision ticks), the idle timer restarts, so closing a laptop lid does not expire a step. The wall-clock `timeout:` is measured on monotonic time, which already excludes the sleep; it is pushed back only by a tick gap, when the process was suspended.

---

## Poll Interval

```yaml
poll_interval: 5s            # Daemon task-polling cadence (duration string; default 5s)
```

Invalid duration strings are a hard load error. Rarely set per-project.

---

## Options (TUI Display)

```yaml
options:
  number: true               # Show task numbers in the list (default: false)
  branch: true               # Show branch column (default: false)
  target: true               # Show target/base branch column (default: false)
  branchview: false          # Group the list by branch (default: false)
```

Cosmetic-only; does not affect task execution.

---

## Notifications Section

```yaml
notifications:
  enabled: true              # Master toggle (default: false)
  on_complete: true          # Notify when task completes
  on_failed: true            # Notify when task fails
  on_waiting_input: true     # Notify when task awaits human input
  on_merge_blocked: true     # Notify once when a merge starts waiting on a dirty target checkout
```

Every switch defaults to `false`, and a tier that sets the block replaces the lower tier's block
whole, so a switch left out of it is off. `enabled` is the master switch: when it is
`false`, nothing is sent, whatever any override says.

### Per-workflow and per-routine overrides

A workflow or a `routines:` entry may carry its own `notifications:` block to override the
per-event switches for the tasks it runs. Every key is optional:

```yaml
workflows:
  - name: radar-refresh
    notifications:
      on_complete: false       # quiet successful runs
      on_failed: true          # but always report failures
    steps: [...]

routines:
  - name: anki-enrich-nightly
    cadence: "0 3 * * *"
    workflow: anki-enrich
    notifications:
      notify_if:               # "only on change": notify on completion only when...
        step_context_contains: report
        marker: NEW_CARDS      # ...step `report`'s context contains this literal
```

- **Cascade, per field:** routine → the task's workflow → global `notifications:`.
  The first tier that sets a field wins, so a routine that sets only `on_complete` still
  inherits `on_failed` from its workflow or from the global config.
- **No `enabled` key:** an override can silence events but cannot turn notifications on while
  the global `enabled` is `false`.
- **`notify_if`** gates only completion notifications and uses exactly one form:
  - `step_context_nonempty: <step>`: notify if that step's context is non-blank.
  - `step_context_contains: <step>` plus `marker: <literal>`: notify if that step's context
    contains the marker (case-sensitive substring, as in loop `exit_condition`).

  `<step>` must be a step or parallel branch of the workflow (for a routine, the workflow it
  binds). It reads the step's own context, so it behaves the
  same whether or not finalization ran the summarizer.
- **"All Tasks Completed"** is skipped when the task that would trigger it had its own
  notification silenced by an override or by `notify_if`.
- Unknown keys inside an override block are load errors (`sakusen validate` reports them).

---

## Worktree Sync Paths

```yaml
worktree-sync-paths:
  link:                      # Hard-linked into each worktree
    - .docs
    - .env.local
    - config/secrets.yml
  copy:                      # Copied into each worktree (independent files)
    - templates/starter.tpl
```

Files and directories listed here are populated into each new worktree before any setup commands run. Paths are relative to the project root.

Only this `copy:` / `link:` mapping is accepted; a plain list (`worktree-sync-paths: [".env"]`) fails to load.

### `link:` vs `copy:`

| Mode | Mechanism | When edits sync | Cross-filesystem | Best for |
|---|---|---|---|---|
| `link` | hard-link | Yes — shared inodes | Fails — both must be on same FS | Shared docs, configs, lockfiles agents read but rarely modify |
| `copy` | file copy | No — independent | Works | Per-task `.env` overrides, scratch templates, files agents will mutate |

### Symlinks are not supported

`link:` performs **hard-links**, not symbolic links: a linked directory is recreated with each file hard-linked. (One nuance: when the *source* path is itself a symlink, it is replicated as a symlink in the worktree — macOS `link(2)` refuses to hard-link symlinks.) If you need a true symlink (e.g., to a path outside the project root, or across filesystems), create it from a setup command:

```yaml
worktree-setup-commands:
  - ln -s /shared/build-cache {{worktree_path}}/.cache
```

### Entries are plain path strings

Each `copy:` / `link:` entry is a **string path relative to the project root** — the destination inside the worktree always mirrors the source path. There is no per-entry `target`/rename form (both keys are lists of strings). To place a synced file at a different path, use a `worktree-setup-command` to move or symlink it after sync.

A missing source path is skipped silently. A `link:` failure (e.g. cross-filesystem) is collected and reported but does not abort the other entries — and sync failures overall only log a warning; the task proceeds. If a synced file is a hard requirement, verify it in a `worktree-setup-command` instead (those DO fail the task on non-zero exit).

### Per-workflow override

`worktree-sync-paths` (and `worktree-setup-command`, `worktree-setup-commands`, `tmux-setup-command`) may also be set on an individual workflow. A non-empty workflow-level value fully replaces the project-level one for tasks running that workflow:

```yaml
workflows:
  - name: heavy
    worktree-sync-paths:
      link: [.docs, vendor/cache]
    steps:
      - name: implementing
        prompt: "..."
```

---

## Worktree Setup Commands

Run shell commands after worktree creation (and after `worktree-sync-paths` is applied). Use for: installing dependencies, generating files, creating real symlinks, copying secrets from a vault, etc.

Two forms:

```yaml
# Single command
worktree-setup-command: |
  pnpm install --frozen-lockfile --dir {{worktree_path}}

# Multiple commands (run in order; preferred when more than one step is needed)
worktree-setup-commands:
  - pnpm install --frozen-lockfile --dir {{worktree_path}}
  - cp ~/.config/myproject/.env.local {{worktree_path}}/.env.local
  - mkdir -p {{worktree_path}}/.cache
```

If both are set, **both run** — the singular command first, then the list in order.

Each command runs via `sh -c` with the **project root** (not the worktree) as `cwd` — always use `{{worktree_path}}` to address the worktree. `{{worktree_path}}` is the **only** template variable available here (`{{session_name}}` / `{{run_agent}}` exist only in `tmux-setup-command`).

A non-zero exit from any command **fails the task** ("worktree setup failed") and stops the remaining commands. This is the opposite of `worktree-sync-paths`, whose per-path failures only log a warning.

---

## Tmux Setup Command

Run when a step uses tmux mode. Customizes the tmux session layout (windows, panes, initial commands) before the agent starts.

```yaml
tmux-setup-command: |-
  tmux rename-window -t {{session_name}}:0 vim
  tmux new-window -t {{session_name}}:1 -n agent -c {{worktree_path}}
  tmux send-keys -t {{session_name}}:1 '{{run_agent}}' C-m
  tmux new-window -t {{session_name}}:9 -n bash -c {{worktree_path}}
  tmux select-window -t {{session_name}}:1
```

Variables:

| Variable | Description |
|---|---|
| `{{session_name}}` | Tmux session created for the task |
| `{{worktree_path}}` | Absolute path to the task's worktree |
| `{{run_agent}}` | Path to the wrapper script that launches the agent with the `SAKUSEN_*` env exported (prefer this) |
| `{{agent_command}}` | Raw agent shell command from the agent record (lacks the env exports; the old `{{claude_command}}` name is a load error) |

The command runs via `sh -c` with the **worktree** as `cwd`; a non-zero exit fails the session launch.

**Agent-launch control:** when the command contains `{{run_agent}}` or `{{agent_command}}`, Sakusen assumes *you* place the agent (as in the example above) and does not auto-start it. When neither appears, Sakusen starts the agent itself in window 0 after your command runs. If you do not set `tmux-setup-command` at all, Sakusen uses a minimal default that just starts the agent.

---

## Tmux Session Hibernation

Tasks paused in `tmux` status hold a live interactive agent process, and they do not count
against `max_workers`. The top-level `tmux:` block bounds how many of those processes survive
and for how long.

```yaml
tmux:
  hibernate_after: 4h        # idle-at-prompt time before the session is killed; "0" disables
  max_live_sessions: 12      # soft cap on live sakusen tmux task sessions; 0 disables
```

Both keys are on by default at the values above. Hibernating kills the tmux session only: the
task stays in `tmux` status, and its worktree, branch, step cursor and recorded agent
conversation are untouched. Attaching (TUI or `sakusen attach`) wakes the task first, restarting
the agent through its `resume_command`, so the conversation comes back. The TUI renders a
hibernated task with a `[zz]` postfix.

A session is hibernated only when every one of these holds: the tmux monitor reports the pane
idle; a turn-end sentinel left the agent parked at its prompt rather than stalled mid-turn (a
session woken on attach waits for its next turn end, so the cap never reclaims a session you
just woke); no tmux client is attached; no advance is in flight; and the session is genuinely
resumable — a recorded session id for that step (or ad-hoc `continue` / `tmux-direct` session)
**plus** an agent record with a `resume_command`. Agents without `resume_command` are therefore
never hibernated. The `max_live_sessions` cap reclaims eligible sessions oldest-idle-first, only
once they have been idle for at least 30 minutes, and is soft: it never touches busy, attached,
recently-idle or non-resumable sessions and never blocks new work.

Both settings are read **daemon-level**, exactly like `max_workers`: the running daemon uses the
values merged from the global tiers plus its own project file, so setting them in another
project's `.sakusen.yml` has no effect on it. `hibernate_after` is a duration string (`30m`, `1h30m`, `200ms`); an
unparseable duration or a negative value for either key is a hard load error.

---

## Prompt Includes (`.sakusen/prompts/`)

Not a YAML section — a directory. Any templated prompt string can inline a shared passage of
text with `{{prompt.<name>}}`, resolved to `<name>.md` and searched project-first, first hit
wins:

1. `<project>/.sakusen/prompts/<name>.md`
2. `~/.sakusen/prompts/<name>.md`

```yaml
merge_conflicts:
  prompt: "{{prompt.conflict-rules}}"        # .sakusen/prompts/conflict-rules.md
workflows:
  - name: sensible
    summarizer_prompt: "{{prompt.wrap-up}}"
    steps:
      - name: implementing
        prompt: |
          Apply the plan for task #{{task.id}}.
          {{prompt.implementer-core}}
        summarization_prompt: "{{prompt.summary-rules}}\n<chat>{{chat}}</chat>"
```

| Rule | Behavior |
|---|---|
| Valid names | `[A-Za-z0-9_-]+` (kebab-case by convention); anything else is a load error |
| Where it works | step `prompt`, step `summarization_prompt`, workflow `summarizer_prompt`, `merge_conflicts.prompt` — **not** `git.branch_template`, `worktree-setup-command`, or `tmux-setup-command` |
| Resolution order | The include is substituted first, then all other placeholders resolve over the combined text — so an included file may itself use `{{task.id}}`, `{{steps.<name>.context}}`, … |
| Nesting | Depth 1 — an included file containing `{{prompt.*}}` is a load error, except `{{prompt.global:<name>}}` in a project-tier file |
| Extending a global passage | `{{prompt.global:<name>}}` inside `<project>/.sakusen/prompts/<name>.md` inlines `~/.sakusen/prompts/<name>.md`; `<name>` must be the file's own name, the global file may not contain `{{prompt.*}}`, and the form is a load error in a templated field, in a global-tier file, or when the global file is missing |
| Whitespace | One trailing newline is stripped; other leading/trailing whitespace is preserved |
| Missing file | Hard error at config load and from `sakusen validate`, naming the workflow, step, field and both searched paths |

A project shadow that adds one rule to a global passage:

```markdown
<!-- .sakusen/prompts/research-discipline.md -->
{{prompt.global:research-discipline}}

Also check the vendored copy under `third_party/` before proposing an upgrade.
```

There is no top-level `prompts:` map and no agent-level prompt — files only. See
[workflow-building.md → Prompt Includes](workflow-building.md#prompt-includes).

---

## Step Configuration, Loops, Cross-Task References

Moved to [workflow-building.md](workflow-building.md) — the single workflow-authoring
reference. It covers step fields (`description`, `timeout`, `human`, `advance`, `require_context`,
summarization strategies), step context flow, execution mode, loops and their validation
rules, [parallel groups](workflow-building.md#parallel-groups) (the `parallel:` step field —
concurrent headless branches on one worktree, joined by a `require:` policy into one aggregated
step context), [fan-out steps](workflow-building.md#fan-out-steps) (the `fanout:` step field —
either `from` (one child task per item that step publishes with `publish_items`) or `nodes:` (a
declared graph whose entries have `name`, `workflow`, `input`, `needs`, `retries`; the step's
`workflow`/`retries` act as node defaults); `input` defaults to `{{item.input}}`, `merge` to `base`,
`require` to `all`, `retries` to `0`, `allow_empty` to `false` — with `from`, `allow_empty: true`
lets the source step publish nothing and the fanout completes with zero children),
[cross-task references](workflow-building.md#cross-task-references)
(`{{tasks.<id>.<field>}}`), and
[MCP orchestration patterns](workflow-building.md#mcp-orchestration-patterns).

---

## Task States

| Status | Description |
|---|---|
| `pending` | Waiting to be picked up by a worker (and, if set, until its not-before time: `sakusen create --not-before <RFC3339>` / `create_task` `not_before`) |
| `init` | Initializing worktree and environment |
| `running` | Agent is executing |
| `awaiting-approval` | Paused at a `human: true` step |
| `awaiting-children` | Fanout step waiting on its child tasks |
| `tmux` | Running in interactive tmux session |
| `finalizing` | Running post-completion steps |
| `summarizing` | Generating task context summary (also used for the step summary of single-step workflows) |
| `summarizing_step` | Summarizing a completed step's transcript (multi-step workflows) |
| `merge-blocked` | Merge waiting for the checkout holding the target branch to be clean (or for a checkout to hold the base branch); `error_message` lists the blocking paths |
| `resolving-conflicts` | Agent resolving merge conflicts |
| `completed` | Successfully finished |
| `failed` | Execution failed |
| `merge-failed` | Merge or pre-merge verify failed; worktree and branch kept (`retry_merge` re-runs finalization) |

---

## Task Priorities

| Priority | Sort Value |
|---|---|
| `low` | 1 |
| `medium` | 2 (default) |
| `high` | 3 |
| `urgent` | 4 |

---

## Continue Workflow

Pressing `c` on a completed/failed task triggers continuation:
1. TUI shows workflow selection (task workflows)
2. User enters a prompt (enhanced with continuation context)
3. Task resets to `pending` with the selected workflow
4. Daemon picks up and re-executes

For terminal tasks, continuation creates/reuses a worktree and starts an interactive (tmux-mode) agent whose initial prompt includes the task input and any previously captured context.

### Fast-Track Finalization

When finalizing a tmux task with no meaningful changes (ignoring `.sakusen-output.log` and `CLAUDE.md`), the task skips summarizer/on_complete and goes directly to `completed`.

---

## Legacy Config Formats (Removed)

All of the following are **hard load errors** with migration messages:

| Removed | Replacement |
|---|---|
| `claude:` (binary override block) | `agents:` records — the whole invocation lives in the agent's `command` |
| `yolo:` | Permission flags directly in the agent's `command` |
| `system_prompt:` | System-prompt flags in the agent's `command`, or fold the text into step prompts |
| `allowed_summarization_models:` (top-level and step-level) | `summarizer:` block — pick the model inside its agent |
| `merge_conflict_agent:` | `agent:` inside the top-level `merge_conflicts:` block |
| `print:` / `tmux:` (workflow and step level) | The resolved agent record's `mode` |
| `{{claude_command}}` in `tmux-setup-command` | `{{agent_command}}` or `{{run_agent}}` |
| `git.on_complete` | Top-level `on_complete:` |
| Singular `workflow:` key; `workflows: {tasks:, one-off:, init:}` map | The current flat `workflows:` list |

```yaml
workflows:
  - name: default
    steps:
      - name: implementing
        prompt: "Implement the task"
```

---

## Complete Example

```yaml
max_workers: 3
default_priority: medium
tmux_nested_attach_behavior: switch

default_agent: claude
agents:
  claude:
    mode: headless
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
    variants:
      haiku:
        env:
          ANTHROPIC_MODEL: haiku
  claude-tmux:
    mode: tmux
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-tmux.sh"'
    resume_command: 'claude --dangerously-skip-permissions --resume "$SAKUSEN_SESSION_ID"'
    chat_log_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-chat-log.sh"'

summarizer:
  agent: claude:haiku
  max_prompt_bytes: 380000

merge_conflicts:
  timeout: 10m

git:
  base_branch: main
  branch_template: "sakusen/{{task_id}}-{{task_slug}}"

on_complete: merge

notifications:
  enabled: true
  on_complete: true
  on_failed: true
  on_waiting_input: true

workflows:
  - name: sensible
    summarizer_prompt: "Summarize what was implemented and any decisions made"
    on_complete: commit    # optional per-workflow override of the top-level on_complete
    steps:
      - name: implementing
        prompt: |
          Implement task #{{task.id}}: {{task.title}}

          <task-input>
          {{task.input}}
          </task-input>
        timeout: 45m
      - name: reviewing
        agent: claude-tmux   # interactive review in a tmux session
        prompt: |
          Review the implementation for task #{{task.id}}.

          Implementation summary:
          <step-context name="implementing">
          {{steps.implementing.context}}
          </step-context>
        human: true
        timeout: 20m
      - name: fixing
        # inherits the headless default agent — loop steps must resolve headless
        prompt: |
          Fix the issues found during review:
          <step-context name="reviewing">
          {{steps.reviewing.context}}
          </step-context>
        timeout: 30m
        loop:
          goto: reviewing
          max_iterations: 3
          exit_condition:
            step_context_empty: reviewing

  - name: quick
    agent: claude-tmux   # every step of this workflow runs interactively
    steps:
      - name: implementing
        prompt: |
          Implement task #{{task.id}}: {{task.title}}

          <task-input>
          {{task.input}}
          </task-input>

  # Fully-pinned: New Task screen is skipped; task created immediately
  - name: housekeeping
    description: "Run standard codebase maintenance: linting, dead code removal, dependency updates"  # metadata only
    input: "Run standard codebase maintenance: linting, dead code removal, dependency updates"        # pins the task input
    worktree: true
    branch: sakusen/housekeeping-{{task.id}}
    target: main
    steps:
      - name: auditing
        prompt: "Audit the codebase for code smells, unused dependencies, and dead code"
        timeout: 20m
      - name: cleaning
        prompt: |
          Apply the following cleanups:
          <step-context name="auditing">
          {{steps.auditing.context}}
          </step-context>
        timeout: 30m

  - name: from-prd
    description: "Analyze a PRD and create implementation tasks"
    worktree: true
    branch: sakusen/from-prd-{{task.id}}
    target: main
    steps:
      - name: analyzing
        prompt: |
          Analyze the PRD and break it into implementable tasks.
          Create sakusen tasks for each piece of work.
        timeout: 30m
```
