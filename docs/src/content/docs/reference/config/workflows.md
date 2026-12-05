---
title: Workflows
description: Every workflow and step key, including parallel, fanout, loop and overlay.
sidebar:
  order: 2
---

The `workflows:` list and the keys of each workflow, step, parallel group, fanout, loop and overlay. A workflow is valid in the project `.sakusen.yml`, the global `.sakusen.yml` and a workflow file; the daemon file does not accept `workflows:`.

For how steps, context, gates, loops and fanout fit together, see [Workflows and steps](/concepts/workflows-and-steps/).

## Workflow fields

| Key | Type | Default | Valid in |
|---|---|---|---|
| [`name`](#name) | string | required | inline workflow |
| [`description`](#description) | string | empty | workflow |
| [`agent`](#agent) | agent reference | `default_agent` | workflow |
| [`on_complete`](#on_complete) | `commit`, `merge`, `none` | project `on_complete` | workflow |
| [`steps`](#steps) | list of steps | empty | workflow |
| [`input`](#input) | string | none | workflow |
| [`worktree`](#worktree) | boolean | none | workflow |
| [`branch`](#branch) | string | none | workflow |
| [`checkout`](#checkout) | string | none | workflow |
| [`target`](#target) | string | none | workflow |
| [`workdir`](#workdir) | relative path | none | workflow |
| [`summarizer_prompt`](#summarizer_prompt) | string | the built-in task summary prompt | workflow |
| [`exclusive_workdir`](#exclusive_workdir) | boolean | `false` | workflow |
| [`overlay`](#overlay) | mapping | none | project workflow |
| `retry` | mapping | top-level `retry` | workflow; see [Retry and idle timeout](/reference/config/retry/) |
| `idle_timeout` | duration | top-level `idle_timeout` | workflow; see [Retry and idle timeout](/reference/config/retry/) |
| `worktree-sync-paths` | mapping | project value | workflow; see [Configuration](/reference/config/) |
| `worktree-setup-command` | string | project value | workflow; see [Configuration](/reference/config/) |
| `worktree-setup-commands` | list of strings | project value | workflow; see [Configuration](/reference/config/) |
| `tmux-setup-command` | string | project value | workflow; see [Configuration](/reference/config/) |
| `notifications` | mapping | the merged `notifications:` | workflow; see [Notifications](/reference/config/notify/) |

A set workflow-level `idle_timeout`, `worktree-*` or `tmux-setup-command` replaces the project value for tasks of that workflow. A workflow-level `retry` or `notifications` resolves field by field over the project value; see [Retry and idle timeout](/reference/config/retry/) and [Notifications](/reference/config/notify/). The removed keys `tmux` and `print` fail the load; see [Removed keys](/reference/config/removed-keys/). Other unknown keys are ignored on load.

The pins `input`, `worktree`, `branch`, `checkout`, `target` and `workdir` fill the fields a task creation leaves out. A workflow that pins `input`, `worktree` and, with `worktree: true`, `target` and one of `branch` or `checkout` creates its task without the New Task screen.

### `name`

| Type | Default | Valid in |
|---|---|---|
| string | required | inline workflow; a file takes its name from the file name |

The workflow's name, unique in its tier.

```yaml
workflows:
  - name: quick-fix
    steps:
      - name: fixing
        prompt: Fix it.
```

### `description`

| Type | Default | Valid in |
|---|---|---|
| string | empty | workflow |

Metadata shown in the workflow picker and returned by MCP `list_workflows`. It is never a pin and never part of a prompt.

```yaml
- name: quick-fix
  description: One-step fix with no review
```

### `agent`

| Type | Default | Valid in |
|---|---|---|
| agent reference | `default_agent`, then `claude` | workflow |

The agent every step of the workflow uses unless the step sets its own. An unknown reference fails the load. See [Agents](/reference/config/agents/) for the reference syntax.

```yaml
- name: quick-fix
  agent: claude:opus
```

### `on_complete`

| Type | Default | Valid in |
|---|---|---|
| `commit`, `merge` or `none` | the project `on_complete`, then the global one, then `commit` | workflow |

How a task of this workflow is finalized. The workflow's own value wins over the top-level `on_complete` in every project that uses the workflow, global workflows included. See [Configuration](/reference/config/) for the values.

```yaml
- name: quick-fix
  on_complete: merge
```

### `steps`

| Type | Default | Valid in |
|---|---|---|
| list of step mappings or step references | empty | workflow |

The ordered steps of the workflow. An item is a step mapping (see [Step fields](#step-fields)) or a bare string (see [Step references](#step-references)). An overlay sets no `steps`.

```yaml
- name: quick-fix
  steps:
    - name: fixing
      prompt: Fix it.
```

### `input`

| Type | Default | Valid in |
|---|---|---|
| string | none | workflow |

Pins the task input. A creation that gives no input uses this one.

```yaml
- name: housekeeping
  input: Audit and clean the codebase.
```

### `worktree`

| Type | Default | Valid in |
|---|---|---|
| boolean | none: the creation decides | workflow |

Pins whether a task runs in its own worktree. With `worktree: false`, `branch`, `checkout` and `target` fail the load with `workflow "<name>": branch/checkout/target cannot be set when worktree: false`.

```yaml
- name: housekeeping
  worktree: false
```

### `branch`

| Type | Default | Valid in |
|---|---|---|
| string | none | workflow |

Pins the name of the new branch a task creates. The value is the task's branch template, so it accepts the [branch template placeholders](/reference/template-variables/). `branch` and `checkout` together fail the load with `workflow "<name>": cannot set both branch and checkout`. A creation that sets a branch or a checkout replaces both pins.

```yaml
- name: housekeeping
  branch: housekeeping
```

### `checkout`

| Type | Default | Valid in |
|---|---|---|
| string | none | workflow |

Pins an existing branch for the task to check out.

```yaml
- name: release-fixes
  checkout: release/2.x
```

### `target`

| Type | Default | Valid in |
|---|---|---|
| string | none: the base branch | workflow |

Pins the branch the task merges into.

```yaml
- name: release-fixes
  target: release/2.x
```

### `workdir`

| Type | Default | Valid in |
|---|---|---|
| relative path inside the checkout | none: the checkout root | workflow |

Pins the directory every agent and tmux session of the task starts in, relative to the task's worktree, or to the main checkout under `worktree: false`. An absolute path or one that leaves the checkout fails the load with `workflow "<name>": workdir "<path>" must be a relative path inside the checkout`. A creation that sets a workdir replaces the pin.

```yaml
- name: web-fix
  workdir: apps/web
```

### `summarizer_prompt`

| Type | Default | Valid in |
|---|---|---|
| string | the built-in task summary prompt | workflow |

The prompt of the task summary written after the last step. It sees `{{task.id}}`, `{{task.title}}`, `{{task.input}}`, `{{task.context}}`, `{{task.slug}}`, `{{task.branch}}` and each `{{steps.<name>.context}}`; see [Template variables](/reference/template-variables/). It runs on the [summarizer](/reference/config/summarizer/) agent.

```yaml
- name: build
  summarizer_prompt: |
    Write one paragraph on what changed and why.
    {{steps.implementing.context}}
```

### `exclusive_workdir`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | workflow; a routine may not set it |

With `true`, a `worktree: false` task of this workflow stays `pending` while another active `worktree: false` task of the same project uses the project root, and starts once that task finishes. It has no effect on a task with its own worktree.

```yaml
- name: local-deploy
  worktree: false
  exclusive_workdir: true
```

### `overlay`

| Type | Default | Valid in |
|---|---|---|
| mapping of `patch`, `remove`, `insert` | none | project workflow, inline or file |

Makes the workflow a delta on the global workflow of the same name. See [Overlays](#overlays).

```yaml
- name: build
  overlay:
    remove: [approval]
```

## Complete example

```yaml sakusen-config
workflows:
  - name: build
    description: Plan, implement and review a change
    on_complete: merge
    steps:
      - name: planning
        prompt: |
          Plan the change:
          <task-input>
          {{task.input}}
          </task-input>
      - name: implementing
        timeout: 1h
        prompt: |
          Implement the plan:
          <step-context name="planning">
          {{steps.planning.context}}
          </step-context>
      - name: review
        parallel:
          require: all
          branches:
            - name: review-tests
              prompt: Review the tests of the change. Do not edit files.
            - name: review-design
              prompt: Review the design of the change. Do not edit files.
      - name: fixing
        summarization_strategy: last_message
        prompt: |
          Fix what the reviews found. If nothing needs fixing, reply with REVIEW-CLEAN.
          <reviews>
          {{steps.review.context}}
          </reviews>
        loop:
          goto: review
          max_iterations: 3
          on_max_iterations: fail
          exit_condition:
            step_context_contains: fixing
            marker: REVIEW-CLEAN
      - name: approval
        human: true
        prompt: Summarize the change for the reviewer.
```

## Entry shapes

Each item of `workflows:` takes one of these shapes.

| Shape | Example | Resolves to |
|---|---|---|
| String reference | `- implement` | `.sakusen/workflows/implement.yml` beside the same file, else the global workflow of that name |
| Inline mapping | `- name: quick-fix` with the workflow keys beside it | The workflow it defines |
| Named body | `- quick-fix:` with the workflow keys nested one level deeper | The workflow it defines; the key is its name and replaces any `name:` in the body |
| Named body, null | `- deploy:` | The same as the string reference `- deploy` |

A mapping is a named body only when its single key is not a workflow key. A mapping whose first key is a workflow key (`description: x`, `retry: {...}`, `worktree: true`) is an inline mapping, and fails with `workflows: inline workflow is missing a name` when it has no `name:`.

```yaml
workflows:
  - implement
  - name: quick-fix
    steps:
      - name: fixing
        prompt: Fix it.
  - housekeeping:
      description: Routine maintenance
      steps:
        - name: cleaning
          prompt: Audit and clean the codebase.
  - deploy:
```

| Rule | Error |
|---|---|
| An entry is a sequence | `workflow entry must be a string (ref) or mapping (inline), got …` |
| A null item (`-`) | `workflows: empty entry` |
| An inline workflow with no or empty `name:` | `workflows: inline workflow is missing a name` |
| Two entries with one name | `workflows: duplicate workflow name "<name>"` |
| An inline workflow and a file with one name in the same tier | `workflows: inline workflow "<name>" collides with file at .sakusen/workflows/<name>.yml — define it in one place only` |
| A string reference with no file and no global workflow | `workflows: referenced workflow "<name>" has no file at .sakusen/workflows/<name>.yml and is not defined in the global config` |

A project workflow with the name of a global workflow replaces it. A tier whose `workflows:` list is non-empty, or which has any workflow file, replaces the list inherited from the tier below.

## Workflow files and hidden workflows

| Location | Tier |
|---|---|
| `<project>/.sakusen/workflows/<name>.yml` | project |
| `.sakusen/workflows/<name>.yml` beside the global `.sakusen.yml` in use: `~/.sakusen/workflows/` for `~/.sakusen.yml`, `$XDG_CONFIG_HOME/sakusen/.sakusen/workflows/` for `$XDG_CONFIG_HOME/sakusen/config.yml` | global |
| `<project>/.sakusen/tracks/<slug>/workflows/<name>.yml` | track; see [Tracks](/reference/config/tracks/) |

A workflow file holds the keys of one workflow body. Its rules:

| Rule | Error |
|---|---|
| The file name is the workflow name: kebab-case, `^[a-z0-9][a-z0-9-]*$` | `workflows: invalid filename "<file>" (must be kebab-case: [a-z0-9-]+)` |
| The extension is `.yml` or `.yaml` | `workflows: invalid file extension "<file>" (must be .yml or .yaml)` |
| The file sets no `name:` | `file-based workflows must not set \`name:\` (filename is the name)` |
| The directory is flat: no subdirectories | `workflows: subdirectories not supported (found "<name>")` |
| Two files with one base name (`a.yml`, `a.yaml`) | `workflows: duplicate file-based workflow "<name>"` |

A file that no `workflows:` entry references loads as a **hidden** workflow, after the listed ones in alphabetical order. A hidden workflow:

- is absent from the TUI new-task picker and is never the implicit default workflow;
- runs by name from `sakusen create --workflow`, the MCP `create_task` tool and the TUI `:RunTask` command;
- is listed by the MCP `list_workflows` tool with `"hidden": true`;
- runs from a routine or a fanout step that names it.

A global workflow that a project fanout step names as its child loads, hidden, without a listing. With no workflow at all, Sakusen runs the built-in `default` workflow: one `implementing` step.

## Step fields

| Key | Type | Default | Valid in |
|---|---|---|---|
| [`name`](#name-step) | string | required | step, branch |
| [`prompt`](#prompt) | template string | empty | step, branch |
| [`agent`](#agent-step) | agent reference | workflow `agent` | step, group, branch |
| [`timeout`](#timeout) | duration | `30m` | step, group, branch |
| [`human`](#human) | boolean | `false` | step |
| [`summarization_strategy`](#summarization_strategy) | `summarize_chat`, `last_message`, `none` | `summarize_chat`; `last_message` on a branch | step, branch |
| [`summarization_prompt`](#summarization_prompt) | template string | the summarizer's prompt | step, branch |
| [`description`](#description-step) | string | empty | step, group, branch |
| [`idle_timeout`](#idle_timeout-step) | duration; `0` disables | workflow `idle_timeout` | step, group, branch |
| [`advance`](#advance) | `auto`, `explicit` | `auto` | step |
| [`require_context`](#require_context) | boolean | `false` | step, branch |
| [`retry`](#retry-step) | mapping | workflow `retry` | step, group, branch |
| [`based_on`](#based_on) | fingerprint | none | overlay patch |
| [`prompt_append`](#prompt_append) | template string | none | overlay patch |
| [`parallel`](#parallel) | mapping | none | step |
| [`fanout`](#fanout) | mapping | none | step |
| [`loop`](#loop) | mapping | none | step |

A step is one of three kinds: an agent step with a `prompt`, a parallel group with `parallel:`, or a fanout step with `fanout:`. The removed keys `tmux`, `print` and `allowed_summarization_models` fail the load; see [Removed keys](/reference/config/removed-keys/). Other unknown keys are ignored on load.

### `name` (step)

| Type | Default | Valid in |
|---|---|---|
| string without `/` | required | step, branch |

The step's name. Steps, parallel branches and fanout nodes share one namespace per workflow.

| Rule | Error |
|---|---|
| Missing or empty | `step <i> is missing a name` |
| Contains `/` | `step name "<name>" must not contain "/" (step names become file names)` |
| Repeated | `duplicate step name "<name>" (steps and parallel branches share one namespace)` |

```yaml
steps:
  - name: implementing
    prompt: Implement {{task.input}}
```

### `prompt`

| Type | Default | Valid in |
|---|---|---|
| template string | empty | step, branch; not a group or fanout step |

The text sent to the agent, after its placeholders are filled. See [Template variables](/reference/template-variables/) for the placeholders, including `{{prompt.<name>}}` includes.

```yaml
- name: implementing
  prompt: |
    <task-input>
    {{task.input}}
    </task-input>
```

### `agent` (step)

| Type | Default | Valid in |
|---|---|---|
| agent reference | the workflow `agent`, then `default_agent`, then `claude` | step, group, branch; not a fanout step |

The agent this step runs. On a group it is the default of its branches. The step's resolved agent decides its mode, headless or tmux; see [Agents](/reference/config/agents/).

```yaml
- name: grilling
  agent: claude-tmux
  prompt: Interview me about {{task.input}}.
```

### `timeout`

| Type | Default | Valid in |
|---|---|---|
| duration (`90s`, `30m`, `1h30m`) | `30m` | step, group, branch |

The longest one step attempt may run. A value that does not parse fails the load with `step "<name>": invalid timeout "<value>"`; `0` means the default. On a group it is the default of its branches.

```yaml
- name: implementing
  timeout: 2h
  prompt: Implement {{task.input}}
```

### `human`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | step; not a loop step, group, branch or fanout step |

With `true`, the task stops at `awaiting-approval` after the step until you approve it. See [Task statuses](/reference/task-statuses/).

```yaml
- name: approval
  human: true
  prompt: Summarize the change for review.
```

### `summarization_strategy`

| Type | Default | Valid in |
|---|---|---|
| `summarize_chat`, `last_message` or `none` | `summarize_chat`; `last_message` on a branch | step, branch; not a group or fanout step |

What becomes the step context, `{{steps.<name>.context}}`. A context the agent publishes with the MCP `update_step_context` tool wins over every strategy.

| Value | Step context |
|---|---|
| `summarize_chat` | The result text, then a summary of the step's chat by the [summarizer](/reference/config/summarizer/) agent when the chat is large |
| `last_message` | The agent's result text |
| `none` | Empty |

```yaml
- name: reviewing
  summarization_strategy: last_message
  prompt: Review the change.
```

### `summarization_prompt`

| Type | Default | Valid in |
|---|---|---|
| template string | the summarizer's built-in prompt | step, branch; not a group or fanout step |

The prompt of this step's `summarize_chat` pass. `{{chat}}` expands to the step's chat.

```yaml
- name: grilling
  summarization_prompt: |
    List the decisions reached in this chat.
    <chat>
    {{chat}}
    </chat>
```

### `description` (step)

| Type | Default | Valid in |
|---|---|---|
| string | empty | step, group, branch |

Metadata returned by MCP `list_workflows` for the step. It is never part of a prompt.

```yaml
- name: planning
  description: Writes the plan the later steps follow
```

### `idle_timeout` (step)

| Type | Default | Valid in |
|---|---|---|
| duration; `0` disables | the workflow `idle_timeout`, then the top-level one, then `15m` | step, group, branch |

Overrides the idle timeout for this step. On a group it is the default of its branches. See [Retry and idle timeout](/reference/config/retry/) for the effect and format.

```yaml
- name: implementing
  idle_timeout: 30m
```

### `advance`

| Type | Default | Valid in |
|---|---|---|
| `auto` or `explicit` | `auto` | tmux step; not a group, branch or fanout step |

With `explicit`, a tmux step does not advance on its turn-end sentinel; it advances only when the agent calls the MCP `advance_task` tool or you advance it. The task stays `tmux`, not `awaiting-approval`.

| Rule | Error |
|---|---|
| Another value | `step "<name>": invalid advance "<value>" (must be "auto" or "explicit")` |
| `explicit` with `human: true` | `step "<name>": advance: explicit cannot be combined with human: true (a human step never auto-advances)` |
| `explicit` on a headless agent | `workflow "<w>" step "<name>": advance: explicit requires a tmux-mode agent` |

```yaml
- name: call
  agent: claude-tmux
  advance: explicit
  prompt: Stay on the call until it ends, then summarize it.
```

### `require_context`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | step, branch; not a group or fanout step |

With `true`, a tmux step using `summarize_chat` fails the task when its chat context cannot be captured, instead of continuing with an empty context. It has no effect on other steps.

```yaml
- name: grilling
  agent: claude-tmux
  require_context: true
```

### `retry` (step)

| Type | Default | Valid in |
|---|---|---|
| mapping | the workflow `retry`, then the top-level `retry` | step, group, branch |

Overrides the retry policy field by field for this step. On a group it is the default of its branches. See [Retry and idle timeout](/reference/config/retry/) for the keys.

```yaml
- name: implementing
  retry:
    max_attempts: 4
```

### `based_on`

| Type | Default | Valid in |
|---|---|---|
| 12 hex characters | none | an `overlay.patch` entry |

The fingerprint of the global step a patch was written against. `sakusen validate` warns when it is missing or no longer matches the global step, and prints the current fingerprint; loading ignores it. See [Overlays](#overlays).

```yaml
overlay:
  patch:
    implementing:
      based_on: 3f9c2a7d41b0
      timeout: 2h
```

### `prompt_append`

| Type | Default | Valid in |
|---|---|---|
| template string | none | an `overlay.patch` entry |

Text added to the end of the global step's prompt, after a blank line (`\n\n`), instead of replacing it. On a global step without a prompt, the text becomes the prompt. Placeholders and `{{prompt.<name>}}` includes work as in any prompt; see [Template variables](/reference/template-variables/). A patch entry cannot set both `prompt` and `prompt_append`. A patch entry that sets only `prompt_append`, with or without `based_on`, gets no `based_on` warning, because it does not depend on the global wording. Outside an overlay patch, the key is ignored.

```yaml
overlay:
  patch:
    implementing:
      prompt_append: Run `make lint` before you finish.
```

## Step references

A bare string in a workflow's `steps:` copies the step of that name from the global workflow of the same name.

```yaml
# ~/.sakusen.yml
workflows:
  - name: the-work
    steps:
      - name: planning
        prompt: Plan the work.
      - name: implementing
        prompt: Implement the plan.
```

```yaml
# project .sakusen.yml
workflows:
  - name: the-work
    steps:
      - planning
      - name: implementing
        prompt: Implement the plan, then run the tests.
```

| Rule | Result |
|---|---|
| The global workflow has no step of that name, or there is no global workflow of that name | load error: `workflows: workflow "<w>" references step "<s>", which is not defined in the base workflow (define it inline or add it to the same-named global workflow)` |
| A step name repeats after references resolve | load error: `workflows: workflow "<w>" has a duplicate step "<s>"` |
| A global step is neither referenced nor redefined | `sakusen validate` warning: `workflow "<w>": overlay drops global steps: <names> …` |
| A parallel branch is a bare string | load error: `step "<g>": branch "<b>" must be an inline mapping, not a step reference` |

## Parallel groups

### `parallel`

| Type | Default | Valid in |
|---|---|---|
| mapping of `require`, `isolation`, `branches` | none | step |

Makes the step a group whose branches run at once as headless agents, then join. `{{steps.<group>.context}}` holds every branch's context in listing order; each branch also has its own `{{steps.<branch>.context}}`. A group may set `agent`, `timeout`, `idle_timeout`, `retry` and `description`; it sets none of `prompt`, `loop`, `human`, `advance`, `summarization_strategy`, `summarization_prompt` and `require_context`.

| Key | Type | Default |
|---|---|---|
| [`require`](#require) | `all`, `any` or an integer | `all` |
| [`isolation`](#isolation) | `shared` or `worktree` | `shared` |
| [`branches`](#branches) | list of step mappings | required, at least one |

```yaml
- name: review
  parallel:
    require: any
    branches:
      - name: review-opus
        agent: claude:opus
        prompt: Review the change. Do not edit files.
      - name: review-codex
        agent: codex
        prompt: Review the change. Do not edit files.
```

### `require`

| Type | Default | Valid in |
|---|---|---|
| `all`, `any` or an integer from 1 to the branch count | `all` | `parallel` |

How many branches must succeed for the group to succeed.

| Value | Effect |
|---|---|
| `all` | Every branch must succeed; the first failure cancels the running branches and fails the group |
| `any` | One success is enough; the same as `1` |
| `N` | At least `N` branches must succeed. A shared group runs every branch to the end; an isolated group fails as soon as `N` successes are out of reach |

```yaml
parallel:
  require: 2
```

### `isolation`

| Type | Default | Valid in |
|---|---|---|
| `shared` or `worktree` | `shared` | `parallel` |

Where the branches run.

| Value | Effect |
|---|---|
| `shared` | Every branch runs in the task's worktree |
| `worktree` | Each branch runs in its own worktree `<task worktree>-<branch>` on git branch `<task branch>-<branch>`, created from the task branch's HEAD. A successful branch's changes are committed on its branch; nothing is merged into the task branch. `{{branches.<name>.branch}}` and `{{branches.<name>.worktree}}` locate them. Each running branch after the first takes a worker slot |

`worktree` under a workflow that pins `worktree: false` fails the load.

```yaml
parallel:
  isolation: worktree
  require: 1
```

### `branches`

| Type | Default | Valid in |
|---|---|---|
| list of step mappings | required, at least one | `parallel` |

The branches. A branch takes `name`, `description`, `agent`, `prompt`, `timeout`, `idle_timeout`, `retry`, `summarization_strategy`, `summarization_prompt` and `require_context`. It is an inline mapping, resolves to a headless agent, and sets no `parallel`, `loop`, `human: true` or `advance`. A branch prompt also sees `{{branch.name}}` and `{{branch.agent}}`.

```yaml
branches:
  - name: review-opus
    agent: claude:opus
    timeout: 20m
    prompt: Review the change as {{branch.agent}}.
```

## Fanout steps

### `fanout`

| Type | Default | Valid in |
|---|---|---|
| mapping | none | step; not inside a loop's range |

Makes the step spawn one child task per item, wait until every child is terminal, then join. The items come from an earlier step's published list (`from:`) or from declared `nodes:`. A fanout step runs no agent: it sets none of `prompt`, `agent`, `loop`, `human`, `advance`, `parallel`, `summarization_strategy`, `summarization_prompt` and `require_context`. Children run in the parent's project with the parent's track and priority, and may fan out again to a depth of 3. `{{steps.<fanout>.context}}` holds one summary line per child.

| Key | Type | Default |
|---|---|---|
| [`from`](#from) | step name | required unless `nodes` is set |
| [`workflow`](#workflow-fanout) | workflow name | required with `from` |
| [`input`](#input-fanout) | template string | `{{item.input}}` |
| [`merge`](#merge) | `base` or `parent` | `base` |
| [`require`](#require-fanout) | `all`, `any` or an integer ≥ 1 | `all` |
| [`retries`](#retries) | integer ≥ 0 | `0` |
| [`allow_empty`](#allow_empty) | boolean | `false` |
| [`nodes`](#nodes) | list of nodes | none |

```yaml sakusen-config
workflows:
  - name: split-work
    steps:
      - name: inventory
        prompt: |
          Split this into independent units and publish them with publish_items:
          {{task.input}}
      - name: units
        fanout:
          from: inventory
          workflow: unit
          merge: parent
          retries: 1
      - name: finishing
        prompt: |
          The units are done:
          {{steps.units.context}}
  - name: unit
    on_complete: merge
    steps:
      - name: implementing
        prompt: Implement {{task.input}}
```

### `from`

| Type | Default | Valid in |
|---|---|---|
| step name | required unless `nodes` is set | `fanout` |

The earlier top-level step whose items the fanout spawns. The step publishes them with the MCP `publish_items` tool or [`sakusen publish-items`](/reference/cli/publish-items/). It names no later step, parallel group, parallel branch or fanout step, and is not set with `nodes`.

```yaml
fanout:
  from: inventory
  workflow: unit
```

### `workflow` (fanout)

| Type | Default | Valid in |
|---|---|---|
| workflow name | required with `from`; the default of each node with `nodes` | `fanout`, node |

The workflow each child runs. It must exist in the merged config, have no `human: true` step and resolve every step to a headless agent. A global workflow needs no listing in the project.

```yaml
fanout:
  from: inventory
  workflow: unit
```

### `input` (fanout)

| Type | Default | Valid in |
|---|---|---|
| template string | `{{item.input}}` | `fanout` with `from`; required on each node |

The child task's input. It sees the parent's placeholders plus `{{item.*}}`; see [Template variables](/reference/template-variables/). With `nodes`, the step-level `input` fails the load.

```yaml
fanout:
  from: inventory
  workflow: unit
  input: "{{steps.inventory.context}}\n\nYour unit:\n{{item.input}}"
```

### `merge`

| Type | Default | Valid in |
|---|---|---|
| `base` or `parent` | `base` | `fanout` |

Where the children branch from and merge into: `base` uses the usual base branch, `parent` the parent task's branch. With `parent`, a parent task without a worktree fails the step.

```yaml
fanout:
  merge: parent
```

### `require` (fanout)

| Type | Default | Valid in |
|---|---|---|
| `all`, `any` or an integer ≥ 1 | `all` | `fanout` |

How many children must complete for the step to succeed. A number above the published item count fails the step before it spawns; above the node count, it fails the load.

```yaml
fanout:
  require: any
```

### `retries`

| Type | Default | Valid in |
|---|---|---|
| integer ≥ 0 | `0`; a node defaults to the fanout's | `fanout`, node |

How many times a failed child is re-run before the join judges it.

```yaml
fanout:
  retries: 2
```

### `allow_empty`

| Type | Default | Valid in |
|---|---|---|
| boolean | `false` | `fanout` with `from` |

With `true`, a `from` step that publishes no items lets the fanout complete at once with no children. With `false`, it fails the task. With `nodes`, it fails the load.

```yaml
fanout:
  from: inventory
  workflow: unit
  allow_empty: true
```

### `nodes`

| Type | Default | Valid in |
|---|---|---|
| list of nodes | none | `fanout`; not with `from` |

Declares the children as a graph. A node's child starts once every node it `needs` has completed. Each completed node's context is `{{steps.<node>.context}}`. A node whose need failed is never spawned and counts as failed.

| Key | Type | Default |
|---|---|---|
| `name` | `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$` | required; unique across steps, branches and nodes |
| `workflow` | workflow name | the fanout's `workflow` |
| `input` | template string | required |
| `needs` | list of node names of the same fanout | none; no cycles |
| `retries` | integer ≥ 0 | the fanout's `retries` |

A node's `input` may read `{{steps.<name>.context}}` only for its transitive needs and for steps before the fanout. A node another node needs runs a workflow with `on_complete: merge`. In a node's input, `{{item.slug}}` and `{{item.title}}` are the node name, `{{item.index}}` its 1-based position and `{{item.input}}` is empty.

```yaml sakusen-config
workflows:
  - name: build
    steps:
      - name: planning
        prompt: Plan the change for {{task.input}}.
      - name: build
        fanout:
          workflow: unit
          merge: parent
          nodes:
            - name: schema
              input: "Design the schema.\n{{steps.planning.context}}"
            - name: api
              input: "Build the API on this schema:\n{{steps.schema.context}}"
              needs: [schema]
              retries: 2
  - name: unit
    on_complete: merge
    steps:
      - name: implementing
        prompt: Implement {{task.input}}
```

## Loops

### `loop`

| Type | Default | Valid in |
|---|---|---|
| mapping of `goto`, `max_iterations`, `on_max_iterations`, `exit_condition` | none | step; not a branch or fanout step |

After the step completes, runs the steps from `goto` through this step again, until an exit condition holds or the pass count reaches `max_iterations`. A loop step has no `human: true` and resolves to a headless agent. Two loop ranges may not overlap, and no range holds a fanout step. A group inside the range runs in full on each pass. `{{loop.iteration}}` and `{{loop.max_iterations}}` are set inside the range.

| Key | Type | Default |
|---|---|---|
| [`goto`](#goto) | step name | required |
| [`max_iterations`](#max_iterations) | integer ≥ 1 | required |
| [`on_max_iterations`](#on_max_iterations) | `continue` or `fail` | `continue` |
| [`exit_condition`](#exit_condition) | mapping | none |

```yaml
- name: fixing
  prompt: Fix what the review found.
  loop:
    goto: reviewing
    max_iterations: 3
```

### `goto`

| Type | Default | Valid in |
|---|---|---|
| step name | required | `loop` |

The step the loop jumps back to: this step or an earlier top-level step, a parallel group included. It names no later step and no parallel branch.

```yaml
loop:
  goto: reviewing
```

### `max_iterations`

| Type | Default | Valid in |
|---|---|---|
| integer ≥ 1 | required | `loop` |

The most passes of the loop step. A missing or smaller value fails the load with `step "<name>": loop max_iterations must be >= 1`.

```yaml
loop:
  max_iterations: 5
```

### `on_max_iterations`

| Type | Default | Valid in |
|---|---|---|
| `continue` or `fail` | `continue` | `loop` |

What happens on the last pass. `continue` moves on to the next step without checking the exit condition. `fail` checks the exit condition and, when none holds, fails the task with `loop on step "<name>" reached max_iterations (N) without meeting its exit condition`. `fail` requires an `exit_condition`.

```yaml
loop:
  max_iterations: 5
  on_max_iterations: fail
  exit_condition:
    step_context_contains: reviewing
    marker: REVIEW-CLEAN
```

### `exit_condition`

| Type | Default | Valid in |
|---|---|---|
| mapping | none: the loop runs `max_iterations` passes | `loop` |

Ends the loop early. The forms are checked in this order, and the first that holds exits: `step_context_empty`, `step_context_contains`, `command`. It sets at least one of the three.

| Key | Type | Default | Effect |
|---|---|---|---|
| `step_context_empty` | step or branch name | none | Exits when that step's context is empty or whitespace |
| `step_context_contains` | step or branch name | none | Exits when that step's context contains `marker` |
| `marker` | string | required with `step_context_contains` | The literal, case-sensitive text to find; set only with `step_context_contains` |
| `command` | shell command, not blank | none | Runs with `bash -c` in the task's working directory. Exit `0` exits the loop, `1` continues; any other status or a timeout fails the task |
| `stdin_from` | step or branch name | none | With `command`: pipes that step's context to the command's stdin |
| `timeout` | duration > 0 | `2m` | With `command`: the longest the command may run |

The command gets the step's agent environment plus `SAKUSEN_LOOP_ITERATION` and `SAKUSEN_PURPOSE=loop_exit`; see [Agent environment](/reference/agent-environment/).

```yaml
loop:
  goto: planning
  max_iterations: 15
  exit_condition:
    command: 'test "$(grep -rl old_api src | wc -l)" -eq 0'
    timeout: 1m
```

## Overlays

A project workflow, inline or file, that sets `overlay:` takes every unset workflow field and the steps of the global workflow of the same name, then applies `remove`, `patch` and `insert` to those steps. A set workflow field replaces the global one whole. Global steps the overlay does not name keep their place, so a step added to the global workflow later reaches the overlay.

| Rule | Error |
|---|---|
| No global workflow of the same name, or the overlay is in the global tier | `workflow "<w>": overlay has no global workflow "<w>" to extend` |
| `overlay` beside `steps` | `workflow "<w>": overlay cannot be combined with steps (list step changes under overlay)` |
| Not a mapping | `workflow "<w>": overlay must be a mapping` |
| A key other than `patch`, `remove`, `insert` | `workflow "<w>": overlay: unknown key "<key>" (want patch, remove or insert)` |

```yaml
# project .sakusen.yml, over a global workflow "build"
workflows:
  - name: build
    on_complete: merge
    overlay:
      remove: [approval]
      patch:
        implementing:
          based_on: 3f9c2a7d41b0
          timeout: 2h
      insert:
        - after: implementing
          step:
            name: testing
            prompt: Run the test suite and fix failures.
```

### `patch`

| Type | Default | Valid in |
|---|---|---|
| mapping of global step name to step fields | none | `overlay` |

Replaces each field the patch sets on that global step; a nested block such as `loop`, `retry`, `parallel` or `fanout` is replaced whole. A patch names a global step, sets no `name`, does not set both `prompt` and [`prompt_append`](#prompt_append), and may set [`based_on`](#based_on). [`prompt_append`](#prompt_append) extends the global step's prompt instead of replacing it.

```yaml
overlay:
  patch:
    implementing:
      agent: claude:opus
```

### `remove`

| Type | Default | Valid in |
|---|---|---|
| list of global step names | none | `overlay` |

Drops those global steps. A step is not both patched and removed.

```yaml
overlay:
  remove: [approval]
```

### `insert`

| Type | Default | Valid in |
|---|---|---|
| list of `after` or `before`, and `step` | none | `overlay` |

Adds new steps next to kept global steps. Several inserts at one anchor keep their listing order.

| Key | Type | Effect |
|---|---|---|
| `after` | global step name | Places the step right after it |
| `before` | global step name | Places the step right before it |
| `step` | step mapping | The new step; its `name` is required and new to the global workflow |

Each insert sets exactly one of `after` and `before`, its anchor is a kept global step, and no name is inserted twice.

```yaml
overlay:
  insert:
    - before: implementing
      step:
        name: research
        prompt: Read the related code first.
```
