---
title: Multiple projects
description: Run Sakusen across several repositories with one daemon, manage its project registry, and split config between global and project files.
sidebar:
  order: 17
---

You want to use Sakusen in several repositories at once, with one daemon and one set of agents. This guide adds projects, sees and works on them from one place, removes the ones you no longer need, and splits config between your global file and each project's file.

## Before you start

- [Your first task](/start/first-task/) sets up one project end to end.
- [Config resolution](/concepts/config-resolution/) explains how the config tiers layer.

## Add a project

One daemon serves every project, so there is nothing to start per repository.

1. In the new repository, run [`sakusen init`](/reference/cli/init/). It writes `.sakusen.yml` and the agent scripts in `.sakusen/agents/`. `init` alone does not add the project to the daemon's registry.
2. Commit `.sakusen.yml` and `.gitignore`.
3. Create the first task from inside the repository with [`sakusen create`](/reference/cli/create/). The daemon registers the project the first time a command or tool uses it, such as creating a task, listing its routines, creating a track or listing its workflows. Later uses reuse the same entry.

## Choose which project a command acts on

The CLI has no project option: a command acts on the project of the directory you run it in.

1. `cd` into the repository, or any directory inside it. Sakusen walks up to the nearest `.sakusen.yml`, but never past the repository's top level. See [Project root](/reference/config/#project-root).
2. Run the command. `sakusen create`, `sakusen tracks` and `sakusen routines` fail with `no .sakusen.yml found — run 'sakusen init' first` when that search finds no project file.

From an agent, pass the project explicitly instead: the MCP tools [`create_task`](/reference/mcp-tools/#create_task), [`list_workflows`](/reference/mcp-tools/#list_workflows), [`list_routines`](/reference/mcp-tools/#list_routines) and [`list_tasks`](/reference/mcp-tools/#list_tasks) take a `project_path` with the project's absolute root.

## Watch every project at once

1. Run [`sakusen tui --global`](/reference/cli/tui/) (or `-g`). The list shows tasks from every project, with a Project column.
2. Running `sakusen tui` outside any git repository, in a directory without a `.sakusen.yml`, opens the same global list.

From an agent, call [`list_tasks`](/reference/mcp-tools/#list_tasks) with `all_projects: true`.

## List registered projects

1. Run [`sakusen projects list`](/reference/cli/projects/#sakusen-projects-list), or plain `sakusen projects`. It needs the running daemon.
2. Read the table. Each row shows the project's `ID`, `NAME` (named after its directory), `PATH`, whether the directory still `EXISTS`, its number of `TASKS`, and how many are `ACTIVE`. With nothing registered it prints `No registered projects.`

A project stays registered after you delete its directory; its `EXISTS` column then reads `no`.

## Remove a project

Removing a project deletes its tasks and everything recorded for them. When its directory still exists, the tasks' worktrees, branches and logs go too. Your repository and its `.sakusen.yml` are left alone.

1. Finish, stop or delete the project's active tasks first. Removal is refused while any task is not `completed`, `failed` or `merge-failed`, and the error lists those tasks.
2. Run [`sakusen projects remove`](/reference/cli/projects/#sakusen-projects-remove) with the project's path or its ID from `sakusen projects list`:

   ```sh
   sakusen projects remove ~/src/old-app
   sakusen projects remove 3
   ```

   An all-digit argument is an ID. To name a directory whose name is all digits, write it as a path, such as `./123`.
3. Answer `y` at the prompt, or pass `--yes` to skip it.
4. To clear every project whose directory you have deleted, run `sakusen projects remove --missing`. It lists them, asks once, and removes each one it can, reporting any it could not.

## Share agents across projects

Put what every project should get in your global `~/.sakusen.yml`, and let each project file hold only what differs.

1. Define your agents in `~/.sakusen.yml`. Agent records merge by name, so every project sees them:

   ```yaml
   # ~/.sakusen.yml
   default_agent: claude
   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'
   ```

   `$SAKUSEN_PROJECT_PATH` is the task's project root, so each project runs the scripts `sakusen init` scaffolded in it.
2. Remove the `agents:` block from a project's `.sakusen.yml` to use the global records there. A project that keeps a record with the same name replaces the global record whole.
3. Put [`max_workers`](/reference/config/#max_workers) in the global file too. The daemon has one worker pool for every project and sizes it once at start, from the configuration of the directory it starts in, so a project's own `max_workers` does not change it. Restart the daemon after changing it.

## Share workflows across projects

1. Define the workflows you use everywhere under `workflows:` in `~/.sakusen.yml`.
2. In a project that should offer all of them, leave `workflows:` out of its `.sakusen.yml` and keep its `.sakusen/workflows/` directory empty. It inherits the global list as it is.
3. In a project that needs its own menu, list its workflows. A bare name adopts the global workflow of that name, and an inline definition adds a project-only one:

   ```yaml
   # project .sakusen.yml
   workflows:
     - review
     - name: release
       steps:
         - name: bump
           prompt: "Bump the version for: {{task.input}}"
   ```

   Once a project lists any workflow, a global workflow it does not name is not offered there. See [Workflows across tiers](/concepts/config-resolution/#workflows-across-tiers).

## Adjust a shared workflow for one project

Redefining a global workflow inline in a project replaces it whole, so later edits to the global workflow no longer reach the project. An overlay keeps the global steps and changes only what you name, so later edits to the global workflow still reach the project.

1. In the project's `.sakusen.yml`, add a workflow with the global workflow's name and an [`overlay`](/reference/config/workflows/#overlay) instead of `steps`:

   ```yaml
   # project .sakusen.yml, over a global workflow "review"
   # whose steps include "implement" and "review"
   workflows:
     - name: review
       overlay:
         patch:
           implement:
             timeout: 2h
         insert:
           - before: review
             step:
               name: test
               prompt: Run the test suite and fix failures.
   ```

2. Run [`sakusen validate`](/reference/cli/validate/) in the project. It checks the file merged with your global file and warns about each patched step without a current [`based_on`](/reference/config/workflows/#based_on) fingerprint, except a patch that only sets [`prompt_append`](/reference/config/workflows/#prompt_append), which does not depend on the global wording.
3. Add the fingerprint the warning prints as `based_on` under the patched step, so a later change to the global step shows up as a warning.

## Related

- [`sakusen projects` reference](/reference/cli/projects/)
- [Configuration: load order and precedence](/reference/config/#load-order-and-precedence)
- [Config resolution](/concepts/config-resolution/)
- [Overlays reference](/reference/config/workflows/#overlays)
- [Files and paths](/reference/files-and-paths/)
- [Routines guide](/guides/routines/)
