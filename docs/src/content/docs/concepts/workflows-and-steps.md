---
title: Workflows and steps
description: How a workflow runs its steps, carries context between them, pauses for you, loops, fans out and ends.
sidebar:
  order: 3
---

A workflow is the plan a task follows: an ordered list of steps, each an agent run with a prompt. Sakusen runs the steps one after another in the task's checkout, passes what each step produced into the prompts of later steps, and finalizes the task once the last step is done. Everything between the first step and the merge is described in the workflow, so the shape of the work lives in your config, not in your head.

<figure>
<svg class="sakusen-diagram" role="img" aria-labelledby="wf-title" viewBox="0 0 720 230" width="100%" xmlns="http://www.w3.org/2000/svg" font-family="inherit" font-size="15">
<title id="wf-title">Steps run in order; a loop jumps back from fixing to reviewing; a human gate pauses at approval; on_complete ends the run</title>
<defs><marker id="wf-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="currentColor"/></marker></defs>
<rect x="20" y="70" width="110" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="75" y="97" text-anchor="middle" fill="currentColor">planning</text>
<line x1="130" y1="92" x2="158" y2="92" stroke="currentColor" marker-end="url(#wf-arrow)"/>
<rect x="160" y="70" width="110" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="215" y="97" text-anchor="middle" fill="currentColor">implementing</text>
<line x1="270" y1="92" x2="298" y2="92" stroke="currentColor" marker-end="url(#wf-arrow)"/>
<rect x="300" y="70" width="110" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="355" y="97" text-anchor="middle" fill="currentColor">reviewing</text>
<line x1="410" y1="92" x2="438" y2="92" stroke="currentColor" marker-end="url(#wf-arrow)"/>
<rect x="440" y="70" width="110" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="495" y="97" text-anchor="middle" fill="currentColor">fixing</text>
<path d="M495,70 C495,24 355,24 355,68" fill="none" stroke="currentColor" stroke-dasharray="5 4" marker-end="url(#wf-arrow)"/>
<text x="425" y="30" text-anchor="middle" fill="currentColor">loop until clean</text>
<line x1="550" y1="92" x2="578" y2="92" stroke="currentColor" marker-end="url(#wf-arrow)"/>
<rect x="580" y="70" width="120" height="44" rx="6" style="fill: var(--sl-color-accent-low); stroke: var(--sl-color-accent)"/>
<text x="640" y="97" text-anchor="middle" style="fill: var(--sl-color-text)">approval</text>
<text x="640" y="134" text-anchor="middle" fill="currentColor">human gate</text>
<line x1="640" y1="142" x2="640" y2="168" stroke="currentColor" marker-end="url(#wf-arrow)"/>
<rect x="580" y="170" width="120" height="44" rx="6" fill="none" stroke="currentColor"/>
<text x="640" y="197" text-anchor="middle" fill="currentColor">on_complete</text>
<text x="20" y="160" fill="currentColor">Each finished step leaves a context</text>
<text x="20" y="182" fill="currentColor">that later prompts can read.</text>
</svg>
<figcaption>A typical workflow: the steps share one checkout, a loop repeats review and fix, a gate waits for you, and on_complete lands the work.</figcaption>
</figure>

## Steps run in order, in one checkout

Each step runs one agent: the step's own, else the workflow's, else the project's default. That agent also decides how the step runs, headless or in a tmux session you can attach to; see [Agents](/reference/config/agents/). Just before the agent starts, Sakusen renders the step's prompt, filling in its placeholders from the task, the earlier steps and the git state. [Agents and sessions](/concepts/agents-and-sessions/) explains the two modes.

