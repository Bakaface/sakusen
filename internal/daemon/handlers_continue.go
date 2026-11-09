package daemon

import (
	"context"
	"errors"
	"fmt"
	"log"
	"net"
	"os"
	"strings"

	"github.com/Bakaface/sakusen/internal/agent"
	"github.com/Bakaface/sakusen/internal/config"
	gitpkg "github.com/Bakaface/sakusen/internal/git"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
	"github.com/Bakaface/sakusen/internal/workflow"
)

func (s *Server) handleContinueTask(conn net.Conn, req ContinueTaskRequest) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}

	// Checked before the paused-task routing below, so a TerminalOnly caller
	// can never take the approval-gate path.
	if req.TerminalOnly && !t.Status.IsTerminal() {
		s.sendError(conn, fmt.Sprintf("task is not terminal (status: %s); only completed, failed or merge-failed tasks can be continued this way", t.Status))
		return
	}

	if t.Status == task.StatusAwaitingApproval || t.Status == task.StatusTmux {
		s.continuePausedTask(conn, t)
		return
	}

	if !t.Status.IsTerminal() {
		s.sendError(conn, fmt.Sprintf("task is not in a continuable state (status: %s)", t.Status))
		return
	}

	// Terminal tasks (completed/failed that made it here) - workflow selected by user
	if req.Workflow != "" {
		if config.IsDynamicWorkflowName(req.Workflow) && req.Workflow != t.Workflow {
			s.sendError(conn, fmt.Sprintf("workflow %q belongs to another task", req.Workflow))
			return
		}
		// User selected a workflow — reset task to run through it
		if err := s.database.ResetTaskForContinue(t.ID, req.Workflow, req.Prompt); err != nil {
			s.sendError(conn, fmt.Sprintf("failed to reset task for continue: %v", err))
			return
		}
		s.noteDynamicReactivated(t)
		log.Printf("%sTask #%d continuing with workflow %q", s.projectLogPrefix(t.ProjectID), t.ID, req.Workflow)
		s.respondWithContinueTask(conn, req.TaskID)
		return
	}

	// Fallback: no workflow specified — use tmux (legacy behavior)
	if t.Status == task.StatusFailed {
		if err := s.database.ResetTaskForRetryFromStep(req.TaskID); err != nil {
			s.sendError(conn, fmt.Sprintf("failed to reset task: %v", err))
			return
		}
		s.noteDynamicReactivated(t)
		log.Printf("%sTask #%d retrying from step %d", s.projectLogPrefix(t.ProjectID), t.ID, t.StepIndex)
		s.respondWithContinueTask(conn, req.TaskID)
		return
	}

	if !tmux.IsAvailable() {
		s.sendError(conn, "tmux is not installed or not in PATH")
		return
	}

	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get project context: %v", err))
		return
	}
	pc = s.contextForTask(pc, t)

	if !t.Worktree {
		// No-worktree mode: run in project root
		t.WorktreePath = pc.repoRoot
	} else if err := s.ensureWorktree(t, pc); err != nil {
		s.sendError(conn, err.Error())
		return
	}

	// Build the continue prompt: task input plus any previously captured
	// context, handed to the interactive agent as its initial prompt.
	var prompt strings.Builder
	fmt.Fprintf(&prompt, "# Continue Task #%d: %s\n\n", t.ID, t.Title)
	prompt.WriteString("You are continuing work on a previously completed task.\n\n")
	prompt.WriteString("## Task Description\n\n")
	prompt.WriteString(t.Input)
	prompt.WriteString("\n\n")
	if t.Context != "" {
		prompt.WriteString("## Previous Context\n\n")
		prompt.WriteString(t.Context)
		prompt.WriteString("\n\n")
	}
	prompt.WriteString("The user wants to continue working on this task. Help them with whatever they need.\n")

	slug, agentCfg, err := interactiveAgent(pc.cfg)
	if err != nil {
		s.sendError(conn, err.Error())
		return
	}

	if _, err := s.spawnInteractiveSession(pc, t, interactiveSpawnOpts{
		label:  "continue",
		prompt: prompt.String(),
		slug:   slug,
		agent:  agentCfg,
	}); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to start continue session: %v", err))
		return
	}

	if err := s.database.UpdateTaskStatus(t.ID, task.StatusTmux); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to update task status: %v", err))
		return
	}
	s.noteDynamicReactivated(t)

	log.Printf("%sContinue session started for task #%d (agent: %s)", s.projectLogPrefix(t.ProjectID), t.ID, slug)
	s.respondWithContinueTask(conn, req.TaskID)
}

