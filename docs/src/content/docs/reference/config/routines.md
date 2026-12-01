---
title: Routines
description: Every key of a routine, the scheduled launcher of a workflow.
sidebar:
  order: 4
---

A routine is one entry of the top-level `routines:` list. It binds an existing workflow and says when it runs: on a `cadence`, `after` another routine completes, or only on demand with [`sakusen routines run`](/reference/cli/routines/).

For how a routine run becomes an ordinary task and how routines combine with tracks, see [Tracks and routines](/concepts/tracks-and-routines/).

`routines:` is valid in the project `.sakusen.yml` and in the global `.sakusen.yml` (see [Files and paths](/reference/files-and-paths/)). The lists never merge: a project `.sakusen.yml` replaces the global list, even when it has no `routines:` key.

| Key | Type | Default | Valid in |
|---|---|---|---|
| [`name`](#name) | string, kebab-case | required | routine entry |
| [`description`](#description) | string | empty | routine entry |
| [`workflow`](#workflow) | workflow name | required | routine entry |
| [`input`](#input) | string | the workflow's `input` | routine entry |
| [`worktree`](#worktree) | boolean | the workflow's `worktree` | routine entry |
| [`branch`](#branch) | string | the workflow's `branch` | routine entry |
| [`checkout`](#checkout) | string | the workflow's `checkout` | routine entry |
| [`target`](#target) | string | the workflow's `target` | routine entry |
| [`workdir`](#workdir) | relative path | the workflow's `workdir` | routine entry |
| [`cadence`](#cadence) | cadence expression | none | routine entry |
| [`after`](#after) | routine name | none | routine entry |
| [`priority`](#priority) | `low`, `medium`, `high`, `urgent` | the project's `default_priority` | routine entry |
| [`paused`](#paused) | boolean | `false` | routine entry |
| [`notifications`](#notifications) | mapping | none | routine entry |

A routine with neither `cadence` nor `after` is on demand. `sakusen routines list` shows each routine's state as `active`, `paused` or `on-demand`.

```yaml sakusen-config
workflows:
  - name: nightly-audit
    steps:
      - name: audit
        prompt: "Audit the dependencies and report outdated ones."
  - name: summarize
    input: "the latest audit"
    steps:
      - name: write
        prompt: "Summarize {{task.input}}."

routines:
  - name: audit-nightly
    description: Dependency audit every night.
    workflow: nightly-audit
    cadence: "TZ=Europe/Paris 0 3 * * *"
    priority: low
  - name: audit-summary
    workflow: summarize
    after: audit-nightly
    worktree: false
  - name: audit-now
    workflow: nightly-audit
```

## Keys

### `name`

| Type | Default | Valid in |
|---|---|---|
| string, kebab-case (`[a-z0-9-]`, starting with a letter or digit) | required | routine entry |

The routine's identity in the CLI, MCP tools and TUI. Names are unique within the list.

```yaml
routines:
  - name: audit-nightly
    workflow: nightly-audit
```

### `description`

| Type | Default | Valid in |
|---|---|---|
| string | empty | routine entry |

Metadata shown by `sakusen routines show`. It never reaches a prompt and is never a pin.

```yaml
routines:
  - name: audit-nightly
    description: Dependency audit every night.
    workflow: nightly-audit
```

### `workflow`

| Type | Default | Valid in |
|---|---|---|
| workflow name | required | routine entry |

The workflow each run creates a task with. Any resolved workflow is valid, including a hidden file workflow from `.sakusen/workflows/` and a track workflow such as `wiki:compose` (see [Tracks](/reference/config/tracks/)). A routine cannot define steps itself.

```yaml
routines:
  - name: wiki-compose
    workflow: "wiki:compose"
```

### `input`

| Type | Default | Valid in |
|---|---|---|
| string | the workflow's `input` | routine entry |

The task input of each run, read by `{{task.input}}`. When the effective input is empty and the workflow references `{{task.input}}`:

- a routine with `cadence` or `after` fails the load;
- an on-demand routine needs an input argument: `sakusen routines run <name> <input>`. An empty argument counts as none.

```yaml
routines:
  - name: summary
    workflow: summarize
    input: "the latest audit"
```

### `worktree`

| Type | Default | Valid in |
|---|---|---|
| boolean | the workflow's `worktree` | routine entry |

Overrides the workflow's `worktree` pin (see [Workflows](/reference/config/workflows/)). With `worktree: false`, `branch`, `checkout` and `target` must stay unset, and the workflow must not have a parallel group with `isolation: worktree`.

```yaml
routines:
  - name: audit-summary
    workflow: summarize
    worktree: false
```

### `branch`

| Type | Default | Valid in |
|---|---|---|
| string | the workflow's `branch` | routine entry |

Overrides the workflow's `branch` pin. `branch` and `checkout` override as a pair: setting either one drops both of the workflow's. Setting both on the routine fails the load.

```yaml
routines:
  - name: audit-nightly
    workflow: nightly-audit
    branch: "audit/{{task_id}}"
```

### `checkout`

| Type | Default | Valid in |
|---|---|---|
| string | the workflow's `checkout` | routine entry |

Overrides the workflow's `checkout` pin, as a pair with [`branch`](#branch).

```yaml
routines:
  - name: docs-refresh
    workflow: refresh
    checkout: docs
```

### `target`

| Type | Default | Valid in |
|---|---|---|
| string | the workflow's `target` | routine entry |

Overrides the workflow's `target` pin.

```yaml
routines:
  - name: audit-nightly
    workflow: nightly-audit
    target: main
```

### `workdir`

| Type | Default | Valid in |
|---|---|---|
| relative path inside the checkout | the workflow's `workdir` | routine entry |

Overrides the workflow's `workdir` pin. An absolute path, or one whose `..` segments leave the checkout, fails the load.

```yaml
routines:
  - name: web-audit
    workflow: nightly-audit
    workdir: web
```

### `cadence`

| Type | Default | Valid in |
|---|---|---|
| cadence expression (see [Cadence syntax](#cadence-syntax)) | none | routine entry |

Fires the routine on a schedule. `cadence` and `after` are mutually exclusive.

- The scheduler checks for due routines about every 30 seconds.
- Missed slots, for example while the daemon was down, fire once, not once per slot.
- A slot that falls while the routine's previous run is still active is consumed without firing.
- A new routine first fires at its next slot. The next fire time is kept until `cadence` changes.
- The routine fires only for a project the daemon has registered. A fire reads the configuration current at that moment; a configuration that fails to load fires nothing.

```yaml
routines:
  - name: audit-nightly
    workflow: nightly-audit
    cadence: "0 3 * * 1-5"
```

### `after`

| Type | Default | Valid in |
|---|---|---|
| name of another routine | none | routine entry |

Fires the routine once each time a run of the named routine completes with status `completed`. Manual runs of the upstream routine count too.

- A failed upstream run is consumed without firing.
- Upstream runs that finished before the `after` routine was added, revived, re-pointed, resumed or unpaused are consumed without firing.
- The named routine must exist, must not be the routine itself, and `after` chains must not form a cycle.

```yaml
routines:
  - name: audit-nightly
    workflow: nightly-audit
    cadence: "@daily"
  - name: audit-summary
    workflow: summarize
    after: audit-nightly
```

### `priority`

| Type | Default | Valid in |
|---|---|---|
| `low`, `medium`, `high` or `urgent` | the project's `default_priority` (see [Configuration](/reference/config/)) | routine entry |

The priority of each task the routine creates.

```yaml
routines:
  - name: hotfix-sweep
    workflow: sweep
    priority: urgent
```

### `paused`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | routine entry |

Stops `cadence` and `after` fires; manual runs still work. Pausing leaves the next fire time alone, so a resumed routine with missed slots fires once. `sakusen routines pause` and `sakusen routines resume` override the declared value until the declared `paused` value itself changes. An on-demand routine cannot be paused.

```yaml
routines:
  - name: audit-nightly
    workflow: nightly-audit
    cadence: "@daily"
    paused: true
```

### `notifications`

| Type | Default | Valid in |
|---|---|---|
| mapping of per-event overrides | none | routine entry |

Overrides the notification switches for the routine's tasks. It takes precedence over the workflow's and the global `notifications:`. Its keys and the `notify_if` step checks, which name steps of the bound workflow, are described on [Notifications](/reference/config/notify/).

```yaml
routines:
  - name: audit-nightly
    workflow: nightly-audit
    cadence: "@daily"
    notifications:
      on_complete: false
```

## Cadence syntax

A `cadence` takes one of three forms, each with an optional time zone prefix.

| Form | Example | Meaning |
|---|---|---|
| five-field cron | `0 3 * * *` | minute, hour, day of month, month, day of week |
| descriptor | `@daily` | a fixed cron expression |
| `@every <duration>` | `@every 15m` | a fixed interval from the previous fire |
| zone prefix | `TZ=Asia/Tokyo 0 9 * * 1-5` | `TZ=<IANA zone>` or `CRON_TZ=<IANA zone>`, then a space |

### Cron fields

| Field | Values | Names |
|---|---|---|
| minute | `0`–`59` | none |
| hour | `0`–`23` | none |
| day of month | `1`–`31` | none |
| month | `1`–`12` | `jan`–`dec`, any case |
| day of week | `0`–`6`, `0` is Sunday | `sun`–`sat`, any case |

| Syntax | Meaning |
|---|---|
| `*` or `?` | every value |
| `a-b` | the range from `a` to `b` |
| `a,b` | a list; each item may be a range or a step |
| `*/n`, `a-b/n` | every `n`th value of the range |
| `a/n` | every `n`th value from `a` to the field's maximum |

When the day of month or the day of week is written as `*`, a day must match both fields; otherwise it matches either one.

Cron expressions are read in the zone the prefix names, else the daemon's local zone. An expression that never fires within five years, such as `0 0 31 2 *`, fails the load.

### Descriptors

| Descriptor | Same as |
|---|---|
| `@yearly`, `@annually` | `0 0 1 1 *` |
| `@monthly` | `0 0 1 * *` |
| `@weekly` | `0 0 * * 0` |
| `@daily`, `@midnight` | `0 0 * * *` |
| `@hourly` | `0 * * * *` |

### `@every`

The duration uses the syntax on the [Configuration](/reference/config/) page, as in `90s` or `1h30m`. It counts in whole seconds; anything below one second becomes one second. Below one minute, `sakusen validate` warns that the interval is observed at the scheduler's ~30 s resolution.

## Rejected keys

Unknown keys in a routine entry are ignored, except these, which fail the load.

| Key | Error |
|---|---|
| `steps`, `agent`, `summarizer_prompt`, `exclusive_workdir` | ``routine field `<key>` is not allowed: routines are bindings — define steps under `workflows:` and reference them with `workflow:` `` |
| `tmux`, `print` | ``routine field `<key>` was removed: execution mode now comes from the agent record — …`` |

The top-level `periodic:` list was replaced by `routines:` and fails the load (see [Removed keys](/reference/config/removed-keys/)).

## Load errors

The first failing check is the error.

| Error | Cause |
|---|---|
| `routines: entry <i> is missing a name` | no `name` |
| `routines: invalid name "<name>" (must be kebab-case)` | `name` is not kebab-case |
| `routines: duplicate name "<name>"` | two entries share a name |
| ``routine "<name>": `workflow` is required (routines are bindings: define steps under `workflows:`)`` | no `workflow` |
| `routine "<name>": referenced workflow "<workflow>" does not exist` | `workflow` names no resolved workflow |
| `routine "<name>": cadence and after are mutually exclusive` | both set |
| `routine "<name>": invalid cadence "<cadence>": <cause>` | the cadence does not parse, or `the expression never fires` |
| `routine "<name>": invalid priority "<priority>" (must be "low", "medium", "high", or "urgent")` | unknown `priority` |
| `routine "<name>": workdir "<workdir>" must be a relative path inside the checkout` | `workdir` leaves the checkout |
| `routine "<name>": cannot set both branch and checkout` | both pins set |
| `routine "<name>": branch/checkout/target cannot be set when worktree: false` | a pin beside `worktree: false` |
| `routine "<name>": workflow "<workflow>" parallel group "<step>" sets isolation: worktree but the routine pins worktree: false` | `worktree: false` against an isolated parallel group |
| `routine "<name>": <notifications error>` | an invalid `notifications` override |
| `routine "<name>": <location> references {{task.input}} but no input is set and the routine has a cadence` | missing input on a scheduled routine; `an after trigger` for `after` |
| `routine "<name>": after must name another routine, not itself` | `after` names itself |
| `routine "<name>": after references unknown routine "<after>"` | `after` names no routine |
| `routine "<name>": after chain forms a cycle through "<routine>"` | an `after` cycle |