Every step works in the same checkout, so a later step sees the files an earlier one changed. With the default [`git.checkpoint_commits`](/reference/config/git/#checkpoint_commits), Sakusen commits a headless step's changes to the task branch when the step succeeds, so each step leaves a reviewable commit and an interrupted step never loses the work before it.

A step that fails stops the task at that step, with the worktree kept, after any retries its [retry policy](/reference/config/retry/) allows. A headless step that produces neither a result nor a code change counts as a failure, because an agent that did nothing has usually broken. From a failed task you can retry from the start or from a named step; see [Task statuses](/reference/task-statuses/#resets).

## Step context carries results forward

Each step's agent starts fresh: it does not inherit the conversation of the step before it. What passes forward is the step context, a piece of text Sakusen stores when a step finishes and that any later prompt reads with `{{steps.<name>.context}}`. You decide what each step sees by placing those placeholders in its prompt, so a reviewer can get the plan and the implementation notes without the full transcript of either.

The context comes from the first of these that exists:

- a value the agent publishes itself with the MCP `update_step_context` tool, which always wins;
- the agent's final result text, unless the step's `summarization_strategy` is `none`;
- under the default `summarize_chat` strategy, a summary of the step's chat written by the [summarizer](/reference/config/summarizer/) agent, which replaces the result text when the chat is long or the result is empty. The task shows `summarizing_step` while it runs, or `summarizing` in a one-step workflow. A failed summary is only a warning, and the step keeps its result text.

Contexts are read when a step launches. A step that has not run yet renders empty, a failed step's context is never visible, and a step that runs again has its earlier context cleared while it runs. For an interactive tmux step, the chat is summarized when you move the task on; with `require_context`, a summary that cannot be captured stops the task instead of passing an empty context on.

After the last step, the workflow's `summarizer_prompt` sees every step context and writes the task's own summary. In a one-step workflow, that step's context becomes the task summary. The placeholders and their exact formats are on [Template variables](/reference/template-variables/#steps); the strategies are on [Workflows](/reference/config/workflows/#summarization_strategy).

## Human gates pause the run where you choose

A step with [`human: true`](/reference/config/workflows/#human) still runs its agent and prompt. When the agent finishes, Sakusen takes the step's checkpoint commit and stops the task at `awaiting-approval`. Nothing else happens until you continue it with [`sakusen continue`](/reference/cli/continue/); the task then runs the next step, or finalizes if the gate was the last one. The gate's own step is not run again, and a paused task stays paused across a daemon restart.

This is how a workflow runs unattended up to the point you care about and no further. Because the gated step runs an agent, you usually give it a prompt such as "summarize the change for review", so that what you read at the gate is already written. An interactive tmux step is a different kind of pause: the task sits at `tmux` while you work with the agent, and moves on when the agent ends its turn or you advance it.

Gates are refused where nobody would be there to answer them. A loop step cannot be a `human: true` step, and the workflow a fanout runs for its children may contain no human gate.

## Loops repeat a range until it is done

A [`loop`](/reference/config/workflows/#loops) on a step makes the run jump back after that step completes: to the step named by `goto`, an earlier step or the step itself, and through the range again. It stops when its exit condition holds or after `max_iterations` passes. The exit condition reads the work itself: an earlier step's context is empty, its context contains a marker the agent was told to write, or a shell command you supply exits `0`, for example one that runs the tests.

`max_iterations` is required, so every loop ends. On the last pass, `on_max_iterations: continue` moves on to the next step without checking the condition, and `on_max_iterations: fail` checks it and fails the task if it still does not hold. Choose `fail` when reaching the cap means the work is not good enough to land.

Each pass re-runs every step in the range, a parallel group included in full, and `{{steps.<name>.context}}` always holds the latest pass. Sakusen keeps the record of every pass with the exit verdict, and the final task summary sees a digest of the passes of each looped step. Two loops may not overlap, and a loop range may not contain a fanout step.

## Parallel groups run several agents at once

A step with [`parallel`](/reference/config/workflows/#parallel-groups) is a group of branches that start together as headless agents and join before the next step. Typical uses are several reviewers looking at the same change from different angles, or the same prompt given to several agents to compare.

The group's `require` decides how many branches must succeed. With `all`, the first failure cancels the other branches, because the group can no longer succeed. With `any` or a count, a group whose branches share the worktree lets every branch finish, and an isolated group cancels the rest only once the threshold is out of reach. The group's context holds every branch's context in listing order, and each branch also keeps its own.

By default the branches share the task's worktree, which suits read-only work such as reviews. With `isolation: worktree`, each branch gets its own worktree and git branch forked from the task's current state, and its changes are committed there. Nothing is merged back into the task branch: a later step reads where each branch's work lives and decides what to keep, which is how a best-of-N workflow picks a winner.

## Fanout splits work into child tasks

When the pieces of a job deserve their own branch, their own run and their own merge, a [fanout](/reference/config/workflows/#fanout-steps) step turns them into child tasks. A fanout step runs no agent. It creates one child task per item, waits at `awaiting-children` until every child is finished, then goes back to `pending` and joins.

The items come from one of two places:

- an earlier step publishes them while it runs, with the MCP `publish_items` tool or [`sakusen publish-items`](/reference/cli/publish-items/), so an agent can decide how to split the work. A source step that finishes without publishing fails the task, unless the fanout sets `allow_empty`;
- the fanout declares `nodes` up front, each with the nodes it `needs`, which makes a dependency graph you can review in the config.

A child starts once every item or node it needs has completed, and one whose need failed never starts. Children are ordinary tasks: each runs the fanout's workflow in its own worktree, in the parent's project with the parent's track and priority, and shows up in your task list. With `merge: parent`, children branch from and merge into the parent's branch, so the parent's later steps work on the combined result. With `merge: base`, they land like any other task.

The join counts completed children against `require`, re-runs a failed child up to `retries` times, and leaves a context with one summary line per child. Because children run unattended, their workflow must run every step headless and contain no human gate. Children may fan out again, down to a depth of three.

Fanout trades the speed of a parallel group for durability. Each child is a full task with its own branch and merge, it survives a daemon restart like any task, and a failed child can be retried on its own.

## Dynamic workflows let an agent shape the run

A task does not have to name a workflow from your config. A task created with `workflow_yaml` through the MCP `create_task` tool carries its own definition, checked by the same rules as a named workflow; `validate_workflow` checks one without running it. See [MCP tools](/reference/mcp-tools/). The definition is stored under the name `dynamic:<id>`. It is hidden from the workflow list, and no other task or fanout can run it.

This suits an agent that plans: it can lay out the steps the task in hand needs rather than pick the closest named workflow. The definition stays editable with the MCP `update_task` tool. Before the task starts, the whole definition can be replaced, as long as its pins stay the same. Once it has started, every step that has started, and every step of a loop the task is inside, is frozen, as are the workflow-level fields. The steps after them can be changed, added or removed, and the run picks up the edit at the next step boundary. A task paused at a gate can have steps appended. A finished task's definition can no longer change.

## A task keeps the workflow it was created with

When a task is created, Sakusen stores a snapshot of its workflow, with `{{prompt.<name>}}` includes already expanded. The task runs that snapshot to the end. Editing `.sakusen.yml` or a prompt file changes only tasks created afterwards, and even removing the workflow does not break a task paused at a gate. A task that runs for an hour, or waits for you overnight, does not change shape halfway through.

A few things are deliberately read live instead. Agents are looked up by name in the current config at each run, so a fix to an agent's command reaches tasks already running, and an agent's environment, which may hold secrets, is never stored with the task. Track context, follow-up fields and `{{tasks.<id>.<field>}}` references are read when each step launches, so later steps see updates made during the run.

## The run ends with on_complete

Merging is not a step. After the last step, the task enters finalization. If the worktree holds no meaningful change, the task completes at once and its worktree is removed. Otherwise the [`on_complete`](/reference/config/workflows/#on_complete) action runs: commit the work to the task branch, also merge it into the target branch, or leave it uncommitted. The workflow's own value wins over the project's. A failed action leaves the task at `merge-failed` with its worktree and branch kept. When the action succeeds, the task summary is written last.

Keeping the landing out of the steps means the same workflow can merge in one project and stop at a commit in another, and the steps stay about the work itself. See [Git and merging](/reference/config/git/) for verify and conflict resolution, and [Task statuses](/reference/task-statuses/) for the statuses finalization passes through.

For every workflow and step key, see [Workflows](/reference/config/workflows/); for every placeholder a prompt can use, see [Template variables](/reference/template-variables/).

For recipes, see the guides to [loops](/guides/workflows/loops/), [human gates](/guides/workflows/human-gates/), [step context](/guides/workflows/step-context/), [fanout](/guides/workflows/fanout/), [dynamic workflows](/guides/workflows/dynamic-workflows/) and [best-of-N](/guides/workflows/best-of-n/).
