---
title: Chaining tasks
description: Build a task on an earlier one, hold a task until others complete, and wait on tasks from a script.
sidebar:
  order: 13
---

You want one task to run only after another, either building on its work or simply in order, and you want a script to block until a task is done. This guide creates follow-up tasks, adds dependencies between existing tasks, and waits on tasks with `sakusen wait`.

## Before you start

- You have a project with a `.sakusen.yml` and a running daemon, as in [Your first task](/start/first-task/).
- [Tasks and lifecycle](/concepts/tasks-and-lifecycle/) explains the statuses a chained task moves through.

## Follow up on a task

A follow-up is a new task that builds on an earlier one, its origin. It waits for the origin, starts from where the origin's work is, and its prompts can read the origin's fields.

1. Write a workflow whose prompt reads the origin through the [`{{follow_up.*}}` placeholders](/reference/template-variables/#follow-ups):

   ```yaml sakusen-config
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   workflows:
     - name: build
       steps:
         - name: implement
           prompt: |
             {{task.input}}
     - name: follow-up
       steps:
         - name: implement
           prompt: |
             This task follows up task #{{follow_up.id}}, "{{follow_up.title}}",
             which is {{follow_up.status}}.

             That task was asked to:
             {{follow_up.input}}

             Its summary:
             {{follow_up.summary}}

             Now do this:
             {{task.input}}
   ```

   `{{follow_up.summary}}` is the origin's summary, and `{{follow_up.branch}}` its branch. The values are read from the origin when each step launches, so they reflect the origin's state at that moment. On a task that is not a follow-up, every `{{follow_up.*}}` placeholder renders empty.
2. Create the follow-up with [`--follow-up-of`](/reference/cli/create/) and the origin's ID:

   ```sh
   sakusen create --workflow follow-up --follow-up-of 42 "Add tests for the new parser"
   ```

   Sakusen prints `Task #<id> created`. The origin must exist and belong to the same project; otherwise the create fails with `task #42 in follow_up_of does not exist` or `task #42 in follow_up_of belongs to another project`.
3. Let it wait. While the origin is still in progress, the follow-up stays `pending` with the origin as its blocker, and starts once the origin reaches `completed`. If the origin fails instead, the follow-up fails with `blocker task #42 failed`. An origin that is already `completed`, `failed` or `merge-failed` adds no blocker, so the follow-up starts right away; this lets a follow-up fix a failed task or a failed merge.
4. Check where the follow-up lands. Without `--target` or `--checkout`, Sakusen picks the follow-up's target branch when it creates the worktree:
   - If the origin's branch still exists and is not merged, the follow-up branches from the origin's branch, and a merge lands back on that branch. A branch that exists only on `origin`, such as a pull request branch, counts too.
   - Otherwise, if the origin landed on a branch other than the base branch and that branch still exists, the follow-up uses that branch.
   - Otherwise, it uses the normal base branch.

   For example, an origin finished with [`on_complete`](/reference/config/#on_complete) set to `commit` keeps its branch unmerged, so a follow-up continues on that branch. Pass `--target <branch>` to choose the branch yourself.

   `sakusen tasks <id>` shows the expected branch on its `Target:` line from the moment the follow-up is created. If the origin's branch is on `origin` but cannot be fetched when the follow-up starts, the follow-up fails rather than landing on the base branch; create it again with `--target` to choose.

An agent creates a follow-up with the MCP tool [`create_task`](/reference/mcp-tools/#create_task) and its `follow_up_of` parameter, which behaves the same way:

```json
{
  "workflow": "follow-up",
  "input": "Add tests for the new parser",
  "follow_up_of": 42
}
```

## Make a task wait for others

A dependency holds a task back until every task blocking it reaches `completed`. Use it when the order matters but the later task doesn't need the earlier one's branch.

1. Create both tasks. A dependency holds back only a task that is still `pending`, so add it before the later task starts. To be sure, create the later task with a start time in the future using [`--not-before`](/reference/cli/create/); it then needs both the time and its blockers.
2. Mark the later task as blocked by the earlier one with [`sakusen depends-on add`](/reference/cli/depends-on/):

   ```sh
   sakusen depends-on add 43 42
   ```

   Sakusen prints `Task #43 now blocked by #42`. Adding the same dependency again changes nothing. Sakusen rejects a dependency that would close a cycle, with `adding this dependency would create a cycle`, and a blocker that has already failed, with `task #42 in blocked_by is failed`.
3. List a task's blockers with `sakusen depends-on list`:

   ```sh
   sakusen depends-on list 43
   ```

   It prints one blocker ID per line, or `Task #43 has no dependencies`. `sakusen tasks 43` shows the same list on its `Blocked by:` line.
4. Let the scheduler run it. Task 43 stays `pending` until every blocker is `completed`, so a blocker at `merge-failed` keeps it waiting. `sakusen tasks 43` then shows a `Stranded:` line, `blocker task #42 is merge-failed: retry its merge or remove the dependency`. Retry the merge with [`sakusen retry-merge`](/reference/cli/retry-merge/) or remove the dependency.
5. If a blocker fails, Sakusen fails every `pending` task that waits on it, directly or through other blockers, with `blocker task #<id> failed`. A task that has already started keeps running.
6. To drop a dependency, run `sakusen depends-on rm`:

   ```sh
   sakusen depends-on rm 43 42
   ```

   Sakusen prints `Task #43 no longer blocked by #42`. Deleting a blocker with [`sakusen delete`](/reference/cli/delete/) also removes its dependencies, which can let the waiting task start.

An agent sets blockers at creation with the `blocked_by` parameter of [`create_task`](/reference/mcp-tools/#create_task), and edits them with `add_blocked_by` and `remove_blocked_by` on [`update_task`](/reference/mcp-tools/#update_task).

## Wait for a task from a script

[`sakusen wait`](/reference/cli/wait/) blocks until a task reaches a target status, so a script can run something after a task finishes.

1. Call `sakusen wait` with the task ID and an optional [`--timeout`](/reference/cli/wait/):

   ```sh
   sakusen wait 42 --timeout 2h > result.json
   case $? in
     0) echo "task 42 reached a target status" ;;
     2) echo "gave up after 2h" ;;
     *) echo "wait failed" ;;
   esac
   ```

   By default it returns when the task is `completed`, `failed`, `merge-failed` or `merge-blocked`. It exits `0` on a match, `2` on a timeout and `1` on an error, such as an unknown task ID. Without `--timeout`, or with `--timeout 0`, it waits indefinitely.
2. Read the result. `sakusen wait` prints a JSON object to stdout: `matched` holds the tasks in a target status, `tasks` holds the latest state of every task you named, and `timed_out` is `true` on a timeout. Check each matched task's `status` field, because `failed` also ends the wait.
3. To wait for other statuses, repeat `--status`. For example, wait for a task to reach a human gate:

   ```sh
   sakusen wait 42 --status awaiting-approval
   ```

4. To wait on several tasks, name them all. The wait returns as soon as any one matches, so re-run it with the IDs not yet matched until none are left.

`sakusen wait` checks the tasks every 5 seconds and needs the daemon running, but not `$SAKUSEN_TASK_ID`, so it works from any shell. Inside a task, an agent can use the MCP tool [`wait_for_task_status`](/reference/mcp-tools/#wait_for_task_status) instead.

## Related

- [`sakusen create`](/reference/cli/create/), [`sakusen depends-on`](/reference/cli/depends-on/) and [`sakusen wait`](/reference/cli/wait/)
- [Template variables: follow-ups](/reference/template-variables/#follow-ups)
- [Task statuses](/reference/task-statuses/)
- [Tasks and lifecycle](/concepts/tasks-and-lifecycle/)
- [Worktrees and branches](/concepts/worktrees-and-branches/)
- [Merging guide](/guides/merging/)
- [Agents spawning tasks guide](/guides/agents-spawning-tasks/)
