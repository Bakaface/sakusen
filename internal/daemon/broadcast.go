package daemon

import (
	"log"
	"net"
	"os"
	"time"

	"github.com/Bakaface/sakusen/internal/agent"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
	"github.com/Bakaface/sakusen/internal/workflow"
)

// broadcastWriteTimeout bounds how long the daemon will wait when pushing a
// broadcast (agent/task/tmux updates) to a single subscriber. A healthy
// subscriber drains a buffered message in microseconds; a 2-second budget
// is conservative enough to absorb a stop-the-world GC on the consumer
// while still preventing one stalled peer from blocking the broadcast loop
// for every other subscriber. The conn is dropped on timeout (or any other
// write error) — see broadcastToSubscribers.
const broadcastWriteTimeout = 2 * time.Second

func (s *Server) onAgentStateChange(a *agent.Agent, oldState, newState agent.State) {
	info := agentToInfo(a)
	s.broadcastToSubscribers(MsgAgentUpdate, AgentUpdateResponse{Agent: info})

	prefix := s.projectLogPrefix(a.Task.ProjectID)
	taskTitle := a.Task.Title
	if taskTitle == "" {
		taskTitle = a.Task.Input
	}

	switch newState {
	case agent.StateCompleted:
		refreshedTask, err := s.database.GetTask(a.Task.ID)
		if err == nil && (refreshedTask.Status == task.StatusAwaitingApproval || refreshedTask.Status == task.StatusTmux) {
			// Only trust the pause-looking status when the engine explicitly
			// signalled a pause during THIS run. Without the signal the status
			// was overwritten by a concurrent request while the agent ran
			// (e.g. a failed advance rolling it back) — skipping finalization
			// on that would strand the task at a step it already finished.
			if s.consumeEnginePaused(a.Task.ID) {
				log.Printf("%sAgent %s paused task #%d for approval (status: %s)", prefix, a.ID, a.Task.ID, refreshedTask.Status)
				eff := s.taskNotifications(a.Task)
				if err := s.notifier.AgentWaitingForInput(a.ID, taskTitle, eff.OnWaitingInput); err != nil {
					log.Printf("%sWarning: notification failed: %v", prefix, err)
				}
				return
			}
			log.Printf("%sWarning: task #%d has status %s at agent completion but the engine did not pause it this run — status was likely overwritten concurrently; proceeding with finalization", prefix, a.Task.ID, refreshedTask.Status)
		}
		// Mid-step suspend on spawned children: do NOT run finalization.
		// The engine left task_waits_on edges behind; the poller will resume
		// the parent at the same step once every child is terminal.
		if err == nil && refreshedTask.Status == task.StatusAwaitingChildren {
			waits, _ := s.database.GetTaskWaitsOn(a.Task.ID)
			log.Printf("%sAgent %s suspended task #%d on %d children: %v", prefix, a.ID, a.Task.ID, len(waits), waits)
			return
		}

		log.Printf("%sAgent %s completed task #%d, starting finalization", prefix, a.ID, a.Task.ID)

		// Kill tmux sessions before finalization
		if pc, err := s.getProjectContext(a.Task.ProjectID); err == nil {
			if err := tmux.KillSessionsForTask(pc.cfg.Project.Name, a.ID, a.Task.Slug); err != nil {
				log.Printf("%sWarning: failed to kill tmux sessions for task %s: %v", prefix, a.ID, err)
			}
		}

		// Run merge + summarization + completion asynchronously
		go s.finalizeCompletedTask(a.Task, a.ID, taskTitle)

	case agent.StateFailed:
		// Drop any pause signal from this run so it can't be misattributed to
		// a later run of the same task.
		_ = s.consumeEnginePaused(a.Task.ID)
		// A shutdown-cancelled run is an interruption, not a failure: the
		// shutdown sweep re-queues the task at its current step.
		if s.isShuttingDown() {
			log.Printf("%sAgent %s for task #%d interrupted by daemon shutdown; leaving the task resumable", prefix, a.ID, a.Task.ID)
			return
		}
		if s.maybeScheduleStepRetry(a, prefix) {
			return
		}
		log.Printf("%sAgent %s failed task #%d: %s", prefix, a.ID, a.Task.ID, a.Error)
		if pc, err := s.getProjectContext(a.Task.ProjectID); err == nil {
			if err := tmux.KillSessionsForTask(pc.cfg.Project.Name, a.ID, a.Task.Slug); err != nil {
				log.Printf("%sWarning: failed to kill tmux sessions for task %s: %v", prefix, a.ID, err)
			}
		}
		s.failTask(a.Task, a.ID, taskTitle, a.Error, prefix)

	case agent.StatePending, agent.StateStarting, agent.StateRunning, agent.StateStopped:
		// Only the broadcast above: a non-terminal agent has no task-side
		// effects yet, and a stop's task-side handling belongs to its caller.
	}
}

