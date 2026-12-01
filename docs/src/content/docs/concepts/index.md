---
title: Concepts
description: Explanations of how Sakusen works and the choices behind it.
sidebar:
  order: 0
---

Explanations of how Sakusen works and the choices behind it, for reading through rather than looking up.

- [Overview](/concepts/overview/): how the daemon, its clients, the agents it runs and their worktrees fit together.
- [Tasks and lifecycle](/concepts/tasks-and-lifecycle/): what a task is, why it moves through its statuses, and how resets bring it back.
- [Workflows and steps](/concepts/workflows-and-steps/): how a workflow runs its steps, carries context between them, pauses for you, loops, fans out and ends.
- [Agents and sessions](/concepts/agents-and-sessions/): how Sakusen runs an agent CLI for each step, headless or in tmux, and how it keeps, resumes and hibernates agent sessions.
- [Worktrees and branches](/concepts/worktrees-and-branches/): why each task works in its own git worktree and branch, and how that branch lands on its target.
- [Config resolution](/concepts/config-resolution/): how Sakusen layers its config files into one configuration, finds your project, and decides which errors stop a load.
- [Tracks and routines](/concepts/tracks-and-routines/): how tracks carry shared context across related tasks, and how routines turn a workflow into recurring work.
- [Design principles](/concepts/design-principles/): the choices behind Sakusen and what each one means for you.
