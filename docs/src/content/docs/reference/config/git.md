---
title: Git and merging
description: The git, merge and merge_conflicts keys that control branches, verification and merging.
sidebar:
  order: 3
---

Three top-level blocks control a task's branch, its finalization commit and its merge. `on_complete`, which picks `commit`, `merge` or `none`, is a top-level key on the [Configuration](/reference/config/) page.

For why each task gets its own worktree and branch, and how that branch lands on its target, see [Worktrees and branches](/concepts/worktrees-and-branches/).

| Key | Type | Default | Valid in |
|---|---|---|---|
| [`git.base_branch`](#base_branch) | string | `main` | project and global `.sakusen.yml` |
| [`git.branch_template`](#branch_template) | string | `sakusen/{{task_id}}-{{task_slug}}` | project and global `.sakusen.yml` |
| [`git.verify_command`](#verify_command) | shell command | none | project and global `.sakusen.yml` |
| [`git.verify_timeout`](#verify_timeout) | duration; `0` means no limit | `15m` | project and global `.sakusen.yml` |
| [`git.verify_parent_merges`](#verify_parent_merges) | boolean | `true` | project and global `.sakusen.yml` |
| [`git.verify_retries`](#verify_retries) | integer ≥ 0 | `0` | project and global `.sakusen.yml` |
| [`git.verify_on_failure`](#verify_on_failure) | `block`, `ignore`, `fix_task` | `block` | project and global `.sakusen.yml` |
| [`git.verify_fix_workflow`](#verify_fix_workflow) | workflow name | the project's default workflow | project and global `.sakusen.yml` |
| [`git.verify_fix_priority`](#verify_fix_priority) | `low`, `medium`, `high`, `urgent` | `high` | project and global `.sakusen.yml` |
| [`git.checkpoint_commits`](#checkpoint_commits) | boolean | `true` | project and global `.sakusen.yml` |
| [`git.push_after_merge`](#push_after_merge) | boolean | `true` | project and global `.sakusen.yml` |
| [`git.commit_message_command`](#commit_message_command) | shell command | none | project and global `.sakusen.yml` |
| [`git.commit_message_timeout`](#commit_message_timeout) | duration > 0 | `2m` | project and global `.sakusen.yml` |
| [`merge.clean_target_timeout`](#clean_target_timeout) | duration; `0` waits forever | `0` | daemon file, global and project `.sakusen.yml` |
| [`merge.ignore_paths`](#ignore_paths) | list of git pathspecs | `[]` | daemon file, global and project `.sakusen.yml` |
| [`merge_conflicts.agent`](#agent) | agent reference | workflow `agent`, then `default_agent`, then `claude` | daemon file, global and project `.sakusen.yml` |
| [`merge_conflicts.timeout`](#timeout) | duration | `10m` | daemon file, global and project `.sakusen.yml` |
| [`merge_conflicts.prompt`](#prompt) | string | built-in prompt | daemon file, global and project `.sakusen.yml` |

None of these blocks is valid inside a workflow.

## Merging across tiers

| Block | How a more local tier applies |
|---|---|
| `git` | Per key. An empty string inherits; an explicit `false` or `0` overrides. |
| `merge` | Per key. An empty `clean_target_timeout` inherits; a non-empty `ignore_paths` replaces the inherited list. |
| `merge_conflicts` | Whole block. A tier that sets `merge_conflicts:` replaces every key of the lower tier's block. |

## Complete example

```yaml sakusen-config
on_complete: merge
git:
  base_branch: main
  branch_template: "feat/{{task_id}}-{{task_slug}}"
  verify_command: cargo test
  verify_timeout: 30m
  verify_parent_merges: true
  verify_retries: 1
  verify_on_failure: fix_task
  verify_fix_workflow: fix-tests
  verify_fix_priority: high
  checkpoint_commits: true
  push_after_merge: false
  commit_message_timeout: 1m
merge:
  clean_target_timeout: 30m
  ignore_paths:
    - "scratch/**"
merge_conflicts:
  timeout: 15m
  prompt: |
    Resolve the conflict markers in these files, left by rebasing `{{task.branch}}` onto `{{git.target_branch}}`:

    {{conflict.files}}

    Stage each resolved file with `git add`. Do not commit.
workflows:
  - name: implement
    steps:
      - name: implementing
        prompt: "{{task.input}}"
  - name: fix-tests
    steps:
      - name: fixing
        prompt: "{{task.input}}"
```

## `git`

### `base_branch`

| Type | Default | Valid in |
|---|---|---|
| string | `main` | project and global `.sakusen.yml` |

The branch a task's worktree branches from and an `on_complete: merge` merges into, unless the task names its own target. The base branch never lands by updating its ref: some checkout must have it checked out, or the merge is blocked. The `{{git.base_branch}}` placeholder renders the configured value, and renders empty when the key is unset.

```yaml
git:
  base_branch: develop
```

### `branch_template`

| Type | Default | Valid in |
|---|---|---|
| string | `sakusen/{{task_id}}-{{task_slug}}` | project and global `.sakusen.yml` |

The name of a worktree task's branch. Substitution is plain text, and any other text, including slashes, is copied as written.

| Placeholder | Value |
|---|---|
| `{{task_id}}` | The numeric task ID. |
| `{{task_slug}}` | The task's slug. When another live task holds the slug, a numbered suffix is added to it. |

Any other placeholder stays in the branch name as written. A task's own branch template (`--branch` on [`sakusen create`](/reference/cli/create/), `branch_name` on the `create_task` MCP tool, or a workflow's or routine's `branch` pin) replaces this key and also accepts `{{task.id}}`, `{{task.slug}}` and `{{task.title}}`. When the rendered name is empty, the branch is `sakusen-task-<id>`.

```yaml
git:
  branch_template: "feat/{{task_id}}-{{task_slug}}"
```

### `verify_command`

| Type | Default | Valid in |
|---|---|---|
| shell command | none | project and global `.sakusen.yml` |

A command `on_complete: merge` runs with `sh -c` in the task worktree root, after the final commit and before the merge. When the merge rebases the task branch onto a target that moved, the command runs again on the new tip. A non-zero exit or a timeout is a failure, handled by [`verify_on_failure`](#verify_on_failure). The output of every attempt is appended to `.sakusen/logs/<task id>/verify.log`. `on_complete: commit` and `none` never run it.

```yaml
git:
  verify_command: mise run check
```

### `verify_timeout`

| Type | Default | Valid in |
|---|---|---|
| duration (`30s`, `15m`, `2h`); `0` means no limit | `15m` | project and global `.sakusen.yml` |

The longest one `verify_command` attempt may run before it counts as a failure. Each retry gets its own full timeout. A negative or unparseable value fails the load.

```yaml
git:
  verify_command: cargo test
  verify_timeout: 30m
```

### `verify_parent_merges`

| Type | Default | Valid in |
|---|---|---|
| boolean | `true` | project and global `.sakusen.yml` |

Whether `verify_command` runs for a merge into a parent task's branch, such as a fanout child with `merge: parent`. With `false`, such merges skip verification and log a line in the task log. The parent's own merge into its target is always verified.

```yaml
git:
  verify_parent_merges: false
```

### `verify_retries`

| Type | Default | Valid in |
|---|---|---|
| integer ≥ 0 | `0` | project and global `.sakusen.yml` |

How many more times a failed verify runs on the same tip before the failure stands. A timeout is never retried. A verify that passes only on a retry is recorded as flaky. A negative value fails the load.

```yaml
git:
  verify_retries: 2
```

### `verify_on_failure`

| Type | Default | Valid in |
|---|---|---|
| `block`, `ignore` or `fix_task` | `block` | project and global `.sakusen.yml` |

What a failed or timed-out verify does, at every verify point.

| Value | Effect |
|---|---|
| `block` | The merge is cancelled. The task becomes `merge-failed` with its worktree and branch kept, and `error_message` names the failure. |
| `ignore` | The merge proceeds and the task completes. A `Verify note:` goes into the task's `verify_note` field and its context. |
| `fix_task` | As `ignore`, and Sakusen also creates a fix task in the same project, targeting the same branch, with [`verify_fix_workflow`](#verify_fix_workflow) and [`verify_fix_priority`](#verify_fix_priority). A project has at most one open fix task: a later failure is added to it instead. A merge into a parent task's branch never creates one. |

Any other value fails the load. A daemon shutdown that interrupts verify still stops the merge in every mode.

```yaml
git:
  verify_command: cargo test
  verify_on_failure: ignore
```

### `verify_fix_workflow`

| Type | Default | Valid in |
|---|---|---|
| workflow name | the project's default workflow | project and global `.sakusen.yml` |

The workflow of the fix task `verify_on_failure: fix_task` creates. A name that matches no workflow fails the load with `git.verify_fix_workflow "<name>" is not defined`.

```yaml
git:
  verify_on_failure: fix_task
  verify_fix_workflow: fix-tests
```

### `verify_fix_priority`

| Type | Default | Valid in |
|---|---|---|
| `low`, `medium`, `high` or `urgent` | `high` | project and global `.sakusen.yml` |

The priority of the fix task `verify_on_failure: fix_task` creates. Any other value fails the load.

```yaml
git:
  verify_fix_priority: urgent
```

### `checkpoint_commits`

| Type | Default | Valid in |
|---|---|---|
| boolean | `true` | project and global `.sakusen.yml` |

Whether a worktree task commits its tree after each successful headless step that changed it, as `wip(sakusen): <task id> <step>`. Before a step re-runs after an interruption, a dirty tree is committed as `wip(sakusen): <task id> <step> interrupted`. Tmux steps are never checkpointed. Before a tmux step, and at `on_complete: commit` or `merge`, the checkpoint commits at the tip of the branch are folded back into staged changes. With `false`, the tree stays uncommitted until finalization.

```yaml
git:
  checkpoint_commits: false
```

### `push_after_merge`

| Type | Default | Valid in |
|---|---|---|
| boolean | `true` | project and global `.sakusen.yml` |

Whether Sakusen runs `git push origin <target>:<target>` after an `on_complete: merge` lands in the project checkout and the repository has an `origin` remote. A follow-up's merge into its origin task's branch is pushed only when that branch already exists on `origin`. A merge into any other task's branch is never pushed. The push is never forced, and a failed push logs `Warning: push to origin failed: …` without failing the task.

```yaml
git:
  push_after_merge: false
```

### `commit_message_command`

| Type | Default | Valid in |
|---|---|---|
| shell command | none | project and global `.sakusen.yml` |

A command that writes the finalization commit message. It runs with `bash -c` in the task worktree root after staging, and only when something is staged.

| Input | Value |
|---|---|
| stdin | The staged diff (`git diff --cached`), capped at 128 KiB with a truncation note. |
| env | The daemon's environment, plus `SAKUSEN_TASK_ID`, `SAKUSEN_TASK_TITLE`, `SAKUSEN_WORKTREE`, `SAKUSEN_PROJECT_PATH`, `SAKUSEN_PURPOSE=commit_message`, and `SAKUSEN_TRACK_ID` for a task on a track. |

The first non-empty line of stdout is the message. When the key is unset, or the command exits non-zero, times out or prints nothing, the message comes from the task title: `<type>: <lowercased title>`, with the type picked by the title's leading verb. A command failure is logged in the task log and never blocks the commit.

```yaml
git:
  commit_message_command: >-
    claude -p --model haiku "Write a one-line conventional commit message for the staged diff on stdin. Print only the message."
```

### `commit_message_timeout`

| Type | Default | Valid in |
|---|---|---|
| duration > 0 | `2m` | project and global `.sakusen.yml` |

The longest `commit_message_command` may run before Sakusen falls back to the title-derived message. A zero, negative or unparseable value fails the load.

```yaml
git:
  commit_message_timeout: 30s
```

## `merge`

Before an `on_complete: merge` lands, Sakusen waits until the checkout that holds the target branch has no uncommitted changes, untracked files included. While it waits, the task is `merge-blocked` and its `error_message` lists the blocking paths. The wait never cleans the checkout. A target branch that no checkout holds, other than the base branch, is fast-forwarded directly, with no wait.

### `clean_target_timeout`

| Type | Default | Valid in |
|---|---|---|
| duration; `0` or empty waits forever | `0` | daemon file, global and project `.sakusen.yml` |

How long a merge stays `merge-blocked` before the task becomes `merge-failed`, with its worktree and branch kept and an error that names the blocking paths. The timeout is checked on each 10-second recheck, so it can fire up to one recheck late. A negative or unparseable value fails the load.

```yaml
merge:
  clean_target_timeout: 30m
```

### `ignore_paths`

| Type | Default | Valid in |
|---|---|---|
| list of git glob pathspecs, relative to the repository root | `[]` | daemon file, global and project `.sakusen.yml` |

Paths that do not count as uncommitted changes in the clean-target wait. In a pattern, `*` does not cross `/`. They affect only this wait. An empty pattern fails the load with `invalid merge.ignore_paths[<i>]: pattern must not be empty`.

```yaml
merge:
  ignore_paths:
    - "scratch/**"
    - "**/*.tmp"
```

## `merge_conflicts`

When a merge's rebase stops on conflicts, Sakusen runs a headless resolver agent in the task worktree as the pseudo-step `resolve-conflicts`, with `SAKUSEN_PURPOSE=merge_conflict`.

### `agent`

| Type | Default | Valid in |
|---|---|---|
| agent reference (slug, variant or alias) | the workflow's `agent`, then `default_agent`, then `claude` | daemon file, global and project `.sakusen.yml` |

The agent that resolves conflicts. An explicit value must resolve to a headless agent, or the load fails. When the default chain reaches a tmux-mode agent, the resolver falls back to a headless `claude` agent. Agent records are on the [Agents](/reference/config/agents/) page.

```yaml
merge_conflicts:
  agent: codex
```

### `timeout`

| Type | Default | Valid in |
|---|---|---|
| duration | `10m` | daemon file, global and project `.sakusen.yml` |

The longest one resolver pass may run. An unparseable value fails the load with `merge_conflicts.timeout: invalid duration "<value>": …`. A zero or negative value uses the default.

```yaml
merge_conflicts:
  timeout: 20m
```

### `prompt`

| Type | Default | Valid in |
|---|---|---|
| string | built-in prompt | daemon file, global and project `.sakusen.yml` |

The resolver's prompt. It replaces the built-in prompt entirely. Prompt includes expand, and task and git placeholders render as in a step. Step placeholders render empty and loop counters render `0`. One placeholder exists only here:

| Placeholder | Value |
|---|---|
| `{{conflict.files}}` | One `` - `path` `` line per conflicted file. |

The full placeholder list is on the [Template variables](/reference/template-variables/) page.

```yaml
merge_conflicts:
  prompt: |
    Resolve the conflicts in:

    {{conflict.files}}

    Stage each file with `git add`. Do not commit.
```
