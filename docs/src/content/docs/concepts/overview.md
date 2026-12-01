---
title: Overview
description: How the daemon, its clients, the agents it runs and their worktrees fit together.
sidebar:
  order: 1
---

Sakusen is one long-running daemon on your machine, and every way you use it is a client of that daemon. The command line, the TUI and the MCP server your agents call all send requests to the same process, and that process alone schedules tasks, keeps their state and starts their agents.

<figure>
<svg class="sakusen-diagram" role="img" aria-labelledby="ov-title" viewBox="0 0 720 475" width="100%" xmlns="http://www.w3.org/2000/svg" font-family="inherit" font-size="15">
<title id="ov-title">The CLI, the TUI and the MCP server talk to the daemon over a Unix socket; the daemon keeps state in SQLite and runs headless agents and tmux sessions, each working in a task worktree beside your main checkout</title>
<defs><marker id="ov-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="currentColor"/></marker></defs>
<rect x="20" y="20" width="180" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="110" y="47" text-anchor="middle" fill="currentColor">sakusen CLI</text>
<rect x="270" y="20" width="180" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="360" y="47" text-anchor="middle" fill="currentColor">sakusen tui</text>
<rect x="520" y="20" width="180" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="610" y="47" text-anchor="middle" fill="currentColor">sakusen mcp</text>
<line x1="110" y1="64" x2="300" y2="108" stroke="currentColor" marker-end="url(#ov-arrow)"/>
<line x1="360" y1="64" x2="360" y2="108" stroke="currentColor" marker-end="url(#ov-arrow)"/>
<line x1="610" y1="64" x2="420" y2="108" stroke="currentColor" marker-end="url(#ov-arrow)"/>
<rect x="240" y="110" width="240" height="40" rx="6" style="fill: var(--sl-color-gray-6); stroke: var(--sl-color-gray-3)"/>
<text x="360" y="135" text-anchor="middle" style="fill: var(--sl-color-text)">Unix socket: daemon.sock</text>
<line x1="360" y1="150" x2="360" y2="186" stroke="currentColor" marker-end="url(#ov-arrow)"/>
<rect x="200" y="188" width="320" height="50" rx="6" style="fill: var(--sl-color-accent-low); stroke: var(--sl-color-accent)"/>
<text x="360" y="211" text-anchor="middle" style="fill: var(--sl-color-text)">daemon</text>
<text x="360" y="230" text-anchor="middle" font-size="14" style="fill: var(--sl-color-gray-2)">scheduling, state, agent processes</text>
<line x1="300" y1="238" x2="110" y2="288" stroke="currentColor" marker-end="url(#ov-arrow)"/>
<line x1="360" y1="238" x2="360" y2="288" stroke="currentColor" marker-end="url(#ov-arrow)"/>
<line x1="420" y1="238" x2="610" y2="288" stroke="currentColor" marker-end="url(#ov-arrow)"/>
<rect x="20" y="290" width="180" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="110" y="317" text-anchor="middle" fill="currentColor">SQLite: tasks.db</text>
<rect x="270" y="290" width="180" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="360" y="317" text-anchor="middle" fill="currentColor">headless agent</text>
<rect x="520" y="290" width="180" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="610" y="317" text-anchor="middle" fill="currentColor">tmux session</text>
<rect x="10" y="352" width="700" height="112" rx="8" fill="none" stroke="currentColor" stroke-dasharray="6 4"/>
<text x="24" y="374" fill="currentColor" font-size="14">your repository</text>
<line x1="360" y1="334" x2="360" y2="390" stroke="currentColor" marker-end="url(#ov-arrow)"/>
<line x1="610" y1="334" x2="610" y2="390" stroke="currentColor" marker-end="url(#ov-arrow)"/>
<rect x="20" y="392" width="180" height="58" rx="6" style="fill: var(--sl-color-gray-6); stroke: var(--sl-color-gray-3)"/>
<text x="110" y="426" text-anchor="middle" style="fill: var(--sl-color-text)">your main checkout</text>
<rect x="270" y="392" width="180" height="58" rx="6" fill="none" stroke="currentColor"/>
<text x="360" y="416" text-anchor="middle" fill="currentColor">task worktree</text>
<text x="360" y="437" text-anchor="middle" font-size="14" style="fill: var(--sl-color-gray-2)">.sakusen/worktrees/…</text>
<rect x="520" y="392" width="180" height="58" rx="6" fill="none" stroke="currentColor"/>
<text x="610" y="416" text-anchor="middle" fill="currentColor">task worktree</text>
<text x="610" y="437" text-anchor="middle" font-size="14" style="fill: var(--sl-color-gray-2)">.sakusen/worktrees/…</text>
</svg>
<figcaption>The clients never touch state directly; the daemon owns it, and each agent works in its task's worktree, not in your main checkout.</figcaption>
</figure>

## One daemon owns everything

