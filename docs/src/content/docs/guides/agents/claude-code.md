---
title: Claude Code
description: Run workflow steps with Claude Code, headless or in tmux, and give Claude Code the Sakusen MCP tools.
sidebar:
  order: 1
---

You want your workflow steps to run Claude Code, some on their own and some in a terminal you can watch. This guide uses the agent records `sakusen init` scaffolds, picks headless or tmux per step and per workflow, and installs the Claude Code plugin that lets Claude drive Sakusen.

## Before you start

- [Your first task](/start/first-task/) and [Your first workflow](/start/first-workflow/) walk you through `sakusen init` and a first run.
- [Agents and sessions](/concepts/agents-and-sessions/) explains the two agent modes and how sessions resume.
- Claude Code (the `claude` command) and `jq` are on your `PATH`.

## Scaffold the Claude Code agents

1. In the root of a git repository, run:

   ```sh
   sakusen init
   ```

   It writes `.sakusen.yml`, copies five user-owned files into `.sakusen/agents/` and adds `.sakusen/` and `.sakusen-output.log` to `.gitignore`. A file already in `.sakusen/agents/` is left as it is.

2. Read the files it wrote. Each is yours to edit:

   | File | What it does |
   |---|---|
   | `claude-headless.sh` | Runs `claude -p` with the step prompt in stream-json mode and pipes the output through `claude-stream-format.sh`. |
   | `claude-stream-format.sh` | Prints readable log lines and writes the final result text to `$SAKUSEN_RESULT_FILE`. |
   | `claude-tmux.sh` | Starts interactive `claude` with the step prompt and loads the hook in `claude-settings.json`. |
   | `claude-settings.json` | A Claude Code `Stop` hook that writes a turn-end sentinel into `$SAKUSEN_DONE_DIR`. |
   | `claude-chat-log.sh` | Prints a tmux step's conversation from its Claude Code transcript. |

3. Read the two agent records in `.sakusen.yml`:

   ```yaml
   default_agent: claude

   agents:
     claude:
       mode: headless
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
       resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'
       variants:
         haiku:
           env:
             ANTHROPIC_MODEL: haiku
     claude-tmux:
       mode: tmux
       command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-tmux.sh"'
       resume_command: 'claude --dangerously-skip-permissions --resume "$SAKUSEN_SESSION_ID"'
       chat_log_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-chat-log.sh"'
   ```

   `claude` runs a step as a subprocess with no terminal. `claude-tmux` runs it in a tmux session you can attach to. The commands reach the scripts through `$SAKUSEN_PROJECT_PATH`, so every task worktree uses the copies in your main checkout. Each key is described in the [agents reference](/reference/config/agents/).

4. To share the scripts with your team, add them to git despite the ignore rule:

   ```sh
   git add -f .sakusen/agents
   ```

## Choose headless or tmux for each step

A step runs the agent its own `agent` names, else its workflow's `agent`, else [`default_agent`](/reference/config/agents/#default_agent), else `claude`. The agent's `mode` decides how the step runs.

