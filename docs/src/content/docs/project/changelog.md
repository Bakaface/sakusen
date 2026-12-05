---
title: Changelog
description: Changes to Sakusen on main, grouped by type, from the conventional commit subjects.
sidebar:
  order: 2
---

Changes are listed from the conventional commit subjects on `main`. Only `feat`, `fix`, `perf` and `revert` commits appear; older entries use names that have since changed.

## Unreleased

Since `v0.1.0`, including the rewrite in Rust.

### Breaking changes

- replace periodics with routine bindings
- rename step context to step output, task context to task summary, and `step_prompt_append` to `step_context`, with no aliases for the old names. Step output: `{{steps.<n>.context}}` is `{{steps.<n>.output}}` and `{{artifacts.<n>}}` is removed; `update_step_context` (argument `context`) is `update_step_output` (argument `output`); `sakusen step-context` is `sakusen step-output`; `require_context` is `require_output`; `step_context_empty`, `step_context_contains` and `step_context_nonempty` are `step_output_empty`, `step_output_contains` and `step_output_nonempty`; `get_task`'s `include_step_contexts` and `step_contexts` are `include_step_outputs` and `step_outputs`; the `context` field of StepInfo and StepPassInfo is `output`. Task summary: `{{task.context}}`, `{{follow_up.context}}` and `{{tasks.<id>.context}}` are `{{task.summary}}`, `{{follow_up.summary}}` and `{{tasks.<id>.summary}}`; the `context` field of TaskInfo is `summary`; `sakusen edit --context/-c` is `--summary/-s`. Step context: `update_task`'s `step_prompt_append` field is `step_context`, and `sakusen edit --step-prompt-append` is `--step-context`

### Features