The daemon is the process [`sakusen daemon start`](/reference/cli/daemon/) runs, in the foreground or as the service `sakusen daemon install` sets up. It holds the scheduler that picks up pending tasks, the database of projects, tasks, tracks and routines, and every agent process it starts. One daemon serves every project on your machine: its state lives in a data directory shared by all of them, not inside any one repository. See [Files and paths](/reference/files-and-paths/) for where that directory is.

Because the daemon owns the work, the work does not depend on any window staying open. You can create a task, close your terminal and come back later to find it finished. Closing the TUI or ending an agent's MCP session stops nothing.

## Every interface is a client

The `sakusen` CLI, the TUI and the MCP server connect to the daemon over a Unix socket in the data directory, `daemon.sock`. They hold no state of their own: listing tasks, creating one or stopping one is a request to the daemon, and the answer comes back over the same connection. This is why the CLI, the TUI and your agents always agree on what is happening.

- **The CLI** sends a command's requests and, for most commands, exits.
- **The TUI** ([`sakusen tui`](/reference/cli/tui/)) keeps a connection open and shows the tasks the daemon reports.
- **The MCP server** ([`sakusen mcp`](/reference/cli/mcp/)) speaks the Model Context Protocol over its standard input and output. An agent such as Claude Code launches it, and the [MCP tools](/reference/mcp-tools/) it exposes turn into daemon requests. This is how an agent creates follow-up tasks or records its step context.

A client never starts the daemon for you. When nothing is listening on the socket, most commands fail with an error saying they cannot reach the daemon, and you start the daemon yourself. Listing tasks and showing one task are the exceptions: they read `tasks.db` directly, so you can still look at your tasks while the daemon is down. A client also checks at connection time that the daemon speaks the same protocol, so a daemon left running from an older build tells you to restart it instead of misreading requests.

When the connection breaks, for example because you restarted the daemon, a client that was only reading reconnects and asks once more. A request that changes something, such as creating a task, is not resent, so a restart never creates a task twice.

## State survives the daemon

The daemon keeps its state in one SQLite database, `tasks.db`, in the data directory. Stopping or restarting the daemon loses no task. When the daemon starts again it recovers what was in flight: a task that was running returns to `pending` at the step it had reached and runs from there, and a task that was being finalized or merged resumes its finalization. If the previous daemon crashed instead of stopping cleanly, the new one first stops any headless agent it left behind, so two agents never work on one task. The [Task statuses](/reference/task-statuses/) page lists the statuses these moves pass through. [Tasks and lifecycle](/concepts/tasks-and-lifecycle/) explains why a task moves between them.

## Agents run as headless processes or tmux sessions

Each agent step runs an agent CLI that you configure; Sakusen starts it and watches it, but does not wrap a model itself. An agent's [`mode`](/reference/config/agents/#mode) decides how it runs.

A **headless** agent is a child process of the daemon, started in its own process group. The daemon captures its output, reads its result and, when the step ends, is stopped or times out, signals the whole group so that nothing the agent spawned outlives it.

A **tmux** agent runs in a detached tmux session named after the project and the task. You attach to it with [`sakusen attach`](/reference/cli/attach/) and work alongside the agent; the step advances when the agent signals the end of its turn. When the daemon shuts down, it closes the tmux sessions of its tasks.

Either way, the agent sees the same [agent environment](/reference/agent-environment/): variables that name its task, its step and its checkout. [Agents and sessions](/concepts/agents-and-sessions/) covers both modes in depth.

## Each task works in its own worktree

By default a task gets its own git worktree on its own branch, under `.sakusen/worktrees/` in your project. Its agents start there, never in your main checkout, so you can keep editing your checkout while several tasks run at once, and every task's result is a branch you can review. When the task finishes, its [`on_complete`](/reference/config/#on_complete) setting decides whether that branch is committed, merged or left as it is. A task created with `--no-worktree`, or by a workflow that sets [`worktree: false`](/reference/config/workflows/#worktree), runs in the project directory instead. [Worktrees and branches](/concepts/worktrees-and-branches/) explains how a task's branch is named, filled and landed, and [Workflows and steps](/concepts/workflows-and-steps/) explains the steps a task runs there.

## Where to look next

The other concept pages go deeper: [Config resolution](/concepts/config-resolution/) explains how your config files combine, [Tracks and routines](/concepts/tracks-and-routines/) explains shared context and recurring work, and [Design principles](/concepts/design-principles/) explains the choices behind all of this.

- [Files and paths](/reference/files-and-paths/): the data directory, the socket, the database, the logs and the worktree locations.
- [`sakusen daemon`](/reference/cli/daemon/): starting, stopping and installing the daemon.
- [MCP tools](/reference/mcp-tools/): what an agent can ask the daemon to do.
- [Agents](/reference/config/agents/): configuring headless and tmux agents.
- [Task statuses](/reference/task-statuses/): every status a task can have.
