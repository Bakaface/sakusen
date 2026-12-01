---
title: Files and paths
description: Every file and directory Sakusen reads or writes.
sidebar:
  order: 14
---

Paths are the same on macOS and Linux except for the service definition. `<data>` is the data directory and `<project>` is a project's root, the directory holding its `.sakusen.yml`.

For how the daemon, its clients and the worktrees fit together, see [Overview](/concepts/overview/).

## Environment variables

| Variable | Moves |
|---|---|
| `XDG_CONFIG_HOME` | The data directory, the global `config.yaml`, the XDG global `.sakusen.yml` and the systemd unit. An empty value counts as unset. |
| `HOME` | Everything under `~`. An empty value counts as unset. |
| `TMPDIR` | The data directory when neither `XDG_CONFIG_HOME` nor `HOME` is set, and the scratch directories of summarizer calls. |

Sakusen does not read `XDG_STATE_HOME` or `TMUX_TMPDIR`.

## Data directory

The data directory holds the daemon's state, shared by every project.

| `<data>` | When |
|---|---|
| `$XDG_CONFIG_HOME/sakusen` | `XDG_CONFIG_HOME` is set |
| `$HOME/.config/sakusen` | `XDG_CONFIG_HOME` is unset and `HOME` is set |
| `$TMPDIR/sakusen` (the system temp directory) | neither is set |

| Path | Holds |
|---|---|
| `<data>/tasks.db` | The SQLite database of projects, tasks, tracks and routines. |
| `<data>/daemon.sock` | The daemon's Unix socket. Removed on a clean stop; a stale one is replaced at start. |
| `<data>/daemon.pid` | The running daemon's PID. Removed on a clean stop. |
| `<data>/daemon.log` | The daemon's output when it runs as an installed service. [`sakusen daemon start`](/reference/cli/daemon/) in the foreground writes to stderr and creates no log file. |
| `<data>/logs/<task id>/` | The task log directory `sakusen logs` falls back to when the task's project is unknown. |

Two daemons with different data directories do not see each other.

## Config files

| Path | Role |
|---|---|
| `<project>/.sakusen.yml` | Project config. |
| `$XDG_CONFIG_HOME/sakusen/config.yml` | Global `.sakusen.yml`, read when it exists. Not looked for when `XDG_CONFIG_HOME` is unset. |
| `$HOME/.sakusen.yml` | Global `.sakusen.yml`, read only when the XDG file above does not exist. |
| `$XDG_CONFIG_HOME/sakusen/config.yaml`, else `$HOME/.config/sakusen/config.yaml` | Global daemon config. |

Sakusen never writes these files, except `sakusen init`, which creates `<project>/.sakusen.yml`. Which keys each file accepts and how they combine is on the [Configuration](/reference/config/) page.

## Definition directories

| Path | Holds |
|---|---|
| `<project>/.sakusen/workflows/` | Project workflow files. |
| `<global>/.sakusen/workflows/`, where `<global>` is the directory of the global `.sakusen.yml` in use | Global workflow files: `~/.sakusen/workflows/` beside `~/.sakusen.yml`, or `$XDG_CONFIG_HOME/sakusen/.sakusen/workflows/` beside the XDG file. Not read without a global `.sakusen.yml`. |
| `<project>/.sakusen/prompts/` | Project prompt files for `{{prompt.<name>}}`. |
| `$HOME/.sakusen/prompts/` | Global prompt files, searched after the project's. Ignores `XDG_CONFIG_HOME`. |
| `<project>/.sakusen/tracks/<slug>/workflows/` | Project track workflows. |
| `$HOME/.sakusen/tracks/<slug>/workflows/` | Global track workflows. Ignores `XDG_CONFIG_HOME`. |
| `<project>/.sakusen/agents/` | The agent scripts `sakusen init` scaffolds. |

The file rules for workflow and track directories are on the [Workflows](/reference/config/workflows/) and [Tracks](/reference/config/tracks/) pages.

## Project state

| Path | Holds |
|---|---|
| `<project>/.sakusen/` | Project definitions and runtime state. `sakusen init` adds `.sakusen/` and `.sakusen-output.log` to `<project>/.gitignore`. |
| `<project>/.sakusen/worktrees/<branch>/` | A task's worktree, named after its branch with every `/` replaced by `-` (`sakusen/12-fix-login` → `sakusen-12-fix-login`). |
| `<task worktree>-<branch name>/` | The worktree of an isolated parallel branch, beside the task's worktree. |
| `<project>/.sakusen/logs/<task id>/task.log` | The task log. |
| `<project>/.sakusen/logs/<task id>/branch-<name>.log` | A parallel branch's log. |
| `<project>/.sakusen/logs/<task id>/raw-<step>.jsonl` | A headless step's raw event stream (`SAKUSEN_RAW_STREAM`). |
| `<project>/.sakusen/logs/<task id>/verify.log` | Output of `git.verify_command`. |

## Checkout files

Each task checkout (a worktree, or `<project>` for a task without one) holds per-step files. The [Agent environment](/reference/agent-environment/) page lists which variable names each.

| Path under the checkout | Holds |
|---|---|
| `.sakusen-output.log` | The raw output of the latest headless step or resolver run. |
| `.sakusen/step-prompt-<step>.txt` | The rendered prompt of a step. |
| `.sakusen/step-result-<step>.txt` | A headless step's result file. |
| `.sakusen/session-prompt-<label>.txt` | The prompt of an interactive or restored tmux session. |
| `.sakusen/run-step-<step>.sh`, `.sakusen/run-<label>.sh` | The tmux wrapper scripts. |
| `.sakusen/step-done/` | Turn-end sentinels of tmux steps. |
| `.sakusen/output-<branch>.log` | The raw output of a parallel branch. |
| `.sakusen/images/` | Images attached to the task. |

## Service definition

[`sakusen daemon install`](/reference/cli/daemon/) writes and loads one of these.

| | macOS | Linux |
|---|---|---|
| Manager | launchd (`launchctl`, domain `gui/<uid>`) | systemd user instance (`systemctl --user`) |
| Name | label `com.bakaface.sakusen.daemon` | unit `sakusen.service` |
| File | `$HOME/Library/LaunchAgents/com.bakaface.sakusen.daemon.plist` | `$XDG_CONFIG_HOME/systemd/user/sakusen.service`, else `$HOME/.config/systemd/user/sakusen.service` |
| Runs | `<binary> daemon start`, restarted when it exits | `<binary> daemon start`, `Restart=always` |
| Output | appended to `<data>/daemon.log` | appended to `<data>/daemon.log` |

- The service captures `PATH`, `HOME` and a non-empty `XDG_CONFIG_HOME` at install time, and no other variable. Its working directory is `HOME`.
- Install fails without `HOME` or with an empty `PATH`. Other platforms are not supported.

## Names

| Name | Value |
|---|---|
| Binary | `sakusen` |
| MCP server | `sakusen` |
| Tmux session | `<project name>-<task id>-<slug>`; an older session may be the bare `<project name>-<task id>`. `<project name>` is the project directory's base name with every `.` replaced by `_`. |
| Default branch | `sakusen/<task id>-<task slug>`, from the default `git.branch_template` |
| Fallback branch | `sakusen-task-<task id>`, when the template yields no usable name |
