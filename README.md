<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/src/assets/logo-dark.svg">
    <img src="docs/src/assets/logo-light.svg" alt="Sakusen" width="96">
  </picture>
</p>

# 作戦

Sakusen is a daemon that orchestrates coding agents through long-lived, multi-step workflows. An agent is any shell command you declare in config: [Claude Code](https://docs.claude.com/en/docs/claude-code), [Codex](https://github.com/openai/codex), [opencode](https://opencode.ai), [aider](https://aider.chat), [Gemini CLI](https://github.com/google-gemini/gemini-cli), Pi or a raw model CLI. Sakusen talks to it through a small contract of environment variables. Each task runs in its own git worktree on its own branch and moves through the steps you define in `.sakusen.yml`. That can be a single "implement" step, or a plan/implement/review chain with loops, parallel reviewers, fanned-out child tasks and human gates. Tasks report back to a terminal UI, where you watch them and decide what happens next.

<p align="center"><img src="docs/public/demo/tour.gif" alt="A tour of the Sakusen TUI: the task list with live activity sparklines, task info following a parallel review, creating a task from the composer, and the radar view" width="800"></p>

You decide what runs, how many tasks run at once, where the human gates go, and how finished work lands on your branch. Sakusen runs the agents within those limits.

> ⚠️ **Early days: expect breaking changes.** Sakusen is under active development. Its CLI, MCP tools, `.sakusen.yml` format and agent environment are held contracts, but they may still change between versions. The socket protocol and the database schema can change at any time.

**Documentation:** [sakusen.cc](https://sakusen.cc) has the tutorials, guides, concepts and full reference. This README is a short tour, and the docs site is the source of truth.

```mermaid
flowchart LR
    subgraph clients["Clients (no state of their own)"]
        cli["sakusen CLI"]
        tui["sakusen tui"]
        mcp["sakusen mcp<br/>(MCP over stdio)"]
    end
    cli <-->|Unix socket<br/>daemon.sock| daemon
    tui <--> daemon
    mcp <--> daemon
    daemon["sakusen daemon<br/>scheduler + workflow engine"] --> db[("SQLite<br/>tasks.db")]
    daemon -->|spawns| headless["Headless agents<br/>(child processes)"]
    daemon -->|spawns| tmux["tmux sessions<br/>(interactive agents)"]
    headless --> wt["Task worktrees<br/>.sakusen/worktrees/&lt;branch&gt;"]
    tmux --> wt
    headless -. "call tools" .-> mcp
    tmux -. "call tools" .-> mcp
```

One daemon serves every project on your machine. The CLI, the TUI and the MCP server are thin clients of it over a Unix socket; the daemon alone schedules tasks, keeps their state in SQLite and starts their agents. Agents work in per-task worktrees, and an agent that loads the MCP server can call back into the daemon to create follow-up tasks, publish its step output or wait on other tasks. See [Overview](https://sakusen.cc/concepts/overview/).

## Why

- **You stay in control.** A `human: true` step pauses the task at `awaiting-approval` until you continue it. Tmux-mode agents run in a session you can attach to and steer.
- **Parallelism without conflicts.** Every task gets its own git worktree and branch, so several agents work on the same repo at once without stepping on each other or on your checkout.
- **Multi-step workflows.** Chain planning, implementation and review. Loop review/implement until it converges, run reviewers in parallel, or fan a job out into child tasks that each get their own branch and merge. Step outputs flow into later prompts.
- **Bring your own agent.** Sakusen contains no model. Any CLI that can read a prompt file works, and you can pick a different agent, model or variant per step.
- **It survives a restart.** Tasks live in SQLite. Stop or restart the daemon and a running task goes back to `pending` at the step it had reached; a task that was merging resumes its merge.
- **Local first.** Sakusen needs no account and no cloud service. It is a Rust binary, a Unix socket and a SQLite file in `~/.config/sakusen/`, and agents run as you, with your own credentials.

## Install

You need a Rust toolchain ([rustup](https://rustup.rs)), `git`, `tmux`, `jq` and, for the scaffolded agents, [Claude Code](https://docs.claude.com/en/docs/claude-code) signed in as the `claude` command.

```bash
cargo install --git https://github.com/Bakaface/sakusen sakusen --locked
sakusen version     # prints "dev" for a build from the repository
```

To pin a build, add `--rev <commit>`. Building from a checkout works too:

```bash
git clone https://github.com/Bakaface/sakusen && cd sakusen
cargo build --release -p sakusen      # binary at target/release/sakusen
```

With [mise](https://mise.jdx.dev), `mise run r` (release) or `mise run b` (debug) builds the binary and links it as `~/.local/bin/sakusen`.

For shell completion, run `sakusen completion bash|zsh|fish|powershell`. See [Install Sakusen](https://sakusen.cc/start/install/).

### Claude Code plugins

The repo is a Claude Code plugin marketplace, `sakusen-local`, with two plugins:

- **`sakusen`** (`claude-code-plugin/`) registers the Sakusen MCP server (`sakusen mcp`). Load it wherever agents should create and track Sakusen tasks, including the Claude Code sessions your workflow steps start.
- **`sakusen-skills`** (`claude-code-skills-plugin/`) adds three skills: `sakusen-configurer` (writes and edits `.sakusen.yml`), `worktree-parity-audit` (finds what a fresh worktree lacks to build and test, and maps each gap to config) and `route-task` (picks a workflow for an ask and creates the task). You can skip this one.

```bash
claude plugin marketplace add Bakaface/sakusen
claude plugin install sakusen@sakusen-local
claude plugin install sakusen-skills@sakusen-local
```

From a checkout you can load them live instead: `claude --plugin-dir ./claude-code-plugin --plugin-dir ./claude-code-skills-plugin` (`mise run c` does the same with `--dangerously-skip-permissions`). Other agent CLIs register `sakusen mcp` as a stdio MCP server; see [Agents spawning tasks](https://sakusen.cc/guides/agents-spawning-tasks/).

## Quick start

```bash
# Inside any git repo:
sakusen init            # writes .sakusen.yml + user-owned agent scripts in .sakusen/agents/
sakusen daemon start    # runs the daemon in the foreground (or: sakusen daemon install)
sakusen tui             # opens the TUI
```

`sakusen init` scaffolds two Claude Code agent records, `claude` (headless) and `claude-tmux` (interactive). Both run editable scripts in `.sakusen/agents/` that need `claude` and `jq` on `PATH`. The config also gets a `claude:haiku` summarizer and a commented-out `workflows:` example, and `.gitignore` gets `.sakusen/` and `.sakusen-output.log`. To use another tool, swap the commands; Sakusen has no agent hardcoded.

Add a workflow to `.sakusen.yml` (this one is from [Your first workflow](https://sakusen.cc/start/first-workflow/)):

```yaml
on_complete: merge
default_agent: claude

agents:
  claude:
    mode: headless
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh"'
    resume_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-headless.sh" --resume'

workflows:
  - name: plan-implement-review
    steps:
      - name: plan
        human: true                      # pause for your approval
        prompt: "Write a short plan for this task: {{task.input}}"
      - name: implement
        prompt: |
          Implement this task: {{task.input}}

          Follow this plan:
          {{steps.plan.output}}

          Address this review feedback, if there is any:
          {{steps.review.output}}
      - name: review
        summarization_strategy: last_message
        prompt: |
          Review the changes on this branch for this task: {{task.input}}
          If the change is right, reply with the single word APPROVED.
          Otherwise, list what to fix.
        loop:                            # back to implement until APPROVED, at most 3 passes
          goto: implement
          max_iterations: 3
          exit_condition:
            step_output_contains: review
            marker: APPROVED
```

Commit it (a merge needs the target checkout clean), then hand Sakusen a task:

```bash
sakusen create "Add a /healthz endpoint" --workflow plan-implement-review
sakusen tasks            # list, or `sakusen tasks <id>` for detail
sakusen logs <id>        # recent log lines
sakusen continue <id>    # approve the plan when the task is awaiting-approval
```

The daemon picks up a pending task on its own when a worker slot is free. In the TUI, `n` opens the composer for a new task, `enter` shows a task's info, `l` its logs, `t` attaches to its tmux session and `c` continues (approves) it; `ctrl+h` shows every key. See [Your first task](https://sakusen.cc/start/first-task/) and [TUI keys](https://sakusen.cc/reference/tui-keys/).

## How a task runs

```mermaid
flowchart TD
    create["sakusen create / TUI / MCP create_task"] --> init["init<br/>summarizer writes title + slug,<br/>branch claimed"]
    init --> pending["pending<br/>waits for blockers<br/>and not-before time"]
    pending -->|"claimed → running;<br/>step waits for a worker slot"| wt["Worktree created at .sakusen/worktrees/&lt;branch&gt;<br/>from the target branch;<br/>sync paths + setup commands run"]
    wt --> step["Run next step<br/>render prompt → start agent<br/>(headless or tmux)"]
    step --> out["Step output saved<br/>→ {{steps.&lt;name&gt;.output}}<br/>checkpoint commit if a headless<br/>step changed files"]
    out -->|human: true| gate["awaiting-approval"]
    gate -->|sakusen continue| next
    out --> next{"loop exit<br/>condition met?"}
    next -->|no: goto earlier step| step
    next -->|yes / no loop| more{"more steps?"}
    more -->|yes| step
    more -->|fanout step| fan["awaiting-children<br/>one child task per item,<br/>each in its own worktree"]
    fan -->|"all children terminal:<br/>re-queued, joins on require"| more
    more -->|no| fin["Finalization: on_complete"]
    fin -->|none| done["completed"]
    fin -->|commit| commit["Final commit on task branch<br/>(worktree + branch kept)"] --> done
    fin -->|merge| merge["verify → land on target<br/>→ remove worktree + branch"] --> done
    merge -->|verify or merge fails| mf["merge-failed<br/>(worktree + branch kept;<br/>sakusen retry-merge)"]
    step -->|step fails after retries| failed["failed"]
```

1. **You create a task** with an input and a workflow, from the TUI, `sakusen create` or the MCP `create_task` tool. The task stores a snapshot of its workflow, so later edits to `.sakusen.yml` reach only new tasks.
2. **The daemon queues it.** A `pending` task is claimed once its blockers are `completed` and its not-before time, if any, has passed. Priority, then creation order, decides who goes first. A claimed task reads `running`, but its step waits for a free worker slot (`max_workers`, default 3).
3. **A worktree is provisioned** under `.sakusen/worktrees/`, on a new branch from `git.branch_template` (default `sakusen/{{task_id}}-{{task_slug}}`) off the target branch (`git.base_branch`, else `main`). `worktree-sync-paths` copies or links ignored files such as `.env`, and `worktree-setup-commands` installs dependencies. A task created with `--no-worktree` runs in the project directory instead.
4. **Each step runs an agent** in that worktree. Sakusen resolves the step's agent (step → workflow → `default_agent` → `claude`), writes the rendered prompt to a file, and runs the agent command with the `SAKUSEN_*` environment exported. Headless steps end when the process exits; tmux steps end when the agent drops a turn-end sentinel or you advance the task.
5. **Step output carries results forward.** A step's output (published by the agent with `update_step_output`, its final result text, or a summary of its chat) is available to later prompts as `{{steps.<name>.output}}`.
6. **Gates, loops, parallel groups and fanout** shape the run (see below).
7. **Finalization** runs the `on_complete` action (`commit` by default, or `merge`, or `none`), then writes the task summary. A worktree task that changed nothing completes at once.

The full status machine, including `merge-blocked`, `resolving-conflicts` and the reset rules, is on [Tasks and lifecycle](https://sakusen.cc/concepts/tasks-and-lifecycle/) and [Task statuses](https://sakusen.cc/reference/task-statuses/).

## Workflows

Workflows live in `.sakusen.yml` as a `workflows:` list, or as files under `.sakusen/workflows/<name>.yml` (and `~/.sakusen/workflows/` beside a global `~/.sakusen.yml`). They live in your repo, so you version and review them like code. `sakusen validate` checks a config without running anything.

| Feature | What it does | Docs |
|---|---|---|
| **Steps** | Run in order in one checkout; each step is an agent run with a templated prompt. | [Workflows and steps](https://sakusen.cc/concepts/workflows-and-steps/) |
| **Human gates** | `human: true` runs the step, then pauses at `awaiting-approval` until `sakusen continue`. | [Human gates](https://sakusen.cc/guides/workflows/human-gates/) |
| **Loops** | `loop:` jumps back to `goto` until an exit condition holds (`step_output_empty`, `step_output_contains` + `marker`, or a `command` exiting 0) or `max_iterations` is reached; `on_max_iterations: fail` refuses to land unfinished work. | [Loops](https://sakusen.cc/guides/workflows/loops/) |
| **Parallel groups** | `parallel:` starts several headless branches at once and joins them on `require` (`all`, `any` or N). Branches share the worktree by default; `isolation: worktree` gives each its own, which is how [best-of-N](https://sakusen.cc/guides/workflows/best-of-n/) works. | [Workflows reference](https://sakusen.cc/reference/config/workflows/#parallel-groups) |
| **Fanout** | `fanout:` spawns one child task per item an earlier step published (`publish_items` / `sakusen publish-items`) or per declared `nodes:` entry with `needs:` edges, waits at `awaiting-children`, then joins. With `merge: parent` children branch from and merge into the parent's branch. Up to three levels deep. | [Fanout](https://sakusen.cc/guides/workflows/fanout/) |
| **Overlays** | A project workflow with `overlay:` is a delta (`patch`, `remove`, `insert`) on the global workflow of the same name, recompiled on every load. A task can carry its own `workflow_overlay` too. | [Config resolution](https://sakusen.cc/concepts/config-resolution/#overlays) |
| **Dynamic workflows** | An agent passes its own definition as `workflow_yaml` to `create_task` (dry-run it with `validate_workflow`). Steps that have not started yet stay editable while the task runs. | [Dynamic workflows](https://sakusen.cc/guides/workflows/dynamic-workflows/) |
| **Pins** | A workflow can pin task fields (`input`, `worktree`, `branch`, `checkout`, `target`, `workdir`); one that pins `input`, `worktree` and, for a worktree task, `target` plus `branch` or `checkout` skips the New Task form. | [Workflows reference](https://sakusen.cc/reference/config/workflows/) |

Prompts use placeholders such as `{{task.input}}`, `{{steps.<name>.output}}`, `{{loop.iteration}}`, `{{track.context}}`, `{{follow_up.summary}}` and `{{prompt.<name>}}` (a shared prompt file from `.sakusen/prompts/`). See [Template variables](https://sakusen.cc/reference/template-variables/).

## Agents

Every step runs an **agent**: a shell command declared under `agents:`. Its `mode` decides how the step runs:

- **`headless`** (default): a child process in the task's worktree, with its output streamed to the task log and its answer read from `$SAKUSEN_RESULT_FILE`. Loops, parallel branches, fanout children, the merge-conflict resolver and the summarizer all need a headless agent.
- **`tmux`**: a detached tmux session you attach to with `sakusen attach <id>` or `t` in the TUI. The step advances when the agent writes a turn-end sentinel to `$SAKUSEN_DONE_DIR` (the scaffolded `claude-tmux` script does this from a Claude Code `Stop` hook) or when you advance it.

Agents also have **variants** (`claude:haiku`: the same record with some fields overridden, such as a model set in `env`) and **aliases** under `agent_aliases:` (`reviewer: claude:opus`). A `resume_command` lets an interrupted step continue its recorded session. Agents also get idle timeouts, retries with backoff for transient and quota failures, and hibernation when a tmux session sits idle. Agent records are looked up live, so a fix to a command reaches tasks that are already running.

The agent environment (`SAKUSEN_PROMPT_FILE`, `SAKUSEN_RESULT_FILE`, `SAKUSEN_TASK_ID`, `SAKUSEN_STEP`, `SAKUSEN_WORKTREE`, `SAKUSEN_PROJECT_PATH`, `SAKUSEN_SESSION_ID`, `SAKUSEN_DONE_DIR` and more) is a held contract. [Agent environment](https://sakusen.cc/reference/agent-environment/) lists all of it. See [Agents and sessions](https://sakusen.cc/concepts/agents-and-sessions/), [Agents config](https://sakusen.cc/reference/config/agents/), and the guides for [Claude Code](https://sakusen.cc/guides/agents/claude-code/) and [Codex and Pi](https://sakusen.cc/guides/agents/codex-and-pi/).

## Merging

```mermaid
flowchart TD
    start["on_complete: merge"] --> verify{"git.verify_command<br/>passes in the worktree?"}
    verify -->|no, verify_on_failure: block| mf["merge-failed"]
    verify -->|yes| ready{"target checkout clean<br/>and on the target branch?"}
    ready -->|no| blocked["merge-blocked<br/>re-checks every 10s"] --> ready
    ready -->|yes| ff{"fast-forward possible?"}
    ff -->|yes| land["git merge --ff-only<br/>(optional push to origin)"] --> done["completed<br/>worktree + branch removed"]
    ff -->|no| rebase["rebase task branch onto target<br/>in the task worktree"]
    rebase -->|conflicts| resolve["resolving-conflicts<br/>headless resolver agent"]
    resolve -->|resolved| reverify["verify again"]
    resolve -->|gave up| mf
    rebase -->|clean| reverify
    reverify --> ready
```

Sakusen never stashes, resets, discards or switches branches in your checkout. It only fast-forwards the target, so history stays linear and each task lands as one commit (checkpoint commits are folded into it). If your checkout has uncommitted changes, the task waits in `merge-blocked` and names the paths in the way. A failed merge keeps the worktree and branch; `sakusen retry-merge <id>` re-runs finalization without re-running any step, and `sakusen revert <id>` undoes a landed task. See [Worktrees and branches](https://sakusen.cc/concepts/worktrees-and-branches/), [Merging](https://sakusen.cc/guides/merging/) and [Git and merging](https://sakusen.cc/reference/config/git/).

## Tracks and routines

- A **track** is shared, persistent context for a stream of related tasks. Its context (and its parents', root first) reaches every step prompt through `{{track.context}}`, and agents append to it (or replace it) with the `update_track` MCP tool. Manage tracks with `sakusen tracks`. See [Tracks](https://sakusen.cc/guides/tracks/).
- A **routine** binds a workflow under `routines:` in `.sakusen.yml` and says when it runs: on a `cadence` (cron, `@daily`, `@every 90m`), `after` another routine completes, or on demand with `sakusen routines run <name>`. See [Routines](https://sakusen.cc/guides/routines/).

## Running supervised (launchd / systemd)

`sakusen daemon start` runs in the foreground. To have the daemon start at login and restart whenever it exits, install it as a user service:

```bash
sakusen daemon install     # write and load the service, then start it
sakusen daemon status      # daemon state plus a "Service:" line
sakusen daemon uninstall   # stop the service and remove it
```

- **macOS:** a LaunchAgent at `~/Library/LaunchAgents/com.bakaface.sakusen.daemon.plist` (`RunAtLoad` and `KeepAlive` true, `ThrottleInterval` 10s, `ExitTimeOut` 60s), loaded with `launchctl bootstrap`.
- **Linux:** a systemd user unit at `~/.config/systemd/user/sakusen.service` (or under `$XDG_CONFIG_HOME`) with `Restart=always`, `RestartSec=10` and `TimeoutStopSec=60`. To keep it running without a login session, run `loginctl enable-linger $USER` yourself; Sakusen never does.

The service's stdout and stderr go to `daemon.log` in the data directory (`~/.config/sakusen/daemon.log`, or under `$XDG_CONFIG_HOME/sakusen/`).

`install` captures `PATH`, `HOME` and, when set, `XDG_CONFIG_HOME` from the invoking shell, so agents find the same tools you have and the CLI and daemon agree on the socket. Re-run `install` after changing `PATH`; reinstalling is safe. The service runs from `$HOME`, so it never sees a project's `.sakusen.yml`. Daemon-wide settings (`max_workers`, `poll_interval`, `tmux:`) belong in the global config (`~/.sakusen.yml`) or the daemon file (`~/.config/sakusen/config.yaml`), and take effect after a daemon restart. While the service is installed, the service manager starts the daemon again after `sakusen daemon stop`; use `sakusen daemon uninstall` to stop it for good.

**The service does not capture secrets.** The service file is plaintext, so API keys and tokens have to come from your environment at run time:

- the agent's `env:` in `.sakusen.yml`, or an agent command or script that reads them (macOS keychain, 1Password CLI, a sourced file);
- macOS: `launchctl setenv NAME value` (per login session);
- Linux: `systemctl --user edit sakusen.service` with an `Environment=` drop-in.

## Where things live

| Path | Holds |
|---|---|
| `~/.config/sakusen/` (`$XDG_CONFIG_HOME/sakusen/`) | The data directory: `tasks.db`, `daemon.sock`, `daemon.pid`, `daemon.log` |
| `~/.sakusen.yml` | Global config, merged under each project's |
| `~/.config/sakusen/config.yaml` | Daemon file: machine-level config, merged under the global config |
| `<project>/.sakusen.yml` | Project config |
| `<project>/.sakusen/workflows/`, `prompts/`, `agents/`, `tracks/` | Workflow files, shared prompts, scaffolded agent scripts, track workflows |
| `<project>/.sakusen/worktrees/<branch>/` | Task worktrees (`/` in the branch name becomes `-`) |
| `<project>/.sakusen/logs/<task id>/` | Task logs, raw headless streams, verify output |

See [Files and paths](https://sakusen.cc/reference/files-and-paths/) and [Configuration](https://sakusen.cc/reference/config/) for the load order and every top-level key.

## Reference

- **CLI:** `sakusen --help` lists every command: tasks (`create`, `tasks`, `edit`, `start`, `stop`, `retry`, `continue`, `logs`, `wait`, `delete`, `cleanup`, `agents`), merging (`retry-merge`, `revert`), branches (`attach`, `detach`, `attach-branch`), `depends-on`, `tracks`, `routines`, `projects`, `step-output`, `publish-items`, `daemon`, `mcp`, `init`, `tui`, `validate`, `version`, `completion`. Each has a page under [CLI reference](https://sakusen.cc/reference/cli/).
- **MCP tools:** `create_task`, `get_task`, `list_tasks`, `update_task`, `retry_task`, `retry_merge`, `advance_task`, `stop_task`, `continue_task`, `wait_for_task_status`, `update_step_output`, `publish_items`, `list_workflows`, `validate_workflow`, `list_routines`, `run_routine`, `create_track`, `get_track`, `list_tracks`, `update_track`. See [MCP tools](https://sakusen.cc/reference/mcp-tools/).
- **Config:** [Configuration](https://sakusen.cc/reference/config/), [Workflows](https://sakusen.cc/reference/config/workflows/), [Agents](https://sakusen.cc/reference/config/agents/), [Git and merging](https://sakusen.cc/reference/config/git/), [Retry](https://sakusen.cc/reference/config/retry/), [Summarizer](https://sakusen.cc/reference/config/summarizer/), [Routines](https://sakusen.cc/reference/config/routines/), [Tracks](https://sakusen.cc/reference/config/tracks/), [Notifications](https://sakusen.cc/reference/config/notify/), [Removed keys](https://sakusen.cc/reference/config/removed-keys/).

## Project layout

A Rust workspace (edition 2024):

| Path | Contents |
|---|---|
| `crates/sakusen` | The `sakusen` binary: CLI and composition root |
| `crates/daemon` | Daemon RPC, handlers and actors; the launchd/systemd service |
| `crates/engine` | Workflow engine, merge and notifications |
| `crates/exec` | Agent, runner, git and tmux processes |
| `crates/config` | YAML loading, configuration tiers and the workflow compiler |
| `crates/store` | SQLite storage |
| `crates/client` | Transport, waiter and actions shared by the CLI, TUI and MCP server |
| `crates/tui` | Terminal UI |
| `crates/mcp` | MCP stdio bridge over the shared client |
| `crates/proto` | Wire types for the socket protocol |
| `crates/domain` | Task model, statuses, slugs, and the product name with every path derived from it |
| `tests/conformance/` | Black-box conformance suite run against the built binary |
| `docs/` | The docs site (Astro Starlight) |
| `claude-code-plugin/`, `claude-code-skills-plugin/` | The `sakusen` and `sakusen-skills` Claude Code plugins |

## Contributing

```bash
cargo build --workspace
cargo test -p <crate>                                   # unit tests of the crates you touched
cargo clippy --workspace --all-targets -- -D warnings   # lint
```

`mise run check` runs lint then the unit tests, and `mise run ds` serves the docs site locally. The conformance suite is black-box and CI runs it in full on every pull request that touches code and on every push to `main`; locally run only a targeted selection with `tests/conformance/run.sh --run '<regex>'` against `SAKUSEN_CONFORMANCE_BIN=$PWD/target/debug/sakusen`. See [Contributing](https://sakusen.cc/project/contributing/), [`CLAUDE.md`](CLAUDE.md) and [`tests/conformance/README.md`](tests/conformance/README.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
