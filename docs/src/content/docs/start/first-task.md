---
title: Your first task
description: Run one task in a new project, watch Claude Code work in tmux, and see its work merged into main.
sidebar:
  order: 2
---

You create a small git project, give Sakusen one task, and watch Claude Code add a script that Sakusen then merges into `main`.

## Before you start

- Sakusen is installed and its daemon runs: `sakusen daemon status` prints `Daemon is running`.
- Claude Code, tmux, git and jq are on your `PATH`.

## 1. Create a project

Make a new git repository with one commit:

```sh
mkdir hello && cd hello
git init -b main
echo "# Hello" > README.md
git add README.md && git commit -m "Initial commit"
```

```text
Initialized empty Git repository in /Users/you/hello/.git/
[main (root-commit) d82c58b] Initial commit
 1 file changed, 1 insertion(+)
 create mode 100644 README.md
```

## 2. Initialize Sakusen

Scaffold the project's Sakusen files:

```sh
sakusen init
```

```text
Initialized Sakusen
  Config: /Users/you/hello/.sakusen.yml
  Agents: /Users/you/hello/.sakusen/agents/ (5 scaffolded scripts — user-owned, edit freely)
Detected project type: unknown
Note: the scaffolded agent scripts require `claude` and `jq` on PATH. Steps reference them via $SAKUSEN_PROJECT_PATH, so worktrees share the project-root copies (`git add -f .sakusen/agents` to share them with teammates).
```

`sakusen init` writes `.sakusen.yml`, puts the agent scripts in `.sakusen/agents/`, and adds `.sakusen/` and `.sakusen-output.log` to `.gitignore`. See [Files and paths](/reference/files-and-paths/).

## 3. Configure the workflow

Replace the whole of `.sakusen.yml` with this file:

```yaml sakusen-config
on_complete: merge
default_agent: claude-tmux

agents:
  claude-tmux:
    mode: tmux
    command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-tmux.sh"'
    resume_command: 'claude --dangerously-skip-permissions --resume "$SAKUSEN_SESSION_ID"'
    chat_log_command: '"$SAKUSEN_PROJECT_PATH/.sakusen/agents/claude-chat-log.sh"'

workflows:
  - name: default
    steps:
      - name: implement
        prompt: "{{task.input}}"
```

Each task runs the `default` workflow: one `implement` step that hands your task text to Claude Code in a tmux session, then merges the work into `main`. See [Workflows and steps](/concepts/workflows-and-steps/), and [Configuration](/reference/config/) for every key.

## 4. Commit the configuration

Commit the new file and the updated `.gitignore`, so the merge finds `main` clean:

```sh
git add .sakusen.yml .gitignore && git commit -m "Configure Sakusen"
```

```text
[main 5017a73] Configure Sakusen
 2 files changed, 17 insertions(+)
 create mode 100644 .gitignore
 create mode 100644 .sakusen.yml
```

## 5. Create the task

Give Sakusen the task:

```sh
sakusen create "Add a hello.sh script that prints Hello, Sakusen"
```

```text
Task #1 created
```

Sakusen gives the task its own git worktree and branch, so `main` stays untouched while Claude Code works. See [Worktrees and branches](/concepts/worktrees-and-branches/).

## 6. Watch the task

Open the TUI:

```sh
sakusen tui
```

The list shows task #1 on its `implement` step while Claude Code works, then `✓ done` once the work lands on `main`. See [Tasks and lifecycle](/concepts/tasks-and-lifecycle/), and [TUI keys](/reference/tui-keys/) for the keys.

## 7. Attach to Claude Code

While task #1 is on its `implement` step, press `q` to quit the TUI, then attach to the task's tmux session:

```sh
sakusen attach 1
```

You see Claude Code working on your task. Press `Ctrl-b d` to detach; Claude Code keeps working. See [Agents and sessions](/concepts/agents-and-sessions/).

When Claude Code ends its turn, Sakusen finishes the task and merges its branch into `main`. See [Tasks and lifecycle](/concepts/tasks-and-lifecycle/).

## 8. Check the result

Once the task is done, show it:

```sh
sakusen tasks 1
```

```text
Task #1
  Title:       Add a hello.sh script that prints Hello, Sakusen
  Status:      completed
  Slug:        add-a-hello-sh-script
  Project:     hello
  Branch:      sakusen/1-add-a-hello-sh-script
  Commits:     [ec515ae4bd956d69d5190dd9ac6e05937817d28e]
  Created:     2026-12-01T10:27:10+04:00
  Started:     2026-12-01T10:27:15+04:00
  Completed:   2026-12-01T10:27:36+04:00

  Input:
    Add a hello.sh script that prints Hello, Sakusen
```

The `completed` status means the work is merged. See [Task statuses](/reference/task-statuses/).

## 9. See the work on main

Show the history of `main`:

```sh
git log --oneline
```

```text
ec515ae Add hello.sh that prints Hello, Sakusen
5017a73 Configure Sakusen
d82c58b Initial commit
```

The top commit is Claude Code's work, now on `main`. Run the script:

```sh
sh hello.sh
```

```text
Hello, Sakusen
```

Next: [Your first workflow](/start/first-workflow/). To choose how a finished task lands, see [Merging](/guides/merging/).
