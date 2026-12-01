---
title: Tasks and lifecycle
description: What a task is, why it moves through its statuses, and how resets bring it back.
sidebar:
  order: 2
---

A task is one piece of work you hand to Sakusen. From creation to its end it holds exactly one status. The status tells you who acts next: the daemon, an agent, or you.

## What a task is

A task starts from your input, the text that becomes the agent's prompt. It also carries these:

- **A workflow.** The workflow's definition is stored when you create the task, so a later edit to `.sakusen.yml` reaches only new tasks.
- **A priority.** The priority orders the queue of tasks that are ready to start.
- **Blockers.** A task with blockers starts only after every blocker is `completed`.
- **A branch.** The task's work lives on this branch until finalization lands it.

The title and slug name the task in lists, logs and branch names. [Workflows and steps](/concepts/workflows-and-steps/) explains what the workflow does, and [Worktrees and branches](/concepts/worktrees-and-branches/) explains the branch.

The daemon owns the status, and every status write it makes goes through one rule set. A status can move only to the statuses that rule set allows. A few operations are resets: they move a task outside those rules on purpose. Retry is one of them.

## The state diagram

<figure>
<svg class="sakusen-diagram" role="img" aria-labelledby="lc-title" viewBox="0 0 770 640" width="100%" xmlns="http://www.w3.org/2000/svg" font-family="inherit" font-size="14">
<title id="lc-title">Task status transitions: init and pending lead into the active statuses, which include the finalization phase; every active status may end in any terminal status; dashed resets return a task to pending</title>
<defs><marker id="lc-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="currentColor"/></marker></defs>
<rect x="165" y="20" width="580" height="410" rx="10" fill="none" style="stroke: var(--sl-color-gray-4)"/>
<text x="178" y="40" style="fill: var(--sl-color-gray-2)">active</text>
<rect x="370" y="230" width="365" height="180" rx="8" style="fill: var(--sl-color-accent-low); stroke: var(--sl-color-accent)"/>
<text x="385" y="251" style="fill: var(--sl-color-text)">finalization phase</text>
<rect x="165" y="465" width="580" height="90" rx="10" fill="none" style="stroke: var(--sl-color-gray-4)"/>
<text x="178" y="485" style="fill: var(--sl-color-gray-2)">terminal</text>
<rect x="20" y="20" width="110" height="40" rx="6" fill="none" stroke="currentColor"/>
<text x="75" y="45" text-anchor="middle" fill="currentColor">init</text>
<rect x="20" y="150" width="110" height="40" rx="6" fill="none" stroke="currentColor"/>
<text x="75" y="175" text-anchor="middle" fill="currentColor">pending</text>
<rect x="190" y="50" width="120" height="40" rx="6" fill="none" stroke="currentColor"/>
<text x="250" y="75" text-anchor="middle" fill="currentColor">tmux</text>
<rect x="190" y="150" width="120" height="40" rx="6" fill="none" stroke="currentColor"/>
<text x="250" y="175" text-anchor="middle" fill="currentColor">running</text>
<rect x="360" y="150" width="160" height="40" rx="6" fill="none" stroke="currentColor"/>
<text x="440" y="175" text-anchor="middle" fill="currentColor">awaiting-approval</text>
<rect x="185" y="250" width="150" height="40" rx="6" fill="none" stroke="currentColor"/>
<text x="260" y="275" text-anchor="middle" fill="currentColor">awaiting-children</text>
<rect x="385" y="262" width="165" height="36" rx="6" style="fill: var(--sl-color-bg); stroke: var(--sl-color-text)"/>
<text x="467" y="285" text-anchor="middle" style="fill: var(--sl-color-text)">summarizing</text>
<rect x="560" y="262" width="165" height="36" rx="6" style="fill: var(--sl-color-bg); stroke: var(--sl-color-text)"/>
<text x="642" y="285" text-anchor="middle" style="fill: var(--sl-color-text)">summarizing_step</text>
<rect x="385" y="310" width="165" height="36" rx="6" style="fill: var(--sl-color-bg); stroke: var(--sl-color-text)"/>
<text x="467" y="333" text-anchor="middle" style="fill: var(--sl-color-text)">merge-blocked</text>
<rect x="560" y="310" width="165" height="36" rx="6" style="fill: var(--sl-color-bg); stroke: var(--sl-color-text)"/>
<text x="642" y="333" text-anchor="middle" style="fill: var(--sl-color-text)">resolving-conflicts</text>
<rect x="385" y="358" width="165" height="36" rx="6" style="fill: var(--sl-color-bg); stroke: var(--sl-color-text)"/>
<text x="467" y="381" text-anchor="middle" style="fill: var(--sl-color-text)">finalizing</text>
<text x="642" y="373" text-anchor="middle" style="fill: var(--sl-color-text)">each may move to</text>
<text x="642" y="391" text-anchor="middle" style="fill: var(--sl-color-text)">any of the others</text>
<rect x="190" y="495" width="120" height="40" rx="6" fill="none" stroke="currentColor"/>
<text x="250" y="520" text-anchor="middle" fill="currentColor">failed</text>
<rect x="385" y="495" width="165" height="40" rx="6" fill="none" stroke="currentColor"/>
<text x="467" y="520" text-anchor="middle" fill="currentColor">merge-failed</text>
<rect x="590" y="495" width="130" height="40" rx="6" fill="none" stroke="currentColor"/>
<text x="655" y="520" text-anchor="middle" fill="currentColor">completed</text>
<g fill="none" stroke="currentColor">
<line x1="75" y1="60" x2="75" y2="150" marker-end="url(#lc-arrow)"/>
<line x1="130" y1="40" x2="190" y2="65" marker-end="url(#lc-arrow)"/>
<path d="M20,40 H12 V525 H190" marker-end="url(#lc-arrow)"/>
<path d="M20,170 H12"/>
<line x1="130" y1="170" x2="190" y2="170" marker-end="url(#lc-arrow)"/>
<line x1="250" y1="90" x2="250" y2="150" marker-start="url(#lc-arrow)" marker-end="url(#lc-arrow)"/>
<line x1="310" y1="170" x2="360" y2="170" marker-start="url(#lc-arrow)" marker-end="url(#lc-arrow)"/>
<line x1="250" y1="190" x2="250" y2="250" marker-end="url(#lc-arrow)"/>
<path d="M185,270 H120 V190" marker-end="url(#lc-arrow)"/>
<line x1="300" y1="190" x2="370" y2="240" marker-start="url(#lc-arrow)" marker-end="url(#lc-arrow)"/>
<line x1="440" y1="190" x2="440" y2="230" marker-start="url(#lc-arrow)" marker-end="url(#lc-arrow)"/>
<path d="M310,70 H650 V230" marker-start="url(#lc-arrow)" marker-end="url(#lc-arrow)"/>
<line x1="335" y1="270" x2="370" y2="270" marker-start="url(#lc-arrow)" marker-end="url(#lc-arrow)"/>
<line x1="340" y1="430" x2="340" y2="465" marker-end="url(#lc-arrow)"/>
<line x1="467" y1="495" x2="467" y2="394" marker-end="url(#lc-arrow)"/>
<path d="M467,535 V580 H755 V35 H250 V50" marker-end="url(#lc-arrow)"/>
<path d="M655,535 V580"/>
<line x1="70" y1="330" x2="70" y2="190" stroke-dasharray="6 4" marker-end="url(#lc-arrow)"/>
</g>
<text x="348" y="453" fill="currentColor">any → any</text>
<text x="475" y="453" fill="currentColor">retry-merge</text>
<text x="600" y="598" text-anchor="middle" fill="currentColor">continue with no workflow</text>
<text x="80" y="350" text-anchor="middle" fill="currentColor">retry, continue,</text>
<text x="80" y="368" text-anchor="middle" fill="currentColor">auto retry,</text>
<text x="80" y="386" text-anchor="middle" fill="currentColor">restart recovery</text>
<line x1="20" y1="625" x2="60" y2="625" stroke="currentColor"/>
<text x="68" y="630" fill="currentColor">status move</text>
<line x1="190" y1="625" x2="230" y2="625" stroke="currentColor" stroke-dasharray="6 4"/>
<text x="238" y="630" fill="currentColor">reset</text>
</svg>
<figcaption>Solid arrows are the moves an ordinary status write allows; a double-headed arrow is a move in both directions. An arrow to or from a box applies to every status inside it. The dashed arrow is a reset.</figcaption>
</figure>

