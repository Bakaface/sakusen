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

The key-by-key reference lives on the docs site, which is generated from the repo. Each section
below names its page twice: the source file under `docs/src/content/docs/reference/` (read it
when working in the Sakusen repo) and its URL on https://sakusen.pages.dev. Where the page and
this file differ, the page wins.

## Agents Section

`agents` (`mode`, `command`, `resume_command`, `chat_log_command`, `env`, `variants`),
`agent_aliases`, `default_agent`, agent references (variants, composed refs, aliases) and the
selection order:

- Repo: `docs/src/content/docs/reference/config/agents.md`
- Site: https://sakusen.pages.dev/reference/config/agents/

The `SAKUSEN_*` variables every spawn receives:

- Repo: `docs/src/content/docs/reference/agent-environment.md`
- Site: https://sakusen.pages.dev/reference/agent-environment/

See SKILL.md → Agents for the tmux turn-end sentinel convention and v1 limitations.

`sakusen init` scaffolds a headless `claude` and a tmux `claude-tmux` record plus the user-owned scripts under `.sakusen/agents/` (they require `claude` and `jq` on PATH; steps reference them via `$SAKUSEN_PROJECT_PATH` so worktrees share the project-root copies). Swap the commands to use any other tool.

There is no system-prompt injection: the fully-resolved step prompt is delivered via `$SAKUSEN_PROMPT_FILE`, and attached images are appended to the step prompt itself. To customize system-level behavior, bake flags into the agent's `command` (e.g. `claude --append-system-prompt "..."`).

---

## Summarizer Section

`summarizer` (`agent`, `slug_agent`, `max_prompt_bytes`, `title_prompt`, `slug_prompt`), its calls
and `SAKUSEN_PURPOSE` values, and what happens without it:

- Repo: `docs/src/content/docs/reference/config/summarizer.md`
- Site: https://sakusen.pages.dev/reference/config/summarizer/

---

## Merge Conflicts Section

`merge_conflicts` (`agent`, `timeout`, `prompt`) and the `{{conflict.files}}` placeholder are on
the Git and merging page:

- Repo: `docs/src/content/docs/reference/config/git.md`
- Site: https://sakusen.pages.dev/reference/config/git/

---

## Git Section

`git` (`base_branch`, `branch_template`, `verify_*`, `checkpoint_commits`, `push_after_merge`,
`commit_message_command`, `commit_message_timeout`), with how each block merges across tiers:

- Repo: `docs/src/content/docs/reference/config/git.md`
- Site: https://sakusen.pages.dev/reference/config/git/

> **Note:** `on_complete` is a **top-level** key (see "Finalization" below), not part of the `git:` section. The legacy `git.on_complete` location was removed — configs that still use it produce a migration error.

### Checkpoint Commits

