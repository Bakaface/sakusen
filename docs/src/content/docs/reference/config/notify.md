---
title: Notifications
description: The notifications keys and their notify_if overrides.
sidebar:
  order: 6
---

The top-level `notifications:` block switches desktop notifications on per event. A workflow or a routine can carry its own `notifications:` block that overrides the event switches for the tasks it runs.

For the statuses a task moves through, see [Tasks and lifecycle](/concepts/tasks-and-lifecycle/).

## Top-level block

| Key | Type | Default | Valid in |
|---|---|---|---|
| [`enabled`](#enabled) | boolean | `false` | daemon file, global and project `.sakusen.yml` |
| [`on_complete`](#on_complete) | boolean | `false` | daemon file, global and project `.sakusen.yml`; workflow and routine overrides |
| [`on_failed`](#on_failed) | boolean | `false` | daemon file, global and project `.sakusen.yml`; workflow and routine overrides |
| [`on_waiting_input`](#on_waiting_input) | boolean | `false` | daemon file, global and project `.sakusen.yml`; workflow and routine overrides |
| [`on_merge_blocked`](#on_merge_blocked) | boolean | `false` | daemon file, global and project `.sakusen.yml` |
| [`notify_if`](#notify_if) | mapping | none | workflow and routine overrides |

- A tier that sets `notifications:` replaces the lower tier's block whole. A switch it leaves out is `false`, not inherited.
- A tier that does not set the block keeps the lower tier's block.
- Each task uses the block of its own project's configuration, read when the event fires.
- Loading ignores an unknown key in the top-level block; [`sakusen validate`](/reference/cli/validate/) rejects it.
- Delivery uses `osascript` on macOS and `notify-send` elsewhere. A delivery that fails is logged and not retried.

For the tiers and their order, see [Configuration](/reference/config/).

```yaml sakusen-config
notifications:
  enabled: true
  on_complete: true
  on_failed: true
  on_waiting_input: true
  on_merge_blocked: true
workflows:
  - name: nightly-report
    notifications:
      on_complete: true
      notify_if:
        step_context_contains: report
        marker: NEW_FINDINGS
    steps:
      - name: report
        prompt: Report new findings. Write NEW_FINDINGS if there are any.
routines:
  - name: nightly
    workflow: nightly-report
    cadence: "0 3 * * *"
    notifications:
      on_failed: false
```

### `enabled`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | daemon file, global and project `.sakusen.yml` |

The master switch. When it is `false`, no notification is sent, whatever the other switches and any override say.

```yaml
notifications:
  enabled: true
  on_failed: true
```

### `on_complete`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | daemon file, global and project `.sakusen.yml`; workflow and routine overrides |

Sends `Agent Completed` once a task has finished its workflow and its finalization, with the body `<id>: <title>`, or the task input when it has no title. A task that pauses, or a parent waiting on fanout children, sends nothing. In the top-level block it also gates `All Tasks Completed`, sent when a task ends and every task of the project is terminal.

```yaml
notifications:
  enabled: true
  on_complete: true
```

### `on_failed`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | daemon file, global and project `.sakusen.yml`; workflow and routine overrides |

Sends `Agent Failed` when a task's failure is final, after its retries are spent, including a finalization that ends `failed` or `merge-failed`. The body is `<id>: <title>` followed by `Error: <message>` when the task has one.

```yaml
notifications:
  enabled: true
  on_failed: true
```

### `on_waiting_input`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | daemon file, global and project `.sakusen.yml`; workflow and routine overrides |

Sends `Agent Needs Input` when a run pauses at a human gate or hands a step to a tmux session.

```yaml
notifications:
  enabled: true
  on_waiting_input: true
```

### `on_merge_blocked`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | daemon file, global and project `.sakusen.yml` |

Sends `Merge Blocked` each time a task enters `merge-blocked`. The body names the task and the blocker; for uncommitted changes in the target checkout it lists the first three paths and a count of the rest. For the merge wait, see [Git and merging](/reference/config/git/).

```yaml
notifications:
  enabled: true
  on_merge_blocked: true
```

## Workflow and routine overrides

A workflow or a `routines:` entry accepts its own `notifications:` block with the keys `on_complete`, `on_failed`, `on_waiting_input` and `notify_if`. Every key is optional.

| Rule | Behaviour |
|---|---|
| per-field cascade | each switch comes from the routine that fired the task, then the task's workflow, then the top-level block; the first tier that sets it wins |
| `notify_if` | taken whole from the most specific tier that sets it; a routine's condition replaces the workflow's |
| no `enabled` or `on_merge_blocked` | an override cannot turn notifications on while the top-level `enabled` is `false`; `on_merge_blocked` is top-level only |
| silenced events | when an override turns `on_complete` or `on_failed` off, or `notify_if` does not match, the task also skips the `All Tasks Completed` check |
| unknown keys | fail the load, with `notifications: unknown field "<key>" (valid: on_complete, on_failed, on_waiting_input, notify_if)` |
| missing workflow or routine | when the task's workflow or routine is no longer in the configuration, its tier is skipped |

The override block goes under a workflow entry or a `routines:` entry.

```yaml
workflows:
  - name: radar-refresh
    notifications:
      on_complete: false
      on_failed: true
    steps:
      - name: refresh
        prompt: Refresh the radar.
```

### `notify_if`

| Type | Default | Valid in |
|---|---|---|
| mapping: exactly one of `step_context_nonempty` or `step_context_contains`, plus `marker` with `step_context_contains` | none: every completion notifies | workflow and routine overrides |

Limits `Agent Completed` to runs where a step's context matches. It applies only when `on_complete` resolves to `true`, and it never gates `Agent Failed` or `Agent Needs Input`. The step reads its own stored context, so the result is the same whether or not finalization ran the summarizer.

| Key | Type | Matches when |
|---|---|---|
| `step_context_nonempty` | step name | the step's context is not blank |
| `step_context_contains` | step name | the step's context contains `marker` |
| `marker` | string | required with `step_context_contains`; a literal, case-sensitive substring |

The step must be a step or parallel branch of the workflow; for a routine, of the workflow it binds. Unknown keys fail with `notify_if: unknown field "<key>"`. The checks report these errors:

| Mistake | Error |
|---|---|
| both step keys set | `` notifications.notify_if: set exactly one of `step_context_nonempty` or `step_context_contains`, not both `` |
| neither step key set | `` notifications.notify_if: set one of `step_context_nonempty` or `step_context_contains` `` |
| `marker` missing or blank with `step_context_contains` | `` notifications.notify_if: `marker` is required with `step_context_contains` `` |
| `marker` with `step_context_nonempty` | `` notifications.notify_if: `marker` is only valid with `step_context_contains` `` |
| unknown step | `notifications.notify_if: step "<step>" does not exist` |

```yaml
routines:
  - name: enrich-nightly
    workflow: enrich
    cadence: "0 3 * * *"
    notifications:
      notify_if:
        step_context_contains: report
        marker: NEW_CARDS
```
