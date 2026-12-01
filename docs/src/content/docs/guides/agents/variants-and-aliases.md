---
title: Variants and aliases
description: Run one agent with a different model, name agents by role, and choose which agent a step or task runs.
sidebar:
  order: 3
---

You want some steps to run Claude Code on a stronger model, your workflows to name roles such as `reviewer` instead of agent records, and a say in which agent runs by default and for a single task. This guide adds a variant, names roles with aliases, sets the default agent and picks an agent for one task.

## Before you start

- You have a project with a `.sakusen.yml` that defines at least one agent, as in [Your first workflow](/start/first-workflow/).
- [Agents and sessions](/concepts/agents-and-sessions/) explains what an agent record is.

## Add a model variant

A variant is a named partial record under its parent, so you change only the fields that differ and don't copy the record.

1. Start from the `claude` record that `sakusen init` scaffolds. Its script runs Claude Code, which reads its model from the `ANTHROPIC_MODEL` environment variable, so set the usual model in [`env`](/reference/config/agents/#env):

   ```yaml
   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'
       env:
         ANTHROPIC_MODEL: sonnet
   ```

2. Add a [`variants`](/reference/config/agents/#variants) entry that sets only the field that differs:

   ```yaml
   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'
       env:
         ANTHROPIC_MODEL: sonnet
       variants:
         opus:
           env:
             ANTHROPIC_MODEL: opus
   ```

   The variant `claude:opus` inherits every field of `claude`. Its `env` merges with the parent's per key, and the variant's value wins.

3. Set a step's `agent` to `claude:opus`:

   ```yaml
   steps:
     - name: plan
       agent: claude:opus
       prompt: "Plan this task: {{task.input}}"
   ```

4. Run `sakusen validate` in the project directory. It loads your global config too and resolves every agent reference, and prints `<path> is valid` when they all resolve. A reference to a variant the parent doesn't declare fails with `unknown agent`. `sakusen validate --file-only` skips agent references, so don't use it for this check.

Variant names are kebab-case, and a variant can't declare its own `variants`. If a more local config file redefines the parent, the parent's variants are dropped; see [`agents`](/reference/config/agents/#agents).

## Combine two variants

1. Declare a second variant that sets a different field or `env` key:

   ```yaml
   variants:
     opus:
       env:
         ANTHROPIC_MODEL: opus
     with-plugins:
       env:
         USE_PLUGINS: "true"
   ```

2. Reference both, separated by colons: `claude:opus:with-plugins`. The order doesn't matter, so `claude:with-plugins:opus` is the same agent.
3. Run `sakusen validate`. Two variants that set the same field or `env` key to different values fail the load, and so does a variant named twice.

`merge_conflicts.agent`, `summarizer.agent` and `summarizer.slug_agent` don't take a combined reference directly; give it an alias instead. See [Agent references](/reference/config/agents/#agent-references).

## Name roles with aliases

An alias lets a workflow say what a step is for, so you can change the agent behind a role in one place.

1. Add [`agent_aliases`](/reference/config/agents/#agent_aliases), mapping each role to an agent, a variant or a combined reference:

   ```yaml
   agent_aliases:
     implementer: claude:opus
     reviewer: claude
   ```

2. Use the alias wherever an agent reference goes:

   ```yaml
   steps:
     - name: review
       agent: reviewer
       prompt: Review the change.
   ```

3. To move a role to another agent, change only its alias target. Aliases merge one by one across config files, so a project `.sakusen.yml` can re-point one alias from your global `~/.sakusen.yml` and keep the rest.

An alias name is kebab-case, must not equal an agent or variant name, and must point straight at an agent: an alias that targets another alias fails the load. The step's `SAKUSEN_AGENT` variable holds the reference as written, so a step that runs `reviewer` sees `reviewer`.

## Set the default agent

1. Set [`default_agent`](/reference/config/agents/#default_agent) to an agent, variant or alias:

   ```yaml
   default_agent: implementer
   ```

   A step runs it when neither the step nor its workflow sets `agent`. The full rule is in [Selection order](/reference/config/agents/#selection-order).

2. Run `sakusen validate`. An explicit `default_agent` that resolves to no agent fails with `default_agent: unknown agent`.

Without `default_agent`, a step falls back to `claude`. If you have no `claude` agent, the load still succeeds, but the step fails when it runs with `no agent "claude" configured`.

## Pick an agent for one task

`sakusen create` and the `create_task` MCP tool have no agent option, so you pick the agent through the workflow the task runs.

### From the command line

1. Add a workflow whose [`agent`](/reference/config/workflows/#agent) names the agent. Every step without its own `agent` runs it:

   ```yaml
   workflows:
     - name: implement-opus
       agent: claude:opus
       steps:
         - name: implement
           prompt: "Implement this task: {{task.input}}"
   ```

2. Create the task with that workflow:

   ```sh
   sakusen create --workflow implement-opus "Add a greet.sh script"
   ```

### From an agent, over MCP

1. Call [`create_task`](/reference/mcp-tools/#create_task) with a `workflow_yaml` that sets `agent`, instead of naming a workflow:

   ```json
   {
     "input": "Add a greet.sh script",
     "workflow_yaml": "agent: claude:opus\nsteps:\n  - name: implement\n    prompt: \"Implement this task: {{task.input}}\"\n"
   }
   ```

2. Sakusen checks the agent references in `workflow_yaml` against the project's config, as it checks a named workflow, and rejects the task if one doesn't resolve.

## Complete example

This `.sakusen.yml` puts the recipes together: a variant, a combined reference behind an alias, a default agent and a per-task workflow.

```yaml sakusen-config
default_agent: implementer

agents:
  claude:
    mode: headless
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
    resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'
    env:
      ANTHROPIC_MODEL: sonnet
      USE_PLUGINS: "false"
    variants:
      opus:
        env:
          ANTHROPIC_MODEL: opus
      with-plugins:
        env:
          USE_PLUGINS: "true"

agent_aliases:
  implementer: claude:opus
  reviewer: claude:opus:with-plugins

workflows:
  - name: build
    steps:
      - name: implement
        prompt: "Implement this task: {{task.input}}"
      - name: review
        agent: reviewer
        prompt: Review the change.
  - name: quick
    agent: claude
    steps:
      - name: implement
        prompt: "Implement this task: {{task.input}}"
```

The `build` workflow's `implement` step runs `implementer`, the default, and its `review` step runs `reviewer`. `sakusen create --workflow quick` runs the whole task on `claude` with Sonnet.

## Related

- [Agents reference](/reference/config/agents/)
- [Workflows reference](/reference/config/workflows/)
- [Agent environment](/reference/agent-environment/)
- [Agents and sessions](/concepts/agents-and-sessions/)
- [Config resolution](/concepts/config-resolution/)
- [`sakusen validate`](/reference/cli/validate/)
- [Claude Code guide](/guides/agents/claude-code/)
- [Codex and Pi guide](/guides/agents/codex-and-pi/)
- [Multiple projects guide](/guides/multiple-projects/)
