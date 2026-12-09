---
name: route-task
description: >
  Pick the Sakusen workflow for an ask and create the task: read the project's own workflow
  list, decide tier (size, decomposability) and gate (how the change must land, irreversible
  side effects), then shape the run with the lightest customisation that fits - a named
  workflow as-is, a per-task workflow_overlay that injects step-specific context with
  prompt_append, a heavier overlay, or a dynamic workflow from scratch. Use whenever a
  session is asked to "create a Sakusen task", "send this to sakusen", "route this to
  project X", "have an agent do X in that repo", "spawn sakusen tasks", "which workflow
  should this use", or hands work to a background agent in a Sakusen project, even without
  naming Sakusen or a workflow. Do NOT use for editing .sakusen.yml or authoring named
  workflows (use sakusen-configurer), or for checking on or continuing an existing task.
---

# Route task

The project's `.sakusen.yml` defines which workflows exist, and each workflow's description says what it is for ("Pick for… / Pick when…"). Read them every time instead of relying on a remembered catalogue, because the set differs per project and changes.

## Policy

- **Maximum automation is the default.** A human gate needs a reason from the gate axis below, never "to be safe", because an unneeded gate parks the task until someone notices.
- **Ask, don't escalate.** If the outcome, target or definition of done is unclear in a way that would change the result, ask one question before creating the task. Never pick a heavier workflow just to get its interview step.
- **A follow-up on an open PR lands on that PR's branch.** Create it with both `follow_up_of: <task that opened the PR>` and `target_branch: <PR branch>` on an auto-merge workflow: Sakusen branches from the PR branch, merges back and pushes, so the PR updates. Bring the local branch level with origin first (`git fetch origin <branch>:<branch>`), or the push is rejected. Before reporting, check that the created task's `target_branch` is the PR branch (the returned TaskInfo, or `Target:` in `sakusen tasks <id>`), and fix it if not. For a PR no Sakusen task opened, use `target_branch: <PR branch>` and push it yourself.
- **Never edit `.sakusen.yml` from this skill.** Per-task needs go in the task (input, overlay, dynamic workflow); a recurring need is a proposal for the user (step 6).

## Steps

1. **Target.** Name the project and its absolute repo root. Note how changes there land: auto-merge to a branch, or only through a reviewed PR (then prefer the workflows that open a PR). A repo with no remote can't use a workflow whose last step opens a PR.
2. **Spec.** Apply "Ask, don't escalate".
3. **List.** `list_workflows(project_path=<root>)`. Read every description and step list, and honour the pinned fields it shows (input, worktree, target).
4. **Choose a workflow on two separate axes.**
   - **Tier**, from the size and decomposability of the change, not of the project: single pass → plan, implement, review → interview first → multi-unit. Take the lightest tier whose "Pick when" fits.
   - **Gate**, from how changes must land (step 1), plus irreversible external side effects (deploys, sends, payments, migrations on shared data), which earn a human gate anywhere. An explicit ask from the user wins either axis.
5. **Shape the run.** Climb only as far as the task needs:
   1. **Named workflow as-is.** Task-wide context goes in `input`, which every step already sees. This is the default.
   2. **Named workflow plus `workflow_overlay` with `prompt_append`**, when context belongs to particular steps: acceptance checks for the review step, constraints for implement, a verification command for test. Encourage this whenever such context exists, because the step gets it at the moment it acts, instead of it being buried in an input that every step reads.
   3. **Heavier overlay** (`patch` of other fields, `remove`, `insert`), when the tier fits but a step is missing, redundant or wrong for this task.
   4. **Dynamic workflow** (`workflow_yaml` instead of `workflow`), only when no listed workflow has the right structure. Call `validate_workflow` on the YAML before `create_task`.

   The overlay has the shape of a workflow's `overlay:` in `.sakusen.yml`, keyed by the step names from the listing:

   ```yaml
   patch:
     review:
       prompt_append: Reject the change if the migration is not reversible.
   insert:
     - after: implement
       step:
         name: benchmark
         prompt: Run `cargo bench -p store` and report regressions over 5%.
   ```

   Rungs 2-4 must keep what the gate axis requires: never remove or bypass a human step, a PR-opening step or a review step the gate called for, and reproduce them in a dynamic workflow. Overlays add and refine; they don't strip gates.
6. **No good fit.** When you reach rung 4, or the project lacks the workflow the axes call for, still create the task if a dynamic workflow serves this one ask, and tell the user which named workflow (name, step outline, why the existing ones miss) would cover it next time. The user decides whether to add it.
7. **Create.** `create_task` with:
   - `project_path`: the absolute repo root, always.
   - `workflow` (or `workflow_yaml`), plus `workflow_overlay` for rungs 2-3.
   - `slug`: two to four plain words, kebab case, at most 24 characters. `title`: what the task does. Neither carries an item ID: they name the branch, worktree and sessions.
   - `input`: the brief, self-contained (the agent sees none of this conversation), ending with one line `Routed: <workflow>[ + overlay (<steps>) | dynamic] — <the axis or reason that decided it>`.
   - `follow_up_of` and `target_branch: <PR branch>`, for a follow-up on an open PR.
   - `wait_for_ready: true`, so the report has the branch.
8. **Report and track.** Report the task ID, workflow, the Routed line, and whether a human step waits on the user. Track completion with `sakusen wait <task-id>` as a background shell command; it exits when the task is `completed`, `failed`, `merge-failed` or `merge-blocked`. `wait_for_task_status` does the same but blocks the turn.

## Gotchas

- The overlay is fixed at creation: `update_task` can't edit it, and `continue_task` with a `workflow` runs that workflow without it, so restate the overlay's context in the continue `prompt` if it still matters. A retry keeps it, because it runs the stored snapshot. To add instructions to a step later, set its step context with `update_task`'s `step_context` (step name to text, appended to that step's prompt at each launch); it is rejected for the step currently running.
- A task overlay applies on top of the project's own overlay of that workflow; `prompt_append` texts stack (base, project, task).
- An overlay that names a step the workflow lacks is rejected at create, so take step names from `list_workflows`, not from memory.