- **tui:** add task tree view for follow-up and fanout children
- **merge:** push follow-up merge into origin's branch when on origin
- **retry:** make failed step retries configurable, default 2 attempts
- **merge:** push target branch to origin after merge
- **tasks:** add follow-up tasks with origin summary interpolation
- **tui:** add list step/age columns, log search and styling, and wide-glyph width fixes
- **tui:** replace new task form with popover composer
- **tui:** confirm before creating a fully pinned task
- **tui:** redesign task info with workflow graph
- **tui:** brighten status palette and colour running work
- **tui:** share screen chrome, scroll help and show inline errors
- **tui:** add workflow graph renderer
- **tui:** add theme tokens and status vocabulary
- **dynamic:** edit remaining steps of a started dynamic workflow
- **dynamic:** add child workflow YAML, pre-start edits and TUI view
- **dynamic:** store dynamic workflows and inject them via create_task
- **config:** add dynamic workflow validation with actionable errors
- **merge:** merge anyway on failed verify and optionally spawn a fix task
- **config:** let project prompt files extend the global passage of the same name
- **config:** warn on unknown step refs and overlay-dropped global steps
- **config:** resolve fan-out children from global pool
- **cli:** run task-id commands without a project config
- **template:** expose verify and worktree vars, warn on merge without worktree
- **supervision:** process groups, persisted pids, idle timeouts, tmux auto-restore
- **daemon:** restore vanished or idle autonomous tmux sessions with capped retries and sleep guard
- **workflow:** supervise headless steps with idle timeout, sleep-aware deadline and timeout retries
- **daemon:** persist agent process groups and reap orphans at startup
- **config:** add idle_timeout and retry.max_timeouts; fix runner group stop races
- **db:** add agent_processes table and timeout_attempts counter
- **runner:** run agents in their own process group and reap it on exit
- **checkpoints:** per-step wip commits and idempotent create_tasks_and_wait
- **session:** record headless session ids and resume them on retry
- **workflow:** log explicit restart for headless steps reset by retry or continue
- **scaffold:** pass session id to claude-headless.sh and declare resume_command
- **daemon:** add retry_task resume to continue the stopped-at step's headless session
- **workflow:** record and resume headless agent sessions
- **db:** add headless chat session columns and tmux-scoped chat lookups
- **config:** allow headless resume_command and add retry.max_resumes
- **workflow:** classify step failures and retry transient ones with backoff
- **workflow:** retry loop exit gate failures with backoff
- **daemon:** block tmux auto-advance on API error turns
- **tui:** surface step retry attempts and last failure class
- **daemon:** schedule transient and quota step failures for retry with backoff
- **workflow:** classify headless step failures and detect exit-0 error results
- **db:** persist step retry attempts and last failure class
- **config:** add retry block with per-tier resolution and validation
- **workflow:** add step failure classifier and retry backoff math
- **merge:** keep full verify output in verify.log and lead failures with the failing test
- **service:** supervise daemon via launchd/systemd with auto-restart
- **cli:** let task-id commands run outside a project
- **daemon:** resume interrupted tasks at their running step
- add a command to remove a project from the registry
- **fanout:** let a fanout from-step publish nothing with allow_empty
- **merge:** add git.verify_parent_merges to skip verify on child-into-parent merges
- let a configured command write the daemon's commit messages
- add declared graph nodes with needs to the fanout step
- **tui:** render fanout node rows in dependency order
- **daemon:** wake node-fanout parents on any terminal child and list nodes
- **workflow:** run fanout nodes when their needs complete
- **config:** add fanout nodes with needs and validation
- add a native fanout step that spawns child tasks from published items
- **tui:** show fanout badge and child sub-rows in task info
- **daemon:** surface fanout in list_workflows and get_task
- **workflow:** retry failed fanout children and reuse them on parent retry
- **workflow:** run fanout steps that spawn and join child tasks
- **daemon:** add publish_items handler, MCP tool and CLI
- **db:** add fanout child columns and published items storage
- **config:** add fanout step config and validation
- isolated worktrees for parallel branches (isolation: worktree)
- **tui:** show isolated parallel branch worktree state
- **workflow:** remove isolated branch worktrees with the task worktree
- **agent:** count isolated parallel branches against max_workers
- **workflow:** run isolated parallel branches in their own worktrees
- **config:** add parallel.isolation key with worktree:false validation
- **tmux:** name task sessions after the task slug
- reload config when a workflow file changes
- log loop exit command output on exit 0 and 1
- stop agent-created tasks from overwriting the project worktree default
- let child tasks merge into their parent's branch
- allow a loop to repeat its own step
- stop a periodic's headless step from launching two agent processes
- retry only the merge of a merge-failed task
- stop stale lint cache from failing verify
- loop option to fail the task at the iteration cap
- loop exit condition that runs a command
- validate task status transitions
- run a verify command before merging a task
- enable errcheck and handle unchecked errors
- **tasks:** add not-before time and after triggers
- **mcp:** add task status waiter for non-task callers
- **notify:** add per-workflow and per-periodic overrides
- **tasks:** start agents in a subdirectory of the worktree
- **daemon:** add exclusive_workdir lock for root tasks
- **tmux:** add explicit-advance mode for tmux steps
- **merge:** surface and time out dirty-target waits
- **scaffold:** show tool args in claude stream formatter
- hibernate idle tmux task sessions
- tUI: surface awaiting-children status and its children
- allow attaching a track to an existing task
- fail dependent tasks when their blocker fails
- add wayfinder-on-sakusen adapter skill and workflows
- **config:** resolve project by nearest .sakusen.yml
- parallel branch steps (fan-out/fan-in) in workflows
- workflow on_complete always beats project on_complete
- reusable prompt includes via {{prompt.\<name\>}} template placeholder
- make system roles (merge conflicts, summarizer) reference registry agents
- composable agent variant modifiers (multi-modifier refs)
- support worktree pin (and other workflow pins) on inline-mode periodic entries
- allow to set prompt in agents
- add periodic tasks
- improve configurer skill
- **config:** add step_context_contains loop exit
- add alt+s shortcut to enable the Slug field in the new task window
- **task:** add slug guardrails and explicit slug field
- rename the project to sakusen
- add "variations" support for agent configs to inherit and override parent agent
- abstract away Claude Code
- make workflow a required argument on MCP task-creation tools
- support cross-project parent/child task waits
- rename task-description pin to `input`; make `description` human-readable metadata
- surface merge/finalization failure instead of marking task completed
- add a stable description field to tracks
- **config:** scope-aware on_complete precedence
- **tracks:** introduce tracks with hierarchical context
- **config:** support step refs and overrides
- **mcp:** add advance_task tool
- extend MCP API with task operations: retry, edit, list, dependencies
- improve task deletion performance
- preserve all fields in New Task form on workflow switch
- eliminate workflow kinds
- eliminate claude code skill gaps
- extract git.on_complete to workflow-level root config
- add MCP endpoint for manual step context setting
- audit worktree-parity-audit skill and split per-stack instructions
- add task suspend/resume primitive for child-task waiting
- add 'update_step_context' MCP tool for in-session context updates
- add 'sortie task step-context' CLI subcommand
- save step summary to task context for single-step tasks
- audit Claude Code harness: skills, docs, and test setup
- display resolving-conflicts status during merge conflicts
- ensure unit and e2e tests pass
- make global workflows accessible to project configurations
- shortcut tips audit