// failTask records msg as t's failure and runs the side effects every final
// failure shares: the failed notification, the dependent cascade and the
// project-done check. A failed error write is logged, not fatal.
func (s *Server) failTask(t *task.Task, notifyID, title, msg, prefix string) {
	if err := s.database.UpdateTaskError(t.ID, msg); err != nil {
		log.Printf("%sFailed to update task error: %v", prefix, err)
	}
	eff := s.taskNotifications(t)
	if err := s.notifier.AgentFailed(notifyID, title, msg, eff.OnFailed); err != nil {
		log.Printf("%sWarning: notification failed: %v", prefix, err)
	}

	// Before checkProjectTasksDone, so its all-terminal scan sees the
	// dependents this failure just resolved.
	s.cascadeFailDependents(t.ID)

	s.checkProjectTasksDone(t.ProjectID, eff.OnFailedOverridden && !eff.OnFailed)
}

// cascadeFailDependents fails every task transitively blocked by a task that
// has just failed, and broadcasts each one. A dependent of a failed blocker
// can never be claimed (GetClaimableTasks only clears a dependency on a
// `completed` blocker) and so would sit `pending` with nothing to time it
// out, stranding any parent suspended on it too — see FailDependentTasks in
// internal/db/task.go for the full rationale and for why `merge-failed` does
// not cascade.
//
// Never reached on daemon shutdown: the shutdown sweep leaves interrupted
// tasks resumable (db.ResetTaskForResume) and a shutdown-cancelled agent's
// failure is ignored, so a restart cannot fail whole dependency trees.
func (s *Server) cascadeFailDependents(blockerID int64) {
	failed, err := s.database.FailDependentTasks(blockerID)
	if err != nil {
		log.Printf("Warning: failed to cascade failure of task #%d to its dependents: %v", blockerID, err)
		return
	}
	for _, id := range failed {
		log.Printf("Failed task #%d: cascaded from failed task #%d", id, blockerID)
		s.broadcastTaskUpdate(id)
	}
}

// maybeFastTrackCompletion is the daemon-side counterpart to
// workflow.Engine.CheckFastTrackCompletion: it owns the side effects (cleanup,
// status, broadcast) for the no-meaningful-changes fast-track path so
// finalizeCompletedTask (agent-completion) and advanceTmuxTask (tmux-advance
// / Finalize-request) don't each duplicate them. The decision itself —
// whether t's worktree has no meaningful changes — is made exactly once in
// CheckFastTrackCompletion; this helper only reacts to it.
//
// Returns true when the task was fast-tracked to StatusCompleted (the caller
// must skip full finalization and perform its own post-completion side
// effects — notifications, checkProjectTasksDone, or building its own
// response message). Returns false when full finalization should proceed,
// including when the meaningful-changes check itself failed (logged here;
// callers fall through to the safe default of full finalization).
func (s *Server) maybeFastTrackCompletion(pc *projectContext, t *task.Task) bool {
	prefix := s.projectLogPrefix(t.ProjectID)
	fastTrack, err := pc.engine.CheckFastTrackCompletion(t, noiseFiles)
	if err != nil {
		log.Printf("%sWarning: failed to check for meaningful changes for task #%d: %v", prefix, t.ID, err)
		return false
	}
	if !fastTrack {
		return false
	}
	log.Printf("%sTask #%d: no meaningful changes detected, fast-tracking to completed", prefix, t.ID)
	s.cleanupWorktreeAndBranch(pc, t)
	if err := s.database.UpdateTaskStatus(t.ID, task.StatusCompleted); err != nil {
		log.Printf("%sError: failed to mark task #%d as completed: %v", prefix, t.ID, err)
	}
	s.broadcastTaskUpdate(t.ID)
	return true
}

