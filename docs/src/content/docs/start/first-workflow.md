---
title: Your first workflow
description: Build a plan, implement and review workflow that pauses for your approval and loops until the review passes.
sidebar:
  order: 3
---

You build a workflow in which Claude Code plans a change, waits for your approval, implements it, and reviews its own work until the review passes, and Sakusen then merges it into `main`.

## Before you start

- Sakusen is installed and its daemon is running.
- Claude Code is installed and signed in.
- You have the `hello` project from the first task: a git repository on `main` where you ran `sakusen init` and committed `.sakusen.yml` and `.gitignore`.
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
          {{steps.plan.context}}

          Address this review feedback, if there is any:
          {{steps.review.context}}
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
            step_context_contains: review
            marker: APPROVED
```

The `plan` step pauses for your approval, and the `review` step sends the work back to `implement` until its reply contains `APPROVED`, at most three times. [Workflows and steps](/concepts/workflows-and-steps/) explains gates, loops and step context, and [Workflows](/reference/config/workflows/) lists every key.

## 2. Commit the workflow

Commit the new file, because Sakusen merges only into a clean `main`:

```sh
git commit -am "Add plan-implement-review workflow"
```

```text
[main 9b3935b] Add plan-implement-review workflow
 1 file changed, 26 insertions(+), 60 deletions(-)
```

## 3. Create the task

Give Sakusen the task:

```sh
sakusen create "Add a greet.sh script that prints Hello, followed by the name given as its first argument"
```

```text
Task #1 created
```

The project has one workflow, so the task runs `plan-implement-review`. The commands below use task `1`; use the number `sakusen create` printed.

## 4. Wait for the plan

Wait until the task pauses for your approval:

```sh
sakusen wait 1 --status awaiting-approval | jq -r '.matched[].status'
```

```text
awaiting-approval
```

Claude Code has written the plan, and the task now waits for you at `awaiting-approval`. [Task statuses](/reference/task-statuses/) lists every status.

## 5. Read the plan

Print what the `plan` step produced:

```sh
sakusen step-context 1 --step plan
```

```text
1. Create greet.sh with a bash shebang.
2. Print "Hello, <name>" using the first argument.
3. Make the script executable.
```

This text is the step context that the `implement` prompt reads through `{{steps.plan.context}}`; see [Template variables](/reference/template-variables/).

## 6. Approve the plan

Let the task run on:

```sh
sakusen continue 1
```

```text
Continue session started for task #1
```

## 7. Wait for the task to finish

Wait until the task completes:

```sh
sakusen wait 1 | jq -r '.matched[].status'
```

```text
completed
```

In the meantime, `implement` writes the script, `review` asks for a change, and `implement` runs again with that feedback before `review` approves it. The task then merges into `main`.

## 8. Check the loop

Find the loop's result in the task log:

```sh
sakusen logs 1 | grep "=== Loop"
```

```text
[10:29:19] === Loop "review" completed after 2 iteration(s) (max 3) ===
```

The review loop ran twice: once to request a change and once to approve it.

## 9. See the work on main

List the commits on `main`:

```sh
git log --oneline main
```

```text
ed30638 Default the name to World
26791cf Add greet.sh
9b3935b Add plan-implement-review workflow
16c5a94 Configure Sakusen
ad60355 Initial commit
```

The task's commits now sit on `main`, above the commit of your workflow. [Worktrees and branches](/concepts/worktrees-and-branches/) explains how the task branch lands.

Next: the [guides](/guides/) show how to get specific jobs done with Sakusen.
