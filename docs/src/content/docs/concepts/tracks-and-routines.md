---
title: Tracks and routines
description: How tracks carry shared context across related tasks, and how routines turn a workflow into recurring work.
sidebar:
  order: 7
---

A task on its own knows only its input and what its own steps produce. Tracks and routines are how work outlives a single task. A track is shared memory that a stream of related tasks reads and writes. A routine decides when a workflow runs again, so recurring work needs no one to start it.

## A track is a context container

A track is a named record the daemon keeps: a name, a slug derived from it, an optional parent, a description, a workflow and a block of free-form context. It is not part of `.sakusen.yml`. You create tracks with [`sakusen tracks`](/reference/cli/tracks/) or the `create_track` [MCP tool](/reference/mcp-tools/), and the daemon stores them with the rest of its state.

You attach a task to a track when you create it, by slug or by ID. You can move a task to another track or detach it later with `update_task`, and a retry then reads the new track. A fan-out child inherits its parent's track, and continuing a task keeps its track. A task whose track cannot be resolved is never created.

A track is either scoped to one project or global. A global track is visible from every project. A project track with the same slug shadows a global one within that project. Removing a project deletes its tracks and leaves the global ones alone.

Tracks are deliberately hard to restructure. Once a track exists, you can change its context and its description, but you cannot rename it, re-parent it, change its workflow or delete it. Tasks refer to a track for their whole life, so its identity stays fixed.

## Parents and the context chain

A track can have a parent, and the parent's context comes before the child's in every prompt that asks for it. This lets you keep broad context, such as a sprint goal or the house rules of a codebase, on one parent, and narrow context on each child, without copying anything.

<figure>
<svg class="sakusen-diagram" role="img" aria-labelledby="tr-title" viewBox="0 0 720 250" width="100%" xmlns="http://www.w3.org/2000/svg" font-family="inherit" font-size="15">
<title id="tr-title">A task on the Payments track, whose parent is the global Sprint 12 track: track.context joins both contexts root first, and track.own_context holds only the Payments context</title>
<defs><marker id="tr-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="currentColor"/></marker></defs>
<rect x="20" y="20" width="200" height="56" rx="6" fill="none" stroke="currentColor"/>
<text x="120" y="44" text-anchor="middle" fill="currentColor">Sprint 12 (global)</text>
<text x="120" y="64" text-anchor="middle" style="fill: var(--sl-color-gray-3)">sprint goal</text>
<line x1="120" y1="76" x2="120" y2="120" stroke="currentColor" marker-end="url(#tr-arrow)"/>
<rect x="20" y="120" width="200" height="56" rx="6" fill="none" stroke="currentColor"/>
<text x="120" y="144" text-anchor="middle" fill="currentColor">Payments (project)</text>
<text x="120" y="164" text-anchor="middle" style="fill: var(--sl-color-gray-3)">payments notes</text>
<line x1="220" y1="148" x2="300" y2="148" stroke="currentColor" marker-end="url(#tr-arrow)"/>
<rect x="300" y="120" width="120" height="56" rx="6" style="fill: var(--sl-color-accent-low); stroke: var(--sl-color-accent)"/>
<text x="360" y="153" text-anchor="middle" style="fill: var(--sl-color-text)">task</text>
<line x1="420" y1="134" x2="480" y2="80" stroke="currentColor" marker-end="url(#tr-arrow)"/>
<line x1="420" y1="162" x2="480" y2="196" stroke="currentColor" marker-end="url(#tr-arrow)"/>
<rect x="480" y="20" width="220" height="104" rx="6" fill="none" stroke="currentColor"/>
<text x="490" y="44" fill="currentColor">{{track.context}}</text>
<text x="490" y="70" style="fill: var(--sl-color-gray-3)">## Track: Sprint 12</text>
<text x="490" y="90" style="fill: var(--sl-color-gray-3)">sprint goal</text>
<text x="490" y="110" style="fill: var(--sl-color-gray-3)">## Track: Payments …</text>
<rect x="480" y="168" width="220" height="62" rx="6" fill="none" stroke="currentColor"/>
<text x="490" y="192" fill="currentColor">{{track.own_context}}</text>
<text x="490" y="216" style="fill: var(--sl-color-gray-3)">payments notes</text>
</svg>
<figcaption>The chain is read root first; a track with blank context adds no section.</figcaption>
</figure>

Two placeholders expose this to a step prompt. `{{track.context}}` is the whole chain, root first: each track with non-blank context becomes a `## Track: <name>` section holding its trimmed context. `{{track.own_context}}` is the task's own track only. On a task without a track both render empty. The [template variables](/reference/template-variables/#tracks) page lists them with `{{track.id}}` and `{{track.name}}`. `sakusen tracks show` prints the same rendered chain a prompt would get, so you can see exactly what an agent will read.

The parent rule follows scope. A project track may have a global parent, but a global track cannot have a project parent, because a global track would then carry context that other projects cannot see. A parent in another project is refused, and a chain is at most ten tracks deep.

## Context is persistent and flows into other prompts

The daemon reads the track chain afresh each time it launches a step, not once when the task starts. Whatever is written to a track reaches the next step of every task on that track or on any of its children, including later steps of a run already in progress and a retried task.

