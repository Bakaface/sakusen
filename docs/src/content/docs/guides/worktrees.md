---
title: Worktrees
description: Make each task's worktree able to build and test like your main checkout, or run a task without one.
sidebar:
  order: 10
---

You want an agent in a task's worktree to build and run the tests just as you do in your main checkout. This guide copies your git-ignored files into each worktree, installs dependencies with setup commands, recovers when setup fails, and runs a task without a worktree when isolation gets in the way.

## Before you start

- You have run a task, as in [Your first task](/start/first-task/).
- You know why a fresh worktree lacks your git-ignored files: see [Making the worktree feel like your checkout](/concepts/worktrees-and-branches/#making-the-worktree-feel-like-your-checkout).

## Find what a worktree is missing

1. List what your build and tests need that git ignores: `.env` files, local credentials, dependency directories such as `node_modules`, generated code.
2. For each item, decide whether to share it from your checkout (a sync path, [next section](#copy-git-ignored-files-into-each-worktree)) or recreate it in the worktree (a setup command, [the section after](#install-dependencies-with-setup-commands)).
3. If you use Claude Code with the `sakusen-skills` plugin from the Sakusen repository, you can ask it to run the `worktree-parity-audit` skill instead. It audits the project and maps each gap to `worktree-sync-paths` or `worktree-setup-commands`.

## Copy git-ignored files into each worktree

1. Add [`worktree-sync-paths`](/reference/config/#worktree-sync-paths) to `.sakusen.yml`. Paths are relative to the project root:

   ```yaml
   worktree-sync-paths:
     copy: [.env, config/local.yml]
     link: [fixtures]
   ```

   - `copy` suits a file the task may change, such as `.env`. The task's edits stay in the worktree and never reach your checkout.
   - `link` hard-links each file, so the worktree shares it with your checkout instead of duplicating it. A linked directory is recreated with its files hard-linked.

2. Create a task. Before the first step, Sakusen copies and links the listed paths from your project root into the new worktree.

Sakusen syncs again each time the task's steps run, including after `sakusen retry`, so the worktree picks up your current version. A path that does not exist in your checkout is skipped. An entry that fails to sync is logged as a warning, and the task continues.

## Install dependencies with setup commands

1. Add [`worktree-setup-commands`](/reference/config/#worktree-setup-commands) to `.sakusen.yml`. Each command runs through `sh -c` in your **project root**, not in the worktree, so reach the worktree through `{{worktree_path}}`:

   ```yaml
   worktree-setup-commands:
     - cd {{worktree_path}} && npm ci
     - cd {{worktree_path}} && npm run codegen
   ```

2. Create a task. Sakusen runs the commands in order after the sync paths and before the first step.

The setup commands run each time the task's steps run, including after `sakusen retry`, so write commands that are safe to run twice. The single-command form [`worktree-setup-command`](/reference/config/#worktree-setup-command) also exists; when you set both, it runs before the list. Setup commands expand only `{{worktree_path}}`; see [Setup commands](/reference/template-variables/#setup-commands). They get none of the `SAKUSEN_*` variables an agent gets.

A complete `.sakusen.yml` with both stages:

```yaml sakusen-config
on_complete: merge
default_agent: claude

agents:
  claude:
    mode: headless
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
    resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

worktree-sync-paths:
  copy: [.env]

worktree-setup-commands:
  - cd {{worktree_path}} && npm ci

workflows:
  - name: implement
    steps:
      - name: implement
        prompt: "Implement this task, then run the tests: {{task.input}}"
```

## Recover when setup fails

A setup command that exits non-zero fails the task before any step runs. The remaining setup commands do not run, and Sakusen keeps the worktree so you can inspect it.

1. Read the task's error:

   ```sh
   sakusen tasks <id>
   ```

   The `Error:` line starts with `worktree setup failed:`. For a command from the list, it names its position, such as `worktree setup command [2/3] failed`, and it ends with the command's output after `Output:`.
2. Fix the command in `.sakusen.yml`, or fix what it needs in your checkout.
3. Retry the task:

   ```sh
   sakusen retry <id>
   ```

   The retry reuses the kept worktree and runs the sync paths and setup commands again.

The setup command's output also goes to the daemon log, not to the task log that [`sakusen logs`](/reference/cli/logs/) shows. For where the daemon log lives, see [Files and paths](/reference/files-and-paths/).

## Give one workflow its own setup

1. Set `worktree-sync-paths`, `worktree-setup-command` or `worktree-setup-commands` on the workflow itself:

   ```yaml
   workflows:
     - name: docs
       worktree-setup-commands:
         - cd {{worktree_path}}/docs && npm ci
       steps:
         - name: write
           prompt: "Update the docs: {{task.input}}"
   ```

2. Create a task with that workflow. Its value replaces the project's for that key; the keys it leaves out keep the project's values.

See [Workflows](/reference/config/workflows/) for the workflow-level keys.

## Open extra panes in a tmux session

For a step that runs its agent in tmux, [`tmux-setup-command`](/reference/config/#tmux-setup-command) runs right after Sakusen creates the session.

1. Add it to `.sakusen.yml`. This one splits the agent's window and opens a shell in the worktree beside it:

   ```yaml
   tmux-setup-command: tmux split-window -h -t {{session_name}} -c {{worktree_path}}
   ```

2. Create a task whose step runs a tmux agent, then attach to it with [`sakusen attach`](/reference/cli/attach/).

The command runs in the task's working directory and has 60 seconds to finish. A failure is only logged as a warning; the agent still starts. To place the agent yourself, put `{{run_agent}}` in the command: the session then starts without the agent, and your command starts it. See [Setup commands](/reference/template-variables/#setup-commands).

## Start agents in a subdirectory

In a monorepo, you may want the agent to start in one package rather than at the top of the worktree.

1. Pin [`workdir`](/reference/config/workflows/#workdir) on the workflow:

   ```yaml
   workflows:
     - name: web
       workdir: apps/web
       steps:
         - name: implement
           prompt: "{{task.input}}"
   ```

   Or pass it for one task: `sakusen create --workdir apps/web "<input>"`. A `--workdir` on the command replaces the workflow's pin.
2. Create the task. Every agent and tmux session of the task starts in that directory. The directory must exist in the checkout; a missing one fails the task before any agent starts.

`{{worktree_path}}` in setup commands still names the top of the worktree.

## Run a task without a worktree

Some work needs no isolation, such as a question about the code or a review that writes nothing. Such a task runs in your project root and works on your files directly.

1. Create the task with `--no-worktree`:

   ```sh
   sakusen create --no-worktree "Explain how the cache layer works"
   ```

   Or pin [`worktree: false`](/reference/config/workflows/#worktree) on the workflow.
2. The task runs in your project root. It gets no branch, no sync paths and no setup commands, and it commits and merges nothing.
3. To keep two such tasks from working in your project root at once, set [`exclusive_workdir: true`](/reference/config/workflows/#exclusive_workdir) on the workflow:

   ```yaml
   workflows:
     - name: review
       worktree: false
       exclusive_workdir: true
       steps:
         - name: review
           prompt: "Review the uncommitted changes: {{task.input}}"
   ```

   A task of this workflow stays `pending` while another active no-worktree task of the same project uses the project root, and starts once that task finishes.

## Related

- [Worktrees and branches](/concepts/worktrees-and-branches/)
- [Configuration reference](/reference/config/)
- [Workflows reference](/reference/config/workflows/)
- [Template variables: setup commands](/reference/template-variables/#setup-commands)
- [`sakusen create`](/reference/cli/create/)
- [`sakusen retry`](/reference/cli/retry/)
- [Merging guide](/guides/merging/)
- [Check out a task's branch](/guides/task-branches/)
