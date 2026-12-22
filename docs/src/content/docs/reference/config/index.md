---
title: Configuration
description: The three config files, their load order, every top-level key, and the top-level keys no other page owns.
sidebar:
  order: 0
---

Sakusen reads up to three YAML files and merges them into one configuration. This page lists the files, the keys each one accepts and how they merge. It also gives a full entry for each top-level key that has no page of its own.

## Config files

| File | Path | Shape | Accepts |
|---|---|---|---|
| daemon file | `$XDG_CONFIG_HOME/sakusen/config.yaml`, else `~/.config/sakusen/config.yaml` | global | the keys marked "daemon" in the [top-level keys](#top-level-keys) table |
| global `.sakusen.yml` | the first that exists: `$XDG_CONFIG_HOME/sakusen/config.yml`, then `~/.sakusen.yml` | project | every top-level key |
| project `.sakusen.yml` | `.sakusen.yml` in the project root | project | every top-level key |

- A missing file is skipped. A file that exists but fails to read, parse or check fails the whole load with `failed to load config: <cause>`.
- The daemon file ignores any key it does not accept, including project-only keys such as `workflows` or `git`.
- A removed key fails the load in any of the three files. See [Removed keys](/reference/config/removed-keys/).
- Loading ignores unknown keys. [`sakusen validate`](/reference/cli/validate/) rejects unknown keys in a project-shaped file, except inside `git`, `workflows`, `routines` and `worktree-sync-paths`. An unknown key inside `retry:` fails the load in any file; see [Retry and idle timeout](/reference/config/retry/).
- Running a command below your home directory does not make `~/.sakusen.yml` a project file. It is loaded as the project file as well only when the project root is your home directory itself: a command run there outside a repository, or in a repository whose top level is your home directory when no nearer `.sakusen.yml` exists.

### Project root

| Where the command runs | Project root | Project file loaded |
|---|---|---|
| inside a git repository | the nearest directory holding `.sakusen.yml`, searching upward but not past the repository's top level | yes |
| inside a git repository, no `.sakusen.yml` up to the top level | the repository's top level | no |
| outside a git repository | the current directory, only if it holds `.sakusen.yml` | yes |

Commands that need a project fail with `no .sakusen.yml found — run 'sakusen init' first` when no project file is found.

### Workflow and prompt directories

Workflow files and prompt includes live in directories beside the files above:

| Directory | Tier |
|---|---|
| `<project root>/.sakusen/workflows/` | project |
| `.sakusen/workflows/` beside the global `.sakusen.yml` in use | global |
| `<project root>/.sakusen/prompts/` | project |
| `~/.sakusen/prompts/` | global |
| `<project root>/.sakusen/tracks/`, `~/.sakusen/tracks/` | tracks |

For the exact paths, see [Files and paths](/reference/files-and-paths/). For the file rules, see [Workflows](/reference/config/workflows/) and [Tracks](/reference/config/tracks/).

## Load order and precedence

For why the tiers exist and how a value travels through them, see [Config resolution](/concepts/config-resolution/).

Sakusen applies the tiers in this order. Each tier overrides the one before it:

1. built-in defaults;
2. the daemon file;
3. the global `.sakusen.yml`;
4. the project `.sakusen.yml`.

A tier overrides a key only when it sets that key. How a set key combines with the lower tier depends on its kind:

| Kind | Keys | Rule |
|---|---|---|
| scalar | `on_complete`, `default_priority`, `tmux_nested_attach_behavior`, `default_agent`, `tmux-setup-command`, `worktree-setup-command` | a non-empty value replaces; `""` inherits |
| positive number | `max_workers`, `poll_interval` | a value above zero replaces; `0` or a negative value inherits |
| per field | `options`, `tmux`, `git`, `merge`, `retry` | each field the tier sets replaces that field |
| per entry | `agents` (per slug, record replaced whole), `agent_aliases` (per name) | each entry replaces the same-named entry |
| whole block | `notifications`, `merge_conflicts`, `summarizer` | a present block replaces the lower block; fields it omits take their defaults |
| whole list | `worktree-sync-paths`, `worktree-setup-commands` | a non-empty value replaces the lower value |
| `workflows` | `workflows` | a non-empty list, or any file in the tier's `.sakusen/workflows/`, replaces the inherited list |
| `routines` | `routines` | the last project-shaped file loaded decides the list; they never merge |
| `idle_timeout` | `idle_timeout` | a non-empty value replaces |

A workflow can override `on_complete`, `retry`, `idle_timeout`, `notifications` and the `worktree-*` and `tmux-setup-command` keys for its own tasks. See [Workflows](/reference/config/workflows/).

The daemon reads `max_workers`, `poll_interval` and the `tmux` block once at start, from the configuration of its working directory. Editing them takes effect after a daemon restart. Every other key is read again for each command and task run.

## Top-level keys

"daemon" means the key is also valid in the daemon file. Every key is valid in both `.sakusen.yml` files.

| Key | Type | Default | Valid in | Page |
|---|---|---|---|---|
| `on_complete` | `commit`, `merge` or `none` | `commit` | `.sakusen.yml` | [this page](#on_complete) |
| `default_priority` | `low`, `medium`, `high` or `urgent` | unset (tasks get `medium`) | `.sakusen.yml` | [this page](#default_priority) |
| `poll_interval` | duration | `5s` | `.sakusen.yml`, daemon | [this page](#poll_interval) |
| `max_workers` | integer | `3` | `.sakusen.yml`, daemon | [this page](#max_workers) |
| `options` | mapping | `theme` is `auto`; the toggles are all `false` except `animation`, `activity`, `priority`, `project`, `status`, `step` and `age` | `.sakusen.yml`, daemon | [this page](#options) |
| `tmux_nested_attach_behavior` | `switch` or `nest` | unset (`switch`) | `.sakusen.yml`, daemon | [this page](#tmux_nested_attach_behavior) |
| `tmux` | mapping | see entry | `.sakusen.yml`, daemon | [this page](#tmux) |
| `worktree-sync-paths` | mapping | none | `.sakusen.yml` | [this page](#worktree-sync-paths) |
| `worktree-setup-command` | string | none | `.sakusen.yml` | [this page](#worktree-setup-command) |
| `worktree-setup-commands` | list of strings | none | `.sakusen.yml` | [this page](#worktree-setup-commands) |
| `tmux-setup-command` | string | none | `.sakusen.yml` | [this page](#tmux-setup-command) |
| `workflows` | list | none | `.sakusen.yml` | [Workflows](/reference/config/workflows/) |
| `agents` | mapping | none | `.sakusen.yml`, daemon | [Agents](/reference/config/agents/) |
| `agent_aliases` | mapping | none | `.sakusen.yml`, daemon | [Agents](/reference/config/agents/) |
| `default_agent` | string | unset | `.sakusen.yml`, daemon | [Agents](/reference/config/agents/) |
| `git` | mapping | see page | `.sakusen.yml` | [Git and merging](/reference/config/git/) |
| `merge` | mapping | see page | `.sakusen.yml`, daemon | [Git and merging](/reference/config/git/) |
| `merge_conflicts` | mapping | see page | `.sakusen.yml`, daemon | [Git and merging](/reference/config/git/) |
| `routines` | list | none | `.sakusen.yml` | [Routines](/reference/config/routines/) |
| `notifications` | mapping | all `false` | `.sakusen.yml`, daemon | [Notifications](/reference/config/notify/) |
| `retry` | mapping | see page | `.sakusen.yml`, daemon | [Retry and idle timeout](/reference/config/retry/) |
| `idle_timeout` | duration | see page | `.sakusen.yml`, daemon | [Retry and idle timeout](/reference/config/retry/) |
| `summarizer` | mapping | see page | `.sakusen.yml`, daemon | [Summarizer](/reference/config/summarizer/) |

A duration is one or more numbers, each with a unit (`ns`, `us`, `ms`, `s`, `m`, `h`), such as `500ms`, `30s`, `15m`, `4h` or `1h30m`. A bare `0` is also accepted. A number without a unit, such as `90`, is invalid.

### `on_complete`

| Type | Default | Valid in |
|---|---|---|
| `commit`, `merge` or `none` | `commit` | project and global `.sakusen.yml` |

The action taken when a task's workflow finishes:

| Value | Effect |
|---|---|
| `commit` | commits the worktree's changes to the task branch |
| `merge` | commits, then merges the task branch into its target branch |
| `none` | leaves the changes uncommitted in the worktree |

A workflow's own `on_complete` takes precedence. A task without a worktree commits and merges nothing. Only `sakusen validate` checks the value; loading accepts any string.

```yaml
on_complete: merge
```

### `default_priority`

| Type | Default | Valid in |
|---|---|---|
| `low`, `medium`, `high` or `urgent` | unset; tasks get `medium` | project and global `.sakusen.yml` |

The priority a new task gets when it is created without one. Only `sakusen validate` checks the value; loading accepts any string.

```yaml
default_priority: high
```

### `poll_interval`

| Type | Default | Valid in |
|---|---|---|
| duration | `5s` | all three files |

How often the daemon's scheduler looks for tasks to start. A value that does not parse fails the load with `invalid poll_interval "<value>": <cause>`. A zero or negative value is ignored. The daemon reads it once at start.

```yaml
poll_interval: 2s
```

### `max_workers`

| Type | Default | Valid in |
|---|---|---|
| integer | `3` | all three files |

The most task runs the daemon executes at once. Each isolated parallel branch after a task's first also takes a worker. A zero or negative value is ignored. The daemon reads it once at start. Run `sakusen daemon workers` to see the limit the running daemon uses and how many workers are in use.

```yaml
max_workers: 5
```

### `options`

| Type | Default | Valid in |
|---|---|---|
| mapping | `theme` is `auto`; every other field is `false` except `animation`, `activity`, `priority`, `project`, `status`, `step` and `age` | all three files |

The TUI's display settings: the colour theme and the initial toggles of the task list. Each field merges on its own across tiers. A toggle that is not a boolean fails the load, and so does an unknown `theme`: `options.theme: invalid value "<value>" (must be "auto", "dark", or "light")`.

| Field | Type | Default | Effect |
|---|---|---|---|
| `number` | boolean | `false` | shows line numbers |
| `branch` | boolean | `false` | shows the branch column |
| `target` | boolean | `false` | shows the target branch column |
| `branchview` | boolean | `false` | accepted; the branch view always starts off |
| `animation` | boolean | `true` | animates the TUI, such as the spinner on running tasks and the plane launch animation after a new task is created; off as well when stdout is not a terminal or `NO_COLOR` is set |
| `activity` | boolean | `true` | shows the Activity column: a sparkline of each running task's recent agent output |
| `priority` | boolean | `true` | shows the P (priority) column |
| `project` | boolean | `true` | shows the Project column in the global view |
| `status` | boolean | `true` | shows the Status column |
| `step` | boolean | `true` | shows the Step column, which is still dropped when the terminal is too narrow |
| `age` | boolean | `true` | shows the Age column, which is still dropped when the terminal is too narrow |
| `theme` | `auto`, `dark` or `light` | `auto` | picks the dark or light palette; `""` inherits |

The first of these that gives an answer picks the palette:

1. `theme: dark` or `theme: light`.
2. The terminal's background colour, which the TUI asks for with an OSC 11 query.
3. The `COLORFGBG` environment variable.
4. The dark palette.

With `auto`, an open TUI also follows theme changes in terminals that report them (private mode 2031). With `dark` or `light`, it ignores the terminal's background and its reports. `NO_COLOR` disables colours in every mode.

```yaml
options:
  number: true
  branch: true
  target: true
  theme: light
```

### `tmux_nested_attach_behavior`

| Type | Default | Valid in |
|---|---|---|
| `switch` or `nest` | unset, which acts as `switch` | all three files |

How the TUI attaches to a task's tmux session when the TUI itself runs inside tmux. `switch` moves the current client to the task's session. `nest` runs `tmux attach-session` inside the current pane. Only `sakusen validate` checks the value; loading accepts any string.

```yaml
tmux_nested_attach_behavior: nest
```

### `tmux`

| Type | Default | Valid in |
|---|---|---|
| mapping | see fields | all three files |

The hibernation of idle tmux agent sessions. Each field merges on its own across tiers. The daemon reads the block once at start.

For when a session is safe to hibernate and how it comes back, see [Agents and sessions](/concepts/agents-and-sessions/).

| Field | Type | Default | Effect |
|---|---|---|---|
| `hibernate_after` | duration; `0` disables | `4h` | how long a session may sit idle before the daemon kills it; the task stays in `tmux` status |
| `max_live_sessions` | integer; `0` disables | `12` | a soft cap on live sessions; above it the daemon hibernates the sessions idle longest, once each has been idle for 30 minutes |

A value that does not parse, or a negative value, fails the load with `invalid tmux.hibernate_after "<value>": <cause>` or `invalid tmux.max_live_sessions <n>: must not be negative`.

```yaml
tmux:
  hibernate_after: 1h
  max_live_sessions: 0
```

### `worktree-sync-paths`

| Type | Default | Valid in |
|---|---|---|
| mapping with `copy` and `link` lists | none | project and global `.sakusen.yml`; a workflow |

Paths, relative to the project root, that are copied or linked from the project root into each new task worktree before the setup commands run. A missing source path is skipped. A failed entry is logged as a warning and the task continues. A plain list instead of the mapping fails the load.

| Field | Type | Effect |
|---|---|---|
| `copy` | list of paths | copies each file or directory, following symlinks |
| `link` | list of paths | hard-links each file; a directory is recreated with its files hard-linked; a source that is a symlink is recreated as a symlink |

A workflow's non-empty `worktree-sync-paths` replaces this value for its tasks.

```yaml
worktree-sync-paths:
  copy: [.env.local]
  link: [.docs]
```

### `worktree-setup-command`

| Type | Default | Valid in |
|---|---|---|
| string | none | project and global `.sakusen.yml`; a workflow |

A shell command run once in each new task worktree, after the sync paths and before the first step. It runs through `sh -c` with the project root as its working directory, and `{{worktree_path}}` is replaced with the worktree's absolute path. A non-zero exit fails the task with `worktree setup failed: <cause>`. When both setup keys are set, this command runs first.

A workflow's non-empty value replaces this value for its tasks.

```yaml
worktree-setup-command: npm ci --prefix {{worktree_path}}
```

### `worktree-setup-commands`

| Type | Default | Valid in |
|---|---|---|
| list of strings | none | project and global `.sakusen.yml`; a workflow |

Shell commands run in order after `worktree-setup-command`, under the same rules. Empty entries are skipped. The first non-zero exit fails the task and the remaining commands do not run.

A workflow's non-empty list replaces this list for its tasks.

```yaml
worktree-setup-commands:
  - npm ci --prefix {{worktree_path}}
  - cp .env.example {{worktree_path}}/.env
```

### `tmux-setup-command`

| Type | Default | Valid in |
|---|---|---|
| string | none | project and global `.sakusen.yml`; a workflow |

A shell command run through `sh -c` right after Sakusen creates a tmux session for a task, in the task's working directory. It has a 60-second limit, and a failure is logged as a warning only. It expands `{{session_name}}`, `{{worktree_path}}`, `{{run_agent}}` and `{{agent_command}}`; their values, and how they change the way the session starts, are on [Template variables](/reference/template-variables/).

A workflow's non-empty value replaces this value for its tasks.

```yaml
tmux-setup-command: tmux split-window -h -t {{session_name}} -c {{worktree_path}}
```

## Complete example

```yaml sakusen-config
on_complete: commit
default_priority: medium
poll_interval: 5s
max_workers: 3
tmux_nested_attach_behavior: switch
options:
  number: true
  branch: true
  target: false
  branchview: false
  animation: true
  activity: true
  priority: true
  project: true
  status: true
  step: true
  age: true
  theme: auto
tmux:
  hibernate_after: 4h
  max_live_sessions: 12
worktree-sync-paths:
  copy: [.env.local]
  link: [.docs]
worktree-setup-command: echo "setting up {{worktree_path}}"
worktree-setup-commands:
  - mkdir -p {{worktree_path}}/.cache
tmux-setup-command: tmux rename-window -t {{session_name}} agent
workflows:
  - name: implement
    steps:
      - name: implementing
        prompt: Implement the task.
```
