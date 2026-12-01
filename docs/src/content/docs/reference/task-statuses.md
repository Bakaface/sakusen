---
title: Task statuses
description: Every status a task can have and what it means.
sidebar:
  order: 12
---

A task has exactly one status at a time. The CLI, the MCP tools and the TUI all use the same spelling. An unknown status in a filter fails with the full list of valid ones.

For how statuses fit together and why a task moves between them, see [Tasks and lifecycle](/concepts/tasks-and-lifecycle/).

## Statuses

| Status | Meaning | Terminal | TUI list shows |
|---|---|---|---|
| `init` | The task was just created; its title and slug are being refined and its branch claimed. | no | `◌ starting` |
| `pending` | The task waits for its blockers, its workdir, or its not-before time. | no | `○ pending`, `○ blocked`, `✗ deadlocked`, `○ workdir busy #<id>`, `○ until <time>` |
| `running` | An agent runs a step, or the claimed task waits for a worker slot. | no | `● <step>` |
| `awaiting-approval` | The task paused after a `human: true` step and waits for you to continue it. | no | `◆ review` |
| `awaiting-children` | A fanout step waits on its child tasks. | no | `⑂ waiting` |
| `tmux` | The task paused at an interactive tmux step, or runs a tmux session directly. | no | `▣ tmux` |
| `finalizing` | The steps are done and the `on_complete` action runs: verify, commit, merge or push. | no | `◔ finalizing` |
| `summarizing` | The final task summary is generated; also the step summary of a one-step workflow. | no | `◔ summarizing` |
| `summarizing_step` | A finished step's transcript is summarized into its context (multi-step workflow). | no | `◔ summarizing <step>` |
| `merge-blocked` | The merge waits for the checkout of the target branch to be clean. The error message lists the blocking paths. | no | `◆ merge blocked` |
| `resolving-conflicts` | An agent resolves merge conflicts. | no | `◆ resolving` |
| `completed` | The task finished and its `on_complete` action succeeded. | yes | `✓ done` |
| `failed` | A step failed, the task was stopped, or a blocker failed. | yes | `✗ failed` |
| `merge-failed` | Verify or the merge failed. The worktree and branch are kept. | yes | `✗ merge failed` |

`summarizing_step` is spelled with an underscore; every other multi-word status uses hyphens.

## Status groups

| Group | Statuses |
|---|---|
| Terminal | `completed`, `failed`, `merge-failed` |
| Finalization phase | `finalizing`, `summarizing`, `summarizing_step`, `merge-blocked`, `resolving-conflicts` |
| Active (claimed by the engine, not terminal) | `running`, `awaiting-approval`, `awaiting-children`, `tmux`, and the finalization phase |
| Waiting to start | `init`, `pending` |

## Effective status

Task records carry a stored status and an effective status. They differ only for `tmux`:

| Stored status | Paused step | Effective status |
|---|---|---|
| `tmux` | a `human: true` step, or a direct tmux task with no workflow | `awaiting-approval` |
| `tmux` | any other step | `running` |
| any other | | the stored status |

The MCP `list_tasks` `status` filter matches either value. See [MCP tools](/reference/mcp-tools/).

## Transitions

An ordinary status change follows this table. Writing the current status again is always allowed.

| From | May move to |
|---|---|
| `init` | `pending`, `tmux`, `failed` |
| `pending` | `running`, `failed` |
| `running` | `awaiting-approval`, `awaiting-children`, `tmux`, any finalization phase, any terminal status |
| `awaiting-approval` | `running`, any finalization phase, any terminal status |
| `tmux` | `running`, any finalization phase, any terminal status |
| `awaiting-children` | `pending`, any finalization phase, any terminal status |
| `finalizing`, `summarizing`, `summarizing_step`, `merge-blocked`, `resolving-conflicts` | any active status, any terminal status |
| `completed` | `tmux` |
| `merge-failed` | `tmux`, `finalizing` |
| `failed` | none |

## Resets

These operations set the status outside the transition table.

| Operation | From | To |
|---|---|---|
| Retry ([`sakusen retry`](/reference/cli/retry/), `retry_task`) | any status; a live run is stopped first | `pending`, at the first step or the named step |
| Continue with a workflow ([`sakusen continue`](/reference/cli/continue/), `continue_task`) | `completed`, `failed`, `merge-failed` | `pending`, at the workflow's first step |
| Continue with no workflow | `failed` | `pending`, at the failed step, with earlier step contexts dropped |
| Continue with no workflow | `completed`, `merge-failed` | `tmux`, in a new interactive session |
| Continue a paused task | `awaiting-approval`, `tmux` | the next step runs, or finalization after the last one |
| Retry merge ([`sakusen retry-merge`](/reference/cli/retry-merge/), `retry_merge`) | `merge-failed` | `finalizing` |
| A blocker fails | `pending`, `init` dependents, transitively | `failed`, with `blocker task #<id> failed` |
| Daemon start | `running`, `summarizing_step`, `init` | `pending`, at the same step |
| Daemon start | `finalizing`, `summarizing`, `merge-blocked`, `resolving-conflicts` | finalization runs again |

[`sakusen revert`](/reference/cli/revert/) needs a terminal task and leaves its status unchanged. [`sakusen cleanup`](/reference/cli/cleanup/) with a task ID accepts only `completed` or `failed`.

## Waiting on a status

[`sakusen wait`](/reference/cli/wait/) and the MCP tool `wait_for_task_status` return when a task reaches a target status. Their default targets are `completed`, `failed`, `merge-failed` and `merge-blocked`.

## Priorities

A task's priority orders the queue of startable tasks. Ties start in creation order, then by ID.

| Priority | Starts |
|---|---|
| `urgent` | first |
| `high` | second |
| `medium` | third; also a task with no priority |
| `low` | last |

Set the default with `default_priority` (see [Configuration](/reference/config/)), per task with [`sakusen create`](/reference/cli/create/) or `create_task`, and later with [`sakusen edit`](/reference/cli/edit/), `update_task` or `p` in the TUI (see [TUI keys](/reference/tui-keys/)).
