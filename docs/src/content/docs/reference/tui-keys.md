---
title: TUI keys
description: Every keybinding in the Sakusen TUI.
sidebar:
  order: 13
---

The TUI starts with `sakusen tui` (see [`sakusen tui`](/reference/cli/tui/)). Its keys are fixed; there is no keymap file.

For what attaching to a task's tmux session does and why detaching ends nothing, see [Agents and sessions](/concepts/agents-and-sessions/).

## Key names

| Written | Key |
|---|---|
| `a`, `G`, `/` | the printable character; an uppercase letter is that letter with Shift |
| `ctrl+x` | Ctrl and the key |
| `alt+x` | Alt (Option) and the key |
| `enter`, `esc`, `tab`, `shift+tab`, `backspace`, `delete`, `space` | the named key |
| `up`, `down`, `left`, `right`, `home`, `end`, `pgup`, `pgdown` | the arrow and paging keys |
| `gg`, `dd`, `oa` | a chord: press the keys one after the other |

The help overlay (`ctrl+h`) lists every chord. While the first key of a chord is pending, any other key cancels the chord.

On every screen, any key first clears the bottom-line status or error message, then acts as listed.

## Task list

![The task list with running spinners and activity sparklines](/demo/task-list.gif)

The task list at 80×24:

```text
  作戦  project ────────────────────────────────────────────────────────────────

  ID  P  Status               Step  Age  Title
────────────────────────────────────────────────────────────────────────────────
  active
  2      ◆ review             1/1   4m   approval task
  1      ○ until 12-02 09:00  0/1   6m   pending task
  finished
  4      ✗ failed · broken    1/1   9m   failed task
  3      ✓ done               1/1   12m  completed task

  enter task info · l logs · n new task · c continue · q quit · ctrl+h help
```

### Navigation

