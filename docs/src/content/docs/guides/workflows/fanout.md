---
title: Fanout
description: Split a job into child tasks, from a list an agent publishes or from a graph you declare, and watch them land.
sidebar:
  order: 4
---

You want one task to split its work into pieces that each get their own branch, run and merge. This guide shows how to have an agent publish the pieces, how to declare them up front, where the children merge, how to tolerate failed children, and how to watch them.

## Before you start

- You have run a workflow, as in [Your first workflow](/start/first-workflow/).
- [Fanout splits work into child tasks](/concepts/workflows-and-steps/#fanout-splits-work-into-child-tasks) explains why a fanout makes child tasks rather than parallel branches.

## Let an agent split the work

1. In `.sakusen.yml`, add a workflow for the children and a parent workflow with a source step and a [`fanout`](/reference/config/workflows/#fanout) step whose [`from`](/reference/config/workflows/#from) names the source step:

   ```yaml sakusen-config
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

   workflows:
     - name: split-work
       steps:
         - name: inventory
           prompt: |
             Split this job into independent units. Publish one item per unit
             with the publish_items tool, then stop:
             {{task.input}}
         - name: units
           fanout:
             from: inventory
             workflow: unit
         - name: wrap-up
           prompt: |
             The units are done:
             {{steps.units.context}}
             Check that they fit together.
     - name: unit
       on_complete: merge
       steps:
         - name: implement
           prompt: "Implement this unit: {{task.input}}"
   ```

   The child workflow must exist, have no `human: true` step and run every step on a headless agent. The fanout step itself runs no agent, so it sets no `prompt` or `agent`.

2. Run `sakusen validate` to check the file.
3. Make sure the source step can publish. Inside a running step, the agent publishes with either:
   - the MCP [`publish_items`](/reference/mcp-tools/#publish_items) tool, if the agent has the Sakusen MCP server ([`sakusen mcp`](/reference/cli/mcp/)); or
   - [`sakusen publish-items`](/reference/cli/publish-items/), which reads a JSON array from `--file` or stdin:

     ```json
     [
       {"slug": "schema", "title": "Database schema", "input": "Add the orders table."},
       {"slug": "api", "input": "Add the orders endpoint.", "needs": ["schema"]}
     ]
     ```

   Each item needs an `input`. `slug` defaults to `item-<n>`, and `needs` names other items whose children must complete first. The task and step default to `$SAKUSEN_TASK_ID` and `$SAKUSEN_STEP`, so the agent passes neither. On success the command prints `published <n> items for step "<step>" of task #<id>: <slugs>`.
4. Create a task with the `split-work` workflow. When `inventory` finishes, `units` creates one child task per published item and the parent waits at `awaiting-children`.
5. When every child is finished, the parent goes on to `wrap-up`, whose `{{steps.units.context}}` holds one summary line per child, as described in [Fanout aggregate](/reference/template-variables/#fanout-aggregate).

Each publish replaces the list the step published before, and the daemon rejects an empty input, a duplicate slug, an unknown need or a cycle. A source step that ends without publishing fails the task; to accept that, see [Allow an empty list](#allow-an-empty-list).

To give each child more than the item's text, set the fanout's [`input`](/reference/config/workflows/#input-fanout) template, which can read `{{item.input}}`, `{{item.slug}}`, `{{item.title}}` and the parent's placeholders. See [Fanout items](/reference/template-variables/#fanout-items).

## Declare the children up front

1. Replace `from` with a [`nodes`](/reference/config/workflows/#nodes) list, giving each node a `name`, an `input`, and the nodes it `needs`:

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
         - name: planning
           prompt: "Plan the change for {{task.input}}."
         - name: parts
           fanout:
             workflow: unit
             merge: parent
             nodes:
               - name: schema
                 input: "Design the schema.\n{{steps.planning.context}}"
               - name: api
                 input: "Build the API on this schema:\n{{steps.schema.context}}"
                 needs: [schema]
               - name: docs
                 input: "Document the change.\n{{steps.planning.context}}"
     - name: unit
       on_complete: merge
       steps:
         - name: implement
           prompt: "Implement {{task.input}}"
   ```

2. Create a task with the `build` workflow. `schema` and `docs` start at once; `api` starts when `schema` has completed, and its input reads the schema child's context.

A node's input may read `{{steps.<name>.context}}` only for nodes it needs, directly or through other needs, and for steps before the fanout. A node that another node needs must run a workflow with `on_complete: merge`. A node can name its own `workflow` and `retries`. With `nodes`, the step-level `input` and `allow_empty` are rejected.

## Merge the children into the parent's branch

By default ([`merge: base`](/reference/config/workflows/#merge)) each child branches from and merges into the base branch, like any other task.

1. Set `merge: parent` on the fanout step, as in the `build` example above.
2. Give the child workflow `on_complete: merge`, so each child merges its work into the parent's branch.
3. Run the parent in a worktree. A parent with no worktree has no branch for the children, and the fanout step fails.
4. Later steps of the parent now see every child's work in the parent's worktree, and the parent's own `on_complete` takes the combined work to its target.

[Follow-ups and fanout children](/concepts/worktrees-and-branches/#follow-ups-and-fanout-children) explains when a child's merge into the parent waits.

## Tolerate failed children

### Need only some children

1. Set [`require`](/reference/config/workflows/#require-fanout) on the fanout step:

   ```yaml
   fanout:
     from: inventory
     workflow: unit
     require: any
   ```

   `all` (the default) needs every child to complete, `any` needs one, and a number needs that many. A number above the published item count fails the step before it spawns anything.

### Re-run failed children

1. Set [`retries`](/reference/config/workflows/#retries) to the number of times a failed child is re-run before the join counts it as failed:

   ```yaml
   fanout:
     from: inventory
     workflow: unit
     retries: 2
   ```

2. With `nodes`, a node's own `retries` overrides the fanout's.

A child whose need failed never starts, and counts as failed.

### Allow an empty list

1. Set [`allow_empty: true`](/reference/config/workflows/#allow_empty) on a `from` fanout:

   ```yaml
   fanout:
     from: inventory
     workflow: unit
     allow_empty: true
   ```

2. Now a source step that publishes nothing lets the fanout complete at once with no children, instead of failing the task.

## Watch the children

1. Open [`sakusen tui`](/reference/cli/tui/). In the default list view, each child sits under its parent, joined by a `═` connector, and the parent shows `⑂ waiting · <n> children` while it is [`awaiting-children`](/reference/task-statuses/#statuses).
2. To read the children from an agent, call [`get_task`](/reference/mcp-tools/#get_task) on the parent. Its `task.fanout_children` lists each child's `step`, `slug`, `task_id`, `status` and `attempts`, and `task.published_items` holds each source step's list.
3. To find a child's parent from the command line, run `sakusen tasks --json`. Each child carries `fanout_parent` with the parent's `task_id`, the fanout `step` and its `item`.
4. Read the parent's log with [`sakusen logs`](/reference/cli/logs/). Lines such as `=== fanout units: waiting on 2 of 2 child task(s) ===` and `=== fanout units: 2/2 children completed (require all) ===` show the join.

## Recover a failed fanout

When too few children complete, the parent fails with an error that names the failed children.

1. Fix the cause.
2. Run `sakusen retry <parent-id> --from-step <fanout-step>`, for example:

   ```sh
   sakusen retry 12 --from-step units
   ```

   The fanout keeps the children that completed and re-runs only the failed ones. See [`sakusen retry`](/reference/cli/retry/).

## Related

- [Fanout steps reference](/reference/config/workflows/#fanout-steps)
- [Workflows and steps](/concepts/workflows-and-steps/#fanout-splits-work-into-child-tasks)
- [`sakusen publish-items`](/reference/cli/publish-items/)
- [`publish_items` MCP tool](/reference/mcp-tools/#publish_items)
- [Fanout items](/reference/template-variables/#fanout-items) and [Fanout aggregate](/reference/template-variables/#fanout-aggregate)
- [Task statuses](/reference/task-statuses/)
- [Merging guide](/guides/merging/)