// continuePausedTask resumes a task paused at an approval gate (awaiting
// approval or tmux): kills the tmux session and restarts the workflow agent.
// Serialized per task via taskFlowLock and re-validated under the lock so a
// concurrent advance/continue can't double-start the agent or clobber each
// other's status writes.
func (s *Server) continuePausedTask(conn net.Conn, t *task.Task) {
	mu := s.taskFlowLock(t.ID)
	mu.Lock()
	defer mu.Unlock()

	// Re-read under the lock: the caller's snapshot may predate a concurrent
	// transition (another continue/advance may already have resumed the task).
	t, err := s.database.GetTask(t.ID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to reload task: %v", err))
		return
	}
	if t.Status != task.StatusAwaitingApproval && t.Status != task.StatusTmux {
		s.sendError(conn, fmt.Sprintf("task is no longer paused (status: %s)", t.Status))
		return
	}

	agentID := fmt.Sprintf("%d", t.ID)
	pc, pcErr := s.getProjectContext(t.ProjectID)
	if pcErr == nil {
		if err := tmux.KillSessionsForTask(pc.cfg.Project.Name, agentID, t.Slug); err != nil {
			log.Printf("%sWarning: failed to kill tmux sessions for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		}
	}

	// Ensure worktree exists for worktree tasks before continuing.
	// The worktree may have been cleaned up after a previous completion/merge.
	if pcErr == nil {
		if err := s.ensureWorktree(t, pc); err != nil {
			s.sendError(conn, err.Error())
			return
		}
	}

	origStatus := t.Status

	if err := s.database.TransitionTaskStatus(t.ID, origStatus, task.StatusRunning); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to update task status: %v", err))
		return
	}
	if origStatus == task.StatusTmux && pcErr == nil {
		pc.engine.RecordPausedTmuxStepEnd(t)
	}
	// Keep the in-memory struct in sync: the engine restores t.Status into
	// the DB after each step summarization, so a stale pause status here
	// would be written back while the task is running.
	t.Status = task.StatusRunning

	if err := s.startTaskAgent(t); err != nil {
		if errors.Is(err, agent.ErrTaskAlreadyTracked) {
			// An agent is already running this task, so the StatusRunning we
			// just wrote is accurate. Rolling back to the pause status here
			// would mark a running task as paused, and its completion would
			// then be misread as an approval pause (task #220, 2026-07-13).
			log.Printf("%sContinue for task #%d found an agent already tracked; leaving status running", s.projectLogPrefix(t.ProjectID), t.ID)
		} else if rbErr := s.database.TransitionTaskStatus(t.ID, task.StatusRunning, origStatus); rbErr != nil {
			log.Printf("%sWarning: failed to roll back task #%d status to %s: %v", s.projectLogPrefix(t.ProjectID), t.ID, origStatus, rbErr)
		}
		log.Printf("%sContinue failed for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		s.sendError(conn, fmt.Sprintf("failed to start agent: %v", err))
		return
	}

	s.respondWithContinueTask(conn, t.ID)
}

// respondWithContinueTask refreshes the task from the DB, broadcasts the
// update, and sends a ContinueTaskResponse to the caller. Used by every exit
// path of handleContinueTask so callers receive a fresh TaskInfo without an
// extra round trip.
func (s *Server) respondWithContinueTask(conn net.Conn, taskID int64) {
	refreshed, err := s.database.GetTask(taskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after continue: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(refreshed)})
	_ = s.sendMessage(conn, MsgContinueTask, ContinueTaskResponse{Task: s.taskToInfo(refreshed)})
}

func (s *Server) handleAdvanceTask(conn net.Conn, req AdvanceTaskRequest) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}

	outcome, err := s.advanceTmuxTask(t)
	if err != nil {
		// Log daemon-side too: sendError only reaches the requesting client,
		// and a failed advance with no trace in the daemon log made the #220
		// incident (2026-07-13) nearly impossible to reconstruct.
		log.Printf("%sAdvance failed for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		s.sendError(conn, err.Error())
		return
	}
	_ = s.sendMessage(conn, MsgOK, OKResponse{Message: outcome.message})
}

