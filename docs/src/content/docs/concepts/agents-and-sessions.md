---
title: Agents and sessions
description: How Sakusen runs an agent CLI for each step, headless or in tmux, and how it keeps, resumes and hibernates agent sessions.
sidebar:
  order: 4
---

Sakusen does not contain a model. Each step runs an agent: a command-line program you name in your configuration, which Sakusen starts on your machine with your credentials. This page explains how Sakusen talks to that program, the two ways it can run, and how an agent's conversation survives an interruption.

## The agent contract

An agent record is a shell command plus a few options. For each step, Sakusen renders the step's prompt into a file and starts the command with a set of `SAKUSEN_*` environment variables. Those variables tell the agent where the prompt is, where to write its answer, which task and step it serves, and which session to use. The command never gets the prompt as an argument or a template placeholder. It reads `$SAKUSEN_PROMPT_FILE` itself, so any CLI that can read a file can be an agent.

A headless agent hands its answer back through `$SAKUSEN_RESULT_FILE`. If it writes nothing there, Sakusen uses the end of its output. A tmux agent talks to you in a terminal instead, so it signals that a turn is over by dropping a small sentinel file in `$SAKUSEN_DONE_DIR`.

Because the contract is only environment variables and files, swapping one agent CLI for another is a change to one config record, not to your workflows. The agent's own `env:` values are applied first, and the contract variables override them, so a record cannot accidentally point an agent at the wrong task.

## Which agent a step runs

A step names an agent by reference. When it names none, it takes its workflow's agent, then `default_agent`, then the agent called `claude`. A reference can be a plain agent, a variant such as `claude:opus`, or an alias such as `implementer`.

Variants let you keep one base command and change only what differs, usually a model or an `env` value, without copying the record. Aliases give a role a name, so your workflows say `reviewer` and you decide in one place which agent plays it. The agent the step resolves to decides everything on this page: its `mode` makes the step headless or tmux, and its `resume_command` decides whether the step's conversation can be continued.

Sakusen looks an agent up in your current configuration each time it starts one. It does not freeze the record when a task is created, so a fix to an agent's command reaches tasks that are already running.

## Headless agents

A headless agent runs as a plain subprocess in the task's worktree, with no terminal and an empty stdin. Its output streams into the task log, and the step is over when the process exits. Exit 0 is success; anything else fails the step. If the agent reports its final result but then keeps running, Sakusen stops it and treats the step as finished.

This is the mode for work that needs no human: implementing, reviewing, fixing. It is also the only mode Sakusen can run unattended at scale. Loop steps, parallel branches, fanout children, the merge-conflict resolver and the summarizer all require a headless agent.

Each headless agent runs in its own process group. When Sakusen stops one, it signals the whole group, waits a few seconds and then kills what is left, so helper processes the agent started do not linger.

## Tmux agents

A tmux agent runs inside a detached tmux session named after the task. Sakusen writes a small wrapper script that exports the contract variables, runs the agent command, and then drops into a shell, so the pane stays open after the agent exits. The task pauses at the `tmux` status while the session is up.

This is the mode for steps where you want to watch or steer the agent, or work alongside it. The step does not end when a process exits. It ends on a turn-end sentinel:

- On an autonomous tmux step, the sentinel advances the task to the next step. A turn that ended on an API or usage-limit error holds the task where it is.
- On a step marked `human: true` or `advance: explicit`, the sentinel only records the session. The task waits until you advance it.

[`sakusen continue`](/reference/cli/continue/) on a finished task, and a task that skips its workflow to go straight to tmux, both open the same kind of session. They run your default agent when it is a tmux agent, or otherwise the agent called `claude-tmux`.

A tmux session lives as long as the task needs it. [`sakusen stop`](/reference/cli/stop/) leaves a tmux session running; deleting the task kills it.

## Attaching and detaching

[`sakusen attach`](/reference/cli/attach/), or the attach key in the TUI, puts your terminal in the task's session. From a plain terminal it runs `tmux attach-session`. From inside tmux the CLI switches your current client to the task's session instead, so you do not end up with tmux running inside tmux.