| Key | Action |
|---|---|
| `k`, `up` | Move up one row. |
| `j`, `down` | Move down one row. |
| `ctrl+u`, `pgup` | Move up one page. |
| `ctrl+d`, `pgdown` | Move down one page. |
| `gg` | Go to the first row. |
| `G` | Go to the last row. |
| `:` then a number, `enter` | Go to that row (1 is the first). |
| `/` | Search forward; type the query, then `enter`. |
| `?` | Search backward. |
| `n` | Next match, while a search is active. |
| `N` | Previous match, while a search is active. |
| `esc` | Clear the search. |
| `enter` | Open [task info](#task-info). |
| `l` | Open the [log screen](#logs). |
| `space` | Fold or unfold the selected task's children; on a child without children, fold its parent and select it. |
| `zM` | Fold every parent. |
| `zR` | Unfold every parent. |
| `za` | As `space`. |
| `zo` | Open the selected task's fold. |
| `zc` | Close the selected task's fold; on a child without children, close its parent and select it. |
| `zO` | Open the selected task and every parent under it. |
| `zC` | Close the selected task and every parent under it; on a child without children, do so from its parent and select it. |
| `zA` | `zC` when the selected task is open, else `zO`. |
| `zx` | Drop every fold choice, so each parent returns to its default. |
| `zj` / `zk` | Go to the next / previous row with children. |
| `[z` | Go to the selected task's parent. |
| `]z` | Go to the last visible row of the selected task's subtree (of its parent's, on a child without children). |

A search stays active only through `n`, `N`, `/` and `?`. Any other key ends it and then acts as usual; `esc` only ends it.

A parent whose shown descendants have all finished (completed, failed or merge-failed) starts folded; any other parent starts open. A folded parent shows `▸n` before its title, where n is the number of hidden tasks. A fold or unfold you choose sticks across refreshes and view toggles. Search and `:` reach visible rows only.

### Actions

Each action applies to the selected task. Actions marked "asks" open the [confirmation prompt](#confirmation-prompts) first.

| Key | Action | When it applies |
|---|---|---|
| `n` | Open the [composer](#composer) for a new task. A fully pinned workflow opens the [pinned workflow prompt](#confirmation-prompts) instead. | connected, inside a project |
| `N` | As `n`, and the new task blocks the selected task. | connected, inside a project |
| `b` | Pick a local branch in the `Select Branch` dialog and create a task that checks it out in a worktree and opens a tmux session on it. | connected, inside a project |
| `alt+b` | Toggle branch view; turning it on also shows the branch column. | always |
| `P` | Open the [routine list](#routines). | connected, inside a project |
| `W` | Pick a workflow in the `Workflows` dialog and review or change it on the [workflow screen](#workflow-screen). Outside a project it shows `workflows need a project`. | inside a project |
| `s` | Stop the task (asks). | connected |
| `r` | Retry: one top-level step retries at once; several open the `Retry From Step` dialog. | connected; status `failed`, `merge-failed`, `completed` or `tmux` |
| `M` | Retry the merge (asks). | connected; status `merge-failed` |
| `R` | Revert the task's commits (asks). | connected; status `completed` or `failed` |
| `c` | Continue: on `awaiting-approval`, approve (asks); on `completed`, `failed` or `merge-failed`, open the continue composer; on `tmux`, advance to the next step, or finalize after the last one (asks). | connected |
| `p` | Set the priority in the `Select Priority` dialog. | connected |
| `dd` | Delete the task (asks). | connected |
| `t` | Attach to the task's tmux session. | always |
| `D` | Detach the branch from the task's worktree. | connected; the task has a worktree whose branch is attached |
| `A` | Reattach the branch to the task's worktree. | connected; the task has a worktree on a detached HEAD |
| `oa` | Open a step's output in the [viewer](#step-output-and-workflow-yaml). One openable step opens directly; several open the `Step Output` dialog. | connected |
| `ow` | Open the task's submitted workflow YAML in the [viewer](#step-output-and-workflow-yaml). A task on a named workflow shows `task has no dynamic workflow`. | connected |
| `ea` | Edit a step's output in `$EDITOR`. One editable step opens directly; several open the `Step Output` dialog. | connected; the step is completed and has an output |
| `ed` | Edit the task's input (description) in `$EDITOR`. | always |
| `et` | Edit the task's title in `$EDITOR`. | always |
| `ec` | Edit the task's summary in `$EDITOR`. | always |
| `ctrl+r` | Refresh the list. | connected |
| `V` | Start [visual mode](#visual-mode). | the list is not empty |

### Visual mode

`V` starts a linewise visual mode anchored on the selected row. Moving the cursor selects every row between the anchor and the cursor, inclusive. A selected folded parent also selects every task in its hidden subtree; tasks hidden by `:set nofinished` are not selected. Selected rows are highlighted, the cursor row stays highlighted as usual, and the footer reads `-- VISUAL -- n selected`.

The motions `k`, `j`, `up`, `down`, `gg`, `G`, `ctrl+u`, `ctrl+d`, `pgup` and `pgdown` move the cursor. `V` or `esc` leaves visual mode without acting. Every other key is ignored. Visual mode also ends when a refresh removes the anchor task from the list.

Each action below asks once for the whole batch, with a [prompt](#confirmation-prompts) such as `Stop 3 tasks?` that counts the tasks it applies to. It then sends one request per task, skips tasks it does not apply to, and leaves visual mode. The status line shows a summary such as `Stopped 3, skipped 2`. A failed request does not stop the batch; the summary then lists each failure, as in `Reverted 1, skipped 1, 1 failed: #12: <error>`, and shows as an error. When no selected task is eligible, no prompt opens: the status line shows `nothing to <action>` and visual mode stays on.

| Key | Action | Applies to |
|---|---|---|
| `d`, `dd` | Delete the tasks. | every selected task |
| `s` | Stop the tasks. | tasks with a run: not `pending`, `completed`, `failed` or `merge-failed` |
| `r` | Retry the tasks from their first step, as `:retry`. | status `failed`, `merge-failed`, `completed` or `tmux` |
| `M` | Retry the merges. | status `merge-failed` |
| `R` | Revert the tasks' commits. | status `completed` or `failed`, with commits |
| `p` | Pick a priority in the `Select Priority` dialog, then set it on the tasks. Cancelling the dialog keeps visual mode on. | every selected task |

Every action needs a daemon connection.

### General

| Key | Action |
|---|---|
| `:` | Open the [command line](#command-line). |
| `ctrl+h` | Toggle the [help overlay](#help-overlays). |
| `q`, `ctrl+c` | Quit the TUI. |

## Search and command input

These keys apply while typing a list search (`/`, `?`) or a command (`:`).

| Key | Action |
|---|---|
| printable character | Append it. |
| `backspace` | Delete the last character; on an empty line, close the input. |
| `ctrl+w` | Delete the last word; on an empty line, close the input. |
| `up`, `ctrl+p` | Previous history entry. |
| `down`, `ctrl+n` | Next history entry. |
| `tab` | Command line only: complete the argument of `RunTask` or `RunRoutine`. |
| `enter` | Run the search or command. |
| `esc` | Close the input. |

## Command line

Type these after `:` on the task list.

| Command | Action |
|---|---|
| `<n>` | Go to row `n`. |
| `q`, `q!`, `qa`, `qa!`, `qall`, `qall!`, `wq`, `wq!`, `wqa`, `wqa!`, `x`, `x!`, `xa`, `xa!`, `xall`, `xall!` | Quit. |
| `RunTask [workflow]` | Start a task on the named workflow, hidden ones included; with no name, pick one in the `Run Task` dialog. A fully pinned workflow creates its task at once; any other opens the composer on it. |
| `RunRoutine [routine]` | Run the named routine; with no name, pick one in the `Run Routine` dialog. A routine that needs input opens the routine input. |
| `stop <id>` | Stop a task. |
| `retry <id>` | Retry a task from its first step. |
| `retry-merge <id>` | Retry a `merge-failed` task's merge. |
| `revert <id>` | Revert a task's commits. |
| `delete <id>` | Delete a task. |
| `detach <id>` | Detach the branch from a task's worktree. |
| `attach-branch <id>` | Reattach the branch to a task's worktree. |
| `continue <id> [workflow] [prompt…]` | Continue a task, optionally on another workflow with a new prompt. |
| `edit <id> <field>=<value>…` | Set `title`, `input`, `summary` or `priority` (`low`, `medium`, `high`, `urgent`). A value is one word. |
| `depends-on <id> <blocked-by-id> [add\|remove]` | Add (default) or remove a dependency. |
| `cleanup [id]` | Clean up one finished task, or every one when no ID is given. |
| `logs <id> [tail]` | Show a task's log lines on the bottom line. |
| `validate [path]` | Validate a config file, by default `.sakusen.yml` in the working directory. Works without a daemon. |
| `create <input>` | Always fails with `project path is required`; use `n`. |
| `set <option>` | Turn a list option on. |
| `set no<option>` | Turn a list option off. |
| `set <option>!` | Toggle a list option. |
| `set inv<option>` | Toggle a list option, like `set <option>!`. |
| `noh`, `nohlsearch` | Clear the search highlight. |
| `radar` | Open the radar: the scope's running and waiting tasks as radar contacts. |

The `set` options are `number` (row numbers), `finished` (show finished tasks), `branch` (branch column), `target` (target column), `branchview` (branch view; turning it on also turns on `branch`), `animation` (the running-task spinner and the plane launch animation after a new task is created from the composer; the spinner shows a static `●` when off or when stdout is not a terminal or `NO_COLOR` is set; it also drives the radar's sweep), `activity` (the Activity column, a sparkline of each running task's recent output; shown while a task is running; independent of `animation`), `priority` (the P column), `project` (the Project column; shown only in the global view), `status` (the Status column), `step` (the Step column; also dropped automatically when the terminal is too narrow) and `age` (the Age column; likewise dropped automatically). The ID and Title columns are always shown, and a hidden column's width goes to Title. Their starting values come from `options` in the config (see [Configuration](/reference/config/)).

`:set <option>` turns an option on, `:set no<option>` turns it off, and `:set <option>!` or `:set inv<option>` toggles it. An unknown option shows `unknown option: <name>`.

## Confirmation prompts

| Prompt | Key | Action |
|---|---|---|
| any "asks" action | `y` | Confirm. |
| | `n`, `esc` | Cancel. |
| visual mode batch (`Stop 3 tasks?`) | `y` | Run the action on every eligible task and leave visual mode. |
| | `n`, `esc` | Cancel and stay in visual mode with the same selection. |
| pinned workflow (`n`, `N` on a fully pinned workflow, or `n` on its [workflow screen](#workflow-screen)) | `y` | Create the task with the workflow's pins. |
| | `e` | Open the composer with the pins locked. |
| | `n`, `esc` | Cancel. |
| global file (`gf` or `E` on the [workflow screen](#workflow-screen)) | `y` | Open the file, which every project uses. |
| | `n`, `esc` | Cancel. |
| [unsaved edit](#unsaved-edits) on the workflow screen | `e` | Reopen your text in the editor. |
| | `n`, `esc` | Discard your text. |

Other keys are ignored while a prompt shows.

## Selection dialogs

### Numbered dialogs

`Select Priority`, `Step Output`, `Retry From Step` and the workflow screen's `Save To`, `Open Include`, `Open File`, `Rename Step`, `Remove "<step>"`, `Agent`, `New Workflow`, `Create In` and `Create "<name>"` dialogs and its form's value pickers list numbered rows.

| Key | Action |
|---|---|
| `k`, `up` | Previous row. |
| `j`, `down` | Next row. |
| `ctrl+u`, `pgup` | Up half the rows. |
| `ctrl+d`, `pgdown` | Down half the rows. |
| `gg` | First row. |
| `G` | Last row. |
| `1`–`9` | Choose that row. |
| `enter` | Choose the selected row. |
| `e` | `Step Output` only: edit the selected step's output. |
| `v` | `Step Output` only: view the selected step's output. |
| `esc`, `q` | Cancel. |

Disabled rows are skipped and cannot be chosen.

### Filterable dialogs

`Run Task`, `Run Routine`, `Workflows`, `Overlay Workflow`, `Select Branch` and the composer's pickers filter their rows as you type.

| Key | Action |
|---|---|
| printable character | Add it to the filter. |
| `backspace` | Delete the last filter character. |
| `ctrl+w` | Clear the filter. |
| `up`, `ctrl+p`, `ctrl+k` | Previous row. |
| `down`, `ctrl+n`, `ctrl+j` | Next row. |
| `ctrl+u`, `pgup` | Up half the rows. |
| `ctrl+d`, `pgdown` | Down half the rows. |
| `enter` | Choose the selected row. |
| `esc` | Clear the filter; on an empty filter, cancel. `Select Branch` cancels at once. |

## Task info

Opened with `enter` on the list.

![Task info with the workflow progress rail](/demo/task-info.gif)

Task info, with the workflow's progress:

```text
  作戦  project › Task Info ────────────────────────────────────────────────────

╭──────────────────────────────────────────────────────────────────────────────╮
│ #1 seeded                                                                    │
│ ✓  1/1                                                                       │
│                                                                              │
│ Status:     completed                                                        │
│ Priority:   medium                                                           │
│ Branch:     sakusen/1-seeded                                                 │
│ Target:     main                                                             │
│ Workflow:   simple                                                           │
│ Step:       implementing (1)                                                 │
│ Created:    2026-12-01 09:41:07                                              │
│ Started:    2026-12-01 09:41:08                                              │
│ Completed:  2026-12-01 09:42:31                                              │
│                                                                              │
│ Workflow Progress                                                            │
│   ✓  implementing                                                            │
│                                                                              │
│ Input                                                                        │
│ seeded input                                                                 │
╰──────────────────────────────────────────────────────────────────────────────╯
  k up · j down · gg top · l logs · t tmux attach · esc/q back · ctrl+h help
```

| Key | Action |
|---|---|
| `k`, `up` | Scroll up one line. |
| `j`, `down` | Scroll down one line. |
| `ctrl+u`, `pgup` | Scroll up half a page. |
| `ctrl+d`, `pgdown` | Scroll down half a page. |
| `gg` | Scroll to the top. |
| `G` | Scroll to the bottom. |
| `l` | Open the [log screen](#logs). |
| `t` | Attach to the task's tmux session. |
| `gd` | Open the [diff view](#diff-view) of the whole task branch. |
| `gc` | Pick a commit and open its [diff](#diff-view). |
| `oa`, `ow`, `ea`, `ed`, `et`, `ec` | As on the [task list](#actions). |
| `yd` | Copy the task's input (description) to the clipboard. |
| `yc` | Copy the task's summary to the clipboard. |
| `ctrl+c` | Stop the task (asks). |
| `ctrl+h` | Toggle the help overlay. |
| `esc`, `q` | Back to the list. |

## Diff view

Opened with `gd` or `gc` on [task info](#task-info). The diff is a snapshot: it does not refresh while open, and pressing `gd` again reloads it.

- `gd` shows the task branch's diff, from its merge-base with the target branch to the branch tip. When the task's worktree is on the task branch, the diff goes to the worktree instead and includes staged, unstaged and untracked changes; git-ignored files are left out, and the title reads `<slug> branch diff + uncommitted`.
- `gc` opens the `Commits` dialog, a [filterable dialog](#filterable-dialogs) of the branch's commits, newest first, as `<short hash> <subject>`. `enter` shows that commit's diff, titled `<slug> commit <short hash>`. A branch without commits shows `no commits on this branch`.
- When the task branch is deleted, the diff comes from the task's recorded commits. When those are unreachable too, the status line shows `branch and commits are gone, nothing to diff`.

The diff view at 80×24, with uncommitted work in the worktree:

```text
  作戦  project › seeded branch diff + uncommitted ─────────────────────────────
 / filter files     │▾ .gitignore +1 -0 ■■■■■
 ▾ .github/workflow…│@@ -1,1 +1,2 @@
   + ci.yml         │1 1   .sakusen/
▌~ .gitignore       │  2 + .sakusen-output.log
 + wide.txt         │▾ .github/workflows/ci.yml +5 -0 ■■■■■
                    │@@ -0,0 +1,5 @@
                    │  1 + name: ci
                    │  2 + on: push
                    │  3 + jobs:
                    │  4 +   test:
                    │  5 +     runs-on: ubuntu-latest
                    │▾ wide.txt +2 -0 ■■■■■
                    │@@ -0,0 +1,2 @@
                    │  1 + short line
                    │  2 + widewidewidewidewidewidewidewidewidewidewidewidewidew
                    │      idewidewidewidewidewidewidewidewidewidewidewidewidewi
                    │      dewidewidewide
                    │
                    │
                    │
                    │
                    │
  tab switch pane · j/k move · ]f/[f next/prev file · esc/q back · ctrl+h help
```

### Panes

- **File tree**, on the left: `clamp(width / 4, 20, 40)` columns wide, and hidden below 60 columns. Folders come before files, and a chain of single-child folders shows as one row such as `.github/workflows/`. Each file is marked `+` added, `~` modified, `-` deleted or `→` renamed, and `✓` once viewed. The file under the diff cursor is marked `▌`.
- **Diff**, on the right: each file starts with a header showing its path (`old → new` for a rename), its `+added -removed` counts and a five-block change bar, followed by `@@` hunk rows and numbered lines. A line wider than the pane wraps under its text column, a tab takes 8 cells, and control characters are replaced.
- **Filter box**, above the tree: `/` filters the tree to the paths that contain the typed text, ignoring case. The diff pane is not filtered. A filter with no match shows `no matching files`.

A file's lines are replaced by a note when they cannot be shown:

| Note | When |
|---|---|
| `binary file` | The file is binary. |
| `diff too large (+N -M)` | The file's diff exceeds 5000 lines or 1 MiB, or the diff as a whole has passed 20 000 lines or 4 MiB. |
| `empty file added`, `empty file deleted`, `renamed without changes` | The change has no lines. |

At most 1000 untracked files are listed, and at most 5000 files in all; a muted row after the last file says how many more there are.

### Both panes

| Key | Action |
|---|---|
| `tab` | Move focus between the tree and the diff; the tree has focus first. Does nothing while the tree is hidden. |
| `esc`, `q` | Back to task info, as it was. |
| `ctrl+h` | Toggle the `Diff Help` overlay. |

### Tree

| Key | Action |
|---|---|
| `k`, `up` / `j`, `down` | Previous / next row. |
| `ctrl+u`, `pgup` / `ctrl+d`, `pgdown` | Up / down half a page. |
| `gg` / `G` | First / last row. |
| `enter` | On a file, scroll the diff to it; on a folder, fold or unfold it. |
| `h` / `l` | Fold / unfold the folder. |
| `za` | Toggle the folder. |
| `/` | Open the filter box. |

### Filter

| Key | Action |
|---|---|
| printable character | Add it to the filter. |
| `backspace` | Delete the last character. |
| `enter` | Keep the filter and return to the tree. |
| `esc` | Clear the filter and return to the tree. |

### Diff

| Key | Action |
|---|---|
| `k`, `up` / `j`, `down` | Move up / down one row. |
| `ctrl+u`, `pgup` / `ctrl+d`, `pgdown` | Move up / down half a page. |
| `gg` / `G` | First / last row. |
| `]f` / `[f` | Next / previous file header. |
| `]c` / `[c` | Next / previous hunk. |

`]f`, `[f`, `]c` and `[c` also work from the tree: focus moves to the diff first.
| `za` | Collapse or expand the file under the cursor. |
| `v` | Mark the file viewed and collapse it; again, undo both. |

## Radar

Opened with `:radar` on the task list. The radar shows the running tasks of the list's scope (project or global) as blips on a radar with a rotating sweep, with a `CONTACTS` panel on the right listing the same tasks: glyph, ID, current step and `k/n` progress.

![The radar](/demo/radar.gif)

- `◆` is a running task; `◇` is a task awaiting a human, blinking amber and marked `⏸` in the panel. Pending tasks are not shown.
- A task's bearing is fixed by its ID. Its range is its step progress: step 1 sits near the rim and each finished top-level step moves it inward. A task whose step count is unknown, as in the global scope, sits mid-range and shows `-`.
- A blip lights up as the sweep passes and dims afterwards; its brightness follows the task's recent output, so a silent agent is a dim blip.
- A task that completes while the radar is open pings once at the centre; one that fails shows `✕` in red for a few seconds. Both then disappear.
- Below 60×20 the radar is hidden and only the panel shows, under the note `terminal too small for the radar`.
- With `animation` off the radar is a static frame: no sweep and every blip at normal brightness.

| Key | Action |
|---|---|
| `j`, `down` | Select the next contact. |
| `k`, `up` | Select the previous contact. |
| `enter` | Open task info for the selected contact; `esc` or `q` there returns to the radar. |
| `esc`, `q` | Back to the list. |

## Logs

Opened with `l` on the list or task info. The screen opens in follow mode, tracking the end of the log.

The log screen in follow mode:

```text
  作戦  project › Logs ─────────────────────────────────────────────────────────

  #1 seeded
╭──────────────────────────────────────────────────────────────────────────────╮
│ [09:41:08]  Implement the task                                               │
│                                                                              │
│ [09:41:09] layout-log-line                                                   │
│ [09:42:30] stub-stdout-decoy                                                 │
│ [09:42:30] === Step implementing finished (exit=0) ===                       │
│ [09:42:30] === Finalization started for task #1: seeded ===                  │
│ [09:42:30] Running on_complete action: merge                                 │
│ [09:42:30] Committing changes in worktree before merge...                    │
│ [09:42:30] Running verify command: test ! -e tui-fail-merge                  │
│ [09:42:31] Verify command passed                                             │
│ [09:42:31] Checking target checkout is clean and on main...                  │
│ [09:42:31] Fast-forwarding main to branch sakusen/1-seeded...                │
│ [09:42:31] Merge successful                                                  │
│ [09:42:31] Promoted step "implementing" output to task #1 summary (13 chars) │
│ [09:42:31] Cleaning up worktree and branch...                                │
│ [09:42:31] Cleanup completed                                                 │
│ [09:42:31] === Finalization completed ===                                    │
╰──────────────────────────────────────────────────────────────────────────────╯
  FOLLOW esc normal mode · q back to list · ctrl+c stop · ctrl+h help
```

| Key | Action |
|---|---|
| `k`, `up` | Scroll up one line; leaves follow mode. |
| `j`, `down` | Scroll down one line; leaves follow mode. |
| `ctrl+u`, `pgup` | Scroll up half a page; leaves follow mode. |
| `ctrl+d`, `pgdown` | Scroll down half a page; leaves follow mode. |
| `gg` | Go to the top; leaves follow mode. |
| `G` | Go to the bottom; leaves follow mode. |
| `enter` | Follow the end of the log. |
| `w` | Toggle line wrapping. |
| `/` | Search; type the query, then `enter`. |
| `n` | Next match. |
| `N` | Previous match. |
| `t` | Attach to the task's tmux session. |
| `e` | Open the log file in `$EDITOR`. |
| `ctrl+c` | Stop the task (asks). |
| `ctrl+h` | Toggle the help overlay. |
| `esc` | Clear the search; else leave follow mode; else back to the list. |
| `q` | Back to the list. |

The log search input takes printable characters, `backspace`, `ctrl+w` (delete the last word), `enter` (search) and `esc` (close).

## Step output and workflow YAML

The viewer shows a step's output (`oa`) or a submitted workflow's YAML (`ow`).

| Key | Action |
|---|---|
| `k`, `up` | Scroll up one line. |
| `j`, `down` | Scroll down one line. |
| `ctrl+u`, `pgup` | Scroll up half a page. |
| `ctrl+d`, `pgdown` | Scroll down half a page. |
| `gg` | Scroll to the top. |
| `G` | Scroll to the bottom. |
| `e` | Edit the step's output in `$EDITOR`; only a completed step with an output is editable, and workflow YAML is not. |
| `ctrl+h` | Toggle the help overlay. |
| `esc`, `q` | Back to the list. |

## Composer

The composer opens for a new task (`n`, `N`, `RunTask`), to continue a finished task (`c`), or to give a routine its input (`RunRoutine`, `r` on the routine list). Focus moves between the prompt, the option chips and the advanced fields.

![Creating a task from the composer, with the plane launch](/demo/submit.gif)

The composer for a new task:

```text
  作戦  project › new task ─────────────────────────────────────────────────────

 ╭────────────────────────────────────────────────────────────────────────────╮
 │ ❯ Input for the agent...                                                   │
 ╰────────────────────────────────────────────────────────────────────────────╯
   workflow ▸ simple   worktree ▸ new branch   target ▸ main   priority ▸ —
   track ▸ —   schedule ▸ now   advanced …

   ○  1 steps














  enter create · ctrl+j newline · tab options · / commands · ctrl+h help
```

### Anywhere in the composer

| Key | Action |
|---|---|
| `tab` | Move focus forward: prompt, chips, advanced fields. |
| `shift+tab` | Move focus backward. |
| `alt+a` | Show or hide the advanced fields (new task only). |
| `ctrl+h` | Toggle the help overlay; in the routine input it deletes the previous character. |

### Prompt

| Key | Action |
|---|---|
| `enter` | Create the task, continue it, or run the routine. |
| `ctrl+j`, `alt+enter` | Insert a newline. |
| `/` at the start of a line | Open the `/` command menu (see [`/` commands](#-commands)). |
| `ctrl+g` | Edit the prompt in `$EDITOR`. |
| `ctrl+x` | Remove the last attached image. |
| `esc` | Cancel and go back to the list, or to the [workflow screen](#workflow-screen) the composer was opened from. |

A line of the prompt that is the path of an existing image file, starting with `/`, `~` or `.`, becomes an attached image. A workflow that pins its input locks the prompt: only `enter`, `esc` and `ctrl+x` act.

### Text editing

These keys edit the prompt and the advanced text fields.

| Key | Action |
|---|---|
| `left`, `ctrl+b` | Move left one character. |
| `right`, `ctrl+f` | Move right one character. |
| `up`, `down` | Move between prompt lines. |
| `home`, `ctrl+a` | Move to the start of the line. |
| `end`, `ctrl+e` | Move to the end of the line. |
| `alt+left`, `ctrl+left`, `alt+b` | Move left one word. |
| `alt+right`, `ctrl+right`, `alt+f` | Move right one word. |
| `backspace` | Delete the previous character. |
| `delete`, `ctrl+d` | Delete the next character. |
| `ctrl+w`, `alt+backspace` | Delete the previous word. |
| `alt+delete`, `alt+d` | Delete the next word. |
| `ctrl+u` | Delete to the start of the line. |
| `ctrl+k` | Delete to the end of the line. |

### Option chips

| Key | Action |
|---|---|
| `left`, `h` | Previous chip. |
| `right`, `l` | Next chip. |
| `enter`, `space` | Open the chip's picker; the `advanced` chip shows or hides the advanced fields. |
| `esc` | Back to the prompt. |

A new task has the chips `workflow`, `worktree`, `target` (only with a worktree), `priority`, `track`, `schedule` and `advanced`. The continue composer has only `workflow`; the routine input has none. A chip locked by a workflow pin does not open. The pickers take the [filterable dialog](#filterable-dialogs) keys, except that `esc` always closes them.

### Advanced fields

The fields are `title`, `slug`, `workdir`, `branch` and `checkout`.

| Key | Action |
|---|---|
| text editing keys | Edit the field. |
| `enter` | Create the task; on `checkout`, open the branch picker. |
| `space` | On `checkout`, open the branch picker. |
| `esc` | Back to the prompt. |

### `/` commands

Typing `/` at the start of a prompt line opens a menu. Keep typing to filter it, `up`/`down`, `ctrl+p`/`ctrl+n`, `ctrl+k`, `pgup`/`pgdown` to move, `enter` to run the command, `esc` to close the menu.

| Command | Action |
|---|---|
| `/workflow` | Pick the workflow. |
| `/worktree` | Pick new branch, existing branch or off. |
| `/target` | Pick the branch to merge into. |
| `/priority` | Pick the task priority. |
| `/track` | Pick the track the task belongs to. |
| `/schedule` | Pick the earliest start time. |
| `/title` | Focus the title field. |
| `/slug` | Focus the slug field. |
| `/branch` | Focus the new branch name field, switching to a new-branch worktree. |
| `/checkout` | Focus the existing branch field, switching to an existing-branch worktree. |
| `/workdir` | Focus the directory inside the checkout. |

The menu lists only the commands the current composer has a chip or field for.

## Routines

Opened with `P` on the list.

| Screen | Key | Action |
|---|---|---|
| routine list | `k`, `up` | Previous routine. |
| | `j`, `down` | Next routine. |
| | `enter` | Show the routine's runs. |
| | `space` | Pause or resume the routine; an on-demand routine has nothing to pause. |
| | `r` | Run the routine now; one that needs input opens the routine input. |
| | `esc` | Back to the task list. |
| | `q`, `ctrl+c` | Quit the TUI. |
| routine runs | `k`, `up` | Previous run. |
| | `j`, `down` | Next run. |
| | `esc` | Back to the routine list. |
| | `q`, `ctrl+c` | Quit the TUI. |

## Workflow screen

Opened with `W` on the list, after picking a workflow in the `Workflows` dialog, a [filterable dialog](#filterable-dialogs). The dialog lists every workflow; one that is not listed under `workflows:` is marked `hidden`. You can review each prompt and [edit it](#editing-prompts), change [fields and steps](#fields-and-steps), and create a [new workflow](#new-workflow). The screen works without a daemon connection, except for `n`.

The workflow screen at 100×18, on a project overlay:

```text
  作戦  project › Workflows › sensible ─────────────────────────── project overlay on global ✓ valid
    ◆  researching                human │ implementing                  from: global + project patch
    │                                   │ claude · 1h30m · summarize_chat (default)
▸   ○  implementing           ~ project │ ──────────────────────────────────────────────────────────
    │                                   │ Implement the plan for task #{{task.id}}.
    ⑃  checks                           │
    ├─┬ ○ review-correctness            │ <plan>
    │ └ ○ review-tests                  │ {{steps.researching.output}}
    ├─┘                                 │ </plan>
    │                                   │
    ○  reviewing                        │ ▾ {{prompt.discipline}}
    │                                   │ │ Keep the change minimal.
    ○  shipping               + project │ │ Run the tests as you go.
    │                                   │
    ■  on_complete: none      ~ project │ Update the changelog.
                                        │
                                        │
  j/k step · e edit · enter fields · o/O add step · x includes · w switch · esc/q back · ctrl+h help
```

The header names the workflow's source (`global`, `project`, `project overlay on global` or `built-in`) and shows `✓ valid` when the configuration loads, `✗ invalid` when it does not.

### Step graph

The left pane, `clamp(width × 2 / 5, 36, 60)` columns wide, draws the workflow from its first step to `on_complete`. You can select every step, parallel group, parallel branch, fanout step and declared fanout node, and the `on_complete` row. The right edge of a row shows one of:

| Mark | Meaning |
|---|---|
| `+ project` | The project overlay inserts the step. |
| `~ project` | The project overlay patches the step. On the `on_complete` row, it sets `on_complete` or `summarizer_prompt`. |
| `human` | The step waits for a human and has no mark. |

An unmarked step of an overlay is inherited from the global workflow.

### Prompt pane

The right pane shows the selected row: its name, origin and settings, then its text.

| Row | Settings | Text |
|---|---|---|
| step, parallel branch | agent, timeout, summarization strategy, `human`, and the loop of a step | the prompt with overlay patches and `prompt_append` applied, then `summarization_prompt` when set |
| parallel group | `require`, `isolation` | its branches with their agents |
| fanout step | source step or node count, child workflow, `merge`, `require` | its nodes, or the input template |
| fanout node | child workflow, `needs`, retries | its input |
| `on_complete` | the action, and whether the workflow or the config default sets it | `summarizer_prompt` |

The origin reads `from: global`, `from: project`, `from: project (inserted)`, `from: global + project patch` or `from: built-in`. A bare step reference reads `from: global`. A branch or fanout node has the origin of its step.

- A `{{prompt.<name>}}` include starts expanded: its name as a heading, then the included text, dimmed behind a `│`. `x` switches to the prompt as written.
- Task placeholders such as `{{task.input}}` are never filled in, and are highlighted.

### Narrow terminals

Below 100 columns one pane shows at a time, the step graph first, and `tab` switches. `j` and `k` move the selection from either pane.

### Configuration changes

The screen follows edits to the configuration, workflow and prompt files within about a second and keeps the selected row. When the configuration does not load, the error replaces both panes; when the workflow is gone, the screen says so. Both clear once the files are fixed. Until then only `w`, `esc`, `q` and `ctrl+h` act, and `E` while the configuration does not load.

### Editing prompts

`e` opens the selected row's prompt in `$EDITOR` (default `vi`) as written, with includes and placeholders unexpanded. On a `from:` fanout step or a fanout node it edits `input`; on `on_complete` it edits `summarizer_prompt`. A parallel group and a fanout with `nodes:` have no prompt of their own.

Only the prompt's value changes in the YAML file; comments, key order and spacing around it stay as they are. The result is checked as [`sakusen validate`](/reference/cli/validate/) checks it before the file is written. An editor that exits with an error saves nothing.

New tasks use the edited prompt. Existing tasks keep the definition stored when they were created.

#### Where an edit is saved

| Selected row | Saved to |
|---|---|
| step written in a project file, or inserted by the overlay | that file |
| step the overlay patches | the patch: its `prompt_append` text only when it sets one, otherwise its `prompt` |
| branch, fanout node or `input` of a patched step | the patch when it holds the `parallel:` or `fanout:` block, otherwise as inherited |
| inherited row (`from: global`) | asks in the `Save To` dialog |
| `on_complete` | the project file that sets `summarizer_prompt`, or that defines the workflow when nothing sets it; otherwise asks |
| any row of the built-in workflow | nowhere: it has no file |

`Save To` offers:

1. `This project only`: a patch in the project's overlay of the workflow, with `based_on` set. When the project has no overlay, the edit creates `.sakusen/workflows/<name>.yml`.
2. `Global, affects every project`: the global file.

`This project only` is disabled, with the reason, when:

- the project has no `.sakusen.yml`;
- the project lists no workflows and has no workflow files, because a project file would replace the global ones;
- the project's workflow lists its own `steps:` and names the step by a bare reference;
- the row is a branch, a fanout node or a fanout `input`, because a patch replaces the whole block;
- the workflow belongs to a global track;
- the workflow's name is not kebab-case;
- a new overlay file would change which workflows are listed, or their order.

A prompt that YAML shares through an anchor, alias or merge key, or that is in a file with several documents, is refused. Use `E` for anything `e` does not cover.

#### Unsaved edits

When a prompt cannot be saved, because the result is not valid, an edited prompt is empty or the file changed while the editor was open, the file is left alone and the error stays on the bottom lines. `e` reopens your text over the file as it is now; `n` or `esc` discards it. Other keys are ignored.

#### Opening files

`gf` opens the prompt file of a `{{prompt.<name>}}` include, from the project or else the global directory. With several includes, pick one in the `Open Include` dialog.

`E` opens the YAML file that defines the row, at its line when `$EDITOR` is `vi`, `vim`, `nvim`, `gvim`, `mvim`, `nano`, `emacs`, `emacsclient`, `kak` or `micro`. For an inherited step of a workflow the project defines, the `Open File` dialog offers the project file and the global file.

Opening a global file asks first, unless you chose it in the `Open File` dialog.

### Fields and steps

`enter`, `o`, `O`, `dd`, `J`, `K` and `a` change the YAML files that hold the workflow. Every change is checked as [`sakusen validate`](/reference/cli/validate/) checks it before a file is written, keeps comments and the text around it, and can be [undone](#undo) with `u`. New tasks use the changed workflow; existing tasks keep the definition stored when they were created.

A change that would lose a comment or move it to another step, as inside a `[…]` list that holds comments, is refused: use `E`.

A fanout node has no form, and a parallel branch or fanout node cannot be added, removed or moved: use `E`. The built-in workflow has no file; `a` copies it.

#### Fields form

`enter` opens a form over the selected row. It names the file it saves to.

| Row | Fields |
|---|---|
| agent step | `name`, `description`, `agent`, `timeout`, `human`, `summarization strategy`, `loop goto`, `loop max iterations`, `exit: step output empty`, `exit: step output contains`, `exit: marker`, `exit: command` |
| parallel branch | `name`, `description`, `agent`, `timeout`, `summarization strategy` |
| parallel group | `name`, `description`, `agent`, `timeout` |
| fanout step | `name`, `description` |
| `on_complete` | `on_complete`: `commit`, `merge` or `none` |

[Workflows](/reference/config/workflows/) describes each key.

| Key | Action |
|---|---|
| `up`, `shift+tab` / `down`, `tab` | Previous / next field. |
| typing | Edit a text field; an empty one is unset. |
| `enter`, `space` on `agent`, `human`, `summarization strategy` or `on_complete` | Pick a value, `unset` first. |
| `backspace` on the same fields | Unset the field. |
| `enter` on a text field, `ctrl+s` on any field | Save the changed fields. |
| `esc` | Close without saving. |

- An unset field shows the value that applies, marked `(inherited)` or `(default)`, or `not set`.
- A field marked `edit with E` is read-only: its value is not plain text on one line, is longer than 200 characters, or is shared through a YAML alias.
- An inherited step's `name` is read-only when the form saves to an overlay.
- Unsetting every loop field removes the loop. Any other loop field needs `loop goto`.
- The first loop change of an overlay patch copies the inherited loop into the patch.
- A refused save keeps the form open with the error.

#### Adding a step

`o` adds a step after the selected one and `O` before it. `O` on `on_complete` adds the last step.

1. `New Step` asks for a name that is unused in the workflow.
2. `Agent` lists the agents, `unset` first.
3. `$EDITOR` opens on an empty prompt. The step is written when the editor closes; an empty prompt adds nothing.

A prompt that cannot be saved is kept as an [unsaved edit](#unsaved-edits).

#### Removing a step

`dd` opens a `Remove "<step>"` dialog that names the file and lists what still uses the step. It offers `Remove`, or `Remove anyway` when something uses the step. When the workflow would not be valid without the step, the dialog gives the reason and offers only `Cancel`.

#### Moving a step

`J` moves the selected step one place down and `K` one place up.

#### Renaming a step

A changed `name` opens the `Rename Step` dialog when something refers to the step, or when the global file changes.

| Choice | Effect |
|---|---|
| `Rename and update references` | Renames the step, and updates the references in the same workflow definition. |
| `Rename only`, or `Rename` without references | Renames the step alone. |
| `Cancel` | Returns to the form. |

References elsewhere, such as an overlay of the workflow, an included prompt file or a routine's `notify_if`, are listed and never changed. For the global file, the dialog says that overlays in other projects are not checked.

#### Where a change is saved

| Selected row | Fields | `o`, `O`, `dd`, `J`, `K` |
|---|---|---|
| step written in a project file, or inserted by the overlay | that file | that file |
| step the overlay patches | the patch | `o`, `O`, `dd`: the overlay; `J`, `K`: as an inherited step |
| inherited step | asks | asks; the project file when the workflow lists its own `steps:` there |
| parallel branch | the patch when it holds the `parallel:` block, otherwise as its step | |
| `on_complete` | the project file that sets it or defines the workflow, otherwise asks | `O`: as `o` on the last step |

Asking opens the [`Save To`](#where-an-edit-is-saved) dialog. For an inherited step, `This project only` writes a `patch`, `insert` or `remove` entry to the [overlay](/reference/config/workflows/#overlay). Besides the reasons listed for prompts, it is disabled for `J` and `K`, because an overlay cannot reorder inherited steps.

An overlay that no longer changes anything stays as `overlay: {}`; its file is not deleted.

### New workflow

`a` opens the `New Workflow` dialog:

| Choice | Creates |
|---|---|
| `Blank` | a workflow with one step, whose name, agent and prompt are asked as for [a new step](#adding-a-step) |
| `Copy of "<current>"` | a copy of the workflow on the screen, with overlays applied |
| `Project overlay on a global workflow` | an empty overlay of the global workflow picked in the `Overlay Workflow` dialog |

`Blank` and `Copy` then ask where, in `Create In`: `This project` or `Global, affects every project`. A side without a `.sakusen.yml` is disabled. The name is kebab-case and unused.

The workflow is written to `.sakusen/workflows/<name>.yml` beside the `.sakusen.yml` of its side, and its name is added to `workflows:` there when the workflow would not be listed otherwise:

- A project's first `workflows:` list also gets the names of the global workflows listed until then.
- A global workflow created from a project with its own list is added to that list too.

A `Create "<name>"` dialog asks first when the default workflow changes, the built-in workflow is replaced, global workflows are added to the project's list, or hidden global workflows stop being available in the project. `Cancel` writes nothing.

The screen then shows the new workflow.

### Undo

`u` undoes the last edit made on this screen, in every file it changed, one edit deep. Undoing a new workflow removes its file and returns to the previous workflow. `u` refuses when one of the files changed since. Files edited through `gf` or `E` are not undone.

### Keys

| Key | Action |
|---|---|
| `k`, `up` / `j`, `down` | Select the previous / next row. |
| `gg` / `G` | Select the first / last row. |
| `ctrl+u`, `pgup` / `ctrl+d`, `pgdown` | Scroll the prompt up / down half a page. |
| `x` | Show includes expanded or as written. |
| `e` | [Edit the prompt](#editing-prompts). |
| `enter` | Open the [fields form](#fields-form). |
| `o` / `O` | [Add a step](#adding-a-step) after / before the selected one. |
| `dd` | [Remove the step](#removing-a-step) (asks). Any other key after `d` cancels. |
| `J` / `K` | [Move the step](#moving-a-step) down / up. |
| `a` | Create a [new workflow](#new-workflow). |
| `gf` | Open an included prompt file in `$EDITOR`. |
| `E` | Open the YAML file that defines the row in `$EDITOR`. |
| `u` | [Undo](#undo) the last edit. |
| `tab` | Below 100 columns, switch pane. |
| `w` | Pick another workflow. |
| `n` | Open the [composer](#composer) on this workflow; `esc` there returns here. A fully pinned workflow opens the [pinned workflow prompt](#confirmation-prompts) instead. Needs a connection. |
| `ctrl+h` | Toggle the `Workflow Help` overlay. |
| `esc`, `q` | Back to the list. |

## Help overlays

`ctrl+h` opens the help overlay of the task list, task info, logs, the viewer, the composer, the diff view (`Diff Help`) and the workflow screen (`Workflow Help`).

| Key | Action |
|---|---|
| `j`, `down` | Scroll down one line, when the overlay does not fit. |
| `k`, `up` | Scroll up one line. |
| `ctrl+d`, `pgdown` | Scroll down half a page. |
| `ctrl+u`, `pgup` | Scroll up half a page. |
| `/` | Search forward: open the search prompt on the close line. |
| `?` | Search backward. |
| `enter` | Run the search typed in the prompt. |
| `n` | Next match, in the search's direction. |
| `N` | Previous match. |
| `esc` | Clear the active search; with no search, close the overlay. |
| `ctrl+h` | Close the overlay. |
| `q` | Close the overlay on task info, logs, the viewer, the diff view and the workflow screen. |

The search prompt takes typed characters, `backspace` and `ctrl+w`; `enter` runs the search and `esc` cancels it. A search matches the overlay's lines ignoring case, scrolls the match to the top of the body, underlines every matching line and highlights the current one; the close line shows `/query [k/n]`. A search with no match does nothing. Closing the overlay discards the search.

While the search prompt is open, it takes every printable key, so `j`, `k`, `n` and `q` go into the query; `ctrl+h` still closes the overlay. Other keys are ignored while an overlay shows.
