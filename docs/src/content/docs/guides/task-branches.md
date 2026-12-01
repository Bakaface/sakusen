---
title: Check out a task's branch
description: Free a task's branch so you can check it out in your own checkout, then hand it back to the task.
sidebar:
  order: 11
---

You want a task's branch in your own checkout, to read its work, run it or fix something by hand. Git checks a branch out in only one place at a time, and the task's worktree holds it. This guide frees the branch with `sakusen detach`, then hands it back with `sakusen attach-branch`.

## Before you start

- [Worktrees and branches](/concepts/worktrees-and-branches/) explains why each task has its own worktree and branch.
- The task must run in a worktree. A task created with `--no-worktree` has no branch to free.

## Free the branch

1. Find the task's branch. [`sakusen tasks`](/reference/cli/tasks/) with the task's ID prints it on the `Branch:` line, next to the worktree path on the `Worktree:` line:

   ```sh
   sakusen tasks 42
   ```

2. Make sure no agent is working on the task: detach a task that waits for you at `awaiting-approval`, or one that has ended at `completed`, `failed` or `merge-failed` with its worktree kept. Sakusen refuses to detach a task at `running`, `finalizing` or `resolving-conflicts`, among others.
3. Detach the branch:

   ```sh
   sakusen detach 42
   ```

   Sakusen puts the task's worktree on a detached HEAD and prints:

   ```text
   Branch detached from task #42 worktree
   ```

   The task's status does not change. The TUI marks the task `[detached]`.

4. In your own checkout, check out the branch from step 1:

   ```sh
   git checkout sakusen/42-add-login
   ```

5. Read, run or edit the work. Commit any change you want to keep on the branch.

## Hand the branch back

1. Commit or discard your changes in your checkout, so nothing stops git from switching branches there.
2. Reattach the branch:

   ```sh
   sakusen attach-branch 42
   ```

   Sakusen first checks out the repository's default branch in your main checkout, in case it still holds the task's branch. The default branch is the one `origin/HEAD` points to, else `main` or `master`. Then it checks the branch out in the task's worktree again and prints:

   ```text
   Branch reattached to task #42 worktree
   ```

3. Switch your checkout to another branch if the default branch isn't the one you want.
4. Carry on with the task. Commits you made on the branch are now in its worktree.

If Sakusen cannot switch your main checkout, for example because of uncommitted changes, it logs a warning and still tries the worktree. That fails while your checkout holds the branch, so switch your checkout off it yourself and run `sakusen attach-branch` again.

## Use the TUI instead

1. Select the task in the list.
2. Press `D` to detach its branch, or `A` to reattach it. See [TUI keys](/reference/tui-keys/) for when each key applies.

## When Sakusen refuses

Each command exits with an error that names the reason. Match it and act:

1. If it prints `task does not have a worktree`, the task runs in your project root, so its work is already in your checkout.
2. If `sakusen detach` prints `cannot detach while agent is active (status: <status>)`, wait until the task waits at `awaiting-approval` or ends, then detach.
3. If `sakusen detach` prints `worktree branch is already detached`, the branch is free already; check it out.
4. If `sakusen attach-branch` prints `worktree branch is not detached`, the worktree already has its branch, so there is nothing to hand back.

## Related

- [`sakusen detach`](/reference/cli/detach/)
- [`sakusen attach-branch`](/reference/cli/attach-branch/)
- [Worktrees and branches](/concepts/worktrees-and-branches/)
- [Task statuses](/reference/task-statuses/)
- [TUI keys](/reference/tui-keys/)
- [Merging guide](/guides/merging/)
