---
title: Merging
description: Choose how a finished task lands, check it before it merges, and recover when a merge is blocked or fails.
sidebar:
  order: 12
---

You want each finished task to land on the right branch on its own, only when it passes your checks, and to know what to do when it can't. This guide sets the landing action and its target, adds a check and a conflict resolver, and recovers from a blocked, failed or unwanted merge.

## Before you start

- [Your first task](/start/first-task/) shows a task merging into `main`.
- [Worktrees and branches](/concepts/worktrees-and-branches/) explains the task branch and how it lands on its target.

## Choose what happens when a task finishes

1. Set the project's [`on_complete`](/reference/config/#on_complete) in `.sakusen.yml`. `merge` commits the work to the task branch and merges it into the target branch. `commit`, the default, only commits it to the task branch. `none` leaves the changes uncommitted in the worktree.
2. Give a workflow its own [`on_complete`](/reference/config/workflows/#on_complete) when its tasks should land differently. The workflow's value wins over the project's. Here `implement` tasks merge and `spike` tasks stay on their branch:

   ```yaml sakusen-config
   on_complete: merge
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   workflows:
     - name: implement
       steps:
         - name: implementing
           prompt: "{{task.input}}"
     - name: spike
       on_complete: commit
       steps:
         - name: exploring
           prompt: "Try out this idea and leave the result on the branch: {{task.input}}"
   ```

3. Commit `.sakusen.yml`, so your main checkout is clean when a merge runs.

After a merge lands, Sakusen removes the task's worktree and branch. After a `commit`, both stay, so you can inspect or merge the branch yourself.

## Land a task on another branch

A merge lands on [`git.base_branch`](/reference/config/git/#base_branch), `main` unless you set it. To land elsewhere:

1. For every task in the project, set the base branch:

   ```yaml
   git:
     base_branch: develop
   ```

2. For one task, name its target when you create it:

   ```sh
   sakusen create --target release "Fix the date parsing bug"
   ```

3. For every task of a workflow, pin [`target`](/reference/config/workflows/#target):

   ```yaml
   workflows:
     - name: release-fixes
       target: release
       steps:
         - name: fixing
           prompt: "{{task.input}}"
   ```

The checkout that has the target branch checked out must be clean when the merge runs. A target branch that no checkout holds, other than the base branch, is fast-forwarded directly.

## Check the work before it merges

1. Set [`git.verify_command`](/reference/config/git/#verify_command) to the command that must pass. It runs in the task's worktree after the final commit and before the merge, and runs again if the merge has to rebase the branch onto a target that moved:

   ```yaml sakusen-config
   on_complete: merge
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   git:
     verify_command: cargo test
     verify_timeout: 30m
     verify_retries: 1

   workflows:
     - name: implement
       steps:
         - name: implementing
           prompt: "{{task.input}}"
   ```

   [`verify_timeout`](/reference/config/git/#verify_timeout) caps one run, and [`verify_retries`](/reference/config/git/#verify_retries) re-runs a check that exits non-zero before the failure stands; a timed-out check is not re-run. The check runs only for `on_complete: merge`.

2. Choose what a failure does with [`git.verify_on_failure`](/reference/config/git/#verify_on_failure). With the default, `block`, the merge is cancelled and the task becomes `merge-failed` with its worktree and branch kept. `ignore` merges anyway and records a verify note. `fix_task` merges anyway and also creates a task to fix the failure, or adds the failure to the fix task already open.
3. When a check fails, read the error with `sakusen tasks <id>`: its `Error:` line names the command and the tail of its output. The full output of every run is in `.sakusen/logs/<id>/verify.log` in your project.

## Let an agent resolve merge conflicts

When the target branch has moved on since the task started, Sakusen rebases the task branch onto it. If the rebase stops on conflicts, a headless agent resolves them in the task's worktree while the task shows `resolving-conflicts`. This is on by default; the steps below change who resolves and how.

1. Pick the agent with [`merge_conflicts.agent`](/reference/config/git/#agent). It must be a headless agent. Without it, Sakusen uses the workflow's agent, then `default_agent`, then `claude`:

   ```yaml sakusen-config
   on_complete: merge
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'
     resolver:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'

   merge_conflicts:
     agent: resolver
     timeout: 20m
     prompt: |
       Resolve the conflict markers in these files, left by rebasing `{{task.branch}}` onto `{{git.target_branch}}`:

       {{conflict.files}}

       Stage each resolved file with `git add`. Do not commit.

   workflows:
     - name: implement
       steps:
         - name: implementing
           prompt: "{{task.input}}"
   ```

2. Give the resolver more time with [`merge_conflicts.timeout`](/reference/config/git/#timeout), `10m` by default.
3. Replace its instructions with [`merge_conflicts.prompt`](/reference/config/git/#prompt). `{{conflict.files}}` lists the conflicted files.

If the resolver fails, times out or leaves a file conflicted, Sakusen aborts the rebase, leaves the target branch untouched and marks the task `merge-failed`.

## Unblock a waiting merge

A task shows `merge-blocked` while the checkout that holds its target branch has uncommitted changes, untracked files included. A task that merges into the base branch is also blocked while your main checkout is on another branch. Sakusen never cleans or switches the checkout for you.

1. Run `sakusen tasks <id>` and read the `Error:` line. It names the blocking paths or the branch the checkout is on.
2. Commit, stash or remove those changes, or check the target branch out again.
3. Wait. Sakusen checks again every 10 seconds and merges as soon as the checkout is clean.

To stop files you always leave around from blocking a merge, list them in [`merge.ignore_paths`](/reference/config/git/#ignore_paths). To give up after a while instead of waiting forever, set [`merge.clean_target_timeout`](/reference/config/git/#clean_target_timeout); the task then becomes `merge-failed`.

```yaml
merge:
  clean_target_timeout: 30m
  ignore_paths:
    - "scratch/**"
```

## Retry a failed merge

A task at `merge-failed` keeps its worktree and branch, so you can fix the cause and merge again without re-running any step.

1. Run `sakusen tasks <id>` and read the `Error:` line to find the cause: a failed check, a conflict the resolver could not settle, or a checkout that stayed dirty.
2. Fix the cause, for example the test setup the check depends on, or the changes left in your checkout.
3. Retry only the merge:

   ```sh
   sakusen retry-merge <id>
   ```

   ```text
   Task #<id> retrying merge
   ```

   Sakusen runs finalization again: the check, the merge with its rebase and conflict handling, the summary and the cleanup. No workflow step runs again.
4. Wait for the outcome with `sakusen wait <id>`. The task ends `completed`, or `merge-failed` again with the new error and its worktree kept.

`sakusen retry-merge` accepts only a `merge-failed` task. An agent can do the same with the [`retry_merge`](/reference/mcp-tools/#retry_merge) MCP tool.

## Undo a landed task

1. In your main checkout, check out the branch the task merged into. The revert commits go on whichever branch that checkout has checked out.
2. Revert the task:

   ```sh
   sakusen revert <id>
   ```

   ```text
   Task #<id> reverted
   ```

   Sakusen runs `git revert --no-edit` for each commit the task recorded, newest first, so a task that merged more than once is undone in full. The task keeps its status.

`sakusen revert` needs a finished task with recorded commits; a task that recorded no commits fails with `no commits found for this task`. If a revert conflicts with later work, the command fails at that commit and the reverts before it stay.

## Related

- [Git and merging reference](/reference/config/git/)
- [`on_complete`](/reference/config/#on_complete)
- [Task statuses](/reference/task-statuses/)
- [`sakusen retry-merge`](/reference/cli/retry-merge/)
- [`sakusen revert`](/reference/cli/revert/)
- [Worktrees and branches](/concepts/worktrees-and-branches/)
- [Worktrees guide](/guides/worktrees/)
- [Check out a task's branch](/guides/task-branches/)
- [Troubleshooting guide](/guides/troubleshooting/)
