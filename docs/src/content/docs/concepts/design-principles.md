---
title: Design principles
description: The choices behind Sakusen and what each one means for you.
sidebar:
  order: 8
---

A handful of choices shape everything Sakusen does. Each one below is stated with what it means for you in practice, so you can predict how Sakusen behaves in a case the rest of the docs do not spell out.

## Local-first

The daemon, its state and the agents it starts all run on your machine. The state is one SQLite database in a data directory on your disk, and every agent is a process the daemon starts on your machine as your user, either directly or in a tmux session, so it runs with your own credentials and your own agent CLI's login. There is no Sakusen account and no Sakusen service to sign in to.

The consequence is that the daemon is a process you own, not a session you can lose. Stopping or restarting it loses no task: on the next start, a task that was running goes back to `pending` at the step it had reached and runs from there, and a task that was being finalized or merged resumes its finalization. A completed task stays completed. You can stop the daemon to upgrade the binary or reboot your machine without planning around the work in flight. [Files and paths](/reference/files-and-paths/) shows where the database, the logs and the socket live.

## Bring your own agent

Sakusen orchestrates agent CLIs; it does not wrap a model. An agent is a record whose [`command`](/reference/config/agents/#command) is a shell command you write, and Sakusen's side of the bargain is the [agent environment](/reference/agent-environment/): it hands the agent its prompt in a file, tells it where to write its result, names its task, step and checkout, and for a tmux agent tells it where to signal the end of its turn. Any CLI that honours that contract works, with a thin wrapper script if it needs one.

For you, this means the agent you already use and pay for is the agent Sakusen runs, with its own model choice, plugins and settings. You can pick a different agent for each step of a workflow, define variants of one agent with different models, and switch agents by editing config rather than waiting for Sakusen to support a new one. [Agents](/reference/config/agents/) covers the records, variants and aliases.

## One task, one worktree

By default each task gets its own git worktree on its own branch, under `.sakusen/worktrees/` in your project, and its agents start there. Unless a workflow opts out, your main checkout is not where an agent works. [Worktrees and branches](/concepts/worktrees-and-branches/) explains how this works.

You keep editing your own checkout while several tasks run at once, and the tasks do not trip over each other or over you. Every task's result is a branch you can diff, review and test before it lands. What happens to that branch when the task finishes is your call through [`on_complete`](/reference/config/#on_complete): commit it, merge it, or leave it as it is. When you want an agent to work directly in the project, a workflow can set [`worktree: false`](/reference/config/workflows/#worktree) and the task runs in the project directory instead. [Git and merging](/reference/config/git/) covers the branch and merge settings.

## Workflows are config in your repo

Your workflows, agents and project settings live in `.sakusen.yml` at the root of your project, and workflows can also be files under `.sakusen/workflows/`, next to the code they act on. You define a workflow by writing a file, not through a workflow editor.

Because it is a file in your repository, a workflow is versioned, diffed and reviewed like any other code. A change to how your team's tasks run goes through a pull request, and everyone who clones the repository gets the same workflows. [`sakusen validate`](/reference/cli/validate/) checks the file without running anything: it rejects unknown top-level keys and keys that Sakusen no longer supports, so a typo or a stale key surfaces as an error instead of a setting the loader silently ignores. Personal settings that should not be shared go in your global `~/.sakusen.yml` instead. [Configuration](/reference/config/) lists the files and the order they load in.

## Humans gate where they choose

A workflow runs unattended from its first step to finalization unless you say otherwise. You say otherwise by marking a step [`human: true`](/reference/config/workflows/#human): after that step finishes, the task stops at `awaiting-approval` and waits until you continue it with [`sakusen continue`](/reference/cli/continue/). A step run by a tmux agent is not a gate by itself: the task shows `tmux` while you and the agent work in that session, and the workflow moves on once the agent signals the end of its turn.

You decide where the gates sit, and nothing else asks for your attention. Put a gate after planning to read the plan before any code is written, before finalization to review the branch before it merges, or nowhere at all for work you trust to run end to end. If you want to hear about a waiting task, turn on the [`on_waiting_input`](/reference/config/notify/#on_waiting_input) notification. [Task statuses](/reference/task-statuses/) shows where `awaiting-approval` sits in a task's life.

## Stable contracts

Four surfaces are held contracts: the [CLI](/reference/cli/), the [MCP tools](/reference/mcp-tools/), the [`.sakusen.yml` format](/reference/config/) and the [agent environment](/reference/agent-environment/). Everything else, including the socket protocol between the clients and the daemon and the database schema, may change between versions.

Scripts, agent wrappers and automation you build on the four held surfaces keep working as Sakusen evolves. Build on anything else and an upgrade may break it: read task state through `sakusen tasks` or the MCP tools, not by opening the database, and talk to the daemon through the CLI, not the socket.

For the details behind these principles, see:

- [Agent environment](/reference/agent-environment/): the contract every agent sees.
- [Configuration](/reference/config/): the `.sakusen.yml` files, their load order and every top-level key.
- [Workflows](/reference/config/workflows/): steps, human gates and the `worktree` setting.
- [Task statuses](/reference/task-statuses/): every status a task can have.
- [Files and paths](/reference/files-and-paths/): where Sakusen keeps its state on your machine.
