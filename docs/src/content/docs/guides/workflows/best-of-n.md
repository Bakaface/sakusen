---
title: Best-of-N
description: Run several agents on the same task in isolated worktrees, then keep the best attempt.
sidebar:
  order: 6
---

You want several agents to attempt the same task side by side, each on its own branch, and a later step to compare the attempts and keep the best one. This guide builds a best-of-N workflow with an isolated parallel group, tunes how many attempts must succeed, cleans up the attempts, and adds read-only reviewers that share one worktree.

## Before you start

- You have a project with a `.sakusen.yml` that defines at least one agent, as in [Your first workflow](/start/first-workflow/).
- [Worktrees and branches](/concepts/worktrees-and-branches/) explains the task worktree and task branch that the attempts fork from.

## Run N attempts in isolated worktrees

1. Add a [parallel group](/reference/config/workflows/#parallel) with [`isolation: worktree`](/reference/config/workflows/#isolation), one branch per attempt, and a step after it that compares them:

   ```yaml sakusen-config
   on_complete: merge
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   workflows:
     - name: best-of-3
       steps:
         - name: attempts
           parallel:
             isolation: worktree
             require: 1
             branches:
               - name: attempt-a
                 prompt: "Implement this task: {{task.input}}"
               - name: attempt-b
                 prompt: "Implement this task: {{task.input}}"
               - name: attempt-c
                 prompt: "Implement this task: {{task.input}}"
         - name: pick
           prompt: |
             Three agents attempted this task: {{task.input}}

             Their reports:
             {{steps.attempts.context}}

             Each attempt is on its own git branch, checked out in its own worktree:
             - attempt-a: {{branches.attempt-a.branch}} in {{branches.attempt-a.worktree}}
             - attempt-b: {{branches.attempt-b.branch}} in {{branches.attempt-b.worktree}}
             - attempt-c: {{branches.attempt-c.branch}} in {{branches.attempt-c.worktree}}

             Compare them with git diff, run their tests, and pick the best one.
             Merge the winning branch into the current branch with git merge.
             Reply with the winner's name and why it won.
   ```

   Each branch runs in its own worktree `<task worktree>-<branch>` on git branch `<task branch>-<branch>`, both created from the task branch's HEAD. Set a branch's [`agent`](/reference/config/workflows/#branches) to pit different agents or [variants](/reference/config/agents/#variants) against each other.

2. Commit any work the attempts need before the group starts. An attempt forks from the task branch's HEAD, so it sees what earlier steps committed; with [`git.checkpoint_commits`](/reference/config/git/#checkpoint_commits) on, which is the default, each finished step's work is committed for you, except a tmux step's.
3. Create the task with the workflow:

   ```sh
   sakusen create --workflow best-of-3 "Add a --json flag to the export command"
   ```

   Keep the task in a worktree: with `--no-worktree` the group fails with `parallel group "attempts": isolation: worktree requires a worktree`. A workflow that pins [`worktree: false`](/reference/config/workflows/#worktree) fails the load instead.
4. Wait for the group to join. Sakusen commits each successful attempt on its own branch with the message `sakusen: task #<id> branch <branch>`. A failed attempt is not committed. Nothing from an attempt reaches the task branch yet.
5. The `pick` step runs in the task's worktree. [`{{branches.<name>.branch}}`](/reference/template-variables/#parallel-branches) and `{{branches.<name>.worktree}}` tell its agent where each attempt is, and [`{{steps.attempts.context}}`](/reference/template-variables/#parallel-aggregate) holds every attempt's report, with failed attempts marked. The agent merges the winner into the task branch.
6. When `pick` ends, `on_complete: merge` merges the task branch, now carrying the winner, into the target branch.

## Choose how many attempts must succeed

1. Set [`require`](/reference/config/workflows/#require) on the group:

   ```yaml
   parallel:
     isolation: worktree
     require: 2
   ```

   - `all`, the default, needs every attempt to succeed; the first failure cancels the others and fails the group.
   - `any`, the same as `1`, needs one success.
   - An integer `N` needs at least `N` successes.

2. Expect every attempt to run to the end while `N` is still reachable. An isolated group keeps running the remaining attempts after `N` have succeeded, so `pick` has all of them to compare, and fails as soon as `N` successes are out of reach.

## Clean up the attempts

1. With `on_complete: merge`, do nothing: after the merge, Sakusen removes each attempt's worktree and git branch along with the task's own.
2. With another [`on_complete`](/reference/config/#on_complete), inspect the attempt branches yourself, then remove them with the task's worktree:

   ```sh
   sakusen cleanup <id>
   ```

For a task created with `--checkout`, both paths remove the attempts' worktrees but keep their git branches.

## Run read-only reviewers in one worktree

For agents that only read the change, such as reviewers, you don't need a worktree each. A shared group runs every branch in the task's worktree.

1. Leave out `isolation`, or set it to `shared`, the default:

   ```yaml sakusen-config
   on_complete: merge
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   workflows:
     - name: implement-and-review
       steps:
         - name: implement
           prompt: "Implement this task: {{task.input}}"
         - name: review
           parallel:
             require: all
             branches:
               - name: review-correctness
                 prompt: Review the change on this branch for correctness bugs. Do not edit files.
               - name: review-tests
                 prompt: Review the tests of the change on this branch. Do not edit files.
         - name: address
           prompt: |
             Address this review feedback:
             {{steps.review.context}}
   ```

2. Tell each reviewer not to edit files. The branches run at the same time in the same worktree, so edits from two branches can collide.
3. Read the reviews in the next step: `{{steps.review.context}}` holds every branch's context in listing order, and `{{steps.<branch>.context}}` holds one branch's.

## Related

- [Parallel groups reference](/reference/config/workflows/#parallel-groups)
- [Parallel branch template variables](/reference/template-variables/#parallel-branches)
- [Workflows and steps](/concepts/workflows-and-steps/)
- [Worktrees and branches](/concepts/worktrees-and-branches/)
- [`sakusen cleanup`](/reference/cli/cleanup/)
- [Variants and aliases guide](/guides/agents/variants-and-aliases/)
- [Worktrees guide](/guides/worktrees/)
- [Merging guide](/guides/merging/)