The TUI makes the same choice by default. If you prefer to keep your own session in view and nest the task's session inside the TUI's pane, set [`tmux_nested_attach_behavior`](/reference/config/#tmux_nested_attach_behavior) to `nest`.

You leave with tmux's own detach or session switch. Detaching ends nothing: the agent keeps working, and you can attach again later. When you attach to a task paused at `tmux` whose session is gone, Sakusen first brings the session back, as described in [Idle agents and hibernation](#idle-agents-and-hibernation).

## Sessions and resume

Most agent CLIs keep a conversation under a session ID. Sakusen records that ID so an interrupted step can pick up its conversation instead of starting over. An agent takes part only when its record has a [`resume_command`](/reference/config/agents/#resume_command): the command that continues the session in `$SAKUSEN_SESSION_ID`.

For a headless agent, Sakusen chooses the ID. Each fresh run gets a new UUID, which the agent should adopt, for example with `--session-id`. If the step does not finish, because the daemon stopped, the step failed and is retried, or you ran [`sakusen retry --resume`](/reference/cli/retry/), the next run uses `resume_command` with the same ID. Instead of the step prompt, it gets a fixed note saying that the earlier run was interrupted and that some of its work may already be in the worktree. Sakusen resumes a step at most [`retry.max_resumes`](/reference/config/retry/#max_resumes) times, and starts fresh when the agent reports it no longer knows the session. A plain `sakusen retry` discards the session, so the step starts fresh.

For a tmux agent, the agent chooses the ID and reports it in its turn-end sentinel. When Sakusen has to recreate a session, it runs `resume_command` with the last recorded ID, so you come back to the same conversation. Without a recorded ID or a `resume_command`, the new session starts fresh.

## Idle agents and hibernation

An agent that goes quiet costs you either a stuck task or a live process. Sakusen handles the two modes differently.

A headless agent that shows no activity for its [`idle_timeout`](/reference/config/retry/#idle_timeout) is stopped, and the step fails as transient, so the retry policy runs it again, resuming its session when it can. On an autonomous tmux step, an idle session is restarted on its resumed conversation when one is recorded, and is otherwise left running. A detected machine sleep restarts the idle timer, so closing your laptop does not count as idling.

Hibernation is separate: it frees idle tmux sessions you are not using. When a session has sat idle at its prompt for [`tmux.hibernate_after`](/reference/config/#tmux), the daemon kills it. The task does not change. It stays at `tmux`, on the same step, with its worktree and branch intact. When more sessions are live than `tmux.max_live_sessions`, the daemon hibernates the sessions idle longest, but never one idle for under 30 minutes, so the cap is soft and never blocks new work.

Only a session that is safe to bring back is hibernated. It must have ended a turn, be idle, have no client attached, and run an agent with a `resume_command` and a recorded session for that step. A hibernated session stays down across daemon restarts. Attaching wakes it: Sakusen recreates it with `resume_command` and you continue the same conversation. A retry also clears hibernation, starting the step fresh.

## When the daemon stops

A clean daemon shutdown kills the tmux sessions of its tasks and spares every other tmux session. At the next start, the daemon recreates the session of each task paused at `tmux`, except hibernated ones, resuming the recorded conversation when it can. A sentinel an agent wrote while the daemon was down still counts.

If the daemon crashes, headless agents may still be running. The daemon records each headless agent's process group, and at the next start it stops the survivors before it resumes any task, so two runs of one step never overlap.

For every agent key, see [Agents](/reference/config/agents/). For how the steps an agent runs fit into a workflow, see [Workflows and steps](/concepts/workflows-and-steps/). For the variables, files and sentinel format an agent sees, see [Agent environment](/reference/agent-environment/). For the retry and idle limits, see [Retry and idle timeout](/reference/config/retry/).

For recipes, see the guides to [Claude Code](/guides/agents/claude-code/), [Codex and Pi](/guides/agents/codex-and-pi/) and [variants and aliases](/guides/agents/variants-and-aliases/).