// finalizeCompletedTask handles merge, summarization, and completion for a
// task whose agent has finished running all workflow steps.
func (s *Server) finalizeCompletedTask(t *task.Task, agentID string, taskTitle string) {
	prefix := s.projectLogPrefix(t.ProjectID)
	// The shutdown sweep re-queues a still-running task at its last step;
	// finalizing it now would merge work the next start runs again.
	if s.isShuttingDown() {
		log.Printf("%sSkipping finalization of task #%d: daemon shutting down", prefix, t.ID)
		return
	}

	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		log.Printf("%sWarning: failed to get project context for task #%d, marking completed: %v", prefix, t.ID, err)
		if err := s.database.UpdateTaskStatus(t.ID, task.StatusCompleted); err != nil {
			log.Printf("%sFailed to update task status: %v", prefix, err)
		}
		s.broadcastTaskUpdate(t.ID)
		s.notifyCompleted(t, agentID, taskTitle)
		return
	}

	// Fast-track: if no meaningful changes, skip finalization
	if s.maybeFastTrackCompletion(pc, t) {
		s.notifyCompleted(t, agentID, taskTitle)
		return
	}

	// Set finalizing status
	if err := s.database.UpdateTaskStatus(t.ID, task.StatusFinalizing); err != nil {
		if s.isShuttingDown() {
			// Lost to the shutdown sweep, which re-queued the task.
			log.Printf("%sSkipping finalization of task #%d: daemon shutting down (%v)", prefix, t.ID, err)
			return
		}
		log.Printf("%sWarning: failed to set finalizing status for task #%d: %v", prefix, t.ID, err)
	} else {
		// The merge coordinator restores t.Status after transient phases
		// (merge-blocked, resolving-conflicts), so it must not be stale.
		t.Status = task.StatusFinalizing
	}
	s.broadcastTaskUpdate(t.ID)

	// Run merge → summarize → cleanup → complete
	if s.runFinalization(t, pc) {
		// Re-finalized (and notified) on the next start.
		return
	}

	log.Printf("%sAgent %s completed task #%d", prefix, agentID, t.ID)
	s.notifyCompleted(t, agentID, taskTitle)
}

// taskNotifications resolves t's notification switches from its routine
// entry and workflow over the global notifier config. Any tier that cannot be
// looked up is skipped, falling back to the global switches.
func (s *Server) taskNotifications(t *task.Task) config.EffectiveNotifications {
	base := s.notifier.Config()
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return config.EffectiveNotifications{
			OnComplete:     base.OnComplete,
			OnFailed:       base.OnFailed,
			OnWaitingInput: base.OnWaitingInput,
		}
	}
	routineName := ""
	if t.PeriodicID != nil {
		if d, err := s.database.GetPeriodicByID(*t.PeriodicID); err == nil {
			routineName = d.Name
		}
	}
	return pc.cfg.EffectiveNotifications(t.Workflow, routineName, base)
}

