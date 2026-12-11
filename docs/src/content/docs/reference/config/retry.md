---
title: Retry and idle timeout
description: The retry keys and idle_timeout that govern failed and silent steps.
sidebar:
  order: 7
---

The `retry:` block decides how often and how soon a failed step runs again. `idle_timeout` stops an agent that has gone silent.

For how an automatic retry moves a task back to `pending`, see [Tasks and lifecycle](/concepts/tasks-and-lifecycle/).

| Key | Type | Default | Valid in |
|---|---|---|---|
| [`retry`](#retry) | mapping | see its keys | daemon file, global and project `.sakusen.yml`, workflow, step, parallel group, parallel branch |
| [`max_attempts`](#max_attempts) | integer ≥ 0 | `2` | `retry` |
| [`backoff_min`](#backoff_min) | duration | `30s` | `retry` |
| [`backoff_max`](#backoff_max) | duration | `15m` | `retry` |
| [`quota_wait`](#quota_wait) | duration | `30m` | `retry` |
| [`max_resumes`](#max_resumes) | integer ≥ 0 | `3` | `retry` |
| [`idle_timeout`](#idle_timeout) | duration; `0` disables | `15m` | daemon file, global and project `.sakusen.yml`, workflow, step, parallel group, parallel branch |

Durations use the syntax on the [Configuration](/reference/config/) page.

```yaml sakusen-config
retry:
  max_attempts: 3
  backoff_min: 1m
  backoff_max: 30m
  quota_wait: 1h
  max_resumes: 2
idle_timeout: 20m
workflows:
  - name: build
    retry:
      max_attempts: 1
    steps:
      - name: implement
        prompt: Implement the change.
        idle_timeout: 45m
      - name: review
        prompt: Review the change.
        retry:
          max_attempts: 0
```

## `retry`

### `retry`

| Type | Default | Valid in |
|---|---|---|
| mapping of `max_attempts`, `backoff_min`, `backoff_max`, `quota_wait`, `max_resumes` | the defaults of its keys | daemon file, global and project `.sakusen.yml`, workflow, step, parallel group, parallel branch |

The retry policy of a step. Each key resolves on its own: step, then workflow, then project `.sakusen.yml`, then global `.sakusen.yml`, then daemon file, then the default. A key a tier leaves out inherits from the next tier out.

- A parallel branch without its own `retry:` takes its group's block. A branch with its own block uses it in place of the group's block, then the workflow and file tiers.
- A parallel group retries as one step under the group's policy; a branch's own block sets only that branch's `max_resumes`.
- Unknown keys fail the load, also in a workflow or step: `retry: unknown field "<key>" (valid: max_attempts, backoff_min, backoff_max, quota_wait, max_resumes)`.
- A value that is not a mapping fails, for example ``cannot unmarshal !!int `5` into config.RetryConfig``.
- After each tier is applied, the resolved `backoff_max` must not be less than `backoff_min`: `invalid retry: backoff_max (<max>) is less than backoff_min (<min>)`. A tier that sets only `backoff_min: 20m` therefore fails against the default `backoff_max` of `15m`.

```yaml
retry:
  max_attempts: 4
  backoff_min: 1m
```

A failed step is classified, and the class is recorded on the task as `last_failure_class`:

| Class | Cause | Retried |
|---|---|---|
| `transient` | API error, overload, network error, idle timeout | within `max_attempts` |
| `permanent` | any other error | within `max_attempts` |
| `timeout` | the step's `timeout` expired | within `max_attempts` |
| `quota` | usage limit reached | after the parsed reset or `quota_wait`, without counting; see [`quota_wait`](#quota_wait) |

A step whose agent called [`fail_step`](/reference/mcp-tools/#fail_step) has no class and is never retried automatically, and neither is a parallel group failed by such a branch. [`sakusen retry`](/reference/cli/retry/) re-runs it.

A retried task returns to `pending` at the same step, with the error `<label> in step "<step>" (attempt <n>/<runs>): <reason>; retrying at <UTC time>`, where `<label>` is `transient failure`, `permanent failure`, `quota failure` or `timeout`. Once the retries are spent, the task fails and its error ends with `; giving up after <runs> attempts`. Dependent tasks fail only then. The attempt count resets when the step succeeds and on a manual [`sakusen retry`](/reference/cli/retry/).

For an autonomous tmux step, each restore of a lost or idle session counts as one attempt and waits for the backoff. A loop's `exit_condition.command` retries a failed check up to 3 times with the step's backoff.

### `max_attempts`

| Type | Default | Valid in |
|---|---|---|
| integer ≥ 0 | `2` | `retry` |

The number of retries a failed step gets after its first run, so a step runs at most `max_attempts + 1` times. `0` never retries a counted failure. A negative value fails with `invalid retry.max_attempts <n>: must not be negative`. A quoted number fails with ``cannot unmarshal !!str `<value>` into int``.

```yaml
retry:
  max_attempts: 0
```

### `backoff_min`

| Type | Default | Valid in |
|---|---|---|
| duration ≥ 0 | `30s` | `retry` |

The wait before the first retry. Each later retry doubles it, capped at `backoff_max`, with ±20% jitter that never exceeds `backoff_max`. An invalid value fails with `invalid retry.backoff_min "<value>": <cause>`.

```yaml
retry:
  backoff_min: 10s
```

### `backoff_max`

| Type | Default | Valid in |
|---|---|---|
| duration ≥ `backoff_min` | `15m` | `retry` |

The longest wait between two retries. A negative value fails with `invalid retry.backoff_max "<value>": must not be negative`.

```yaml
retry:
  backoff_min: 1m
  backoff_max: 1h
```

### `quota_wait`

| Type | Default | Valid in |
|---|---|---|
| duration ≥ 0 | `30m` | `retry` |

The wait after a quota failure whose output gives no reset time. When the output gives a reset time, the step retries a minute after it, at least a minute and at most 24 hours from now, whatever `quota_wait` says. Neither wait counts toward `max_attempts`. With `quota_wait: 0` and no reset time, the quota failure retries with the backoff and counts like any other failure.

```yaml
retry:
  quota_wait: 2h
```

### `max_resumes`

| Type | Default | Valid in |
|---|---|---|
| integer ≥ 0 | `3` | `retry` |

How many times a headless step or branch resumes its unfinished agent session instead of starting fresh. It applies only to an agent with a `resume_command` (see [Agents](/reference/config/agents/)). `0` always starts fresh. A negative value fails with `invalid retry.max_resumes <n>: must not be negative`.

```yaml
retry:
  max_resumes: 0
```

## `idle_timeout`

### `idle_timeout`

| Type | Default | Valid in |
|---|---|---|
| duration ≥ 0; `0` disables | `15m` | daemon file, global and project `.sakusen.yml`, workflow, step, parallel group, parallel branch |

How long an agent may produce no output before Sakusen stops it. The first level that sets a value wins: step, then workflow, then project `.sakusen.yml`, then global `.sakusen.yml`, then daemon file, then `15m`. An explicit `0` therefore beats an inherited value. A parallel branch without its own value takes its group's.

- **Headless step or branch:** activity is any stdout line, any stderr output, or growth of the raw stream or the result file. An idle agent is stopped with `no agent output for <duration>`. If it wrote a non-blank result file during this spawn, the step ends as if the agent exited 0 with that result, and the task log records that the agent wrote its result but kept running; see [Headless steps](/reference/agent-environment/#headless-steps). Otherwise the step fails as `transient`, so it retries under [`retry`](#retry).
- **Autonomous tmux step** (neither `human: true` nor `advance: explicit`): an idle session is restored on its resumed conversation when the step has one; otherwise the daemon logs `idle timeout reached for step "<step>" but no resumable session; leaving it running`.
- **Sleep:** a detected clock jump restarts the idle timer.

An invalid top-level value fails the load with `<tier>: invalid idle_timeout "<value>": <cause>`, where `<tier>` is `project` or `global`. A negative value fails with `must not be negative`.

```yaml
idle_timeout: 30m
workflows:
  - name: long-build
    steps:
      - name: build
        prompt: Build everything.
        idle_timeout: 0
```