`checkpoint_commits`: see the Git and merging page above
(https://sakusen.pages.dev/reference/config/git/).

### Branch Template Variables

The placeholders of `git.branch_template` and of a task's own branch template:

- Repo: `docs/src/content/docs/reference/template-variables.md`
- Site: https://sakusen.pages.dev/reference/template-variables/

### Verify Command

`verify_command` and the other `verify_*` keys: see the Git and merging page above
(https://sakusen.pages.dev/reference/config/git/).

Details the page leaves out:

- After the outcome and the verify.log path, `error_message` lists the lines that identify the
  failure (`--- FAIL:` with its assertion lines, `panic:`, `WARNING: DATA RACE`, `FAIL\t<pkg>`;
  deduplicated and capped) ahead of a short output tail, staying around 4 KB. Fix the cause and
  `retry_merge` (TUI `M`, CLI `sakusen retry-merge <id>`) to re-run only finalization, with no
  agent step re-run.
- A `fix_task` fix task's input names the verify command, the failing lines, the verify.log path
  and the merged task's id, title and commit, says whether the failure reproduces on the base
  branch (`unknown (not checked)`), and asks to fix the tests or the code so the command passes,
  making a flaky test deterministic rather than deleting it. A later failure is not appended to
  the open fix task when the same failing lines (or, when none are recognised, the same result
  line) are already there. A fix task whose own verify fails merges per the mode but never spawns
  another.

### Commit Message Command

`commit_message_command` and `commit_message_timeout`: see the Git and merging page above
(https://sakusen.pages.dev/reference/config/git/).

Both keys merge per key across tiers like the other `git:` keys, so this usually lives in
`~/.sakusen.yml`.

---

## Finalization (`on_complete`)

The top-level `on_complete` key (`commit`, `merge`, `none`):

- Repo: `docs/src/content/docs/reference/config/index.md`
- Site: https://sakusen.pages.dev/reference/config/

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

---

## Merge Section (clean-target wait)

The clean-target wait and the `merge` block (`clean_target_timeout`, `ignore_paths`) are on the
Git and merging page:

- Repo: `docs/src/content/docs/reference/config/git.md`
- Site: https://sakusen.pages.dev/reference/config/git/

A fanout child with `merge: parent` lands on its parent's branch, so it waits on the parent's
worktree instead (same rules — see workflow-building.md → Fan-out Steps).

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
`main checkout is on branch X instead of <base>`. Set `notifications.on_merge_blocked` for a
desktop notification each time a merge becomes blocked.

---

## Retry Section

`retry` (`max_attempts`, `backoff_min`, `backoff_max`, `quota_wait`, `max_resumes`), the failure
classes, and how each key resolves across global, project, workflow, step and parallel branch:

- Repo: `docs/src/content/docs/reference/config/retry.md`
- Site: https://sakusen.pages.dev/reference/config/retry/

### Idle Timeout

`idle_timeout` is on the same page:

- Repo: `docs/src/content/docs/reference/config/retry.md`
- Site: https://sakusen.pages.dev/reference/config/retry/

An agent that redirects all its output into `$SAKUSEN_RESULT_FILE` and writes it only on exit (e.g. `claude -p ... > "$SAKUSEN_RESULT_FILE" 2>&1`) shows no activity while it works: give it `idle_timeout: 0`, or one longer than its longest step.

---

## Poll Interval

`poll_interval`:

- Repo: `docs/src/content/docs/reference/config/index.md`
- Site: https://sakusen.pages.dev/reference/config/

Rarely set per-project.

---

## Options (TUI Display)

`options` (`number`, `branch`, `target`, `branchview`):

- Repo: `docs/src/content/docs/reference/config/index.md`
- Site: https://sakusen.pages.dev/reference/config/

Cosmetic-only; does not affect task execution.

---

## Notifications Section

The top-level `notifications` block (`enabled`, `on_complete`, `on_failed`, `on_waiting_input`,
`on_merge_blocked`):

- Repo: `docs/src/content/docs/reference/config/notify.md`
- Site: https://sakusen.pages.dev/reference/config/notify/

### Per-workflow and per-routine overrides

Workflow and routine `notifications:` overrides and `notify_if` (`step_context_nonempty`,
`step_context_contains`, `marker`) are on the same page:
https://sakusen.pages.dev/reference/config/notify/

---

## Worktree Sync Paths

`worktree-sync-paths` (`copy`, `link`):

- Repo: `docs/src/content/docs/reference/config/index.md`
- Site: https://sakusen.pages.dev/reference/config/

### `link:` vs `copy:`

| Mode | Mechanism | When edits sync | Cross-filesystem | Best for |
|---|---|---|---|---|
| `link` | hard-link | Yes — shared inodes | Fails — both must be on same FS | Shared docs, configs, lockfiles agents read but rarely modify |
| `copy` | file copy | No — independent | Works | Per-task `.env` overrides, scratch templates, files agents will mutate |

### Symlinks are not supported

`link:` performs **hard-links**, not symbolic links. If you need a true symlink (e.g., to a path outside the project root, or across filesystems), create it from a setup command:

```yaml
worktree-setup-commands:
  - ln -s /shared/build-cache {{worktree_path}}/.cache
```

### Entries are plain path strings

Each `copy:` / `link:` entry is a **string path relative to the project root** — the destination inside the worktree always mirrors the source path. There is no per-entry `target`/rename form. To place a synced file at a different path, use a `worktree-setup-command` to move or symlink it after sync.

Sync failures only log a warning; the task proceeds. If a synced file is a hard requirement, verify it in a `worktree-setup-command` instead (those DO fail the task on non-zero exit).

### Per-workflow override

A workflow's non-empty `worktree-sync-paths` (and `worktree-setup-command`,
`worktree-setup-commands`, `tmux-setup-command`) replaces the project-level one for its tasks:
see the Configuration page above (https://sakusen.pages.dev/reference/config/).

---

## Worktree Setup Commands

`worktree-setup-command` and `worktree-setup-commands`, their order, working directory and
failure behavior:

- Repo: `docs/src/content/docs/reference/config/index.md`
- Site: https://sakusen.pages.dev/reference/config/

Use them for: installing dependencies, generating files, creating real symlinks, copying secrets
from a vault, etc. Prefer the list form when more than one step is needed, and always address the
worktree through `{{worktree_path}}`.

---

## Tmux Setup Command

`tmux-setup-command`:

- Repo: `docs/src/content/docs/reference/config/index.md`
- Site: https://sakusen.pages.dev/reference/config/

Its placeholders (`{{session_name}}`, `{{worktree_path}}`, `{{run_agent}}`, `{{agent_command}}`):

- Repo: `docs/src/content/docs/reference/template-variables.md`
- Site: https://sakusen.pages.dev/reference/template-variables/

A layout that places the agent itself (prefer `{{run_agent}}`, which exports the `SAKUSEN_*`
environment):

```yaml
tmux-setup-command: |-
  tmux rename-window -t {{session_name}}:0 vim
  tmux new-window -t {{session_name}}:1 -n agent -c {{worktree_path}}
  tmux send-keys -t {{session_name}}:1 '{{run_agent}}' C-m
  tmux new-window -t {{session_name}}:9 -n bash -c {{worktree_path}}
  tmux select-window -t {{session_name}}:1
```

---

## Tmux Session Hibernation

The top-level `tmux` block (`hibernate_after`, `max_live_sessions`):

- Repo: `docs/src/content/docs/reference/config/index.md`
- Site: https://sakusen.pages.dev/reference/config/

Hibernating kills the tmux session only: the task stays in `tmux` status, and its worktree,
branch, step cursor and recorded agent conversation are untouched. Attaching (TUI or
`sakusen attach`) wakes the task first, restarting the agent through its `resume_command`, so the
conversation comes back. The TUI renders a hibernated task with a `[zz]` postfix.

A session is hibernated only when every one of these holds: the tmux monitor reports the pane
idle; a turn-end sentinel left the agent parked at its prompt rather than stalled mid-turn (a
session woken on attach waits for its next turn end, so the cap never reclaims a session you
just woke); no tmux client is attached; no advance is in flight; and the session is genuinely
resumable — a recorded session id for that step (or ad-hoc `continue` / `tmux-direct` session)
**plus** an agent record with a `resume_command`. Agents without `resume_command` are therefore
never hibernated. The `max_live_sessions` cap is soft: it never touches busy, attached,
recently-idle or non-resumable sessions and never blocks new work.

Both settings are read **daemon-level**, exactly like `max_workers`: the running daemon uses the
values merged from the global tiers plus its own project file, so setting them in another
project's `.sakusen.yml` has no effect on it.

---

## Prompt Includes (`.sakusen/prompts/`)

Not a YAML section — a directory. `{{prompt.<name>}}` and `{{prompt.global:<name>}}`, where they
are valid, the search order and the load errors:

- Repo: `docs/src/content/docs/reference/template-variables.md`
- Site: https://sakusen.pages.dev/reference/template-variables/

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

The key-by-key reference of every workflow, step, `parallel`, `fanout`, `loop` and `overlay` field:

- Repo: `docs/src/content/docs/reference/config/workflows.md`
- Site: https://sakusen.pages.dev/reference/config/workflows/

---

## Task States

- Repo: `docs/src/content/docs/reference/task-statuses.md`
- Site: https://sakusen.pages.dev/reference/task-statuses/

---

## Task Priorities

`low`, `medium` (the default), `high`, `urgent`; see the Priorities section of the Task statuses
page:

- Repo: `docs/src/content/docs/reference/task-statuses.md`
- Site: https://sakusen.pages.dev/reference/task-statuses/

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

Every removed key or placeholder, its error message and its replacement:

- Repo: `docs/src/content/docs/reference/config/removed-keys.md`
- Site: https://sakusen.pages.dev/reference/config/removed-keys/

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