// notifyCompleted sends t's completion notification (subject to its resolved
// switches and notify_if) and then runs the all-tasks-done check, which is
// skipped when an override silenced this completion so quiet runs stay quiet.
func (s *Server) notifyCompleted(t *task.Task, agentID, taskTitle string) {
	prefix := s.projectLogPrefix(t.ProjectID)
	eff := s.taskNotifications(t)
	send := eff.OnComplete
	suppressed := eff.OnCompleteOverridden && !eff.OnComplete
	if send && eff.NotifyIf != nil {
		stepCtx, err := s.database.GetTaskStepContext(t.ID, eff.NotifyIf.Step())
		if err != nil {
			log.Printf("%sWarning: failed to read step %q context for notify_if on task #%d: %v", prefix, eff.NotifyIf.Step(), t.ID, err)
		}
		if !eff.NotifyIf.Matches(stepCtx) {
			send, suppressed = false, true
		}
	}
	if err := s.notifier.AgentCompleted(agentID, taskTitle, send); err != nil {
		log.Printf("%sWarning: notification failed: %v", prefix, err)
	}
	s.checkProjectTasksDone(t.ProjectID, suppressed)
}

// checkProjectTasksDone sends "All Tasks Completed" once every task in the
// project is terminal. suppressed skips it when the triggering task's own
// notification was silenced by a per-task override.
func (s *Server) checkProjectTasksDone(projectID int64, suppressed bool) {
	if suppressed {
		return
	}
	tasks, err := s.database.GetTasksByProject(projectID)
	if err != nil || len(tasks) == 0 {
		return
	}
	for _, t := range tasks {
		if !t.Status.IsTerminal() {
			return
		}
	}
	log.Printf("%sAll tasks completed for project %d", s.projectLogPrefix(projectID), projectID)
	if err := s.notifier.AllTasksCompleted(); err != nil {
		log.Printf("%sWarning: notification failed: %v", s.projectLogPrefix(projectID), err)
	}
}

// broadcastToSubscribers pushes msgType to every subscribed connection.
// msgType must be classified as a broadcast by IsBroadcast — that function is
// the single source of truth clients rely on to route this message onto their
// subscription channel rather than their RPC response channel. A mismatch
// here would silently desync every client's routing logic, so it is asserted
// rather than left implicit.
func (s *Server) broadcastToSubscribers(msgType MessageType, payload any) {
	if !IsBroadcast(msgType) {
		log.Printf("daemon: BUG: broadcastToSubscribers called with non-broadcast type %s", msgType)
	}

	s.mu.RLock()
	subs := make([]net.Conn, 0, len(s.subscribers))
	for conn := range s.subscribers {
		subs = append(subs, conn)
	}
	s.mu.RUnlock()

	// Collect dead conns during iteration, then drop them in one critical
	// section after the loop. Deleting-while-iterating from s.subscribers
	// here would race against handleConnection's own cleanup defer.
	var failed []net.Conn
	for _, conn := range subs {
		if err := s.broadcastSend(conn, msgType, payload); err != nil {
			log.Printf("daemon: client write failed, dropping conn: %v", err)
			failed = append(failed, conn)
		}
	}

	if len(failed) > 0 {
		s.dropDeadConns(failed)
	}
}

// broadcastSend writes a single broadcast message to one subscriber with
// a write deadline. Returns the write error so the caller can drop the
// conn from s.subscribers / s.clients. The deadline is cleared after the
// write so subsequent RPC writes on the same conn (handled by handleMessage)
// are not subject to it — broadcasts are the only push-from-daemon path.
func (s *Server) broadcastSend(conn net.Conn, msgType MessageType, payload any) error {
	msg, err := NewMessage(msgType, payload)
	if err != nil {
		log.Printf("Failed to create broadcast message: %v", err)
		return err
	}
	data, err := EncodeMessage(msg)
	if err != nil {
		log.Printf("Failed to encode broadcast message: %v", err)
		return err
	}
	_ = conn.SetWriteDeadline(time.Now().Add(broadcastWriteTimeout))
	_, writeErr := conn.Write(data)
	_ = conn.SetWriteDeadline(time.Time{})
	return writeErr
}