### Fixes

- **engine:** keep a headless step's result when its agent lingers past the idle timeout
- **init:** block scheduling tools in the scaffolded headless Claude agent
- **finalize:** merge into a target branch that no checkout has checked out
- **task:** end cut titles with an ellipsis
- **protocol:** fail loudly on client/daemon protocol mismatch
- **workflow:** squash checkpoint commits before tmux steps
- **daemon:** reject tasks whose work branch equals their target
- **daemon:** reload config when symlinked workflow target changes
- **db:** keep concurrent tasks from sharing a generated branch and worktree
- **daemon:** stop cancelled run from overwriting retried task
- **merge:** don't count merge attempts when rebase made progress
- **workflow:** give TestResolveConflictsFinalizeVars a database
- **steps:** stamp paused tmux step end at gate release
- **supervision:** resume only step-scoped chats on tmux auto-restore; stop double-extending deadline after sleep
- **daemon:** stop tmux supervision during shutdown; reset timeout_attempts on success; bound survivor drain
- **workflow:** keep resumed session open when the not-found fallback fails to record
- **db:** reset headless state when a tmux write takes over a chat row
- **workflow:** clear stale failure class at the start of each attempt
- **workflow:** document shared require:N semantics and create branch rows in YAML order
- **db:** store timestamps as UTC and migrate legacy rows
- **tui:** sort in-flight tasks above finalized ones in the task list
- **daemon:** pass task slug to KillSessionsForTask in retry
- **workflow:** cap fanout aggregate lines at 200 runes
- **workflow:** cap fanout aggregate summaries at 120 runes
- **daemon:** skip routines of symlink-alias project rows
- **db:** resolve project paths through symlinks
- broken tests and add strict lint and race checks
- **merge:** never hard-reset the main checkout
- **daemon:** surface config errors in periodics list
- **config:** resolve agent refs in sakusen validate
- **tmux:** kill task sessions by exact name, not prefix
- **cli:** switch tmux client on attach inside tmux
- **daemon:** stop hibernation killing sessions mid-turn
- **daemon:** reload project config on global config edits
- **tmux:** resolve attach sessions by task's project
- reject unresolvable task workflow names
- false-positive hidden-workflow validate warning for inline periodics
- **db:** make started_at write-once
- **workflow:** never summarize the echoed prompt as chat
- **tui:** read branch placeholder from config
- **daemon:** run title/slug summarizer in project dir
- slug generation: better default prompt, configurable command/prompt, no trimming of generated slugs
- daemon shutdown killing tmux sessions with matching prefix but non-task
- stale daemon.pid left behind by daemon stop shutdown race
- **daemon:** sync in-memory task status to running
- **config:** default notifications to disabled
- **daemon:** stop advance race stranding tmux tasks
- **tmux:** remove idle-pane auto-advance fallback
- **tmux:** capture step session from stop-hook sentinel
- **workflow:** extract clean tmux step transcript
- **claude:** reapply default_args on resume and tmux steps
- **step-context:** support paused tmux steps
- **workflow:** don't silently drop tmux step context
- **tui:** gate [wip] fallback on live tmux session
- **tmux:** stability-only idle detection
- **tui:** correct [wip]/[T] tmux postfix fallback
- **ipc:** client reconnect on broken connection + daemon dead-subscriber cleanup
- **merge:** rebase + --ff-only for linear history
- **tui:** use live tmux activity for wip/T postfix

### Reverts

- remove agent prompt and merge_conflict_agent

## 0.1.0

Tagged `v0.1.0`.
