---
title: Step output
description: Pass a step's results to later steps, choose what they contain, and read or edit them.
sidebar:
  order: 3
---

You want a later step to build on what an earlier step found: a plan, a review, a list of decisions. This guide passes a step's output forward, chooses what goes into it, has the agent write it directly, and reads or edits it while a task runs.

## Before you start

- [Your first workflow](/start/first-workflow/) builds a workflow that already uses step output.
- [Workflows and steps](/concepts/workflows-and-steps/#step-output-carries-results-forward) explains what a step output is.

## Pass a step's result to a later step

1. Write the earlier step so its final answer is what the later step needs. A headless step's result is the text its agent writes to `$SAKUSEN_RESULT_FILE`, or the last 50 lines it printed when that file is missing or blank. See [Headless steps](/reference/agent-environment/#headless-steps).
2. In the later step's prompt, reference the earlier step by name with [`{{steps.<name>.output}}`](/reference/template-variables/#steps):

   ```yaml sakusen-config
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   workflows:
     - name: plan-and-build
       steps:
         - name: plan
           summarization_strategy: last_message
           prompt: |
             Write a numbered plan for this task. Do not edit files.

             {{task.input}}
         - name: build
           prompt: |
             Implement this plan:

             {{steps.plan.output}}
   ```

   Sakusen reads the output when the `build` step launches. A step that has not run yet renders as an empty string.
3. Run [`sakusen validate`](/reference/cli/validate/). It warns about each `{{steps.<name>}}` that names no step or branch of the workflow, because such a reference always renders empty.

A parallel group's or fanout step's own name gives an aggregate of its branches or children; each branch also has its own output. The formats are under [Steps](/reference/template-variables/#steps).

## Choose what becomes the output

1. Set [`summarization_strategy`](/reference/config/workflows/#summarization_strategy) on the step:
   - `last_message` keeps the agent's result text.
   - `summarize_chat`, the default for a step, keeps the result text, then replaces it with a summary of the step's chat when the chat is large or the result is blank.
   - `none` leaves the output empty.

   A parallel branch defaults to `last_message`.
2. For `summarize_chat`, set [`summarizer.agent`](/reference/config/summarizer/#agent) to the agent that writes the summaries.
3. To control the summary, set [`summarization_prompt`](/reference/config/workflows/#summarization_prompt) on the step. Put `{{chat}}` where the chat goes; without it, Sakusen appends the chat after `--- CONVERSATION LOG ---`:

   ```yaml
   - name: grilling
     agent: claude-tmux
     summarization_prompt: |
       List the decisions reached in this chat.
       <chat>
       {{chat}}
       </chat>
   ```

A tmux step's chat comes from its agent's [`chat_log_command`](/reference/config/agents/), and Sakusen summarizes it when the task moves past the step. With `last_message` or `none`, or an agent without a `chat_log_command`, a tmux step gets no automatic output.

## Write the output from the agent

The agent can publish the output itself, which wins over every `summarization_strategy`. Use this for a long artifact, such as a refined spec, that should reach later steps word for word.

1. Register the Sakusen MCP server with your agent CLI under the name `sakusen`. See [MCP server and identity defaults](/reference/agent-environment/#mcp-server-and-identity-defaults).
2. In the step's prompt, tell the agent to call the [`update_step_output`](/reference/mcp-tools/#update_step_output) tool with the text in `output`:
   - With no `mode`, or `mode: replace`, the text overwrites the output; an empty text clears it.
   - With `mode: append`, the text is added after the current output on a new line.
   - `task_id` and `step_name` default to the running step's `SAKUSEN_TASK_ID` and `SAKUSEN_STEP`, so the agent can leave them out.
3. Keep the call inside the step. The tool writes only to the task's active step: the running step, a branch of the running parallel group, or a tmux step the task is paused on. Any other step fails with `step "<name>" is not the active step (current: "<active>")`, and a parallel group's own name fails with `"<group>" is a parallel group; branches publish their own output`.

A published value that is blank falls back to the step's result.

## Fail the task when a tmux step has no output

1. Set [`require_output: true`](/reference/config/workflows/#require_output) on a tmux step that uses `summarize_chat`:

   ```yaml
   - name: grilling
     agent: claude-tmux
     require_output: true
   ```

2. Give the step's agent a `chat_log_command`, so Sakusen can read the chat.

When the chat cannot be loaded or summarized, or the summary is empty, the task fails with `required step output could not be captured` instead of moving on with an empty output. A value the agent published with `update_step_output` satisfies the requirement. The key has no effect on headless steps.

## Read a step's output

1. Print one step's saved output, byte for byte:

   ```sh
   sakusen step-output 12 --step plan
   ```

2. Print every saved step output of the task as one JSON object keyed by step name:

   ```sh
   sakusen step-output 12 --all
   ```

`sakusen step-output` needs exactly one of `--step` and `--all`. An unknown step fails with `step "<name>" not found; available steps: <names>`. From an agent, call the [`get_task`](/reference/mcp-tools/#get_task) tool with `include_step_outputs: true`. See [`sakusen step-output`](/reference/cli/step-output/).

## View and edit an output in the TUI

1. Run [`sakusen tui`](/reference/cli/tui/) and select the task.
2. Press `oa` to open a step's output in the viewer. With several steps to choose from, the `Step Output` dialog lists them; pick one with `enter`.
3. To change it, press `e` in the viewer, or `ea` from the list. The output opens in `$EDITOR`; save and quit to store the new text. An empty file clears the output.

Only a completed step with an output can be edited. An edit reaches steps that launch after it; steps that already ran keep what they read. The keys are in [TUI keys](/reference/tui-keys/#step-output-and-workflow-yaml).

## Related

- [Template variables: Steps](/reference/template-variables/#steps)
- [Workflows reference](/reference/config/workflows/)
- [Agent environment: Step output](/reference/agent-environment/#step-output)
- [`update_step_output`](/reference/mcp-tools/#update_step_output)
- [`sakusen step-output`](/reference/cli/step-output/)
- [Workflows and steps](/concepts/workflows-and-steps/)
- [Fanout guide](/guides/workflows/fanout/)
- [Best-of-N guide](/guides/workflows/best-of-n/)
- [Agents spawning tasks guide](/guides/agents-spawning-tasks/)
