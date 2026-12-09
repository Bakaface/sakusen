---
title: Worktrees and branches
description: Why each task works in its own git worktree and branch, and how that branch lands on its target.
sidebar:
  order: 5
---

Each task does its work in a separate git worktree on its own branch. Agents edit files there, not in your checkout, and when the task finishes, its result is a branch you can review, keep or merge. This page explains where that branch comes from, how the worktree is prepared, and how the work gets back to the branch you care about.

## Why a worktree per task

An agent running in your main checkout would compete with you for the same files, and two agents would compete with each other. A [git worktree](https://git-scm.com/docs/git-worktree) gives each task its own copy of the files and its own branch, while sharing the repository's history. So you can keep editing, several tasks can run at once, and nothing a task does reaches your checkout until it merges.

Each task's work also stays on one branch. With [`git.checkpoint_commits`](/reference/config/git/#checkpoint_commits) on, a worktree task commits its tree after each headless step that changed something, so you can follow the history of the run. When the task commits or merges, those checkpoint commits are folded into one final commit. You review a single change per task, and you can inspect it with ordinary git tools before it lands.

## Where worktrees live

Worktrees live inside your project, under `.sakusen/worktrees/`. Each one is a directory named after its branch, with every `/` replaced by `-`. The task records the path, so you can `cd` there, run the tests or open an editor. [Files and paths](/reference/files-and-paths/#project-state) lists the exact layout.

Git checks a branch out in only one place at a time. If you want the task's branch in your main checkout, [`sakusen detach`](/reference/cli/detach/) puts the task's worktree on a detached HEAD to free the branch, and [`sakusen attach-branch`](/reference/cli/attach-branch/) puts it back.

## Naming the branch

The branch name comes from a template. The project default is [`git.branch_template`](/reference/config/git/#branch_template), `sakusen/{{task_id}}-{{task_slug}}` unless you change it. The slug comes from the task's title, so branch names stay readable. If another live task already holds that slug, Sakusen adds a numbered suffix, so two tasks with the same title still get distinct branches and worktrees.

A task can bring its own template. `--branch` on [`sakusen create`](/reference/cli/create/), or a workflow or routine `branch` pin, replaces the project template for that task. A pin like this is how a recurring job reuses a branch name you choose. If a branch with that name already exists, the worktree is added on it as it is, keeping its commits.

To work on an existing branch instead of a new one, use `--checkout` or a workflow's [`checkout`](/reference/config/workflows/#checkout) pin. Sakusen checks that branch out in the task's worktree, fetching it from `origin` when it is not local. Because you named the branch yourself, Sakusen never deletes it. A branch template and a checkout cannot both be set on one task.

## Where a branch starts and where it lands

Every worktree task has a target branch: the branch its worktree starts from and the branch an `on_complete: merge` lands on. Unless the task names one, the target is [`git.base_branch`](/reference/config/git/#base_branch), and when that is unset it is `main`. Sakusen does not look at your repository's default branch to pick it. A task names its own target with `--target` on `sakusen create` or a workflow's [`target`](/reference/config/workflows/#target) pin.

So a task branch starts from the same branch it later merges into, and the merge is usually a small step forward.

## Making the worktree feel like your checkout

A fresh worktree holds only what git tracks. Anything git ignores is missing: `.env` files, local credentials, installed dependencies, build caches. An agent that cannot build or run the tests does poor work. Worktree parity is how you close that gap, and you configure it once in `.sakusen.yml` rather than in every prompt.

Sakusen fills each worktree in two stages before the first step runs:

- **Sync paths.** [`worktree-sync-paths`](/reference/config/#worktree-sync-paths) copies or hard-links named files and directories from your project root into the worktree. A copy suits a file the task may change, such as a local `.env`. A link suits a large directory the task should share with you rather than duplicate. Syncing is one-way and happens again on every run, so the worktree always picks up your current version. A source that does not exist is skipped, and a failed entry is logged as a warning without stopping the task.
- **Setup commands.** [`worktree-setup-command`](/reference/config/#worktree-setup-command) and [`worktree-setup-commands`](/reference/config/#worktree-setup-commands) run after the sync. They run in your project root, with `{{worktree_path}}` replaced by the worktree's path, which suits commands like `npm ci --prefix {{worktree_path}}`. A failing setup command fails the task and keeps the worktree, because an agent in a half-prepared tree would produce misleading results.

A workflow can set its own sync paths and setup commands for its tasks, replacing the project's.

## Finishing: commit, merge or leave

When every step has succeeded, the task's `on_complete` action decides what happens to the worktree. It comes from the workflow, then the project; see [`on_complete`](/reference/config/#on_complete). [Tasks and lifecycle](/concepts/tasks-and-lifecycle/) explains the statuses a task shows while it runs.

- `none` leaves the changes in the worktree as the agent left them.
- `commit` makes the final commit on the task branch and keeps the worktree and branch, so the work waits for you to review it.
- `merge` commits, then lands the branch on its target, then removes the worktree and the branch.

A worktree task that changed nothing skips this. It completes at once, and its worktree and branch are removed.

## How a merge lands

A merge never touches your work. Sakusen never stashes, resets, discards or switches branches in your checkout. It only fast-forwards the target, so the history stays linear and each task appears as its own commit on the target.

Before landing, Sakusen runs [`git.verify_command`](/reference/config/git/#verify_command), if you set one, in the task's worktree on the commit that is about to land. A failure stops the merge unless [`verify_on_failure`](/reference/config/git/#verify_on_failure) says otherwise.

Next, the target must be ready. When the target branch is checked out in your main checkout, or in a plain git worktree of yours, that checkout must have no uncommitted changes, untracked files included, before Sakusen fast-forwards it with `git merge --ff-only`. If it has changes, the task waits in `merge-blocked`, and its error message lists the paths in the way. It checks again every ten seconds and lands as soon as the checkout is clean. If the main checkout has another branch checked out instead of the target, the task waits the same way. It waits indefinitely unless you set [`merge.clean_target_timeout`](/reference/config/git/#clean_target_timeout). Paths in [`merge.ignore_paths`](/reference/config/git/#ignore_paths) do not count as changes. If the target branch no longer exists, the merge fails at once, because waiting will not bring it back. A target branch that no checkout holds, other than the base branch, lands by moving its ref directly, with no checkout involved.

If the target moved on since the task branched, a fast-forward is no longer possible. Sakusen then rebases the task branch onto the target inside the task's worktree, and runs the verify command again on the new commit, since that is now the commit that will land. When the rebase stops on conflicts, the task moves to `resolving-conflicts`. A headless resolver agent, set by [`merge_conflicts`](/reference/config/git/#merge_conflicts), then fixes the conflicted files in the worktree, and the rebase continues. Conflicts are always resolved on the task's side, never in your target. After three counted attempts, the merge gives up.

After a merge into your main checkout, Sakusen pushes the target to `origin` when the repository has an `origin` remote and [`git.push_after_merge`](/reference/config/git/#push_after_merge) is on. The push is never forced, and a failed push is logged without failing the task, because the merge has already landed locally.

## When a merge fails

A failed verify under the default `verify_on_failure: block`, a conflict the resolver could not fix, a timed-out wait or a vanished target branch ends the task in `merge-failed`. Its worktree and branch are kept, so nothing the agent produced is lost, and you can inspect it, fix it by hand, or clean up what was in the way. [`sakusen retry-merge`](/reference/cli/retry-merge/) then runs finalization again without re-running any step. If you removed the worktree directory, it is recreated from the kept branch. [Task statuses](/reference/task-statuses/) shows where `merge-blocked`, `resolving-conflicts` and `merge-failed` sit in the lifecycle.

## Tasks without a worktree

Some work does not need isolation, such as a question about the code or a review that writes nothing. A task created with `--no-worktree`, or from a workflow that pins [`worktree: false`](/reference/config/workflows/#worktree), runs in your project root. It gets no branch, no sync paths and no setup commands, and it commits and merges nothing. An `on_complete: merge` is skipped, and the task's summary notes that its changes are left uncommitted in your working tree. Because such a task works in your files directly, use it only where that is what you want.

## Follow-ups and fanout children

A task that builds on another task's work needs that work in its starting point, even before it reaches the base branch.

A follow-up task, created with `follow_up_of`, decides its base when its worktree is created. If the origin task's branch exists and is not yet merged, the follow-up starts from that branch and merges back into it. This holds too when the branch exists only on `origin`, as after a workflow pushed it and opened a pull request: Sakusen fetches it, recreates the local branch tracking `origin/<branch>`, and lands the follow-up there. If the origin already landed on a branch other than the normal base, and that branch still exists, the follow-up starts from there. Otherwise it uses the normal base. An explicit target on the follow-up wins over all of these. A follow-up's merge into its origin's branch is pushed only when that branch already exists on `origin`.

The same decision runs once, from local state only, when the follow-up is created, so its expected target shows on the task before it runs. Sakusen decides again when the worktree is created, because the origin may have merged in between; a target you gave yourself is never re-decided. When the origin's branch is known on `origin` but Sakusen cannot resolve it, for example because `origin` is unreachable, the follow-up fails before its first step instead of landing on the base branch, and its error tells you to set the target explicitly.

When a task ends with no change of its own, such as after a step that shipped its branch as a pull request, Sakusen removes its worktree and normally its branch too. While a follow-up of that task is still pending, the branch is kept, and it is deleted after the last follow-up ends, provided its tip is on `origin` or on the branch the task landed on.

A [fanout](/reference/config/workflows/#fanout-steps) step with `merge: parent` makes every child task branch from the parent task's branch and merge back into it. The parent's worktree has that branch checked out, so a child's merge fast-forwards the parent's worktree. That happens only while no agent of the parent can be writing there, for example while it is `awaiting-children`; otherwise the child waits in `merge-blocked`. The parent's own `on_complete` then takes the combined work to its target. A merge into a parent's branch is never pushed, and [`git.verify_parent_merges`](/reference/config/git/#verify_parent_merges) decides whether it is verified.

## Cleaning up and reverting

A successful merge removes the worktree and the task's branch by itself. Other outcomes keep them on purpose, because a `commit` result or a failed task is something you may still want to read. [`sakusen cleanup`](/reference/cli/cleanup/) removes the worktrees, the branches Sakusen created and the logs of completed or failed tasks once you are done with them. It does not touch a `merge-failed` task, whose work has not landed yet, and it never deletes a branch you named with `--checkout`. Deleting a task removes its worktree too.

To undo a task that has landed, [`sakusen revert`](/reference/cli/revert/) reverts every commit the task recorded, newest first, in your project checkout, and leaves the task itself as it was.

For every key on this page, see [Git and merging](/reference/config/git/) and [Configuration](/reference/config/); for where things live on disk, see [Files and paths](/reference/files-and-paths/).

For recipes, see the guides to [worktrees](/guides/worktrees/), [checking out a task's branch](/guides/task-branches/) and [merging](/guides/merging/).
