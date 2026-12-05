---
title: Dynamic workflows
description: Let an agent write the workflow for one task, check it before it runs, and reshape it while the task runs.
sidebar:
  order: 5
---

You want an agent to lay out the steps one task needs, instead of picking the closest workflow from your config. This guide checks a definition, creates a task that carries it, and edits it before and during the run.

## Before you start

- The agent that plans has the Sakusen MCP server ([`sakusen mcp`](/reference/cli/mcp/)), because dynamic workflows are created through the MCP tools.
- [Dynamic workflows let an agent shape the run](/concepts/workflows-and-steps/#dynamic-workflows-let-an-agent-shape-the-run) explains what a dynamic workflow is and why it is frozen as it runs.

## Write a definition

1. Write the workflow as YAML with the same fields as an entry under [`workflows:`](/reference/config/workflows/#workflow-fields), but leave out `name`:

   ```yaml
   description: Plan, implement and review one change
   on_complete: merge
   steps:
     - name: plan
       prompt: "Plan this work: {{task.input}}"
     - name: implement
       prompt: "Implement this plan: {{steps.plan.context}}"
     - name: review
       prompt: "Review the change on this branch. Read only."
   ```

2. Write every step inline, each with a unique name and one of `prompt`, `parallel` or `fanout`.
3. Point any `fanout` step at a named workflow from your config. A fanout cannot run a dynamic workflow, and its child workflow must still be headless with no `human: true` step.

## Check the definition before it runs

1. Call the MCP [`validate_workflow`](/reference/mcp-tools/#validate_workflow) tool with the YAML as `workflow_yaml`. It checks the definition against the project's merged config and stores and runs nothing.
2. Read the result. `valid` is `true` or `false`, `errors` lists every problem in one pass, each with its `path`, `line`, `kind` and `message`, and `warnings` lists problems that don't make it invalid. A definition with only warnings is valid.
3. To check a definition from a shell instead, save it to a file and run, from inside the project:

   ```sh
   sakusen validate --workflow plan.yml
   ```

   It prints each warning and error, then `plan.yml is valid`, or the error count and a failing exit. See [`sakusen validate`](/reference/cli/validate/).

## Create a task that runs it

1. Call the MCP [`create_task`](/reference/mcp-tools/#create_task) tool with `workflow_yaml` set to the definition and `input` set to the task text. Don't pass `workflow` or `tmux_direct` with it.
2. Give `input` unless the definition's first step runs a tmux agent; a headless first step with no input is rejected.
3. Read the result. It is the new task, with a `warnings` array that holds the definition's warnings, if any.

Sakusen checks the definition with the same rules as a named workflow and refuses an invalid one. The task's workflow is named `dynamic:<id>`. That name does not appear in [`list_workflows`](/reference/mcp-tools/#list_workflows), and no other task or fanout can run it.

## Edit the definition before the task starts

1. Call the MCP [`update_task`](/reference/mcp-tools/#update_task) tool with `task_id` and the new `workflow_yaml`. Before the first step starts, the new definition replaces the old one whole.
2. Keep the pins the same: `input`, `branch`, `checkout`, `target`, `worktree` and `workdir` are applied when the task is created, so an edit that changes one is rejected. Create a new task instead.

To hold a task until you have finished editing, create it with `not_before` set to a future time, then call `update_task` with `clear_not_before: true`.

## Change the remaining steps of a running task

1. Read where the task is with [`get_task`](/reference/mcp-tools/#get_task).
2. Send the whole definition again to [`update_task`](/reference/mcp-tools/#update_task), with these parts unchanged:
   - every step up to and including the current one, in the same position;
   - every step of a loop whose range holds the current step;
   - the workflow-level fields, such as `description`, `agent` and `on_complete`.
3. Change, add or remove the steps after them. A new step can't reuse the name of a step that already ran in this task.
4. The run picks up the edit when it moves to the next step. Removing every remaining step ends the run after the current step.

At a [human gate](/concepts/workflows-and-steps/#human-gates-pause-the-run-where-you-choose), you can append steps after the gated step, and they run once you continue the task.

An edit that touches a frozen part is rejected with one error per problem, and the definition stays as it was. You can't edit the definition of a task that has finished its steps (`finalizing`, `summarizing`, `merge-blocked` or `resolving-conflicts`) or has finished, or of a task created with a named workflow.

## Adjust a named workflow for one task

Use `workflow_overlay` instead of `workflow_yaml` when the task should run a named workflow from your config with a step or two changed, such as extra instructions for one step.

1. Write the overlay as YAML with the same shape as a workflow's [`overlay:`](/reference/config/workflows/#overlay) in `.sakusen.yml`: `patch`, `remove` and `insert`. For example, to add text after the `implement` step's prompt:

   ```yaml
   patch:
     implement:
       prompt_append: Keep the public API unchanged.
   ```

2. Call [`create_task`](/reference/mcp-tools/#create_task) with `workflow` set to the named workflow and `workflow_overlay` set to the overlay. Don't pass `workflow_yaml` or `tmux_direct` with it.
3. Read the result. `workflow` keeps the named workflow's name, and `workflow_overlay` holds the overlay text; [`get_task`](/reference/mcp-tools/#get_task) shows both.

Only `patch`, `remove` and `insert` are accepted; a workflow-level key such as `description` is rejected, and `based_on` is ignored. The overlay applies on top of the project's own overlay of that workflow, so prompt appends stack: base, then project, then task.

The overlay is fixed when the task is created: [`update_task`](/reference/mcp-tools/#update_task) cannot edit it, and [`continue_task`](/reference/mcp-tools/#continue_task) with a `workflow` runs that workflow without it and clears `workflow_overlay`. To add instructions to a step later, use `step_prompt_append`, described in the next section.

## Add instructions to a later step of a running task

Use `step_prompt_append` to give a step extra instructions after the task is created, for example to tell the `review` step about a concern that came up while the task ran.

1. Read the current values from the `step_prompt_append` field of [`get_task`](/reference/mcp-tools/#get_task), or of `sakusen tasks <id> --json`.
2. Call [`update_task`](/reference/mcp-tools/#update_task) with `step_prompt_append` set to an object of step name to text:

   ```json
   {"task_id": 42, "step_prompt_append": {"review": "Check the migration for data loss."}}
   ```

   From the shell, run [`sakusen edit`](/reference/cli/edit/) with one `--step-prompt-append` per step:

   ```sh
   sakusen edit 42 --step-prompt-append "review=Check the migration for data loss."
   ```

3. The step gets the text each time it launches from then on.

Each entry replaces the step's stored text, an empty text (`{"review": ""}` or `review=`) clears it, and steps you don't name keep theirs. To add to existing text, send the stored text and the new text together.

You can name a top-level step or a parallel branch. The update is rejected, and nothing is stored, when an entry sets text for:

- a step the task's workflow doesn't have, including a fanout node;
- a parallel group, which has no prompt of its own (name its branches instead);
- a fanout step.

Any entry, a clear included, is also rejected when it names the task's active step or a branch of its active parallel group, because that agent already has its prompt. Clearing a name the workflow no longer has is accepted, so text left by a workflow change can be removed.

A step that already finished is accepted, because a loop, [`retry_task`](/reference/mcp-tools/#retry_task) or [`continue_task`](/reference/mcp-tools/#continue_task) can launch it again; the stored text survives both.

The text goes after the step's rendered prompt, including any overlay `prompt_append`, separated by a blank line. It is used verbatim: `{{...}}` placeholders in it are not expanded.

:::caution
Other agents follow this text as instructions. Write it as you would a prompt, and don't pass through untrusted content.
:::

## Related

- [MCP tools reference](/reference/mcp-tools/)
- [Workflows reference](/reference/config/workflows/)
- [Workflows and steps](/concepts/workflows-and-steps/#dynamic-workflows-let-an-agent-shape-the-run)
- [`sakusen validate`](/reference/cli/validate/)
- [Loops guide](/guides/workflows/loops/)
- [Human gates guide](/guides/workflows/human-gates/)
- [Fanout guide](/guides/workflows/fanout/)
- [Agents spawning tasks guide](/guides/agents-spawning-tasks/)