The statuses fall into four groups. `init` and `pending` wait to start. The active statuses are claimed by the daemon, and they include the five statuses of the finalization phase. `completed`, `failed` and `merge-failed` are terminal.

## Creation: `init`

Every new task begins in `init`. Your create call returns straight away. The daemon then asks the summarizer for a title and a slug, unless you gave them, and claims the task's branch. Only then does the task move to `pending`. The work happens after the call returns, so a slow summarizer never makes `create` slow.

A direct tmux task skips refinement and keeps the title it has. Its session starts and it moves from `init` to `tmux`. If the session cannot be set up, the task moves to `failed` with the reason.

## Queueing: `pending`

A `pending` task waits until it may start. It is claimable only when two things hold: its not-before time, if it has one, has passed, and every blocker is `completed`. A blocker that ends in `merge-failed` does not fail its dependents. They stay `pending` until you land or retry that merge, and the task record explains why they are waiting.

Among claimable tasks, priority decides the order, and creation order breaks ties. One more gate applies to a task that runs without a worktree when its workflow sets `exclusive_workdir`. That task waits while another active no-worktree task of the same project holds the checkout.

Claiming a task moves it to `running`. If every worker slot is in use, the claimed task is queued: its status already reads `running`, but its step does not launch until a slot frees. [`sakusen start`](/reference/cli/start/) claims a `pending` task by hand and skips the blockers, the not-before time and the workdir gate. The worker cap still holds.

