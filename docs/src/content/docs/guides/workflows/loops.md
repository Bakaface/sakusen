---
title: Loops
description: Repeat a range of steps until a review approves the work or a check passes, with a cap on the passes.
sidebar:
  order: 1
---

You want an agent to keep reworking a change until a review approves it or a check passes, without looping forever. This guide builds a review loop, ends a loop on a shell command, makes a loop that never converges fail the task, and shows how to see how a loop ended.

## Before you start

- [Your first workflow](/start/first-workflow/) walks through a workflow with a loop.
- [Workflows and steps](/concepts/workflows-and-steps/) explains how a loop range runs.

## Loop back to a step until a review approves

1. Write the steps of the range in order. The last step of the range decides whether to go round again; here `review` checks the work of `implement`:

   ```yaml sakusen-config
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   workflows:
     - name: review-loop
       steps:
         - name: implement
           prompt: |
             Implement this task: {{task.input}}

             Fix what this review found, if there is anything:
             {{steps.review.context}}
         - name: review
           summarization_strategy: last_message
           prompt: |
             Review the changes on this branch. Do not edit files.
             If nothing needs fixing, reply with REVIEW-CLEAN.
             Otherwise, list what to fix.
           loop:
             goto: implement
             max_iterations: 3
             exit_condition:
               step_context_contains: review
               marker: REVIEW-CLEAN
   ```

2. Put [`loop`](/reference/config/workflows/#loop) on that last step. [`goto`](/reference/config/workflows/#goto) names the first step of the range: the step itself or an earlier top-level step, a parallel group included. The loop step runs on a headless agent and is not a `human: true` step.
3. Set [`max_iterations`](/reference/config/workflows/#max_iterations) to the most passes you allow. It must be at least `1`.
4. Set an [`exit_condition`](/reference/config/workflows/#exit_condition). `step_context_contains` with a `marker` ends the loop when that step's context holds the marker text, matched case-sensitively.
5. Set [`summarization_strategy: last_message`](/reference/config/workflows/#summarization_strategy) on the step the marker is read from, so its context is the agent's reply itself rather than a summary of the chat.
6. Read the review in the first step's prompt with `{{steps.review.context}}`. On the first pass it renders empty, because `review` has not run yet; on each later pass it holds the latest review. See [Template variables](/reference/template-variables/).
7. Check the file:

   ```sh
   sakusen validate
   ```

   It prints `<path> is valid` when the loop is well formed.

8. Create a task with this workflow. After each `review` pass, Sakusen checks the exit condition: when the marker is missing it runs the range again from `implement`, and when it is found, or when `max_iterations` passes have run, the task moves on to the next step.

To end the loop when a step has nothing to say instead, use `step_context_empty: <step>` in place of `step_context_contains` and `marker`.

## End a loop when a command succeeds

1. Give the exit condition a `command`. Sakusen runs it with `bash -c` in the task's working directory after each pass of the loop step, before that pass's changes are committed:

   ```yaml
   - name: fix-tests
     prompt: "Make the test suite pass for this task: {{task.input}}"
     loop:
       goto: fix-tests
       max_iterations: 5
       exit_condition:
         command: 'npm test >/dev/null 2>&1 && exit 0 || exit 1'
         timeout: 10m
   ```

2. Make the command exit `0` to end the loop and `1` to go round again. Any other exit status, or running past `timeout`, makes Sakusen run the command again, 3 runs in all, and then fails the task, which is why the example maps every test failure to `1`.
3. Set `timeout` when the command needs more than the default of `2m`.
4. To hand the command a step's output, set `stdin_from: <step>`: that step's context arrives on the command's stdin.
5. Read the iteration count from `SAKUSEN_LOOP_ITERATION`: it is `0` when the command runs after the first pass, `1` after the second, and so on. The command also gets the task's `SAKUSEN_TASK_ID`, `SAKUSEN_STEP`, `SAKUSEN_WORKTREE` and `SAKUSEN_PROJECT_PATH` (see the [agent environment](/reference/agent-environment/)) and `SAKUSEN_PURPOSE=loop_exit`, but not the agent's `env:`.

When an exit condition sets more than one form, Sakusen checks `step_context_empty`, then `step_context_contains`, then `command`, and the first that holds ends the loop.

## Fail the task when the loop never converges

By default, [`on_max_iterations`](/reference/config/workflows/#on_max_iterations) is `continue`: after the last allowed pass the task moves on to the next step without checking the exit condition, so unreviewed work can still land.

1. Set `on_max_iterations: fail` on the loop, next to its exit condition:

   ```yaml
   loop:
     goto: implement
     max_iterations: 3
     on_max_iterations: fail
     exit_condition:
       step_context_contains: review
       marker: REVIEW-CLEAN
   ```

2. Keep the `exit_condition`: `fail` is rejected without one.
3. Create a task. On the last pass Sakusen still checks the exit condition, and a pass that meets it ends the loop normally. When none holds, the task fails with:

   ```text
   loop on step "review" reached max_iterations (3) without meeting its exit condition
   ```

4. Read the reviews, then re-run the task with [`sakusen retry`](/reference/cli/retry/) once you have changed what made the loop stall.

## See how a loop ended

1. Find the loop lines in the task log:

   ```sh
   sakusen logs <id> | grep "Loop"
   ```

2. Read the result. A loop that ended, on its exit condition or at `max_iterations` with `on_max_iterations: continue`, logs:

   ```text
   === Loop "review" completed after 2 iteration(s) (max 3) ===
   ```

   The count is how many times the loop step ran. A loop that failed the task logs `=== Loop "review" reached max_iterations (3) without meeting its exit condition ===`, and an exit command logs `` Loop exit: command `<command>` exited 0, exiting loop `` or `exited 1, continuing loop` on each pass.

3. For the record of every pass, call the MCP [`get_task`](/reference/mcp-tools/#get_task) tool with `include_step_passes: true`. Each pass of each step keeps its own context, and each pass of the loop step carries the exit gate's verdict: `continue`, `exit`, `max_iterations` or `fail`.

## Related

- [Workflows reference: Loops](/reference/config/workflows/#loops)
- [Template variables](/reference/template-variables/)
- [Workflows and steps](/concepts/workflows-and-steps/)
- [Your first workflow](/start/first-workflow/)
- [Step context guide](/guides/workflows/step-context/)
- [Human gates guide](/guides/workflows/human-gates/)
