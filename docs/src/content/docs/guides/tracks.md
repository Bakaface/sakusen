---
title: Tracks
description: Group related tasks on a track so they share context and a workflow, and let agents add to that context as they work.
sidebar:
  order: 14
---

You want a stream of related tasks to share what they know: the goal, the decisions made so far, the conventions of one area of the code. This guide creates a track, attaches tasks to it, feeds its context into step prompts, and keeps that context up to date by hand and from agents.

## Before you start

- You have run a workflow, as in [Your first workflow](/start/first-workflow/).
- You know what a track is: see [Tracks and routines](/concepts/tracks-and-routines/).

## Create a track

1. In your project, create the track with a description that states its purpose and a first block of context:

   ```sh
   sakusen tracks create "Payments API" \
     --description "Work on the payments service API" \
     --context "The ledger service owns all balances. Never write to it directly."
   ```

   Sakusen derives the slug from the name, so this track is `payments-api`, and prints `Created track #<id> (payments-api)`.

2. Run `sakusen tracks list` to see the tracks visible from this project, with their slug, scope, parent, workflow, description and context size.

The track belongs to this project. Add `--global` to make one that tasks in any project can attach to. A slug must be unique within its scope, and you cannot rename, re-parent or delete a track once it exists, so pick the name with care.

## Share broad context through a parent

1. Create the broad track, for example one for the current sprint, and make it global so every project can use it:

   ```sh
   sakusen tracks create "Sprint 12" --global --context "Sprint goal: ship refunds."
   ```

2. Create the narrow track with `--parent`, by slug or numeric ID:

   ```sh
   sakusen tracks create "Refunds" --parent sprint-12 --context "Refunds go through the ledger's reverse endpoint."
   ```

A task on `refunds` now reads the sprint goal first and the refunds notes after it. A project track may have a global parent, but a global track cannot have a project parent, and a chain holds at most ten tracks. See [Parents and the context chain](/concepts/tracks-and-routines/#parents-and-the-context-chain).

## Put the track's context into prompts

1. Add [`{{track.context}}`](/reference/template-variables/#tracks) to the step prompts that need it. A complete `.sakusen.yml`:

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
         - name: implement
           prompt: |
             {{track.context}}

             Implement this task: {{task.input}}
   ```

   `{{track.context}}` holds every track in the chain from the root down, each with non-blank context as a `## Track: <name>` section. Use `{{track.own_context}}` for the task's own track only. On a task without a track both render empty, so the same workflow serves tracked and untracked tasks.

2. Run `sakusen tracks show refunds` to see the rendered chain exactly as a prompt receives it. Add `--json` for the track record, its chain and the rendered text.

## Attach tasks to a track

1. Create the task with [`--track`](/reference/cli/create/), giving the slug or the numeric ID:

   ```sh
   sakusen create --track refunds "Add partial refunds to the refund endpoint"
   ```

   An agent attaches a task the same way with the `track` parameter of the `create_task` MCP tool.

2. To move an existing task to another track, call the `update_task` MCP tool with `track` set to the new slug or ID. Set `track` to `none` to detach it. A retry of the task then reads the new track.

A track that does not resolve fails the create, and no task is made. Within a project, a project track shadows a global track with the same slug.

## Give the track its own workflow

1. Create the track with `--workflow`:

   ```sh
   sakusen tracks create "Docs" --workflow implement
   ```

2. Create tasks on the track without `--workflow`. They run the track's workflow; a task that names its own workflow runs that one instead.

The name is not checked when you create the track. A task created on it fails with `track "docs" references unknown workflow "<name>"` while the name resolves to nothing. The name can be a track workflow file such as `docs:impl`; see [Tracks](/reference/config/tracks/) for where those files go.

## Edit a track's context and description

1. Replace the track's own context:

   ```sh
   sakusen tracks set-context refunds "Refunds go through the ledger's reverse endpoint. Partial refunds are allowed."
   ```

   It prints `Track refunds context updated (replace)`. An empty value clears the context.

2. Add a note after the existing context instead, separated by a blank line:

   ```sh
   sakusen tracks set-context refunds --append "The reverse endpoint is idempotent per refund ID."
   ```

3. Pipe longer text on stdin by leaving out the context argument:

   ```sh
   sakusen tracks set-context refunds < notes/refunds.md
   ```

4. Change the one-line purpose that routing agents read:

   ```sh
   sakusen tracks set-description refunds "Refund flows in the payments service"
   ```

The daemon reads the track chain each time it launches a step, so a change reaches the next step of every task on the track, including a task already running and a retried one.

## Let agents publish to the track

1. Tell the agent in a step prompt to record what later tasks need, for example: `When you finish, call update_track with any decision a later refunds task must know.`
2. The agent calls the `update_track` MCP tool with `context`. It needs no task ID: the tool reads the calling task from `SAKUSEN_TASK_ID`. The text is appended after a blank line by default; `context_mode: replace` overwrites the whole context, including what other tasks wrote.
3. To avoid repeating what is already there, have the agent call `get_track` first. It returns the track, its chain and the rendered context.

`update_track` writes only the calling task's own track, and only while that task is in a step. A task with no track, a finished task and a task waiting at a human gate are refused. Whatever an agent writes reaches the prompts of every later task on the track and its children, so keep it short and true; see [Context is persistent](/concepts/tracks-and-routines/#context-is-persistent-and-flows-into-other-prompts).

## Let an agent manage tracks

An agent that routes work can manage tracks through MCP:

1. Call `list_tracks` to see the project's tracks and the global ones, each with its description and a short preview of its context.
2. Pick the track whose description fits, or call `create_track` with `name`, `description` and, for a global track, `scope: global`.
3. Call `create_task` with `track` set to that track's slug.

## Related

- [`sakusen tracks`](/reference/cli/tracks/)
- [MCP tools](/reference/mcp-tools/): `create_track`, `get_track`, `update_track`, `list_tracks`
- [Template variables: tracks](/reference/template-variables/#tracks)
- [Tracks reference](/reference/config/tracks/): track workflow files
- [Agent environment](/reference/agent-environment/): `SAKUSEN_TRACK_ID`
- [Tracks and routines](/concepts/tracks-and-routines/)
- [Routines guide](/guides/routines/)