// handleWakeTask brings a tmux task's interactive session back up, whether it
// went away through hibernation or some other way (a crash, a stray
// kill-session). The reply is sent only once the session exists: `tmux
// new-session -d` returns after the session is created, so a client may
// attach the moment it sees the OK.
func (s *Server) handleWakeTask(conn net.Conn, req WakeTaskRequest) {
	message, err := s.wakeTmuxTask(req.TaskID)
	if err != nil {
		log.Printf("Wake failed for task #%d: %v", req.TaskID, err)
		s.sendError(conn, err.Error())
		return
	}
	_ = s.sendMessage(conn, MsgOK, OKResponse{Message: message})
}

// wakeTmuxTask is the implementation behind handleWakeTask. Serialized per
// task via taskFlowLock with a re-read under the lock, so it cannot race a
// concurrent advance/continue (both of which kill the session on purpose) or
// a hibernation pass.
//
// Waking is allowed for ANY tmux task whose session is missing, not just
// hibernated ones: that makes attach self-heal a session lost outside
// sakusen's control, exactly as daemon-startup restore would have.
func (s *Server) wakeTmuxTask(taskID int64) (string, error) {
	mu := s.taskFlowLock(taskID)
	mu.Lock()
	defer mu.Unlock()

	t, err := s.database.GetTask(taskID)
	if err != nil {
		return "", fmt.Errorf("failed to get task: %v", err)
	}
	if t.Status != task.StatusTmux {
		return "", fmt.Errorf("task is not in tmux state (status: %s)", t.Status)
	}

	clearMarker := func() {
		if t.HibernatedAt == nil {
			return
		}
		if err := s.database.SetTaskHibernatedAt(t.ID, nil); err != nil {
			log.Printf("%sWarning: failed to clear hibernation marker for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			return
		}
		s.broadcastTaskUpdate(t.ID)
	}

	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return "", fmt.Errorf("failed to get project context: %v", err)
	}
	session := tmux.FindSession(pc.cfg.Project.Name, fmt.Sprintf("%d", t.ID), t.Slug, t.WorktreePath)
	if session.Exists() {
		// Nothing to spawn, but a stale marker would keep rendering the task
		// as hibernated — e.g. after the user started a session by hand.
		clearMarker()
		return fmt.Sprintf("task #%d already has a live tmux session", t.ID), nil
	}

	resumed, err := s.restoreTmuxSession(t)
	if err != nil {
		return "", fmt.Errorf("failed to wake tmux session: %v", err)
	}
	clearMarker()
	if resumed {
		// Deliberately NOT marked at-prompt: wake means the user is about to
		// use the session, and a turn they start before the pane first settles
		// produces no idle->wip edge to clear the mark — so it would survive
		// into that turn and let a quiet stretch get the session killed
		// mid-turn. The next turn-end sentinel makes it eligible again.
		log.Printf("%sWoke tmux session for task #%d (resumed previous agent session)", s.projectLogPrefix(t.ProjectID), t.ID)
		return fmt.Sprintf("task #%d woken (resumed previous agent session)", t.ID), nil
	}
	log.Printf("%sWoke tmux session for task #%d (no resumable agent session; started fresh)", s.projectLogPrefix(t.ProjectID), t.ID)
	return fmt.Sprintf("task #%d woken (started a fresh agent session)", t.ID), nil
}

// tmuxAdvanceOutcome describes the action taken by advanceTmuxTask. The
// `message` field is used as the OKResponse body for socket callers and as
// a log line for the auto-advance path. The `advanced` flag distinguishes
// "moved to next step" from "fully finalized".
type tmuxAdvanceOutcome struct {
	advanced bool
	message  string
}

