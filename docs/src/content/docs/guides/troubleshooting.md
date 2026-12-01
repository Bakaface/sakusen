---
title: Troubleshooting
description: Find the message Sakusen printed, learn what causes it, and fix it.
sidebar:
  order: 19
---

You hit an error, or a task stopped moving. This guide is organised by the message you see: find it, read its cause, then follow the steps to fix it. In the quoted messages, `<placeholder>` stands for a value Sakusen fills in.

## Before you start

- [Your first task](/start/first-task/) shows a task running from start to finish.
- [Task statuses](/reference/task-statuses/) lists every status a task can show.

## Find out what went wrong

1. Check the daemon:

   ```sh
   sakusen daemon status
   ```

   It prints `Daemon is running (PID: <pid>)` or `Daemon is not running`.
2. List your tasks and their statuses:

   ```sh
   sakusen tasks
   ```

3. Show one task. Its `Error:` line holds the task's error message, and its `Stranded:` line says why a pending task can't start:

   ```sh
   sakusen tasks <id>
   ```

4. Read the task's log, the record of its steps and its merge:

   ```sh
   sakusen logs <id>
   ```

   The same file is `.sakusen/logs/<id>/task.log` in your project.

A CLI command that fails prints `Error: <message>` and exits with status 1.

## The daemon is not running

### `failed to connect to daemon: <cause>`

**Cause:** A command that needs the daemon could not reach its socket. `sakusen daemon status` prints `Daemon is not running`. `sakusen tasks` doesn't need the daemon: it reads the task database directly when the daemon is down.

1. Start the daemon in the foreground:

   ```sh
   sakusen daemon start
   ```

2. To have it start at login and restart when it dies, install it as a user service instead:

   ```sh
   sakusen daemon install
   ```

3. Run the failed command again.

### `sakusen daemon not reachable on <socket>: <cause>`