// dropDeadConns removes the given conns from s.clients and s.subscribers
// and closes each one. Idempotent w.r.t. handleConnection's own deferred
// cleanup: delete on a missing key is a no-op and net.Conn.Close on an
// already-closed conn is benign.
func (s *Server) dropDeadConns(conns []net.Conn) {
	s.mu.Lock()
	for _, conn := range conns {
		delete(s.clients, conn)
		delete(s.subscribers, conn)
	}
	s.mu.Unlock()
	for _, conn := range conns {
		_ = conn.Close()
	}
}

func (s *Server) broadcastTaskUpdate(taskID int64) {
	t, err := s.database.GetTask(taskID)
	if err != nil {
		log.Printf("Failed to re-fetch task #%d for broadcast: %v", taskID, err)
		return
	}
	s.broadcastToSubscribers(MsgTaskUpdate, TaskUpdateResponse{Task: s.taskToInfo(t)})
}

// sendMessage writes a 1:1 RPC response to conn. No write deadline is applied
// — RPC responses are naturally bounded by a specific in-flight request, and
// handleConnection's scanner loop will detect a dead peer on the next read.
// The write error is surfaced so callers can log it; the returned value is
// intentionally ignored by most callers because (a) there's nothing actionable
// for an RPC handler to do once the reply has failed, and (b) the broken
// conn will be cleaned up by handleConnection's exit-defer.
func (s *Server) sendMessage(conn net.Conn, msgType MessageType, payload any) error {
	msg, err := NewMessage(msgType, payload)
	if err != nil {
		log.Printf("Failed to create message: %v", err)
		return err
	}

	data, err := EncodeMessage(msg)
	if err != nil {
		log.Printf("Failed to encode message: %v", err)
		return err
	}

	if _, writeErr := conn.Write(data); writeErr != nil {
		log.Printf("daemon: RPC write to client failed (type=%s): %v", msgType, writeErr)
		return writeErr
	}
	return nil
}

func (s *Server) sendError(conn net.Conn, message string) {
	// sendMessage already logs the underlying write error; we don't propagate
	// it because there's no path back to the caller (no Go return).
	_ = s.sendMessage(conn, MsgError, ErrorResponse{Message: message})
}

func agentToInfo(a *agent.Agent) AgentInfo {
	return AgentInfo{
		ID:        a.ID,
		TaskID:    a.Task.ID,
		Input:     a.Task.Input,
		WorkDir:   a.WorkDir,
		State:     AgentState(a.GetState()),
		StartedAt: a.StartedAt,
		Error:     a.Error,
	}
}

// TaskInfoFromTask converts a *task.Task into the wire-format TaskInfo using
// only fields available directly on the DB row. It is the single source of
// truth for that pure mapping, shared by the daemon (taskToInfo, below) and
// the CLI's offline fallback (cmd/sakusen/tasks.go) when the daemon is
// unreachable.
//
// It deliberately does NOT populate fields that require extra state beyond
// the task row itself — ProjectName/ProjectPath (DB lookup), WaitsOn (DB
// lookup), TmuxActivity/StepHuman (live in-memory daemon state), and
// LatestChat (DB lookup). Callers with access to that extra state enrich the
// returned TaskInfo themselves; see taskToInfo for the daemon's enrichment.
func TaskInfoFromTask(t *task.Task) TaskInfo {
	return TaskInfo{
		ID:               t.ID,
		ProjectID:        t.ProjectID,
		TrackID:          t.TrackID, // slug enrichment needs a DB handle — see taskToInfo
		Title:            t.Title,
		Input:            t.Input,
		Slug:             t.Slug,
		Workflow:         t.Workflow,
		Status:           string(t.Status),
		EffectiveStatus:  string(t.Status),
		Priority:         string(t.Priority),
		StepIndex:        t.StepIndex,
		CurrentStep:      t.CurrentStep,
		LoopIteration:    t.LoopIteration,
		BranchName:       t.BranchName,
		Branch:           t.Branch,
		TargetBranch:     t.TargetBranch,
		CheckoutBranch:   t.CheckoutBranch,
		Worktree:         t.Worktree,
		WorktreePath:     t.WorktreePath,
		WorktreeDetached: t.WorktreeDetached,
		Workdir:          t.Workdir,
		ErrorMessage:     t.ErrorMessage,
		Context:          t.Context,
		Images:           t.Images,
		Commits:          t.Commits,
		BlockedBy:        t.BlockedBy,
		PeriodicID:       t.PeriodicID,
		CreatedAt:        t.CreatedAt,
		StartedAt:        t.StartedAt,
		CompletedAt:      t.CompletedAt,
		NotBefore:        t.NotBefore,
		StepAttempts:     t.StepAttempts,
		LastFailureClass: t.LastFailureClass,
		VerifyNote:       t.VerifyNote,
		VerifyFixFor:     t.VerifyFixFor,
		HibernatedAt:     t.HibernatedAt,
	}
}