// advanceTmuxTask kills the task's tmux session and either resumes the engine
// (when more workflow steps remain) or kicks off the full finalization
// pipeline (merge + summarizer + cleanup). It is the shared implementation for
// both the user-driven AdvanceTask handler and the daemon's auto-advance
// pathway triggered by the Claude Stop hook sentinel.
//
// Concurrent advance/continue attempts for the same task are serialized via
// taskFlowLock, and the task is re-read from the DB under the lock, so callers
// may pass a stale snapshot; only t.ID is trusted. The caller surfaces the
// returned message to whoever requested the advance.
func (s *Server) advanceTmuxTask(t *task.Task) (tmuxAdvanceOutcome, error) {
	mu := s.taskFlowLock(t.ID)
	mu.Lock()
	defer mu.Unlock()

	// Re-read under the lock: two requests racing here used to both observe
	// StatusTmux and double-start the agent — the loser's error path then
	// rolled the status back to tmux while the winner's agent was running,
	// stranding the task at a finished step (task #220, 2026-07-13).
	t, err := s.database.GetTask(t.ID)
	if err != nil {
		return tmuxAdvanceOutcome{}, fmt.Errorf("failed to reload task: %v", err)
	}
	if t.Status != task.StatusTmux {
		return tmuxAdvanceOutcome{}, fmt.Errorf("task is not in tmux state (status: %s)", t.Status)
	}

	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return tmuxAdvanceOutcome{}, fmt.Errorf("failed to get project context: %v", err)
	}

	// Kill tmux sessions
	agentID := fmt.Sprintf("%d", t.ID)
	if err := tmux.KillSessionsForTask(pc.cfg.Project.Name, agentID, t.Slug); err != nil {
		log.Printf("%sWarning: failed to kill tmux sessions for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
	}

	// Determine whether the workflow has more steps to run after the one the
	// task is paused on. See workflow.HasMoreSteps for the cursor invariant.
	// Strict lookup: a nil workflow here would read as "no steps left" and
	// finalize the task on the spot, so an unresolvable name must stop the
	// advance instead (the usual cause is the project's `workflows:` list
	// being edited while the task sat at its gate).
	wf := pc.cfg.GetTaskWorkflow(t.Workflow)
	if wf == nil {
		return tmuxAdvanceOutcome{}, fmt.Errorf("workflow %q is not available for this project (check the `workflows:` list in .sakusen.yml)", t.Workflow)
	}
	pc.engine.RecordPausedTmuxStepEnd(t)
	hasMoreSteps := workflow.HasMoreSteps(t, wf)

	if hasMoreSteps {
		// Advance to the next step: resume the engine. ResumeAfterApproval will
		// run summarise_chat for the just-completed tmux step and then continue
		// with the remaining workflow steps.
		origStatus := t.Status
		if err := s.database.TransitionTaskStatus(t.ID, origStatus, task.StatusRunning); err != nil {
			return tmuxAdvanceOutcome{}, fmt.Errorf("failed to update task status: %v", err)
		}
		// Keep the in-memory struct in sync: ResumeAfterApproval summarizes
		// the just-finished tmux step, and markSummarizingStep restores
		// t.Status into the DB afterwards — a stale "tmux" here would be
		// written back while the task is running.
		t.Status = task.StatusRunning
		s.resetTmuxStepAttempts(t)

		engine := pc.engine
		manager := s.manager
		runner := func(ctx context.Context) error {
			var outputFn func([]string)
			if a, ok := manager.GetAgentByTaskID(t.ID); ok {
				outputFn = a.AppendOutput
			}
			return engine.ResumeAfterApproval(ctx, t, outputFn)
		}
		if _, err := s.manager.StartAgent(t, t.WorktreePath, runner); err != nil {
			if errors.Is(err, agent.ErrTaskAlreadyTracked) {
				// An agent is already running this task, so the StatusRunning
				// we just wrote is accurate. Rolling back to tmux here would
				// mark a running task as paused, and its completion would then
				// be misread as an approval pause (task #220, 2026-07-13).
				log.Printf("%sAdvance for task #%d found an agent already tracked; leaving status running", s.projectLogPrefix(t.ProjectID), t.ID)
			} else if rbErr := s.database.TransitionTaskStatus(t.ID, task.StatusRunning, origStatus); rbErr != nil {
				log.Printf("%sWarning: failed to roll back task #%d status to %s: %v", s.projectLogPrefix(t.ProjectID), t.ID, origStatus, rbErr)
			}
			return tmuxAdvanceOutcome{}, fmt.Errorf("failed to start agent: %w", err)
		}

		s.broadcastTaskUpdate(t.ID)
		log.Printf("%sTask #%d: tmux step done, advancing to step %d of %d", s.projectLogPrefix(t.ProjectID), t.ID, t.StepIndex, len(wf.Steps))
		return tmuxAdvanceOutcome{advanced: true, message: fmt.Sprintf("task #%d advancing to next step", t.ID)}, nil
	}

	// Last step: run full finalization (on_complete merge + summarizer + cleanup).
	s.resetTmuxStepAttempts(t)

	// Fast-track: if no meaningful changes were made, skip full finalization
	// and go straight to completed, cleaning up worktree and branch. See
	// maybeFastTrackCompletion (broadcast.go) for the shared decision + side
	// effects — this is the tmux-advance twin of finalizeCompletedTask's use
	// of the same helper.
	if s.maybeFastTrackCompletion(pc, t) {
		return tmuxAdvanceOutcome{message: fmt.Sprintf("task #%d fast-tracked to completed (no changes)", t.ID)}, nil
	}

	// Set finalizing status while we run summarizer + on_complete
	if err := s.database.UpdateTaskStatus(t.ID, task.StatusFinalizing); err != nil {
		log.Printf("%sWarning: failed to set finalizing status for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
	} else {
		// The merge coordinator restores t.Status after transient phases
		// (merge-blocked, resolving-conflicts), so it must not be stale.
		t.Status = task.StatusFinalizing
	}
	s.broadcastTaskUpdate(t.ID)

	// Run summarizer + on_complete asynchronously so the caller doesn't block.
	go s.runFinalization(t, pc)
	return tmuxAdvanceOutcome{message: fmt.Sprintf("task #%d finalizing", t.ID)}, nil
}

// resetTmuxStepAttempts zeroes the retry counters a finished tmux step's
// session restores accumulated, so they never count against the next step.
func (s *Server) resetTmuxStepAttempts(t *task.Task) {
	s.resetTmuxSupervision(t.ID)
	if t.StepAttempts == 0 && t.TimeoutAttempts == 0 {
		return
	}
	if err := s.database.ResetStepAttempts(t.ID); err != nil {
		log.Printf("%sWarning: failed to reset step attempts for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		return
	}
	t.StepAttempts, t.TimeoutAttempts = 0, 0
	t.LastFailureClass, t.ErrorMessage = "", ""
}

// runFinalization finalizes t and writes its outcome. It reports interrupted
// when FinalizeTask failed during daemon shutdown: the task is then left in
// its finalization status, untouched, for startup recovery to re-finalize.
func (s *Server) runFinalization(t *task.Task, pc *projectContext) (interrupted bool) {
	if err := pc.engine.FinalizeTask(s.ctx, t); err != nil {
		if s.isShuttingDown() {
			log.Printf("%sFinalization of task #%d interrupted by daemon shutdown (%v); leaving it %s for re-finalization on next start", s.projectLogPrefix(t.ProjectID), t.ID, err, t.Status)
			return true
		}
		// A required-context capture failure blocks the task: fail it instead
		// of merging/completing with an empty step context. Preserve the
		// worktree and branch so the user can inspect and retry.
		if errors.Is(err, workflow.ErrStepContextRequired) {
			log.Printf("%sBlocking task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			if dbErr := s.database.UpdateTaskError(t.ID, err.Error()); dbErr != nil {
				log.Printf("%sError: failed to mark task #%d failed: %v", s.projectLogPrefix(t.ProjectID), t.ID, dbErr)
			}
			s.broadcastTaskUpdate(t.ID)
			s.cascadeFailDependents(t.ID)
			return false
		}
		// With both worktree and branch gone no retry_merge can succeed, so fail
		// the task and let its dependents cascade. Recoverable merge failures
		// below stay merge-failed and do not cascade. The stale path is cleared
		// so a retry re-provisions.
		if t.Worktree && !dirExists(t.WorktreePath) && !pc.repo.BranchExists(t.Branch) {
			log.Printf("%sError: finalize failed for task #%d with no worktree or branch left: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			msg := fmt.Sprintf("%v; branch %s and its worktree no longer exist, so the merge cannot be retried", err, t.Branch)
			if dbErr := s.database.UpdateTaskError(t.ID, msg); dbErr != nil {
				log.Printf("%sError: failed to mark task #%d failed: %v", s.projectLogPrefix(t.ProjectID), t.ID, dbErr)
			}
			if dbErr := s.database.ClearWorktreePath(t.ID); dbErr != nil {
				log.Printf("%sWarning: failed to clear worktree path for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, dbErr)
			}
			s.broadcastTaskUpdate(t.ID)
			s.cascadeFailDependents(t.ID)
			return false
		}
		// The branch never landed, so this is not `completed`. Keep the worktree
		// and branch: they still hold the unmerged work a retry/continue needs.
		log.Printf("%sError: finalize failed for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		if dbErr := s.database.UpdateTaskStatusError(t.ID, task.StatusMergeFailed, err.Error()); dbErr != nil {
			log.Printf("%sError: failed to mark task #%d merge-failed: %v", s.projectLogPrefix(t.ProjectID), t.ID, dbErr)
		}
		s.broadcastTaskUpdate(t.ID)
		return false
	}

	// Mark task as completed
	if err := s.database.UpdateTaskStatus(t.ID, task.StatusCompleted); err != nil {
		log.Printf("%sError: failed to mark task #%d as completed: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		return false
	}

	s.broadcastTaskUpdate(t.ID)
	log.Printf("%sTask #%d finalized from tmux continue session", s.projectLogPrefix(t.ProjectID), t.ID)
	return false
}

// handleRetryMerge re-runs finalization (verify, merge, summarize, cleanup)
// for a merge-failed task without re-running any workflow step. A repeat
// failure lands the task back in merge-failed with the new error.
func (s *Server) handleRetryMerge(conn net.Conn, req RetryMergeRequest) {
	t, pc, err := s.startMergeRetry(req.TaskID)
	if err != nil {
		log.Printf("Retry merge failed for task #%d: %v", req.TaskID, err)
		s.sendError(conn, err.Error())
		return
	}
	s.broadcastTaskUpdate(t.ID)
	go s.runFinalization(t, pc)

	refreshed, err := s.database.GetTask(t.ID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after retry merge: %v", err))
		return
	}
	_ = s.sendMessage(conn, MsgRetryMerge, RetryMergeResponse{Task: s.taskToInfo(refreshed)})
}

// startMergeRetry moves a merge-failed task to finalizing under its flow lock
// and returns the task and project context finalization should run with.
func (s *Server) startMergeRetry(taskID int64) (*task.Task, *projectContext, error) {
	mu := s.taskFlowLock(taskID)
	mu.Lock()
	defer mu.Unlock()

	t, err := s.database.GetTask(taskID)
	if err != nil {
		return nil, nil, fmt.Errorf("failed to get task: %v", err)
	}
	if t.Status != task.StatusMergeFailed {
		return nil, nil, fmt.Errorf("task is not merge-failed (status: %s); only merge-failed tasks can retry their merge", t.Status)
	}
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return nil, nil, fmt.Errorf("failed to get project context: %v", err)
	}
	if config.IsDynamicWorkflowName(t.Workflow) && s.contextForTask(pc, t).cfg.GetTaskWorkflow(t.Workflow) == nil {
		return nil, nil, fmt.Errorf("workflow %q is not available for this project", t.Workflow)
	}
	if err := s.database.StartMergeRetry(t.ID); err != nil {
		return nil, nil, fmt.Errorf("failed to set finalizing status: %v", err)
	}
	if config.IsDynamicWorkflowName(t.Workflow) {
		// Now non-terminal, the task is injected; finalization needs an engine
		// that sees its real on_complete.
		s.noteDynamicReactivated(t)
		if pc, err = s.getProjectContext(t.ProjectID); err != nil {
			msg := fmt.Sprintf("failed to get project context: %v", err)
			if writeErr := s.database.UpdateTaskStatusError(t.ID, task.StatusMergeFailed, msg); writeErr != nil {
				log.Printf("%sFailed to restore merge-failed on task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, writeErr)
			}
			return nil, nil, errors.New(msg)
		}
	}
	// The merge coordinator restores t.Status after transient phases
	// (merge-blocked, resolving-conflicts), so it must not be stale.
	t.Status = task.StatusFinalizing
	t.ErrorMessage = ""
	log.Printf("%sTask #%d retrying merge", s.projectLogPrefix(t.ProjectID), t.ID)
	return t, pc, nil
}

// ensureWorktree ensures a task's worktree exists, creating it if needed —
// e.g. because it was cleaned up (cleanupWorktreeAndBranch) since it was last
// recorded and the task is now being resumed. The create/checkout + branch
// resolution + DB persistence sequence lives once in
// workflow.Engine.EnsureWorktree (shared with Engine.RunTask's first-run
// provisioning); this wrapper only adds the daemon-specific setup-command
// run, which — unlike RunTask — fires ONLY when EnsureWorktree actually
// (re)created the worktree (checkDisk=true below), not on every call, and
// deliberately does not run worktree-sync-paths or resolve a workflow-level
// setup-command override (nil workflow): both are pre-existing daemon
// behaviors preserved as-is by this refactor, not something this phase
// changed. Returns an error if worktree creation fails.
func (s *Server) ensureWorktree(t *task.Task, pc *projectContext) error {
	_, provisioned, err := pc.engine.EnsureWorktree(t, true)
	if err != nil {
		return fmt.Errorf("failed to ensure worktree for task #%d: %v", t.ID, err)
	}
	if !provisioned {
		return nil
	}
	log.Printf("%sRecreated worktree for task #%d at %s", s.projectLogPrefix(t.ProjectID), t.ID, t.WorktreePath)

	if setupCmd := pc.cfg.GetWorktreeSetupCommand(nil); setupCmd != "" {
		if err := workflow.RunWorktreeSetupCommand(context.Background(), pc.repoRoot, t.WorktreePath, setupCmd); err != nil {
			log.Printf("%sWarning: worktree setup command failed for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		}
	}
	if setupCmds := pc.cfg.GetWorktreeSetupCommands(nil); len(setupCmds) > 0 {
		if err := workflow.RunWorktreeSetupCommands(context.Background(), pc.repoRoot, t.WorktreePath, setupCmds); err != nil {
			log.Printf("%sWarning: worktree setup commands failed for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		}
	}

	return nil
}

// cleanupWorktreeAndBranch removes the worktree and branch for a task while
// holding the per-repo merge serializer (so it cannot race with an in-progress
// merge). It logs warnings on errors rather than returning them, since cleanup
// is best-effort.
func (s *Server) cleanupWorktreeAndBranch(pc *projectContext, t *task.Task) {
	pc = s.contextForTask(pc, t)
	pc.engine.Coord().Lock().WithLock(func() {
		if t.WorktreePath != "" {
			shared, err := s.database.ReleaseSharedWorktree(t.ProjectID, t.ID, t.WorktreePath)
			if err != nil {
				log.Printf("%sWarning: keeping worktree for task #%d: could not check for other users: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
				return
			}
			if shared {
				log.Printf("%sKeeping worktree and branch for task #%d: another task still uses %s", s.projectLogPrefix(t.ProjectID), t.ID, t.WorktreePath)
				return
			}
			if err := pc.repo.RemoveWorktree(t.WorktreePath); err != nil {
				log.Printf("%sWarning: failed to remove worktree for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			}
			if err := pc.repo.CleanupWorktrees(); err != nil {
				log.Printf("%sWarning: failed to prune worktrees for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			}
			prefix := fmt.Sprintf("%sTask #%d: ", s.projectLogPrefix(t.ProjectID), t.ID)
			workflow.RemoveIsolatedBranchWorktrees(pc.repo, pc.cfg.GetTaskWorkflow(t.Workflow), t, t.Branch != "" && t.CheckoutBranch == "", func(format string, args ...any) {
				log.Printf(prefix+format, args...)
			})
		}
		// With no worktree path the guard above never ran, and git does not
		// protect a branch that no worktree has checked out.
		if t.WorktreePath == "" {
			held, err := s.database.OtherLiveTaskOnBranch(t.ProjectID, t.ID, t.Branch)
			if err != nil {
				log.Printf("%sWarning: keeping branch for task #%d: could not check for other users: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
				return
			}
			if held {
				log.Printf("%sKeeping branch %s for task #%d: another task still holds it", s.projectLogPrefix(t.ProjectID), t.Branch, t.ID)
				return
			}
		}
		// Only delete branches that sakusen created; preserve user-provided branches
		if t.Branch != "" && t.CheckoutBranch == "" {
			if err := pc.repo.ForceDeleteBranch(t.Branch); err != nil {
				log.Printf("%sWarning: failed to delete branch for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			}
		}
		if t.WorktreePath != "" {
			if err := s.database.ClearWorktreePath(t.ID); err != nil {
				log.Printf("%sWarning: failed to clear worktree path for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			}
		}
	})
}

// setupTmuxDirect creates a tmux session for a task that should go directly into tmux state,
// skipping the normal workflow. Used for branch tasks created via the "b" keybind and for
// MCP create_task with tmux_direct=true. When the task has a non-empty description, it is
// passed to claude as the initial prompt so the user lands in a session that's already
// thinking about the request.
func (s *Server) setupTmuxDirect(taskID, projectID int64, title string) {
	slug := task.Slugify(title)

	t, err := s.database.GetTask(taskID)
	if err != nil {
		log.Printf("%sFailed to get task #%d for tmux-direct: %v", s.projectLogPrefix(projectID), taskID, err)
		return
	}

	pc, err := s.getProjectContext(projectID)
	if err != nil {
		log.Printf("%sFailed to get project context for tmux-direct task #%d: %v", s.projectLogPrefix(projectID), taskID, err)
		return
	}

	claimedSlug, branch, err := s.database.ClaimTaskIdentity(taskID, title, slug, func(candidate string) string {
		switch {
		case t.CheckoutBranch != "":
			return t.CheckoutBranch
		case t.Worktree:
			return pc.cfg.ResolveBranchForTask(taskID, title, candidate, t.BranchName)
		default:
			return ""
		}
	})
	if err != nil {
		log.Printf("%sFailed to finalize identity for tmux-direct task #%d: %v", s.projectLogPrefix(projectID), taskID, err)
		return
	}
	t.Slug, t.Branch = claimedSlug, branch

	// Ensure worktree exists
	if err := s.ensureWorktree(t, pc); err != nil {
		log.Printf("%sFailed to ensure worktree for tmux-direct task #%d: %v", s.projectLogPrefix(projectID), taskID, err)
		return
	}

	if !tmux.IsAvailable() {
		log.Printf("%sTmux not available for tmux-direct task #%d", s.projectLogPrefix(projectID), taskID)
		return
	}

	slug, agentCfg, err := interactiveAgent(pc.cfg)
	if err != nil {
		log.Printf("%sFailed to resolve interactive agent for tmux-direct task #%d: %v", s.projectLogPrefix(projectID), taskID, err)
		return
	}

	if _, err := s.spawnInteractiveSession(pc, t, interactiveSpawnOpts{
		label:  "tmux-direct",
		prompt: strings.TrimSpace(t.Input),
		slug:   slug,
		agent:  agentCfg,
	}); err != nil {
		log.Printf("%sFailed to start tmux-direct session for task #%d: %v", s.projectLogPrefix(projectID), taskID, err)
		return
	}

	if err := s.database.UpdateTaskStatus(taskID, task.StatusTmux); err != nil {
		log.Printf("%sFailed to update status for tmux-direct task #%d: %v", s.projectLogPrefix(projectID), taskID, err)
		return
	}

	s.broadcastTaskUpdate(taskID)
	log.Printf("%sTmux-direct session started for task #%d (agent: %s)", s.projectLogPrefix(projectID), taskID, slug)
}

func (s *Server) handleDetachBranch(conn net.Conn, req DetachBranchRequest) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}

	if !t.Worktree || t.WorktreePath == "" {
		s.sendError(conn, "task does not have a worktree")
		return
	}

	if t.Status == task.StatusRunning || t.Status == task.StatusInit || t.Status == task.StatusPending || t.Status == task.StatusFinalizing || t.Status == task.StatusSummarizing || t.Status == task.StatusSummarizingStep || t.Status == task.StatusResolvingConflicts {
		s.sendError(conn, fmt.Sprintf("cannot detach while agent is active (status: %s)", t.Status))
		return
	}

	if t.WorktreeDetached {
		s.sendError(conn, "worktree branch is already detached")
		return
	}

	if err := gitpkg.DetachWorktreeHead(t.WorktreePath); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to detach worktree HEAD: %v", err))
		return
	}

	if err := s.database.SetWorktreeDetached(t.ID, true); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to update detached state: %v", err))
		return
	}

	refreshed, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after detach: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(refreshed)})
	_ = s.sendMessage(conn, MsgDetachBranch, DetachBranchResponse{Task: s.taskToInfo(refreshed)})
}

func (s *Server) handleAttachBranch(conn net.Conn, req AttachBranchRequest) {
	t, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to get task: %v", err))
		return
	}

	if !t.Worktree || t.WorktreePath == "" {
		s.sendError(conn, "task does not have a worktree")
		return
	}

	if !t.WorktreeDetached {
		s.sendError(conn, "worktree branch is not detached")
		return
	}

	// Auto-checkout the default branch on root repo before reattaching,
	// in case root is currently on the task's branch (which would prevent reattach)
	if repoRoot := s.getProjectRepoRoot(t); repoRoot != "" {
		repo := gitpkg.NewRepo(repoRoot)
		defaultBranch := repo.GetDefaultBranch()
		if err := repo.CheckoutBranch(defaultBranch); err != nil {
			log.Printf("%sWarning: failed to checkout %s on root before reattach: %v", s.projectLogPrefix(t.ProjectID), defaultBranch, err)
		}
	}

	if err := gitpkg.ReattachWorktreeBranch(t.WorktreePath, t.Branch); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to reattach branch: %v", err))
		return
	}

	if err := s.database.SetWorktreeDetached(t.ID, false); err != nil {
		s.sendError(conn, fmt.Sprintf("failed to update detached state: %v", err))
		return
	}

	refreshed, err := s.database.GetTask(req.TaskID)
	if err != nil {
		s.sendError(conn, fmt.Sprintf("failed to load task after attach: %v", err))
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(refreshed)})
	_ = s.sendMessage(conn, MsgAttachBranch, AttachBranchResponse{Task: s.taskToInfo(refreshed)})
}

func dirExists(path string) bool {
	info, err := os.Stat(path)
	return err == nil && info.IsDir()
}
