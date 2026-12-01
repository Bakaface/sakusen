---
title: Template variables
description: Every placeholder Sakusen expands in prompts and commands.
sidebar:
  order: 11
---

Sakusen replaces `{{...}}` placeholders in prompts, fanout inputs, setup commands and branch templates. Each field expands its own set, listed below by where it is valid.

For how step contexts carry results from one step to the next, see [Workflows and steps](/concepts/workflows-and-steps/).

## Syntax

| Rule | Behaviour |
|---|---|
| Name characters | ASCII letters, digits, `_`, `.` and `-`. No spaces: `{{ task.id }}` stays as written. |
| Known name with no value | Renders as an empty string. |
| Unknown name | Stays verbatim, braces included (`{{nope}}` renders `{{nope}}`). |
| One pass | A substituted value is never scanned again, so `{{...}}` inside a step context or task input stays as written. |
| Prompt includes | `{{prompt.<name>}}` is expanded before any other placeholder. See [Prompt includes](#prompt-includes). |

## Where each placeholder is valid

The prompt placeholders work in five fields. Each column is one field:

- **Step**: a step's or parallel branch's `prompt`, including tmux steps.
- **Fanout**: a fanout's `input` and each node's `input`.
- **Summ.**: a step's or branch's `summarization_prompt`.
- **Wf. summ.**: a workflow's `summarizer_prompt`.
- **Conflict**: `merge_conflicts.prompt`.

"empty" means the name is known but renders as an empty string there; "`0`" means it renders `0`.

| Placeholder | Step | Fanout | Summ. | Wf. summ. | Conflict |
|---|---|---|---|---|---|
| `{{task.*}}` (id, title, input, context, slug, branch) | yes | yes | yes | yes | yes |
| `{{task.images}}` | yes | yes | empty | empty | empty |
| `{{task.worktree}}`, `{{task.finalize}}` | yes | yes | yes | empty | yes |
| `{{git.base_branch}}`, `{{git.target_branch}}`, `{{git.repo_root}}` | yes | yes | yes | empty | yes |
| `{{git.verify_command}}`, `{{git.verify_applies}}` | yes | yes | yes | empty | yes |
| `{{now}}` | yes | yes | yes | empty | empty |
| `{{loop.iteration}}`, `{{loop.max_iterations}}` | yes | yes | `0` | empty | `0` |
| `{{steps.<name>.context}}` and other step forms | yes | yes | empty | yes | empty |
| `{{branch.name}}`, `{{branch.agent}}` | branch prompts | empty | empty | empty | empty |
| `{{branches.<name>.branch}}`, `{{branches.<name>.worktree}}` | yes | yes | yes | empty | empty |
| `{{item.*}}` | empty | yes | empty | empty | empty |
| `{{follow_up.*}}` | yes | yes | yes | empty | empty |
| `{{track.*}}` | yes | yes | empty | empty | empty |
| `{{tasks.<id>.<field>}}` | yes | yes | empty | empty | empty |
| `{{conflict.files}}` | empty | empty | empty | empty | yes |
| `{{chat}}` | — | — | yes | — | — |
| `{{prompt.<name>}}` | yes | yes | yes | yes | yes |

A dash (—) means the field does not expand the placeholder, so it stays verbatim.

## Task

| Placeholder | Value |
|---|---|
| `{{task.id}}` | The task's numeric ID. |
| `{{task.title}}` | The task's title. |
| `{{task.input}}` | The task's input, with its own `{{tasks.<id>.<field>}}` references resolved. |
| `{{task.context}}` | The task's context, with its own `{{tasks.<id>.<field>}}` references resolved. |
| `{{task.slug}}` | The task's slug. |
| `{{task.branch}}` | The task's git branch; empty for a task without one. |
| `{{task.images}}` | The task's attached images, one path per line, relative to the agent's start directory; empty without images. |
| `{{task.worktree}}` | `true` when the task runs in its own worktree, else `false`. |
| `{{task.finalize}}` | One sentence naming what happens when the task completes, for example `commit and merge into main` or `nothing (on_complete: none)`. |

A routine with a `cadence` or `after` trigger and no `input` fails the load when its workflow's first step or branch prompt uses `{{task.input}}`. See [Routines](/reference/config/routines/).

## Git

| Placeholder | Value |
|---|---|
| `{{git.base_branch}}` | The project's base branch (`git.base_branch`). |
| `{{git.target_branch}}` | The branch the task merges into. In `merge_conflicts.prompt`, the branch the rebase moves onto. |
| `{{git.repo_root}}` | The absolute path of the project checkout. |
| `{{git.verify_command}}` | The project's `git.verify_command`; empty when unset. |
| `{{git.verify_applies}}` | `true` when the verify command runs before this task's merge, else `false`. |

The keys behind these values are on [Git and merging](/reference/config/git/).

## Run state

| Placeholder | Value |
|---|---|
| `{{now}}` | The launch time in the daemon's local zone, as `2026-12-01T09:30:00+01:00`. |
| `{{loop.iteration}}` | The current pass of the enclosing `loop` range, starting at `1`; `0` outside a loop range. |
| `{{loop.max_iterations}}` | The enclosing loop's `max_iterations`; `0` outside a loop range. |

## Steps

Step contexts are read when the step launches. A step that has not run yet, or names nothing, renders empty.

| Placeholder | Value |
|---|---|
| `{{steps.<name>.context}}` | The context of step, parallel branch or fanout node `<name>`. |
| `{{steps.<name>}}` | The same as `{{steps.<name>.context}}`. |
| `{{artifacts.<name>}}` | The same as `{{steps.<name>.context}}`. |
| `{{steps.<group>.context}}` on a parallel group | The group's aggregate, described below. |
| `{{steps.<fanout>.context}}` on a fanout step | The fanout's aggregate, described below. |

Any other suffix is read as part of the name: `{{steps.plan.summary}}` looks up a step called `plan.summary` and renders empty.

`sakusen validate` warns about each `{{steps.<name>}}` in a `prompt`, `summarization_prompt` or `summarizer_prompt` that names no step or branch of the workflow:

```text
workflow "w": step "b": prompt references {{steps.pln.context}}, which names no step or branch of workflow "w" and resolves to an empty string
```

A fanout node's `input` that references a step which is neither a transitive need of the node nor an earlier step fails the load.

### Parallel aggregate

One block per branch, in definition order, separated by a blank line:

| Branch outcome | Block |
|---|---|
| Completed with context | `## <branch> (<agent>)`, a blank line, then the trimmed context |
| Completed with blank context | `## <branch> (<agent>) (no context)` |
| Failed | `## <branch> (<agent>) (failed: <reason>)` |

### Fanout aggregate

A header line, then one line per item or node in published or declared order:

| Line | Form |
|---|---|
| Header | `fanout <step>: <completed>/<total> completed (require <policy>)` |
| Completed child | `- <slug> #<id> <status> — <first line of its context>`, or `(no context)` |
| Failed child | `- <slug> #<id> <status> — (failed: <reason>)` |
| Skipped node | `- <slug> (skipped: need <need> failed)` |
| Item not spawned | `- <slug> (not spawned)` |

With `allow_empty` and no published items, the aggregate is `fanout <step>: 0 items published (allow_empty)`.

## Parallel branches

| Placeholder | Value | Empty when |
|---|---|---|
| `{{branch.name}}` | The running branch's name. | Outside a branch prompt. |
| `{{branch.agent}}` | The running branch's agent reference. | Outside a branch prompt. |
| `{{branches.<name>.branch}}` | The git branch of isolated branch `<name>`: `<task branch>-<name>`. | The branch is not isolated, or the task has no worktree. |
| `{{branches.<name>.worktree}}` | The worktree of isolated branch `<name>`: `<task worktree>-<name>`. | The branch is not isolated, or the task has no worktree. |

Any other `{{branches.*}}` name renders empty. See [Workflows](/reference/config/workflows/) for `parallel` and `isolation`.

## Fanout items

These are valid in a fanout's `input` and a node's `input`. An empty fanout `input` means `{{item.input}}`.

| Placeholder | Published item | Declared node |
|---|---|---|
| `{{item.input}}` | The item's input. | Empty. |
| `{{item.slug}}` | The item's slug (`item-<n>` when it was published without one). | The node's `name`. |
| `{{item.title}}` | The item's title; empty when it was published without one. | The node's `name`. |
| `{{item.index}}` | The item's 1-based position in the published list. | The node's 1-based position in `nodes`. |

## Follow-ups

On a follow-up task, these hold the fields of the task it follows up, read at each step launch. On any other task they render empty.

| Placeholder | Value |
|---|---|
| `{{follow_up.id}}` | The origin task's ID. |
| `{{follow_up.title}}` | The origin's title. |
| `{{follow_up.input}}` | The origin's input. |
| `{{follow_up.context}}` | The origin's context. |
| `{{follow_up.branch}}` | The origin's branch. |
| `{{follow_up.status}}` | The origin's status, for example `completed`. See [Task statuses](/reference/task-statuses/). |

## Tracks

The track chain is read at each step launch, so track updates made during a run reach later steps. On a task without a track these render empty.

| Placeholder | Value |
|---|---|
| `{{track.id}}` | The task's track ID. |
| `{{track.name}}` | The task's track name. |
| `{{track.own_context}}` | The context of the task's own track only. |
| `{{track.context}}` | The context of every track from the root to the task's own, skipping blank ones. Each is `## Track: <name>`, a blank line and the trimmed context, joined by a blank line. |

See [Tracks](/reference/config/tracks/).

## Task references

`{{tasks.<id>.<field>}}` reads a field of another task in the same project when the step launches.

| Field | Value |
|---|---|
| `title` | The task's title. |
| `branch` | The task's branch. |
| `input` | The task's input. |
| `context` | The task's context. |

| Case | Result |
|---|---|
| `<id>` is not a positive number, or the field is missing (`{{tasks.1}}`) | Stays verbatim. |
| Another field name, or a task that cannot be read | Renders empty. |
| Used in a task's input or context at create or update | The referenced task must exist, be in the same project and not be `failed` or `merge-failed`. A referenced task that is not `completed` becomes a blocker. Any other field fails with `unsupported task ref field "<field>" in {{tasks.<id>.<field>}} (supported: title, branch, input, context)`. |

## Merge conflicts

| Placeholder | Valid in | Value |
|---|---|---|
| `{{conflict.files}}` | `merge_conflicts.prompt` | One ``- `<path>` `` line per conflicted file. |

The built-in prompt uses `{{task.branch}}`, `{{git.target_branch}}` and `{{conflict.files}}`. See [Git and merging](/reference/config/git/).

## Summarization

| Placeholder | Valid in | Value | When absent |
|---|---|---|---|
| `{{chat}}` | a step's or branch's `summarization_prompt` | The step's chat log. | The log is appended after `--- CONVERSATION LOG ---`. |
| `{{input}}` | `summarizer.title_prompt`, `summarizer.slug_prompt` | The task's input. Every occurrence is replaced. | The input is appended after a blank line. |

`title_prompt` and `slug_prompt` expand only `{{input}}`; every other placeholder there stays verbatim. See [Summarizer](/reference/config/summarizer/).

## Setup commands

These commands expand only the names listed. Substitution is plain text, and anything else stays verbatim.

| Placeholder | `tmux-setup-command` | `worktree-setup-command`, `worktree-setup-commands` | Value |
|---|---|---|---|
| `{{worktree_path}}` | yes | yes | The task's checkout path. |
| `{{session_name}}` | yes | — | The tmux session's name. |
| `{{agent_command}}` | yes | — | The resolved agent's `command`, or its `resume_command` when a session resumes. |
| `{{run_agent}}` | yes | — | The path of the wrapper script that exports the agent's environment and runs the agent command. |

When `tmux-setup-command` contains `{{agent_command}}` or `{{run_agent}}`, the session starts empty and the setup command places the agent itself. Otherwise the session runs the wrapper script and the setup command runs after it starts.

```yaml
tmux-setup-command: tmux split-window -h -t {{session_name}} -c {{worktree_path}} {{run_agent}}
```

`{{claude_command}}` in `tmux-setup-command` fails the load. See [Removed keys](/reference/config/removed-keys/).

An agent's `command`, `resume_command` and `chat_log_command` expand no placeholders; they read environment variables instead. See [Agent environment](/reference/agent-environment/).

The keys are on [Configuration](/reference/config/).

## Branch templates

| Placeholder | `git.branch_template` | A task's branch template | Value |
|---|---|---|---|
| `{{task_id}}` | yes | yes | The task's ID. |
| `{{task_slug}}` | yes | yes | The task's slug. |
| `{{task.id}}` | — | yes | The task's ID. |
| `{{task.slug}}` | — | yes | The task's slug. |
| `{{task.title}}` | — | yes | The task's title. |

A task's branch template comes from `--branch` on `sakusen create`, `branch_name` on the `create_task` MCP tool, or a workflow's or routine's `branch` pin. When it is empty, `git.branch_template` applies; its default is `sakusen/{{task_id}}-{{task_slug}}`. Unknown placeholders stay verbatim. See [Git and merging](/reference/config/git/), [`sakusen create`](/reference/cli/create/) and [MCP tools](/reference/mcp-tools/).

## Prompt includes

`{{prompt.<name>}}` is replaced with the file `<name>.md`, with one trailing newline removed. Includes are expanded before every other placeholder.

| Rule | Behaviour |
|---|---|
| Valid in | Step and branch `prompt`, `summarization_prompt`, a workflow's `summarizer_prompt`, `merge_conflicts.prompt`, a fanout's `input` and a node's `input`. |
| Name | Letters, digits, `-` and `_` only. |
| Search order | `<project>/.sakusen/prompts/<name>.md`, then `~/.sakusen/prompts/<name>.md`. The first that exists wins. |
| Nesting | An included file must not contain `{{prompt.*}}`, except the one form below. |
| `{{prompt.global:<name>}}` | Valid only inside the project-tier file `<name>.md` of the same name. It inlines the global-tier `<name>.md`. |
| When read | At config load, every include must resolve or the load fails. A task stores its workflow with includes expanded when it is created, so later edits to a prompt file reach only new tasks. A fanout `input` is expanded when each child is created. |
| Missing file | Fails with `prompt include {{prompt.<name>}} not found (searched: <paths>)`. |

```yaml
workflows:
  - name: review
    steps:
      - name: review
        prompt: |
          {{prompt.review-rules}}

          Review the change on {{task.branch}}.
```

`~/.sakusen/prompts` ignores `XDG_CONFIG_HOME`. See [Files and paths](/reference/files-and-paths/).

## Example

```yaml sakusen-config
workflows:
  - name: plan-and-build
    steps:
      - name: plan
        prompt: |
          Task #{{task.id}}: {{task.title}}

          {{task.input}}

          Write a plan.
      - name: build
        prompt: |
          Implement this plan on {{task.branch}}:

          {{steps.plan.context}}

          When you finish: {{task.finalize}}.
        summarization_prompt: |
          Summarize what the build step of task #{{task.id}} changed.

          {{chat}}
```