**Cause:** `sakusen mcp` connects to the daemon once, when it starts, and never starts the daemon itself. It exits with this message when the daemon is down. A single [`wait_for_task_status`](/reference/mcp-tools/#wait_for_task_status) call that can't connect fails with `sakusen daemon not reachable: <cause>`.

1. Start the daemon with `sakusen daemon start` or `sakusen daemon install`.
2. Reconnect the MCP server from your MCP client, so `sakusen mcp` starts again and connects.

### `daemon already running (PID <pid>, socket <socket>)`

**Cause:** `sakusen daemon start` found another daemon already listening on the socket. Only one daemon runs per data directory.

1. Run `sakusen daemon status` to see its PID.
2. Use the running daemon, or stop it first with `sakusen daemon stop`.

### `protocol mismatch: …`

The full message is one of these:

```text
protocol mismatch: client speaks <protocol> for "<instance>", daemon speaks <protocol> for "<instance>"; restart the daemon or the client (reconnect the MCP server) so both run the same build
protocol mismatch: daemon speaks an unversioned protocol, <instance> client speaks protocol <protocol>; restart the daemon
```

**Cause:** The daemon and the client come from different builds, usually because you installed a new `sakusen` while the old daemon kept running.

1. Stop the old daemon:

   ```sh
   sakusen daemon stop
   ```

2. Start it again. If it runs as an installed service, the service starts it again on its own; otherwise run `sakusen daemon start`.
3. Reconnect the MCP server from your MCP client, so it runs the new build too.

## The config fails to load

Every command except `sakusen validate` loads the configuration first, and fails with `failed to load config: <cause>` when it can't. A task that starts while the configuration is broken fails with the same message.

### `failed to load config: <file>: <message>` for a removed key

**Cause:** One of your config files still uses a key that Sakusen removed. The message names the file and says what replaces the key, for example:

```text
the `claude:` block was removed: define agents under the top-level `agents:` map instead (run `sakusen init` in a fresh project for scaffolded claude agent records)
```

1. Open the file the message names.
2. Replace the key as the message says. [Removed keys](/reference/config/removed-keys/) lists every removed key with its replacement.
3. Check the file:

   ```sh
   sakusen validate
   ```

### A workflow, step or routine field `tmux` or `print` was removed

The full message is one of these:

```text
<scope> field `tmux` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is "tmux" or "headless"
<scope> field `print` was removed: execution mode now comes from the agent record — set `agent: <slug>` where the agent's `mode` is "headless" (print) or "tmux"
```

**Cause:** A workflow, step or routine sets `tmux:` or `print:`. The execution mode now belongs to the agent.

1. Remove the `tmux:` or `print:` key.
2. Set [`agent`](/reference/config/agents/#agent-references) on the workflow or step to an agent whose [`mode`](/reference/config/agents/#mode) is the one you want.

### `parse yaml: yaml: unmarshal errors:` from `sakusen validate`

The full error lists each unknown key it finds on its own line:

```text
<path>: parse yaml: yaml: unmarshal errors:
  line <n>: field <key> not found in type <type>
```

**Cause:** The file has a key Sakusen doesn't know, usually a typo. Loading ignores an unknown key in most blocks, so other commands run without the key's effect. An unknown key inside `retry:`, a workflow's or routine's `notifications:`, or `notify_if:` fails the load instead. `sakusen validate` reports the rest, except inside `git`, `workflows`, `routines` and `worktree-sync-paths`, which are decoded by their own rules; see [Config resolution](/concepts/config-resolution/#strict-where-it-matters).

1. Go to the line the error names.
2. Fix the key's spelling, or remove it. The [configuration reference](/reference/config/) lists every key.
3. Run `sakusen validate` again until it prints `<path> is valid`.

### `no .sakusen.yml found — run 'sakusen init' first`

**Cause:** `sakusen create`, `sakusen agents`, `sakusen tracks` and `sakusen routines` need a project config, and none was found from your working directory.

1. Change to your project's directory.
2. If the project has no `.sakusen.yml` yet, create one:

   ```sh
   sakusen init
   ```

## An agent is not found or has the wrong mode

### `<place>: unknown agent "<slug>"`

The full message is:

```text
<place>: unknown agent "<slug>" (no such slug under `agents:`)
```

**Cause:** A workflow, step, branch or [`default_agent`](/reference/config/agents/#default_agent) names an agent that no config file defines. `<place>` says where, for example `workflow "build" step "implementing"`. The config fails to load, so every command fails with it.

1. Run `sakusen validate` to see the message for your project file.
2. Fix the slug at the place the message names, or define the agent under [`agents`](/reference/config/agents/#agents).

### `no agent "<slug>" configured: …`

The full message is:

```text
no agent "<slug>" configured: define it under `agents:` in .sakusen.yml (or set `agent:`/`default_agent:` to an existing slug); run `sakusen init` in a fresh project to scaffold defaults
```

**Cause:** A step names no agent, nothing above it does either, and there is no agent with the slug it falls back to, `claude`. The task fails at that step.

1. Define an agent under [`agents`](/reference/config/agents/#agents), or set [`default_agent`](/reference/config/agents/#default_agent) to one you have.
2. Retry the task:

   ```sh
   sakusen retry <id>
   ```

### An agent with the wrong mode

These messages fail the config load:

```text
agent "<slug>": invalid mode "<mode>" (must be "headless" or "tmux")
<place>: loop steps cannot use a tmux-mode agent
<place>: advance: explicit requires a tmux-mode agent
<place>: parallel branches cannot use a tmux-mode agent "<slug>"
<role> "<slug>": must be a headless agent (tmux-mode agents cannot run synchronous passes)
```

**Cause:** The agent's [`mode`](/reference/config/agents/#mode) is not `headless` or `tmux`, or a place that needs one mode got an agent of the other. Loop steps, parallel branches, `merge_conflicts.agent`, `summarizer.agent` and `summarizer.slug_agent` need a headless agent; `advance: explicit` needs a tmux agent.

1. Set the record's `mode` to `headless` or `tmux`.
2. Or point the step, branch or role at another agent with the right mode.
3. Run `sakusen validate` to confirm.

## A task is stuck

### The task stays at `tmux`

**Cause:** The task paused at an interactive tmux step. It moves on when the agent ends its turn, unless the step needs you or the agent to advance it.

1. Run `sakusen tasks <id>` and read its `Step:` line.
2. Open the session and see what the agent is doing:

   ```sh
   sakusen attach <id>
   ```

   Answer it if it waits for input. Detach with `Ctrl-b d`; the agent keeps working.
3. If the step is a `human: true` step, Sakusen waits for you. When you're done, continue the task:

   ```sh
   sakusen continue <id>
   ```

4. If the step sets `advance: explicit`, it moves on when the agent calls [`advance_task`](/reference/mcp-tools/#advance_task), or when you run `sakusen continue <id>`.
5. If the `Error:` line reads `<class> error turn in step "<step>": <reason>`, the agent's turn ended on an API or usage-limit error, so Sakusen didn't advance. Attach and let the agent finish the work; when its next turn ends without an error, the task moves on.

### `<checkout> has uncommitted changes: <paths>` at `merge-blocked`

**Cause:** The task is ready to merge, but the checkout that holds the target branch has uncommitted changes, untracked files included. Sakusen never cleans that checkout for you. When more than ten paths block it, the message ends with `, and <n> more`. A task that merges into the base branch also waits with `main checkout is on branch <branch> instead of <target>` when your main checkout is on another branch.

1. Run `sakusen tasks <id>` and read the `Error:` line.
2. Commit, stash or remove the changes it names, or check the target branch out again.
3. Wait. Sakusen checks again every 10 seconds and merges as soon as the checkout is clean.

To keep files you always leave around from blocking merges, list them in [`merge.ignore_paths`](/reference/config/git/#ignore_paths). To fail the merge after a while instead of waiting, set [`merge.clean_target_timeout`](/reference/config/git/#clean_target_timeout).

### The task is `merge-failed`

The `Error:` line says why, for example:

```text
merge failed after 3 attempts: <cause>
waiting for target branch: target checkout still dirty after <duration>: <reason>
```

**Cause:** The verify command, the merge or the rebase failed, or the target checkout stayed dirty past `merge.clean_target_timeout`. The task's worktree and branch are kept.

1. Run `sakusen tasks <id>` and `sakusen logs <id>` to find the cause.
2. Fix it, for example by cleaning the target checkout.
3. Retry only the merge:

   ```sh
   sakusen retry-merge <id>
   ```

   ```text
   Task #<id> retrying merge
   ```

### `blocker task #<id> is merge-failed: retry its merge or remove the dependency`

**Cause:** The task is `pending` behind a blocker that ended `merge-failed`, so it can't start. `sakusen tasks <id>` shows this on its `Stranded:` line. With several such blockers, it reads `blocker tasks #<id>, #<id> are merge-failed: retry their merges or remove the dependencies`.

1. Fix and retry the blocker's merge with `sakusen retry-merge <blocker id>`, as in the section above.
2. Or remove the dependency:

   ```sh
   sakusen depends-on rm <id> <blocker id>
   ```

## A setup command fails

### `worktree setup failed: <cause>`

**Cause:** A [`worktree-setup-command`](/reference/config/#worktree-setup-command) or one of the [`worktree-setup-commands`](/reference/config/#worktree-setup-commands) exited non-zero in a new task worktree. The task fails before its first step. The cause reads `worktree setup command failed: exit status <code>`, followed by `Output:` and the command's output. For a command from the list, it also names which one, as `worktree setup command [<i>/<n>] failed`.

1. Run `sakusen tasks <id>` and read the command's output in the `Error:` line.
2. Run the command yourself from your project root, with `{{worktree_path}}` replaced by the task's worktree path, and fix it until it exits 0.
3. Retry the task:

   ```sh
   sakusen retry <id>
   ```

### `Warning: tmux setup command failed for task #<id>: <cause>`

**Cause:** The [`tmux-setup-command`](/reference/config/#tmux-setup-command) failed after Sakusen created the task's tmux session. This is only a warning in the daemon's output: the task keeps running.

1. Read the daemon's output: the terminal running `sakusen daemon start`, or the daemon log described in [Files and paths](/reference/files-and-paths/#data-directory) when it runs as a service.
2. Fix the command, then attach with `sakusen attach <id>` to check the session's layout.

## MCP calls fail outside a step

### `task_id is required (SAKUSEN_TASK_ID env var not set; …)`

The full messages are:

```text
task_id is required (SAKUSEN_TASK_ID env var not set; this tool must be called from a running sakusen step)
step_name is required (SAKUSEN_STEP env var not set; this tool must be called from a running sakusen step)
```

**Cause:** [`update_step_context`](/reference/mcp-tools/#update_step_context), [`publish_items`](/reference/mcp-tools/#publish_items) and [`update_track`](/reference/mcp-tools/#update_track) default their `task_id` and `step_name` from `SAKUSEN_TASK_ID` and `SAKUSEN_STEP`. Sakusen sets those only for an agent it runs in a step, so the call fails from any other session. A value that isn't a positive integer fails with `invalid SAKUSEN_TASK_ID="<value>"`.

1. Call the tool from an agent that runs inside a task's step. See [Agent environment](/reference/agent-environment/#mcp-server-and-identity-defaults).
2. Or pass `task_id`, and `step_name` where the tool has it, explicitly.

### `project_path not provided and cwd "<cwd>" is neither inside a git repository nor a directory containing .sakusen.yml`

**Cause:** A tool that works on a project, such as [`create_task`](/reference/mcp-tools/#create_task) or [`list_workflows`](/reference/mcp-tools/#list_workflows), got no `project_path`, and the MCP server's working directory isn't inside a project.

1. Pass `project_path` with your project's path.
2. Or start your MCP client from inside the project, so `sakusen mcp` runs there.

## Related

- [`sakusen daemon`](/reference/cli/daemon/)
- [`sakusen tasks`](/reference/cli/tasks/)
- [`sakusen logs`](/reference/cli/logs/)
- [`sakusen validate`](/reference/cli/validate/)
- [Task statuses](/reference/task-statuses/)
- [Removed keys](/reference/config/removed-keys/)
- [Agents reference](/reference/config/agents/)
- [Git and merging reference](/reference/config/git/)
- [Files and paths](/reference/files-and-paths/)
- [Merging guide](/guides/merging/)
- [Chaining tasks guide](/guides/chaining-tasks/)
- [Human gates guide](/guides/workflows/human-gates/)
- [Step context guide](/guides/workflows/step-context/)
- [Agents spawning tasks guide](/guides/agents-spawning-tasks/)