// effectiveStatus maps a task's stored status to the status clients should
// render. The only mapping is tmux → awaiting-approval/running, driven by
// stepHuman, so the icon/label a client shows reflects what the workflow
// engine is actually doing rather than the transport-level "tmux" status.
// All other statuses pass through unchanged.
func effectiveStatus(status task.Status, stepHuman bool) task.Status {
	if status != task.StatusTmux {
		return status
	}
	if stepHuman {
		return task.StatusAwaitingApproval
	}
	return task.StatusRunning
}

// branchStatuses maps every parallel-branch name in wf to its persisted status,
// defaulting to "pending" for a branch with no row yet. Groups themselves are
// not included — their status is the ordinary step row.
func branchStatuses(wf *config.WorkflowConfig, rows map[string]db.TaskStepRow) map[string]string {
	if wf == nil {
		return nil
	}
	out := make(map[string]string)
	for i := range wf.Steps {
		step := &wf.Steps[i]
		if !step.IsParallel() {
			continue
		}
		for _, b := range step.Parallel.Branches {
			status := "pending"
			if row, ok := rows[b.Name]; ok {
				status = row.Status
			}
			out[b.Name] = status
		}
	}
	if len(out) == 0 {
		return nil
	}
	return out
}

// branchWorktrees reports the worktree of every isolated parallel branch in wf
// for t, with State from a stat of its path. Nil when wf has no isolated group
// or t has no worktree (a worktree:false task's WorktreePath is the project
// root, which has no branch worktrees beside it).
func branchWorktrees(wf *config.WorkflowConfig, t *task.Task) map[string]BranchWorktreeInfo {
	names := workflow.IsolatedBranchNames(wf)
	if len(names) == 0 || !t.Worktree || t.WorktreePath == "" {
		return nil
	}
	out := make(map[string]BranchWorktreeInfo, len(names))
	for _, name := range names {
		path := workflow.IsolatedBranchWorktreePath(t.WorktreePath, name)
		state := BranchWorktreeMissing
		if fi, err := os.Stat(path); err == nil && fi.IsDir() {
			state = BranchWorktreeProvisioned
		}
		out[name] = BranchWorktreeInfo{
			Path:      path,
			GitBranch: workflow.IsolatedBranchGitBranch(t.Branch, name),
			State:     state,
		}
	}
	return out
}

