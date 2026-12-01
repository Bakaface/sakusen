---
title: Notifications
description: Get a desktop notification when a task completes, fails, needs your input or cannot merge.
sidebar:
  order: 16
---

You want to be told when a task completes, fails, waits for your input or is blocked from merging, without watching the TUI. This guide turns desktop notifications on, picks the events, and narrows them per workflow or routine.

## Before you start

- [Tasks and lifecycle](/concepts/tasks-and-lifecycle/) explains the statuses each event follows.
- [Config resolution](/concepts/config-resolution/) explains the configuration tiers.
- On Linux and other non-macOS systems, `notify-send` is installed and on the daemon's `PATH`.

## Turn notifications on

Every switch is off by default, so no notification is sent until you turn one on.

1. Add a `notifications:` block to your project's `.sakusen.yml`. Set [`enabled`](/reference/config/notify/#enabled) to `true`, then turn on each event you want:

   ```yaml
   notifications:
     enabled: true
     on_complete: true
     on_failed: true
     on_waiting_input: true
     on_merge_blocked: true
   ```

   - [`on_complete`](/reference/config/notify/#on_complete) sends `Agent Completed` once a task has finished its workflow and its finalization. It also sends `All Tasks Completed` when every task of the project has ended.
   - [`on_failed`](/reference/config/notify/#on_failed) sends `Agent Failed` when a task's failure is final, after its retries, with the error in the body.
   - [`on_waiting_input`](/reference/config/notify/#on_waiting_input) sends `Agent Needs Input` when a task pauses at a human gate or hands a step to a tmux session.
   - [`on_merge_blocked`](/reference/config/notify/#on_merge_blocked) sends `Merge Blocked` when a task's merge waits on the target checkout, and names what blocks it.

2. Check the file:

   ```sh
   sakusen validate
   ```

3. Create a task. Its events now send the notifications you turned on. On macOS Sakusen delivers them through `osascript`, elsewhere through `notify-send`. A delivery that fails is written to the daemon log and not retried.

`enabled` is the master switch: while it is `false`, nothing is sent, whatever the other switches say.

## Turn notifications on for every project

1. Put the same `notifications:` block in your global `~/.sakusen.yml`.
2. Leave `notifications:` out of the project files that should use it. A project that sets its own block replaces the global one whole: a switch the project block leaves out is `false`, not inherited.

## Change the events for one workflow

A workflow can override `on_complete`, `on_failed` and `on_waiting_input` for its own tasks. It cannot turn notifications on while `enabled` is `false`, and it cannot set `on_merge_blocked`.

1. Add a `notifications:` block under the workflow entry. A switch it leaves out keeps the top-level value. This project is quiet except for review tasks, which tell you when they finish or need you:

   ```yaml sakusen-config
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   notifications:
     enabled: true
     on_failed: true

   workflows:
     - name: implement
       steps:
         - name: implement
           prompt: "Implement this task: {{task.input}}"
     - name: review
       notifications:
         on_complete: true
         on_waiting_input: true
       steps:
         - name: review
           prompt: "Review this change: {{task.input}}"
         - name: approve
           human: true
           prompt: "Read the review and approve or reject it."
   ```

2. Run `sakusen validate`. An unknown key in the override block fails with an error that contains `notifications: unknown field "<key>" (valid: on_complete, on_failed, on_waiting_input, notify_if)`.

When an override turns `on_complete` or `on_failed` off, that task's end also skips the `All Tasks Completed` check.

## Change the events for one routine

A `routines:` entry takes the same override block. For the tasks the routine fires, its switches win over the workflow's, which win over the top-level block.

1. Add a `notifications:` block under the routine entry:

   ```yaml
   routines:
     - name: nightly-deps
       workflow: update-deps
       cadence: "0 3 * * *"
       notifications:
         on_complete: false
         on_failed: true
   ```

2. Run the routine once to try it:

   ```sh
   sakusen routines run nightly-deps
   ```

Tasks you create yourself with the same workflow keep the workflow's switches.

## Notify only when a step finds something

You want a nightly run to stay quiet unless it found something. [`notify_if`](/reference/config/notify/#notify_if) limits `Agent Completed` to runs where one step's context matches. It never gates `Agent Failed` or `Agent Needs Input`.

1. Make the step write a fixed marker when it has news, and set its [`summarization_strategy`](/reference/config/workflows/#summarization_strategy) to `last_message`, so the step context is the agent's own result text rather than a summary of it.
2. Add `notify_if` to the workflow's or routine's `notifications:` block, next to `on_complete: true`. `notify_if` applies only when `on_complete` resolves to `true`.

   ```yaml sakusen-config
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   notifications:
     enabled: true
     on_failed: true

   workflows:
     - name: audit
       notifications:
         on_complete: true
         notify_if:
           step_context_contains: scan
           marker: NEW_FINDINGS
       steps:
         - name: scan
           summarization_strategy: last_message
           prompt: |
             Scan the dependencies for new security advisories.
             If you find any, list them and end with the line NEW_FINDINGS.

   routines:
     - name: nightly-audit
       workflow: audit
       cadence: "0 3 * * *"
   ```

   The marker is a literal, case-sensitive substring. To notify whenever the step left any context at all, use `step_context_nonempty: scan` with no `marker`.

3. Run `sakusen validate`. It rejects a `notify_if` that names a step the workflow does not have, sets both step keys, or leaves out `marker` with `step_context_contains`.

A routine's `notify_if` replaces the workflow's whole. A run whose step does not match also skips the `All Tasks Completed` check.

## Related

- [Notifications reference](/reference/config/notify/)
- [Routines reference](/reference/config/routines/)
- [Git and merging reference](/reference/config/git/), for the merge-blocked wait
- [Task statuses](/reference/task-statuses/)
- [Tracks and routines](/concepts/tracks-and-routines/)
- [Routines guide](/guides/routines/)
- [Merging guide](/guides/merging/)