## Running and pausing

While a task is `running`, an agent works through the workflow's steps. When a step's transcript is summarized into its context, the task shows `summarizing_step` for that moment and then returns to `running`. A one-step workflow shows `summarizing` instead.

A task pauses in three ways, and each has its own status. The status tells you who must act next:

- **`awaiting-approval`.** The task reached the end of a `human: true` step. It waits for you to continue it. Continuing runs the next step, or starts finalization after the last one.
- **`tmux`.** The step runs in an interactive tmux session, which you attach to and work in. The task moves on when that session's step ends.
- **`awaiting-children`.** A fanout step created child tasks and waits for them. The parent holds no worker slot while it waits. When its children are done, it goes back to `pending` and re-enters its step through the normal queue.

## Effective status of tmux tasks

A `tmux` task can be waiting for you, or it can be an agent at work in a session. The stored status cannot tell these apart, so every task record also carries an effective status:

- A `tmux` task paused at a `human: true` step reads `awaiting-approval`.
- A direct tmux task with no workflow also reads `awaiting-approval`.
- Any other `tmux` task reads `running`.
- Every other status reads as itself.

The `human` flag is read from your project's current configuration. If you edit it, the effective status of a paused task changes with it. The TUI shows the effective status, and the MCP `list_tasks` status filter matches either value.

## The finalization phase

When the last step succeeds, the task enters the finalization phase. This is where its work leaves the worktree: the `on_complete` action runs (verify, commit, merge or push), and then the final summary.

The phase has five statuses so that you can see why it is taking time:

- **`finalizing`** is the default while the action runs.
- **`summarizing`** is shown while the final summary is generated.
- **`summarizing_step`** is shown while a step's transcript is summarized.
- **`merge-blocked`** means the merge waits for the target checkout to be clean and on the target branch. The task's error message names the paths in the way. Sakusen never stashes, resets or switches your checkout to get past this; it waits for you.
- **`resolving-conflicts`** means an agent is rebasing the task branch to resolve conflicts with the target.

A phase status may move to any active status or any terminal status. So the diagram shows the phase as one group: a move into or out of the box applies to every status inside it.

A worktree task whose checkout holds no meaningful change skips the phase. Its worktree and branch are removed and it moves straight to `completed`.

## Terminal statuses

A task ends in one of three statuses. Each says something different about your work:

- **`completed`.** The steps succeeded and the `on_complete` action succeeded.
- **`failed`.** A step failed, you stopped the task, or one of its blockers failed. A stopped task keeps its work.
- **`merge-failed`.** The steps succeeded, but verify or the merge did not. The worktree and the branch are kept, so nothing is lost. [`sakusen retry-merge`](/reference/cli/retry-merge/) moves the task back to `finalizing` without running any step again.

A terminal task leaves its status only by a reset, with two exceptions. Continuing a `completed` or `merge-failed` task with no workflow moves it to `tmux` and opens a new interactive session. A `merge-failed` task also moves to `finalizing` when you retry its merge.

## Resets

A reset moves a task to `pending` outside the ordinary rules, because something outside the run decided the task should go again:

- **Retry** ([`sakusen retry`](/reference/cli/retry/)) works from any status and stops a live run first. The task restarts at its first step, or at the step you name.
- **Continue** ([`sakusen continue`](/reference/cli/continue/)) with a workflow restarts a terminal task at that workflow's first step. With no workflow it restarts a `failed` task at the step that failed and drops the earlier step contexts.
- **Automatic retry** puts a `running` task whose step failed back to `pending` at the same step, with a not-before time. The [retry settings](/reference/config/retry/) decide when this happens.
- **Restart recovery** happens when the daemon starts. A task left in `running` or `summarizing_step` goes back to `pending` at the same step. A task left in `init` also goes back to `pending`, keeping the title and slug it had. A task left in `finalizing`, `summarizing`, `merge-blocked` or `resolving-conflicts` runs its finalization again without repeating any step. A clean shutdown returns its running tasks to `pending` in the same way.

When a task fails, the failure spreads to the tasks that wait on it. Every `pending` or `init` task blocked by it, directly or through other blockers, moves to `failed` with the error `blocker task #<id> failed`. This follows the ordinary rules, since `init` and `pending` may always move to `failed`. Tasks that are already running are left alone.

## Where to look things up

- [Task statuses](/reference/task-statuses/) lists every status, its TUI label, the transition table and the reset table.
- [`sakusen wait`](/reference/cli/wait/) waits for a task to reach a status.
- [Retry](/reference/config/retry/) and [Notify](/reference/config/notify/) configure automatic retries and the notifications that some status changes send.
- The [Chaining tasks](/guides/chaining-tasks/), [Merging](/guides/merging/) and [Troubleshooting](/guides/troubleshooting/) guides give recipes for building on tasks, landing them and fixing failures.
