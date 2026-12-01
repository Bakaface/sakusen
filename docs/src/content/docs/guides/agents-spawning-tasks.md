---
title: Agents spawning tasks
description: Give an agent the Sakusen MCP server so it can create, follow up and wait on tasks.
sidebar:
  order: 18
---

You want an agent, in your own interactive session or inside a workflow step, to create Sakusen tasks and keep track of them. This guide registers the Sakusen MCP server with the agent CLI, checks it, and walks through the calls an agent makes most.

## Before you start

- [Install Sakusen](/start/install/) and [run a first task](/start/first-task/), so you have a project with a committed `.sakusen.yml` and at least one workflow.
- Read the [overview](/concepts/overview/) for how the MCP server, the CLI and the daemon fit together.

## Register the MCP server

1. Start the daemon, with [`sakusen daemon start`](/reference/cli/daemon/) in a terminal or `sakusen daemon install` as a user service. The MCP server talks to a running daemon and never starts one. Without one, `sakusen mcp` exits with an error that begins `sakusen daemon not reachable on`.
2. Register [`sakusen mcp`](/reference/cli/mcp/) with your agent CLI under the name `sakusen`. The server speaks MCP over standard input and output, so the agent CLI launches it.
   - **Claude Code:** install the `sakusen` plugin from this repository's `sakusen-local` marketplace. It registers the server for you.
   - **Another agent CLI:** add a stdio server to its MCP configuration. In the common `mcpServers` form, the entry the Claude Code plugin ships is:

     ```json
     {
       "mcpServers": {
         "sakusen": {
           "command": "sakusen",
           "args": ["mcp"]
         }
       }
     }
     ```

3. Register it at the agent CLI's user level rather than in one session, so the agent sessions your workflow steps start load it too.

## Check that it works

1. Open an agent session inside your project.
2. Ask the agent to call `list_workflows`. It returns your project's workflows as a `workflows` list.
3. If the call fails with `project_path not provided and cwd "<dir>" is neither inside a git repository nor a directory containing .sakusen.yml`, the session started outside your project. Start it inside the project, or pass `project_path` with the project's absolute path. Without `project_path`, the server uses the nearest directory above the session's working directory that holds `.sakusen.yml`, without leaving the git repository, else the repository's top level.

## Create a task

1. Have the agent call `list_workflows` and pick a workflow name.
2. Have it call `create_task` with `workflow` and `input`, the text of what the new task should do. For example:

   ```json
   { "workflow": "build", "input": "Add a --verbose flag to the export command" }
   ```

   `create_task` needs `workflow` or `workflow_yaml`, a definition for this task alone. Without either it fails with `workflow or workflow_yaml is required — call list_workflows to see available workflows (only tmux_direct tasks may omit both)`.
3. Read the result: the new task's fields, including its `id`, followed by a `warnings` list when there are any. The task is queued and runs when the daemon has capacity.

Add `blocked_by`, `priority`, `track`, `not_before` or the branch parameters as the task needs. The [`create_task` reference](/reference/mcp-tools/#create_task) lists them all.

## Create a follow-up task

1. Have the agent call `create_task` with `follow_up_of` set to the ID of the task to build on, plus `workflow` and `input` as usual.
2. If the origin task is still running, the follow-up waits for it, as if it were in `blocked_by`. An origin that is already completed, failed or merge-failed does not hold it back.
3. In the follow-up's step prompts, read the origin through the [`{{follow_up.*}}` placeholders](/reference/template-variables/#follow-ups), for example `{{follow_up.context}}` for its summary.

The origin must be in the same project. To re-run a finished task itself instead, optionally with new input, use `continue_task`; it accepts only a completed, failed or merge-failed task.

## Wait for tasks to finish

1. Have the agent call `wait_for_task_status` with the IDs it created:

   ```json
   { "task_ids": [42, 43], "timeout_seconds": 1800 }
   ```

2. The call returns once any watched task reaches a target status; it re-checks every 5 seconds. With no `statuses`, the targets are `completed`, `failed`, `merge-failed` and `merge-blocked`.
3. Read the result: `matched` lists the tasks in a target status, `tasks` the latest state of every watched task, and `timed_out` says whether the wait ran out. A timeout is a normal result, with `timed_out` true and an empty `matched`, so the agent can call again.

`timeout_seconds` defaults to 600 and accepts 1 to 3600. The wait stops no task and suspends nothing, so it works from any session.

## Check on tasks

1. Have the agent call `list_tasks` for compact summaries of the project's tasks, newest first. Filter with `status` or `track`, or pass `all_projects` to see every project.
2. Have it call `get_task` with a `task_id` for one task's full state. Add `include_steps` for per-step status and `tail_output` for the last lines of agent output.

## Call identity tools from inside a step

Sakusen sets `SAKUSEN_TASK_ID` and `SAKUSEN_STEP` in every step's environment, and the MCP server the step's agent launches inherits them.

1. In a step, have the agent call `update_step_context`, `publish_items` or `update_track` without `task_id` or `step_name`. They default to the step's own task and step; see [identity defaults](/reference/agent-environment/#mcp-server-and-identity-defaults).
2. Pass `task_id` or `step_name` only to target something else. An explicit argument wins over the environment.
3. Outside a step, the same calls fail with `task_id is required (SAKUSEN_TASK_ID env var not set; this tool must be called from a running sakusen step)` unless you pass the arguments.

When an agent inside a worktree step creates a task with `create_task`, pass `project_path` set to the value of `SAKUSEN_PROJECT_PATH`, the main checkout. Without it, the server resolves the project from the step's working directory, which is the task's worktree.

## Related

- [MCP tools reference](/reference/mcp-tools/)
- [`sakusen mcp`](/reference/cli/mcp/)
- [Agent environment](/reference/agent-environment/)
- [Template variables](/reference/template-variables/)
- [Task statuses](/reference/task-statuses/)
- [Overview](/concepts/overview/)
- [Claude Code guide](/guides/agents/claude-code/)
- [Chaining tasks guide](/guides/chaining-tasks/)
- [Tracks guide](/guides/tracks/)
- [Step context guide](/guides/workflows/step-context/)
- [Merging guide](/guides/merging/)