func (s *Server) taskToInfo(t *task.Task) TaskInfo {
	info := TaskInfoFromTask(t)

	// Populate waits-on for tasks suspended on spawned children so the TUI
	// (and other clients) can surface "task #N awaiting [#A, #B]".
	if t.Status == task.StatusAwaitingChildren {
		if waits, err := s.database.GetTaskWaitsOn(t.ID); err == nil {
			info.WaitsOn = waits
		}
	}

	if t.Status == task.StatusPending {
		info.WorkdirHeldBy = s.workdirHeldBy(t.ID)
	}

	if proj, err := s.database.GetProject(t.ProjectID); err == nil {
		info.ProjectName = proj.Name
		info.ProjectPath = proj.Path
	}

	// Track slug enrichment (best-effort: a failed lookup leaves the slug
	// empty and consumers fall back to "#<track_id>").
	if t.TrackID != nil {
		if tr, err := s.database.GetTrack(*t.TrackID); err == nil {
			info.Track = tr.Slug
		}
	}

	// Populate TargetBranch with effective base branch (and StepHuman / a
	// best-effort CurrentStep for paused tmux tasks) by peeking the cached
	// project config. We intentionally do not trigger a load here — the
	// serializer must not issue DB queries; missing cache simply means these
	// optional fields stay at their defaults.
	// Workflow shape peeked once under the projects lock; any DB work it
	// implies happens after the lock is released. Holding the *WorkflowConfig
	// past the unlock is safe: a config reload builds a whole new Config
	// rather than mutating this one, so the worst case is a snapshot one
	// reload old — the same staleness the fields below already accept.
	var wfSnapshot *config.WorkflowConfig
	hasParallel := false

	if info.Worktree || t.Status == task.StatusTmux || t.Workflow != "" {
		s.projectsMu.RLock()
		if pc, ok := s.projects[t.ProjectID]; ok {
			if t.Workflow != "" {
				if wf := pc.cfg.GetWorkflow(t.Workflow); wf != nil {
					wfSnapshot = wf
					for i := range wf.Steps {
						if wf.Steps[i].IsParallel() {
							hasParallel = true
							break
						}
					}
				}
			}
			if info.TargetBranch == "" && info.Worktree && pc.cfg.Git.BaseBranch != "" {
				info.TargetBranch = pc.cfg.Git.BaseBranch
			}
			if t.Status == task.StatusTmux && t.Workflow != "" {
				if wf := pc.cfg.GetTaskWorkflow(t.Workflow); wf != nil {
					// The engine clears CurrentStep before pausing, so the
					// step that owns the tmux session is the paused step;
					// see workflow.PausedStep for the cursor invariant.
					if step, ok := workflow.PausedStep(t, wf); ok {
						info.StepHuman = step.Human
						if info.CurrentStep == "" {
							info.CurrentStep = step.Name
						}
					}
				}
			}
		}
		s.projectsMu.RUnlock()
	}

	// Per-branch progress for workflows containing a parallel group. Read
	// OUTSIDE the projectsMu lock above (the workflow shape is all that lock
	// was needed for) because this issues a DB query, which must never happen
	// while a shared lock is held. Gated on hasParallel so the common case —
	// every workflow without a group — costs nothing: taskToInfo runs once per
	// task on every list refresh.
	if hasParallel {
		if rows, err := s.database.GetTaskStepRows(t.ID); err == nil {
			info.BranchStatus = branchStatuses(wfSnapshot, rows)
		}
		info.BranchWorktrees = branchWorktrees(wfSnapshot, t)
	}

	// tmux_direct tasks have no workflow step but are inherently interactive
	// (the user is driving the tmux session), so treat them as human.
	if t.Status == task.StatusTmux && t.Workflow == "" {
		info.StepHuman = true
	}

	// EffectiveStatus must be computed after StepHuman is fully resolved
	// (both blocks above may set it) so the tmux → awaiting-approval/running
	// mapping reflects the final value.
	info.EffectiveStatus = string(effectiveStatus(t.Status, info.StepHuman))

	s.mu.RLock()
	if activity, ok := s.tmuxActivity[t.ID]; ok {
		info.TmuxActivity = activity
	}
	s.mu.RUnlock()

	// Populate latest chat info
	if chat, err := s.database.GetLatestChat(t.ID); err == nil && chat != nil {
		info.LatestChat = &ChatInfo{
			SessionID:       chat.SessionID,
			TmuxSessionName: chat.TmuxSessionName,
			StepName:        chat.StepName,
		}
	}

	return info
}
