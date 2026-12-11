---
title: Agent environment
description: The environment variables Sakusen sets for every agent it runs.
sidebar:
  order: 10
---

Sakusen runs every agent and helper command as a child of the daemon. Each process inherits the daemon's environment, then gets the variables on this page. The agent environment is a held contract: you can script against it.

For why the contract looks this way and how agent sessions are kept and resumed, see [Agents and sessions](/concepts/agents-and-sessions/).

## Variables

| Name | Value |
|---|---|
| `SAKUSEN_TASK_ID` | The task's ID. |
| `SAKUSEN_STEP` | The step name. Inside a parallel group, the branch name. `resolve-conflicts` for the merge-conflict resolver. `continue` or `tmux-direct` for an ad-hoc tmux session. |
| `SAKUSEN_WORKTREE` | Absolute path of the checkout root: the task worktree, an isolated branch's worktree, or the project root when the task runs without a worktree. It never includes `workdir`. |
| `SAKUSEN_PROJECT_PATH` | Absolute path of the project root (the main checkout). |
| `SAKUSEN_PURPOSE` | Why the process runs. See [Purposes](#purposes). |
| `SAKUSEN_AGENT` | The agent reference as written, variant modifiers included (`claude`, `claude:haiku`). |
| `SAKUSEN_TRACK_ID` | The task's track ID. Set only when the task is on a track. |
| `SAKUSEN_PROMPT_FILE` | File holding the fully rendered prompt. See [Files](#files). |
| `SAKUSEN_RESULT_FILE` | File the agent writes its final answer to. See [Files](#files). |
| `SAKUSEN_RAW_STREAM` | `<project>/.sakusen/logs/<task id>/raw-<step>.jsonl`. The agent may write its JSON event stream there; see [Headless steps](#headless-steps). |
| `SAKUSEN_SESSION_ID` | The agent session to start or resume. See [Sessions](#sessions). |
| `SAKUSEN_DONE_DIR` | `<checkout>/.sakusen/step-done`, the directory for turn-end sentinels. |
| `SAKUSEN_DONE_PREFIX` | The file name prefix of this step's sentinels: the step name with every byte outside `A-Z`, `a-z`, `0-9`, `_` and `-` replaced by `_`, or `step` when the name is empty. |
| `SAKUSEN_SENTINEL_FILE` | Path of the step's newest turn-end sentinel. |
| `SAKUSEN_TRANSCRIPT_PATH` | The `transcript_path` from the newest sentinel's payload, when it has one. |
| `SAKUSEN_LOOP_ITERATION` | The loop's current iteration number. |
| `SAKUSEN_TASK_TITLE` | The task's title. |

## Who gets which variables

✓ means always set, "track" means set when the task is on a track, and a blank cell means not set by Sakusen. A blank variable can still arrive from the daemon's environment or the agent's `env:`.

| Variable | Headless step | Tmux step | Conflict resolver | Loop exit command | Commit message command | Chat log command | Summarizer call |
|---|---|---|---|---|---|---|---|
| `SAKUSEN_TASK_ID` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | |
| `SAKUSEN_STEP` | ✓ | ✓ | ✓ | ✓ | | ✓ | |
| `SAKUSEN_WORKTREE` | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | |
| `SAKUSEN_PROJECT_PATH` | ✓ | ✓ | ✓ | ✓ | ✓ | | ✓ |
| `SAKUSEN_PURPOSE` | `step` | `step` | `merge_conflict` | `loop_exit` | `commit_message` | | the call's purpose |
| `SAKUSEN_AGENT` | ✓ | ✓ | ✓ | | | | |
| `SAKUSEN_TRACK_ID` | track | track | track | track | track | | |
| `SAKUSEN_PROMPT_FILE` | ✓ | ✓ | ✓ | | | | ✓ |
| `SAKUSEN_RESULT_FILE` | ✓ | | ✓ | | | | ✓ |
| `SAKUSEN_RAW_STREAM` | ✓ | | ✓ | | | | |
| `SAKUSEN_SESSION_ID` | with `resume_command` | on resume | | | | when recorded | |
| `SAKUSEN_DONE_DIR` | | ✓ | | | | | |
| `SAKUSEN_DONE_PREFIX` | | ✓ | | | | | |
| `SAKUSEN_SENTINEL_FILE` | | | | | | when a sentinel exists | |
| `SAKUSEN_TRANSCRIPT_PATH` | | | | | | when the sentinel has one | |
| `SAKUSEN_LOOP_ITERATION` | | | | ✓ | | | |
| `SAKUSEN_TASK_TITLE` | | | | | ✓ | | |

- **Headless step** covers parallel branches: each branch gets its own `SAKUSEN_STEP`, `SAKUSEN_AGENT`, files and raw stream.
- **Tmux step** covers the sessions `sakusen continue` and `tmux_direct` tasks start, and sessions Sakusen restores after a restart.
- **Summarizer call** covers every call to `summarizer.agent` or `summarizer.slug_agent`.
- `git.verify_command`, `worktree-setup-command`, `worktree-setup-commands` and `tmux-setup-command` get no `SAKUSEN_*` variables and no agent `env:`, only the daemon's environment.

## Purposes

| `SAKUSEN_PURPOSE` | Process |
|---|---|
| `step` | A workflow step, parallel branch or interactive session. |
| `merge_conflict` | The merge-conflict resolver. |
| `loop_exit` | A loop's `exit_condition.command`. |
| `commit_message` | `git.commit_message_command`. |
| `title` | Summarizer call that generates a task title. |
| `slug` | Summarizer call that generates a task slug. |
| `summarize` | Summarizer call that writes the final task summary. |
| `summarize_chat` | Summarizer call that turns a step's chat into its step output. |
| `summarize_chat_chunk` | Summarizer call on one chunk of a chat too long for a single call. |

## Process

| Process | Shell | Working directory | Stdin |
|---|---|---|---|
| Headless step, resolver | `sh -c <command>`, in its own process group | checkout root joined with the task's `workdir` | empty |
| Tmux step | `bash` runs the wrapper script `<checkout>/.sakusen/run-step-<step>.sh` (`run-<label>.sh` for an interactive session) inside the tmux session | checkout root joined with `workdir` | the pane |
| Loop exit command | `bash` | checkout root joined with `workdir` | the `stdin_from` step's output, or empty |
| Commit message command | `bash` | the task worktree | the staged diff |
| Chat log command | `sh` | checkout root joined with `workdir` | empty |
| Summarizer call | `sh -c <command>`, in its own process group | `title`, `slug`: the project root; `summarize`: the task worktree, or the project root without one; `summarize_chat`, `summarize_chat_chunk`: the task's checkout | empty |

- **Precedence:** an agent's `env:` is applied first and the `SAKUSEN_*` variables Sakusen sets override it. A contract variable Sakusen does not set for a process passes through from `env:`.
- **Tmux wrapper:** the wrapper script exports each variable single-quoted, runs the agent command, then `exec bash`, so the pane outlives the agent.
- **`CLAUDECODE`:** headless steps, the resolver, summarizer calls and chat log commands do not inherit the daemon's `CLAUDECODE` variable. Tmux steps, loop exit, commit message, verify and setup commands keep it. Other variables, such as `CLAUDECODEX`, always pass.

## Files

| File | Path | Used by |
|---|---|---|
| Step prompt | `<checkout>/.sakusen/step-prompt-<step>.txt` | headless and tmux steps, the resolver |
| Session prompt | `<checkout>/.sakusen/session-prompt-<label>.txt`, where `<label>` is the `SAKUSEN_DONE_PREFIX` value | interactive and restored tmux sessions |
| Step result | `<checkout>/.sakusen/step-result-<step>.txt`, removed before each spawn | headless steps, the resolver |
| Summarizer prompt and result | `prompt.txt` and `result.txt` in a fresh `sakusen-agent-*` directory under `$TMPDIR`, removed after the call | summarizer calls |
| Raw stream | `<project>/.sakusen/logs/<task id>/raw-<step>.jsonl`, removed before each spawn | headless steps, the resolver |
| Turn-end sentinel | `$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-<digits>.json` | tmux steps |

`<checkout>` is `SAKUSEN_WORKTREE`. For where these sit among Sakusen's other files, see [Files and paths](/reference/files-and-paths/).

## Headless steps

| Event | Effect |
|---|---|
| The command exits 0 | The step succeeds. Its result is the trimmed `SAKUSEN_RESULT_FILE`, or the trimmed last 50 lines of stdout when that file is missing or blank. |
| The command exits non-zero | The step fails with the exit code and the last 20 log lines. |
| `SAKUSEN_RAW_STREAM` holds a `"type":"result"` line and `SAKUSEN_RESULT_FILE` is non-empty | The turn counts as reported: Sakusen stops the agent and the step ends as if it exited 0. |
| The last `"type":"result"` line in the raw stream has `"is_error": true` | The step fails with `step "<step>" returned an error result: <result>`, even after exit 0. |
| No stdout, stderr, raw stream or result file growth for the step's `idle_timeout`, and `SAKUSEN_RESULT_FILE` was written during this spawn and is not blank | Sakusen stops the agent, logs that it wrote its result but kept running, and the step ends as if it exited 0 with that result. |
| No stdout, stderr, raw stream or result file growth for the step's `idle_timeout`, and no result written during this spawn | Sakusen stops the agent and the step fails as transient. |
| The agent called the [`fail_step`](/reference/mcp-tools/#fail_step) MCP tool during this spawn, and the command then exits (any code) or reports its result | The step fails with `step "<step>" reported failure: <reason>` and is not retried automatically. Its result, or the output it published, is recorded on the failed step. A timeout or idle timeout still applies as above. |

Inside a parallel group, `fail_step` targets one branch. That branch fails with `reported failure: <reason>`, which appears in the group's error message and aggregate, and its result is not recorded. The group's `require` decides whether the group fails; a group failed by such a branch is not retried automatically.

Stdout and stderr stream into the task log. A missing or malformed raw stream is ignored.

## Tmux steps

A tmux step starts the agent in a detached session and pauses the task at `tmux`. The agent ends a turn by writing a sentinel file:

```sh
mkdir -p "$SAKUSEN_DONE_DIR"
printf '{"session_id":"%s"}' "$id" > "$SAKUSEN_DONE_DIR/.tmp"
mv "$SAKUSEN_DONE_DIR/.tmp" "$SAKUSEN_DONE_DIR/$SAKUSEN_DONE_PREFIX-$(date +%s).json"
```

| Rule | Detail |
|---|---|
| Name | `<prefix>-<rest>.json`, where `<rest>` starts with a digit and contains no `-`. Names that start with `.` are ignored. |
| Payload | Optional JSON object. `session_id` is recorded for `resume_command` and `chat_log_command`; `transcript_path` is passed to `chat_log_command` and checked for an error turn. Other fields are ignored; an unparseable file still counts as a sentinel with an empty payload. |
| Autonomous step | A sentinel advances the task to the next step, unless the transcript shows the turn ended on an API or usage-limit error, in which case the task stays paused. |
| `human: true` or `advance: explicit` | A sentinel records the session and the task stays paused until you advance it with the `advance_task` MCP tool. |
| No sentinel | The task stays paused until advanced. |

Sakusen clears a step's old sentinels before it starts the step.

`fail_step` is rejected for tmux steps.

## Sessions

| Agent | `SAKUSEN_SESSION_ID` |
|---|---|
| Headless with `resume_command` | A fresh random UUID for each fresh run, which the agent should adopt (for example `--session-id`). When an interrupted step resumes, `resume_command` runs with the same ID and a fixed continuation prompt, up to `retry.max_resumes` times. |
| Tmux with `resume_command` | The session ID recorded from a sentinel, when Sakusen restores the session after a restart and runs `resume_command`. Without a recorded ID or `resume_command`, the session starts fresh with no ID. |
| Chat log command | The session ID recorded for the step. |

## Step output

A finished step's output is what later prompts read as `{{steps.<name>.output}}`. For where it comes from, see [`summarization_strategy`](/reference/config/workflows/#summarization_strategy). Read a saved output with [`sakusen step-output`](/reference/cli/step-output/).

## MCP server and identity defaults

The MCP server is named `sakusen` and runs as [`sakusen mcp`](/reference/cli/mcp/). Register it with your agent CLI under that name. Its tools are listed on the [MCP tools](/reference/mcp-tools/) page.

Inside a step, these calls default their identity from the environment:

| Call | Defaults |
|---|---|
| `update_step_output` MCP tool | `task_id` from `SAKUSEN_TASK_ID`, `step_name` from `SAKUSEN_STEP` |
| `fail_step` MCP tool | `task_id` from `SAKUSEN_TASK_ID`, `step_name` from `SAKUSEN_STEP` |
| `publish_items` MCP tool | `task_id` from `SAKUSEN_TASK_ID`, `step_name` from `SAKUSEN_STEP` |
| `update_track` MCP tool | `task_id` from `SAKUSEN_TASK_ID` |
| [`sakusen publish-items`](/reference/cli/publish-items/) | `--task` from `SAKUSEN_TASK_ID`, `--step` from `SAKUSEN_STEP` |

An explicit argument wins. `SAKUSEN_STEP` is trimmed. A missing variable fails the call with `task_id is required (SAKUSEN_TASK_ID env var not set; this tool must be called from a running sakusen step)` or the `step_name` equivalent; a value that is not a positive integer fails with `invalid SAKUSEN_TASK_ID="<value>"`.