1. Leave `agent` unset on steps that need no human. With the scaffolded `default_agent: claude`, they run headless.
2. Set [`agent`](/reference/config/workflows/#agent-step) to `claude-tmux` on a step you want to watch or steer:

   ```yaml
   steps:
     - name: review
       agent: claude-tmux
       prompt: Review the changes with me.
   ```

3. To run every step of a workflow in tmux, set the workflow's [`agent`](/reference/config/workflows/#agent) instead. A step's own `agent` still wins.
4. Keep loop steps, parallel branches and fanout children on a headless agent: a tmux agent there fails the load.

This complete `.sakusen.yml` has a `build` workflow that implements headless and reviews in tmux, and a `pair` workflow that runs in tmux throughout:

```yaml sakusen-config
default_agent: claude

agents:
  claude:
    mode: headless
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
    resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'
  claude-tmux:
    mode: tmux
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-tmux.sh"'
    resume_command: 'claude --dangerously-skip-permissions --resume "$SAKUSEN_SESSION_ID"'

workflows:
  - name: build
    steps:
      - name: implement
        prompt: "Implement: {{task.input}}"
      - name: review
        agent: claude-tmux
        prompt: Review the changes for task {{task.id}} with me.
  - name: pair
    agent: claude-tmux
    steps:
      - name: pair
        prompt: "Work on this with me: {{task.input}}"
```

When a tmux step starts, run [`sakusen attach`](/reference/cli/attach/) with the task ID to join the session. When Claude Code ends a turn on an autonomous tmux step, the task moves to the next step, unless the turn ended on an API or usage-limit error.

## Check how the scripts meet the agent contract

Sakusen talks to an agent only through `SAKUSEN_*` variables and files; the [agent environment](/reference/agent-environment/) lists them. If you edit the scripts, keep each of these links intact.

1. **Prompt:** both `claude-headless.sh` and `claude-tmux.sh` read the rendered step prompt from `$SAKUSEN_PROMPT_FILE`. Sakusen never passes the prompt as an argument.
2. **Result:** `claude-stream-format.sh` writes the text of Claude Code's final `result` event to `$SAKUSEN_RESULT_FILE`. Sakusen takes that file, trimmed, as the headless step's result, and falls back to the end of the output when it is empty.
3. **Session ID:** for a headless agent with a `resume_command`, Sakusen puts a new UUID in `$SAKUSEN_SESSION_ID` for each fresh run. `claude-headless.sh` passes it as `--session-id`; called with `--resume` as its first argument, it passes `--resume` with the same ID instead.
4. **Turn end:** `claude-tmux.sh` starts `claude` with `--settings` pointing at `claude-settings.json`. After every turn, its `Stop` hook writes Claude Code's hook payload to `$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-<timestamp>.json`. That file is the turn-end sentinel: it advances an autonomous tmux step, and its `session_id` is recorded for the step. Without the hook, a tmux step waits until you advance it.

## Resume interrupted sessions

1. Keep [`resume_command`](/reference/config/agents/#resume_command) on both records. Without it, an interrupted step starts over with a new conversation.
2. For a headless step, nothing else is needed. To cap how many times an interrupted step resumes, set [`retry.max_resumes`](/reference/config/retry/#max_resumes). For how resume works, see [Sessions and resume](/concepts/agents-and-sessions/#sessions-and-resume).
3. For a tmux step, Sakusen runs `resume_command` instead of `command` when it recreates the step's session and has a session ID from a sentinel. The scaffolded command reopens that Claude Code conversation with `claude --resume`.

## Summarize a tmux step's chat

A tmux step has no result file, so its [step context](/reference/agent-environment/#step-context) can come from a summary of its conversation.

1. Keep [`chat_log_command`](/reference/config/agents/#chat_log_command) on the tmux record, and point it at `claude-chat-log.sh` by its absolute path. It is valid only on a tmux agent.

   ```yaml
   chat_log_command: '"/path/to/your/project/.sakusen/agents/claude-chat-log.sh"'
   ```

2. Sakusen runs it in the task's checkout with `SAKUSEN_SESSION_ID` and, from the newest sentinel, `SAKUSEN_TRANSCRIPT_PATH`. It doesn't set `SAKUSEN_PROJECT_PATH` for this command, as [who gets which variables](/reference/agent-environment/#who-gets-which-variables) shows, so the scaffolded `$SAKUSEN_PROJECT_PATH` path doesn't reach the script. `claude-chat-log.sh` reads that transcript, or finds the session file under `~/.claude/projects/` by its ID, and prints each user and assistant message.
3. Leave the step's [`summarization_strategy`](/reference/config/workflows/#summarization_strategy) at its default, `summarize_chat`, so the [summarizer](/reference/config/summarizer/) turns the printed chat into the step context. A context Claude publishes with the `update_step_context` MCP tool wins over the summary.

## Give Claude Code the Sakusen tools

This repository is a Claude Code plugin marketplace named `sakusen-local` with two plugins: `sakusen`, which registers the Sakusen MCP server by running [`sakusen mcp`](/reference/cli/mcp/), and `sakusen-skills`, which adds these skills:

- `sakusen-configurer` writes and edits `.sakusen.yml`: workflows, steps, agents and the other settings.
- `worktree-parity-audit` finds what a fresh worktree lacks to run the project's tests and linters, and maps each gap to a `.sakusen.yml` key.
- `route-task` picks a workflow from `list_workflows` for an ask and creates the task, running the workflow as-is, adjusting it for that task with a `workflow_overlay`, or passing a dynamic workflow with `workflow_yaml`.

1. Add the marketplace:

   ```sh
   claude plugin marketplace add Bakaface/sakusen
   ```

2. Install both plugins:

   ```sh
   claude plugin install sakusen@sakusen-local
   claude plugin install sakusen-skills@sakusen-local
   ```

   Both install at user scope by default, so they load in the Claude Code sessions your steps run too. Those sessions need the MCP tools but rarely the skills, which is why the skills are a separate plugin: you can disable `sakusen-skills` for them and keep the MCP server on.

3. Make sure the daemon is running. The MCP server talks to it and does not start one.

With the server loaded, Claude can:

- create tasks with `create_task`, choosing a workflow from `list_workflows` or passing its own with `workflow_yaml`;
- adjust a named workflow for one task by passing a [`workflow_overlay`](/reference/mcp-tools/#create_task) to `create_task`;
- check tasks with `list_tasks` and `get_task`, and wait on them with `wait_for_task_status`;
- publish a step's context with `update_step_context`, or the items a fanout step spawns with `publish_items`;
- advance a task paused on a tmux step with `advance_task`;
- dry-run a workflow with `validate_workflow`.

The [MCP tools reference](/reference/mcp-tools/) lists every tool and parameter.

## Related

- [Agents and sessions](/concepts/agents-and-sessions/)
- [Agents reference](/reference/config/agents/)
- [Agent environment](/reference/agent-environment/)
- [MCP tools](/reference/mcp-tools/)
- [`sakusen init`](/reference/cli/init/)
- [Variants and aliases guide](/guides/agents/variants-and-aliases/)
- [Agents spawning tasks guide](/guides/agents-spawning-tasks/)
