---
title: Your first workflow
description: Build a plan, implement and review workflow that pauses for your approval and loops on review feedback.
sidebar:
  order: 3
---

You build a workflow in which Claude Code plans a change, waits for your approval, implements it, and reviews its own work in a loop, and Sakusen then merges it into `main`.

## Before you start

- Sakusen is installed and its daemon runs: `sakusen daemon status` prints `Daemon is running`.
- Claude Code, tmux, git and jq are on your `PATH`.
- You have the `hello` project from the first task, with task #1 completed and merged into `main`.
- Your terminal is in the `hello` directory.

## 1. Define the workflow

Replace the whole of `.sakusen.yml` with this file:

```yaml sakusen-config
on_complete: merge
default_agent: claude

agents:
  claude:
    mode: headless
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
    resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

workflows:
  - name: plan-implement-review
    steps:
      - name: plan
        human: true
        prompt: "Write a short plan for this task: {{task.input}}"
      - name: implement
        prompt: |
          Implement this task: {{task.input}}

          Follow this plan:
          {{steps.plan.output}}

          Address this review feedback, if there is any:
          {{steps.review.output}}
      - name: review
        summarization_strategy: last_message
        prompt: |
          Review the changes on this branch for this task: {{task.input}}
          If the change is right, reply with the single word APPROVED.
          Otherwise, list what to fix.
        loop:
          goto: implement
          max_iterations: 3
          exit_condition:
            step_output_contains: review
            marker: APPROVED
```

The `plan` step pauses for your approval, and the `review` step sends the work back to `implement` until its reply contains `APPROVED`, running at most three times before Sakusen moves on and merges the work. [Workflows and steps](/concepts/workflows-and-steps/) explains gates, loops and step output, and [Workflows](/reference/config/workflows/) lists every key. You can also review and build workflows from the TUI, on its [workflow screen](/reference/tui-keys/#workflow-screen).

## 2. Commit the workflow

Commit the new file, because Sakusen merges only into a clean `main`:

```sh
git commit -am "Add plan-implement-review workflow"
```

```text
[main 6e3312e] Add plan-implement-review workflow
 1 file changed, 29 insertions(+), 8 deletions(-)
```

## 3. Create the task

Give Sakusen the task:

```sh
sakusen create "Add a greet.sh script that prints Hello, followed by the name given as its first argument"
```

```text
Task #2 created
```

The project has one workflow, so the task runs `plan-implement-review`. It is task #2, because your first task was #1.

## 4. Wait for the plan

Wait until the task pauses for your approval:

```sh
sakusen wait 2 --status awaiting-approval | jq -r '.matched[].status'
```

```text
awaiting-approval
```

Claude Code has written the plan, and the task now waits for you at `awaiting-approval`. [Task statuses](/reference/task-statuses/) lists every status.

## 5. Read the plan

Print what the `plan` step produced:

```sh
sakusen step-output 2 --step plan
```

```text
1. Create greet.sh with a bash shebang.
2. Print "Hello, <name>" using the first argument.
3. Make the script executable.
```

This text is the step output that the `implement` prompt reads through `{{steps.plan.output}}`; see [Template variables](/reference/template-variables/).

## 6. Approve the plan

Let the task run on:

```sh
sakusen continue 2
```

```text
Continue session started for task #2
```

## 7. Wait for the task to finish

Wait until the task completes:

```sh
sakusen wait 2 | jq -r '.matched[].status'
```

```text
completed
```

In the meantime, `implement` writes the script, and `review` either approves it or sends it back to `implement` with its feedback, before the task merges into `main`; see [Workflows and steps](/concepts/workflows-and-steps/).

## 8. Check the loop

Find the loop's result in the task log:

```sh
sakusen logs 2 | grep "=== Loop"
```

```text
[10:35:01] === Loop "review" completed after 2 iteration(s) (max 3) ===
```

The number is how many times `review` ran: here it asked for one change and then approved, and a review that approves the first version reads `1 iteration(s)`; see [Workflows and steps](/concepts/workflows-and-steps/).

## 9. See the work on main

List the commits on `main`:

```sh
git log --oneline main
```

```text
92c062b Default the name to World
e41dc62 Add greet.sh
6e3312e Add plan-implement-review workflow
ec515ae Add hello.sh that prints Hello, Sakusen
5017a73 Configure Sakusen
d82c58b Initial commit
```

The task's commits now sit on `main`, above the commit of your workflow. [Worktrees and branches](/concepts/worktrees-and-branches/) explains how the task branch lands.

Next: the [guides](/guides/) show how to build on this workflow with [loops](/guides/workflows/loops/), [human gates](/guides/workflows/human-gates/) and [step output](/guides/workflows/step-output/), and the [concepts](/concepts/) explain how Sakusen works.
