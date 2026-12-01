---
title: Tracks
description: Track workflow files and directories, and the rules they follow.
sidebar:
  order: 5
---

Tracks have no `.sakusen.yml` key. A track's record (name, parent, description, context and workflow) lives in the daemon and is managed with [`sakusen tracks`](/reference/cli/tracks/). This page covers the files that add track workflows.

For what a track is, how its context reaches prompts and how tracks combine with routines, see [Tracks and routines](/concepts/tracks-and-routines/).

## Track workflow directories

| Tier | Directory | Workflow name |
|---|---|---|
| project | `<project>/.sakusen/tracks/<slug>/workflows/<file>.yml` | `<slug>:<file>` |
| global | `~/.sakusen/tracks/<slug>/workflows/<file>.yml` | `<slug>:<file>` |

The global directory is always under `$HOME`; `XDG_CONFIG_HOME` does not move it (see [Files and paths](/reference/files-and-paths/)).

For example, `.sakusen/tracks/payments-api/workflows/impl.yml` registers the workflow `payments-api:impl`.

## Rules

| Rule | Effect |
|---|---|
| Track directory name | Each directory directly under `tracks/` is a slug and must be kebab-case (`[a-z0-9-]`, starting with a letter or digit). Files directly under `tracks/` are ignored. |
| `workflows/` directory | Flat: a subdirectory fails the load. A track directory without `workflows/` adds nothing. |
| File name | `.yml` or `.yaml`, with a kebab-case base name. `x.yml` beside `x.yaml` fails the load. |
| File body | The body of one workflow, as a file under `.sakusen/workflows/` (see [Workflows](/reference/config/workflows/)). It must not set `name:`; the path gives the name. Each workflow passes the same checks as every other workflow. |
| Visibility | Track workflows are hidden: one is never the implicit default workflow. It runs only when named, for example with `create --workflow`, as a track's workflow, as a routine's `workflow` or as a fanout child. |
| Freshness | Track workflows are read on every configuration load, so an added or removed file takes effect without a daemon restart. |

## Name collisions

The project tier's track workflows load after every `.sakusen.yml` workflow, then the global tier's.

| Collision | Result |
|---|---|
| A project track workflow has the name of a workflow from `.sakusen.yml` or the global `.sakusen.yml` | The load fails. |
| A global track workflow has the name of a project track workflow | The project one wins; the global one is skipped. |
| A global track workflow has the name of any other resolved workflow | The global one is skipped. |

## A track's workflow

`sakusen tracks create --workflow <name>` stores a workflow name on the track. A task created on the track with no workflow of its own runs it; an explicit workflow wins. The name is not checked when the track is created: a task created on the track fails with `track "<slug>" references unknown workflow "<name>"` while the name resolves to nothing.

## Load errors

| Error | Cause |
|---|---|
| `tracks: invalid track directory name "<slug>" (must be kebab-case)` | a track directory name is not kebab-case |
| `tracks: workflow "<slug>:<file>" collides with an existing workflow` | a project track workflow shares a resolved workflow's name |
| `workflows: subdirectories not supported (found "<dir>")` | a directory under `workflows/` |
| `workflows: invalid file extension "<file>" (must be .yml or .yaml)` | a file without `.yml` or `.yaml` |
| `workflows: invalid filename "<file>" (must be kebab-case: [a-z0-9-]+)` | a base name that is not kebab-case |
| ``<path>: file-based workflows must not set `name:` (filename is the name)`` | the file sets `name:` |
| `workflows: duplicate file-based workflow "<name>"` | `<name>.yml` beside `<name>.yaml` |

## Example

A project file that a track workflow sits beside. The track workflow's file, `.sakusen/tracks/payments-api/workflows/impl.yml`, holds only the workflow body:

```yaml
steps:
  - name: implement
    prompt: "Implement {{task.input}}."
```

The project `.sakusen.yml` beside it, which must not list a workflow named `payments-api:impl`:

```yaml sakusen-config
workflows:
  - name: default
    steps:
      - name: work
        prompt: "{{task.input}}"
```

A routine in that file can bind the track workflow:

```yaml
routines:
  - name: payments-nightly
    workflow: "payments-api:impl"
    input: "the open payment issues"
    cadence: "@daily"
```
