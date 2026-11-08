// Package mcp implements a Model Context Protocol server that lets Claude Code
// (or any MCP client) interact with a running sakusen daemon over its Unix
// socket. The server speaks MCP over stdio and exposes task lifecycle
// management: creating, listing, retrying, advancing, stopping, continuing,
// and editing tasks, managing dependencies, listing workflows, reading task
// state, and creating/reading tracks and publishing step/track context.
// Irrecoverably destructive operations (delete, revert, cleanup) are not
// exposed.
package mcp

import (
	"fmt"

	"github.com/Bakaface/sakusen/internal/client"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/mark3labs/mcp-go/mcp"
	"github.com/mark3labs/mcp-go/server"
)

const (
	serverName    = "sakusen"
	serverVersion = "0.1.0"
)

// Serve constructs the MCP server, registers tools, and runs it over stdio
// until stdin closes. The supplied config is used to find the daemon socket;
// it is not required for the project the caller's tools target — those are
// resolved per-call via git rev-parse on the client cwd.
func Serve(cfg *config.Config) error {
	if cfg == nil {
		return fmt.Errorf("config is required")
	}

	// Build a daemon client up front so we can fail fast if the daemon isn't
	// running. The connection is held for the lifetime of the MCP process.
	c := client.New(cfg)
	if err := c.Connect(); err != nil {
		return fmt.Errorf("sakusen daemon not reachable on %s: %w", cfg.SocketPath, err)
	}
	defer c.Close()

	s := server.NewMCPServer(
		serverName,
		serverVersion,
		server.WithToolCapabilities(false),
	)

	registerTools(s, c, cfg)

	return server.ServeStdio(s)
}

// registerTools wires the public tool surface. Keep this list aligned with
// the package promise: no irrecoverably destructive operations (delete_task,
// revert_task, cleanup).
//
// create_tasks_and_wait and wait_for_tasks are intentionally additive: they
// spawn children and gate the caller's own step, but never delete, stop, or
// retry foreign tasks. They mutate task_waits_on edges only, which the engine
// clears automatically on the parent's resume.
//
// update_step_context is included even though it mutates DB state because the
// daemon enforces strict safety constraints: it only writes to the task's
// currently-active step (verified against tasks.current_step AND task_steps
// row status), and it cannot affect any other task. It cannot delete data,
// stop agents, or retry/revert tasks. The worst-case is that an agent
// overwrites its own in-flight context — recoverable by re-running the step.
//
// retry_task, list_tasks, and update_task were added as an explicit design
// decision (task #217) to let orchestrating agents manage the task lifecycle.
// All are recoverable mutations: retry_task stops the task's own agent and
// re-queues it (no work is deleted — worktree and branch survive; a from-step
// retry preserves earlier step contexts), update_task's input/title/priority
// and dependency edits are plain re-editable DB updates, and list_tasks is
// read-only. Task deletion, revert, and worktree cleanup remain off the
// surface.
//
// stop_task carries the same admission argument as retry_task: it stops only
// the task's OWN agent, deletes nothing, and leaves the worktree and branch
// intact. The task keeps its pre-stop status (there is no "stopped" status),
// so recovery is retry_task — or a daemon restart, whose orphan recovery
// resets a stranded running task to pending.
//
// retry_merge re-runs only finalization for a merge-failed task. The daemon
// accepts nothing but merge-failed, no step state changes, and a repeat
// failure keeps the worktree and branch — the same merge the task would have
// made had finalization succeeded the first time.
//
// continue_task re-runs a TERMINAL task under a named workflow. It always
// sets terminal_only on the daemon request, which makes the daemon reject any
// non-terminal task before its awaiting-approval/tmux routing — that same
// handler is the human-gate approval path, and an agent must never be able to
// approve its own gate. The check is daemon-side (not an MCP-side status
// pre-check) so it cannot be raced. No work is deleted: the branch and
// worktree survive the reset, and an explicit workflow is required so a
// continue never falls back to the legacy no-workflow tmux path.
//
// advance_task is an explicit design decision to let a Claude Code session
// signal "this tmux step is done" from outside the tmux pane (the in-pane
// signal is the step-done sentinel file). The daemon only accepts it for
// tasks in tmux state, and no work is deleted: the workflow either resumes
// at the next step or runs the same finalization the TUI's advance/finalize
// keybind triggers. If it advanced too early, retry_task re-runs the step.
//
// list_routines is read-only, and run_routine is task creation the project
// author pre-approved: a routine fixes the workflow, the pins and the priority
// in .sakusen.yml, so the tool's whole surface is a name plus (sometimes) an
// input. That is strictly narrower than create_task, which is already
// admitted. A run never touches a scheduled routine's cadence.
//
// create_track is additive; list_tracks and get_track are read-only.
// update_track (context and/or description) is admitted with the same
// admission argument as update_step_context: the daemon enforces it can only
// write the CALLING task's own track (the task must have a track and an
// active step), and both fields are plain re-editable DB updates. Note the
// trust-model caveat, though: track context is a PERSISTENT, CROSS-TASK
// prompt-injection surface — anything an agent writes flows verbatim into the
// prompts of every future task attached to that track or its children. That
// is the feature (gradual context
// accumulation across a sprint), but it widens the blast radius of a
// misbehaving agent from "its own step context" to "future prompts on its
// track"; the tool descriptions call this out explicitly.
//
// wait_for_task_status is read-only: it only subscribes and reads task state.
// It opens its own daemon connection per call (hence cfg) so a long wait never
// shares the subscription of the client used by the other tools.
//
// validate_workflow is read-only: it validates submitted YAML against the
// project's config on disk and never contacts the daemon.
func registerTools(s *server.MCPServer, c *client.Client, cfg *config.Config) {
	registerCreateTask(s, c)
	registerCreateTasksAndWait(s, c)
	registerWaitForTasks(s, c)
	registerListWorkflows(s, c)
	registerListRoutines(s, c)
	registerRunRoutine(s, c)
	registerGetTask(s, c)
	registerListTasks(s, c)
	registerRetryTask(s, c)
	registerRetryMerge(s, c)
	registerAdvanceTask(s, c)
	registerStopTask(s, c)
	registerContinueTask(s, c)
	registerUpdateTask(s, c)
	registerUpdateStepContext(s, c)
	registerPublishItems(s, c)
	registerCreateTrack(s, c)
	registerGetTrack(s, c)
	registerUpdateTrack(s, c)
	registerListTracks(s, c)
	registerWaitForTaskStatus(s, cfg)
	registerValidateWorkflow(s)
}

// resultErr builds an MCP error result without losing the underlying error
// message. Returning (result, nil) is the MCP convention for tool-level
// errors — the protocol-level error channel is reserved for transport faults.
func resultErr(format string, args ...any) (*mcp.CallToolResult, error) {
	return mcp.NewToolResultError(fmt.Sprintf(format, args...)), nil
}
