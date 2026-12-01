---
title: Human gates
description: Pause a workflow for your approval, approve or send back the work, and let an interactive step decide when it is done.
sidebar:
  order: 2
---

You want a workflow to stop at a point you choose, wait for you to read what the agent produced, and run on only when you say so. This guide adds an approval gate, approves it or sends the work back, gates an interactive tmux step, and lets a tmux step end only when the agent or you advance it.

## Before you start

- [Your first workflow](/start/first-workflow/) walks through a workflow with an approval gate.
- [Workflows and steps](/concepts/workflows-and-steps/) explains how a gate pauses a run.

## Pause for approval after a step

1. Set [`human: true`](/reference/config/workflows/#human) on the step whose result you want to read before the workflow goes on. The step still runs its agent and prompt, so ask for something worth reading:

   ```yaml sakusen-config
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   workflows:
     - name: gated-plan
       steps:
         - name: plan
           human: true
           prompt: "Write a short plan for this task, and change no files: {{task.input}}"
         - name: implement
           prompt: |
             Implement this task: {{task.input}}

             Follow this plan:
             {{steps.plan.context}}
   ```

2. Create a task with this workflow. When the `plan` agent finishes, Sakusen stops the task at `awaiting-approval`. In a worktree task, it first commits the step's work, unless [`git.checkpoint_commits`](/reference/config/git/#checkpoint_commits) is off.
3. Wait for the gate from a script or a second terminal:

   ```sh
   sakusen wait <id> --status awaiting-approval
   ```

4. Read what the gated step produced:

   ```sh
   sakusen step-context <id> --step plan
   ```

A loop step can't be a human step, and the workflow a fanout runs for its children can't have one.

## Approve and run on

1. Continue the task:

   ```sh
   sakusen continue <id>
   ```

   In the [TUI](/reference/tui-keys/), select the task, press `c` and confirm instead.

2. The task runs the step after the gate, or finalizes when the gate was the last step. The gated step does not run again.

Leave out `--workflow` and `--prompt`: on a paused task, `sakusen continue` ignores them. An agent can't pass a headless gate through the MCP tools: `continue_task` accepts only finished tasks, and `advance_task` only a task at `tmux`.

## Send the work back

There is no reject action. To have the gated step try again, re-run the task from that step.

1. If the step needs different instructions, change the task input, which `{{task.input}}` renders on the next run:

   ```sh
   sakusen edit <id> --input "Write a short plan that keeps the change inside src/"
   ```

2. Re-run from the gated step:

   ```sh
   sakusen retry <id> --from-step plan
   ```

   It prints `Task #<id> reset for retry from step "plan"`. The steps before `plan` keep their captured context.

3. The step runs again and the task stops at `awaiting-approval` once more. Read it and approve it, or send it back again.

## Gate an interactive tmux step

A human step on a tmux-mode agent keeps the agent's session open, so you can work with the agent before you approve.

1. Give the gated step a tmux-mode agent:

   ```yaml sakusen-config
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'
     claude-tmux:
       mode: tmux
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-tmux.sh"'
       resume_command: 'claude --dangerously-skip-permissions --resume "$SAKUSEN_SESSION_ID"'

   workflows:
     - name: pair-then-build
       steps:
         - name: design
           agent: claude-tmux
           human: true
           prompt: |
             Work out a design for this task with me: {{task.input}}
             When we agree, publish the design with the update_step_context tool.
         - name: implement
           prompt: |
             Implement this design:
             {{steps.design.context}}
   ```

   The `design` prompt has the agent publish the agreed design with the MCP [`update_step_context`](/reference/mcp-tools/#update_step_context) tool, which works while the step waits at its gate. That text becomes `{{steps.design.context}}`.

2. Create a task. While `design` runs, the task's status is `tmux`, and the MCP [`get_task`](/reference/mcp-tools/#get_task) tool reports its `effective_status` as `awaiting-approval`. When the agent ends a turn, the task stays on the step.
3. Join the session with [`sakusen attach <id>`](/reference/cli/attach/) and work with the agent.
4. When you are done, run `sakusen continue <id>`, or press `c` on the task in the TUI and confirm. Sakusen closes the session and runs the next step, or finalizes after the last one. An agent can also pass this gate by calling the MCP [`advance_task`](/reference/mcp-tools/#advance_task) tool, because the task is at `tmux`.

To wait for this gate from a script, wait for the stored status: `sakusen wait <id> --status tmux`.

## Let the agent or you decide when a tmux step ends

A tmux step normally moves on when the agent ends its turn. With [`advance: explicit`](/reference/config/workflows/#advance), the step stays open across turns until it is advanced, and the task stays at `tmux`, not `awaiting-approval`.

1. Set `advance: explicit` on a step that runs a tmux-mode agent:

   ```yaml
   - name: investigate
     agent: claude-tmux
     advance: explicit
     prompt: |
       Investigate this bug with me: {{task.input}}
       When we agree on the cause, call the advance_task tool with your task ID.
   ```

   It is rejected on a headless agent and together with `human: true`.

2. Create a task. The agent's turn ends do not advance the step.
3. Advance the step in one of these ways:
   - The agent calls the MCP `advance_task` tool with the task's ID. It replies `task #<id> advancing to next step`, `task #<id> finalizing` after the last step, or `task #<id> fast-tracked to completed (no changes)` when the last step left no changes.
   - You run `sakusen continue <id>`.
   - You press `c` on the task in the TUI and confirm the advance.

## Related

- [Workflows reference: `human`](/reference/config/workflows/#human) and [`advance`](/reference/config/workflows/#advance)
- [Task statuses](/reference/task-statuses/)
- [`sakusen continue`](/reference/cli/continue/)
- [TUI keys](/reference/tui-keys/)
- [Workflows and steps](/concepts/workflows-and-steps/)
- [Loops guide](/guides/workflows/loops/)
- [Fanout guide](/guides/workflows/fanout/)