That makes the context a shared, persistent prompt surface. An agent that writes "the ledger service now uses idempotency keys" into a track publishes that sentence into the prompts of every future task on the track until someone removes it. Treat track context as you would a prompt file: keep it short, current and true.

Agents write to their track through the `update_track` MCP tool. It writes only the calling task's own track, and only while that task is actively in a step. A finished task, a task waiting at a human gate and a task with no track are refused. The step's environment carries `SAKUSEN_TRACK_ID` (see [Agent environment](/reference/agent-environment/)), and `update_track` reads the task from `SAKUSEN_TASK_ID`, so an agent needs no arguments beyond the text. By default it appends after a blank line, so concurrent writers add to each other's notes instead of overwriting them. Replacing the context is possible, but it discards what other tasks published. You can edit any track yourself with `sakusen tracks set-context`.

The description is separate from the context and never reaches a prompt. It is a stable one-line statement of what the track is for, and routing agents read it in `list_tracks` to decide which track a new task belongs to. Progress notes belong in the context, and the purpose belongs in the description.

## Track workflows and track files

A track can name a workflow. A task created on the track without a workflow of its own runs the track's workflow, and an explicit workflow always wins. The name is not checked when you create the track, only when a task needs it.

Workflow files can live beside a track's name on disk, under `.sakusen/tracks/<slug>/workflows/` in the project or `~/.sakusen/tracks/<slug>/workflows/` globally. Each file registers a workflow named `<slug>:<file>`. These workflows are hidden: one is never the implicit default and runs only when named, by a task, a track, a routine or a fan-out. They are read on every configuration load, so adding or removing a file needs no daemon restart. The directory name only gives the workflows their prefix; it does not create a track, and a track does not need a matching directory. [Tracks](/reference/config/tracks/) has the file rules and the load errors.

## A routine is a scheduled binding

A routine is an entry under `routines:` in `.sakusen.yml`. It binds an existing workflow and says when it runs. It cannot define steps or pick an agent, so a workflow behaves the same whether you start it by hand or a routine starts it. A routine can set the task input, priority and the workflow's pins for its runs, and those settings override the workflow's.

Because routines are configuration, they live in your repository and are reviewed like code. The daemon reconciles the declared list into its own records on each scheduler pass. A routine you remove keeps its run history, and adding it back revives it.

A routine runs in one of three ways:

- **On a cadence.** A cron expression, a descriptor such as `@daily` or an `@every` interval fires the routine on a schedule. The scheduler checks for due routines about every 30 seconds. Slots missed while the daemon was down fire once, not once per slot, and a new routine waits for its next slot instead of firing at once.
- **After another routine.** An `after` routine fires once each time a run of the named routine ends `completed`. A failed upstream run is consumed without firing, so a chain stops at the first failure.
- **On demand.** A routine with neither trigger runs only when you ask, with `sakusen routines run`, the `run_routine` MCP tool or the TUI's routines view. You can also run a scheduled routine by hand; that leaves its schedule alone.

An automatic fire is skipped while the routine's previous run is still active, so a slow run never piles up behind itself. Manual runs ignore that check. Pausing a routine stops its cadence and `after` fires but still lets you run it by hand.

## A routine run is an ordinary task

When a routine fires, the daemon reads the configuration as it is at that moment and creates a task through the same path `sakusen create` uses. The task's title is the routine's name and the time, and its workflow, input and pins come from the routine. A configuration that fails to load fires nothing.

From then on the task is like any other. It moves through the same [statuses](/reference/task-statuses/), gets a worktree if its pins ask for one, can stop at a human gate and is finalized and merged in the same way. [Tasks and lifecycle](/concepts/tasks-and-lifecycle/) explains those statuses. The routine only remembers which tasks it created, which is what `sakusen routines runs` lists and what the overlap and `after` checks look at.

## Recurring streams of work

Tracks and routines answer different questions. A routine decides when work starts. A track decides what that work remembers. A routine entry has no track key, so a routine's run starts without a track, and the track placeholders render empty in its prompts.

They meet in two places. A routine can bind a track workflow such as `payments:triage`, which keeps the recurring prompts in the same directory as the rest of that track's workflows. A routine run can also act as a dispatcher: its agent can read the tracks with `list_tracks` and create tasks attached to the right one with `create_task`. Those tasks then read the accumulated context of their track and append what they learn, so each night's work starts from what the previous night's work published.

## Where to look things up

- [Tracks](/reference/config/tracks/): track workflow files, their names and load errors.
- [Routines](/reference/config/routines/): every routine key, the cadence syntax and the load errors.
- [`sakusen tracks`](/reference/cli/tracks/) and [`sakusen routines`](/reference/cli/routines/): the commands.
- [MCP tools](/reference/mcp-tools/): `create_track`, `get_track`, `list_tracks`, `update_track`, `list_routines` and `run_routine`.
- [Template variables](/reference/template-variables/#tracks): the `{{track.*}}` placeholders.
- [Tracks](/guides/tracks/) and [Routines](/guides/routines/): guides to grouping tasks on a track and running workflows on a schedule.
