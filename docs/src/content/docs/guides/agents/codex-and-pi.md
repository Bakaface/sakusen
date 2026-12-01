---
title: Codex and Pi
description: Run workflow steps with the Codex CLI and the Pi CLI as headless agents.
sidebar:
  order: 2
---

You want some workflow steps to run on the Codex CLI or the Pi CLI instead of Claude Code. This guide defines an agent record for each, uses both in one workflow, and gives them the Sakusen MCP server.

Sakusen has no built-in support for either CLI. Each one is an ordinary agent record: a shell command that reads its prompt from `$SAKUSEN_PROMPT_FILE` and hands back its answer, as the [agent environment](/reference/agent-environment/) describes.

## Before you start

- You have run a workflow, as in [Your first workflow](/start/first-workflow/).
- `codex` and `pi` are on the daemon's `PATH`, and each is signed in to its provider.
- You know the [agent contract](/concepts/agents-and-sessions/#the-agent-contract).

## Run steps with Codex

1. Add a `codex` record under [`agents`](/reference/config/agents/#agents) in `.sakusen.yml`:

   ```yaml
   agents:
     codex:
       mode: headless
       command: >-
         codex exec --sandbox workspace-write
         --output-last-message "$SAKUSEN_RESULT_FILE" - < "$SAKUSEN_PROMPT_FILE"
   ```

   `codex exec` runs Codex non-interactively. The `-` makes it read the prompt from stdin, which the redirect fills from `$SAKUSEN_PROMPT_FILE`. `--output-last-message` writes Codex's final message to `$SAKUSEN_RESULT_FILE`, which becomes the step's result. `--sandbox workspace-write` selects the sandbox policy for the shell commands Codex runs.

2. Leave out [`resume_command`](/reference/config/agents/#resume_command). Sakusen gives a headless agent with `resume_command` a fresh session ID to adopt, and `codex exec` has no flag that takes one. Without it, an interrupted Codex step starts over.
3. Point a step at the record with `agent: codex`, or make it the fallback with [`default_agent`](/reference/config/agents/#default_agent).

## Run steps with Pi

1. Add a `pi` record:

   ```yaml
   agents:
     pi:
       mode: headless
       command: pi -p --session-id "$SAKUSEN_SESSION_ID" -- "$(cat "$SAKUSEN_PROMPT_FILE")"
       resume_command: pi -p --session-id "$SAKUSEN_SESSION_ID" -- "$(cat "$SAKUSEN_PROMPT_FILE")"
   ```

   `pi -p` runs the prompt, writes the final answer to stdout and exits. `--` ends option parsing, so a prompt that starts with a dash stays a message. Because nothing writes `$SAKUSEN_RESULT_FILE`, the step's result is the trimmed last 50 lines of that output.

2. Keep `resume_command`, because `--session-id` opens the session with the ID Sakusen chooses, or creates it when it is absent. With it set, each fresh run gets a new `$SAKUSEN_SESSION_ID`, and an interrupted step re-runs `resume_command` with the same ID and a short continuation prompt in `$SAKUSEN_PROMPT_FILE`, up to [`retry.max_resumes`](/reference/config/retry/#max_resumes) times.
3. Point a step at the record with `agent: pi`.

## Use both in one workflow

1. Write `.sakusen.yml` with both records and a workflow that implements with Codex and reviews with Pi:

   ```yaml sakusen-config
   default_agent: codex

   agents:
     codex:
       mode: headless
       command: >-
         codex exec --sandbox workspace-write
         --output-last-message "$SAKUSEN_RESULT_FILE" - < "$SAKUSEN_PROMPT_FILE"
     pi:
       mode: headless
       command: pi -p --session-id "$SAKUSEN_SESSION_ID" -- "$(cat "$SAKUSEN_PROMPT_FILE")"
       resume_command: pi -p --session-id "$SAKUSEN_SESSION_ID" -- "$(cat "$SAKUSEN_PROMPT_FILE")"

   workflows:
     - name: codex-then-pi
       steps:
         - name: implement
           prompt: "Implement this task: {{task.input}}"
         - name: review
           agent: pi
           prompt: |
             Review the changes in this checkout for this task: {{task.input}}
             Implementation notes:
             {{steps.implement.context}}
   ```

   `implement` names no agent, so it runs `default_agent`, Codex. `review` runs Pi and reads Codex's result through `{{steps.implement.context}}`.

2. Check the file with [`sakusen validate`](/reference/cli/validate/).
3. Create a task with [`sakusen create`](/reference/cli/create/).

This guide runs both CLIs headless only. A [tmux step](/reference/agent-environment/#tmux-steps) needs the agent to write a turn-end sentinel when it ends a turn, and this guide sets up no such hook for either CLI.

## Give the agents the Sakusen MCP tools

The Sakusen MCP server lets an agent call the [MCP tools](/reference/mcp-tools/), such as `update_step_context`. It runs as [`sakusen mcp`](/reference/cli/mcp/) over stdio and needs a running daemon.

1. Register it with Codex under the name `sakusen`:

   ```sh
   codex mcp add sakusen -- sakusen mcp
   ```

2. Register it with Pi under the same name:

   ```sh
   pi mcp add sakusen -- sakusen mcp
   ```

## Related

- [Agents reference](/reference/config/agents/)
- [Agent environment](/reference/agent-environment/)
- [Agents and sessions](/concepts/agents-and-sessions/)
- [Retry and idle timeout](/reference/config/retry/)
- [Workflows reference](/reference/config/workflows/)
- [Claude Code guide](/guides/agents/claude-code/)
- [Variants and aliases guide](/guides/agents/variants-and-aliases/)
- [Agents spawning tasks guide](/guides/agents-spawning-tasks/)
