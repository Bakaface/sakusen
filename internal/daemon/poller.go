package daemon

import (
	"context"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"time"

	"github.com/Bakaface/sakusen/internal/agent"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
	"github.com/Bakaface/sakusen/internal/workflow"
)

func (s *Server) taskPollerLoop() {
	defer s.wg.Done()

	ticker := time.NewTicker(s.cfg.PollInterval)
	defer ticker.Stop()

	s.checkPendingTasks()
	s.checkSuspendedParents()

	for {
		select {
		case <-s.ctx.Done():
			return
		case <-ticker.C:
			// Promote suspended parents BEFORE the claimable scan so they
			// hit the same tick — without this, parents whose children all
			// completed during the previous poll interval would wait an
			// extra tick to resume.
			s.checkSuspendedParents()
			s.checkPendingTasks()
		}
	}
}

func (s *Server) checkPendingTasks() {
	// The shutdown sweep re-queues interrupted tasks; none may start again.
	if s.isShuttingDown() {
		return
	}
	tasks, err := s.database.GetClaimableTasks(time.Now())
	if err != nil {
		log.Printf("Failed to get claimable tasks: %v", err)
		return
	}

	claimable := make(map[int64]bool, len(tasks))
	for _, t := range tasks {
		claimable[t.ID] = true
		if s.manager.IsTaskKnown(t.ID) {
			continue
		}

		// Evaluated per candidate against fresh DB state, so a task claimed
		// earlier in this loop already counts as a holder.
		holder, err := s.workdirHolder(t)
		if err != nil {
			log.Printf("%sFailed to check working tree for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			continue
		}
		if holder != nil {
			s.noteWorkdirWait(t, holder)
			continue
		}
		s.clearWorkdirWait(t)

		title := t.Title
		if title == "" {
			title = t.Input
		}
		// Re-checked per candidate: a tick already past the top-of-function
		// check must not start an agent that shutdown would never cancel.
		if s.isShuttingDown() {
			return
		}
		log.Printf("%sStarting agent for task #%d: %s", s.projectLogPrefix(t.ProjectID), t.ID, title)
		if err := s.startTaskAgent(t); err != nil {
			log.Printf("%sFailed to start agent for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
		}
	}

	s.workdirMu.Lock()
	for id := range s.workdirWaits {
		if !claimable[id] {
			delete(s.workdirWaits, id)
		}
	}
	s.workdirMu.Unlock()
}

// workdirHolder returns the task occupying t's working tree when t must wait
// for it, or nil. Only worktree:false tasks whose workflow sets
// exclusive_workdir wait; any other active worktree:false task of the same
// project holds the project root, whether or not it opted in.
//
//nolint:nilnil,nilerr // a nil holder with nil error means "no need to wait"
func (s *Server) workdirHolder(t *task.Task) (*task.Task, error) {
	if t.Worktree {
		return nil, nil
	}
	// A project that fails to load is left to startTaskAgent to report, so
	// tasks that never opted in are not held back by the gate.
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return nil, nil
	}
	if wf := pc.cfg.GetWorkflow(t.Workflow); wf == nil || !wf.ExclusiveWorkdir {
		return nil, nil
	}
	active, err := s.database.GetActiveNonWorktreeTasks(t.ProjectID)
	if err != nil {
		return nil, err
	}
	for _, other := range active {
		if other.ID != t.ID {
			return other, nil
		}
	}
	return nil, nil
}

// noteWorkdirWait records that t is waiting on holder, logging and
// broadcasting only when the wait starts or the holder changes.
func (s *Server) noteWorkdirWait(t, holder *task.Task) {
	s.workdirMu.Lock()
	prev, waiting := s.workdirWaits[t.ID]
	s.workdirWaits[t.ID] = holder.ID
	s.workdirMu.Unlock()
	if waiting && prev == holder.ID {
		return
	}
	log.Printf("%sTask #%d: waiting for working tree, held by task #%d (%s)", s.projectLogPrefix(t.ProjectID), t.ID, holder.ID, holder.Status)
	s.broadcastTaskUpdate(t.ID)
}

// clearWorkdirWait drops t's wait entry, logging if it had been waiting.
func (s *Server) clearWorkdirWait(t *task.Task) {
	s.workdirMu.Lock()
	_, waiting := s.workdirWaits[t.ID]
	delete(s.workdirWaits, t.ID)
	s.workdirMu.Unlock()
	if waiting {
		log.Printf("%sTask #%d: working tree free, starting", s.projectLogPrefix(t.ProjectID), t.ID)
	}
}

// workdirHeldBy returns the holder ID recorded for a waiting task, or 0.
func (s *Server) workdirHeldBy(taskID int64) int64 {
	s.workdirMu.Lock()
	defer s.workdirMu.Unlock()
	return s.workdirWaits[taskID]
}

// checkSuspendedParents promotes tasks in StatusAwaitingChildren back to
// StatusPending once every wait-on child has reached terminal status, or, for
// a parent parked at a `nodes:` fanout, once ANY has (so newly ready nodes
// spawn without waiting for the slowest sibling). The next checkPendingTasks
// tick re-enqueues the parent, the engine re-runs the same step (step_index
// is preserved), and loadAndClearChildren in the engine hydrates
// {{children.*}} from the still-attached wait-on edges before clearing them.
//
// The resume path is project-blind: the parent and its wait-on children may
// live in different projects. The waits-on queries join on task IDs only, and
// the subsequent checkPendingTasks tick re-claims the parent through the same
// global GetClaimableTasks scan, which has no project filter. Only the
// parent's own project context is consulted, to pick the wake rule.
func (s *Server) checkSuspendedParents() {
	suspended, err := s.database.GetTasksAwaitingChildren()
	if err != nil {
		log.Printf("Failed to get awaiting-children tasks: %v", err)
		return
	}
	for _, t := range suspended {
		// Defensive: if the manager still tracks this task (e.g., agent
		// somehow didn't clean up), skip to avoid double-start.
		if s.manager.IsTaskKnown(t.ID) {
			continue
		}
		nodeFanout := s.parkedAtNodeFanout(t)
		var ready bool
		if nodeFanout {
			ready, err = s.database.AnyWaitsOnTerminal(t.ID)
		} else {
			ready, err = s.database.AllWaitsOnTerminal(t.ID)
		}
		if err != nil {
			log.Printf("%sFailed to check waits-on terminal for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			continue
		}
		if !ready {
			continue
		}
		// Failure semantics: even if some children failed, the parent
		// resumes. `failed` is terminal, so this holds for a cross-project
		// child failure exactly as it does for a same-project one. The agent
		// inspects {{children.<id>.status}} on resume and decides whether to
		// fail, retry, or proceed — see loadAndClearChildren in
		// internal/workflow/engine.go for how those vars are hydrated.
		rule := "all waited-on children terminal"
		if nodeFanout {
			rule = "a waited-on fanout node child terminal"
		}
		log.Printf("%sTask #%d: %s, resuming at step %d", s.projectLogPrefix(t.ProjectID), t.ID, rule, t.StepIndex)
		if err := s.database.UpdateTaskStatus(t.ID, task.StatusPending); err != nil {
			log.Printf("%sFailed to flip task #%d to pending for resume: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
			continue
		}
		// The next checkPendingTasks tick picks up the now-pending task and
		// calls startTaskAgent → engine.RunTask. The engine's wait-on probe
		// at step start (loadAndClearChildren) reads the still-attached
		// edges into the template and removes them, so the post-Claude
		// wait-on check sees only NEW edges added during the resumed step.
		s.broadcastTaskUpdate(t.ID)
	}
}

// parkedAtNodeFanout reports whether t's current step is a `nodes:` fanout.
// Any lookup failure yields false, i.e. the all-terminal wake rule.
func (s *Server) parkedAtNodeFanout(t *task.Task) bool {
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return false
	}
	wf := pc.cfg.GetTaskWorkflow(t.Workflow)
	if wf == nil || t.StepIndex < 0 || t.StepIndex >= len(wf.Steps) {
		return false
	}
	step := &wf.Steps[t.StepIndex]
	return step.IsFanout() && len(step.Fanout.Nodes) > 0
}

func (s *Server) startTaskAgent(t *task.Task) error {
	if t.Status == task.StatusPending {
		claimed, err := s.database.ClaimTask(t.ID)
		if err != nil {
			return fmt.Errorf("failed to claim task: %w", err)
		}
		if !claimed {
			return agent.ErrTaskAlreadyTracked
		}
		// Mirror the claim into the in-memory struct: the engine holds this
		// task for the whole run, and markSummarizingStep restores t.Status
		// into the DB after each step summarization — a stale "pending" here
		// would be written back mid-run.
		t.Status = task.StatusRunning
	}

	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return fmt.Errorf("failed to get project context: %w", err)
	}
	s.writeDynamicWorkflowCopy(pc, t)

	workDir := t.WorktreePath
	if workDir == "" {
		workDir = pc.repoRoot
	}

	engine := pc.engine
	manager := s.manager
	runner := func(ctx context.Context) error {
		var outputFn func([]string)
		if a, ok := manager.GetAgentByTaskID(t.ID); ok {
			outputFn = a.AppendOutput
		}
		return engine.RunTask(ctx, t, outputFn)
	}

	if _, err := s.manager.StartAgent(t, workDir, runner); err != nil {
		return err
	}

	return nil
}

// writeDynamicWorkflowCopy saves a dynamic task's stored definition next to its
// logs for debugging, whether or not it still validates. Best-effort.
func (s *Server) writeDynamicWorkflowCopy(pc *projectContext, t *task.Task) {
	if !config.IsDynamicWorkflowName(t.Workflow) {
		return
	}
	yaml, err := s.database.GetDynamicWorkflow(t.ID)
	if err == nil {
		dir := workflow.ProjectLogsDir(filepath.Join(pc.repoRoot, ".sakusen"), t.ID)
		if err = os.MkdirAll(dir, 0755); err == nil {
			err = os.WriteFile(filepath.Join(dir, "workflow.yml"), []byte(yaml), 0644)
		}
	}
	if err != nil {
		log.Printf("%sWarning: failed to write workflow.yml for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
	}
}

func (s *Server) recoverOrphanedTasks() error {
	// Before any task is reset or restarted, so a resumed step never runs
	// alongside its predecessor's agent.
	s.reapOrphanedAgentProcesses()

	allTasks, err := s.database.GetAllTasks()
	if err != nil {
		return err
	}

	var tmuxTasksToRestore []*task.Task

	for _, t := range allTasks {
		prefix := s.projectLogPrefix(t.ProjectID)
		switch t.Status {
		case task.StatusRunning, task.StatusSummarizingStep:
			log.Printf("%sRecovering orphaned task #%d (status: %s), resetting to pending at step %d (%s)", prefix, t.ID, t.Status, t.StepIndex, t.CurrentStep)
			if _, err := s.database.ResetTaskForResume(t.ID); err != nil {
				log.Printf("%sFailed to reset task #%d: %v", prefix, t.ID, err)
			}
		case task.StatusInit:
			log.Printf("%sRecovering task #%d stuck in init, resetting to pending", prefix, t.ID)
			if err := s.database.UpdateTaskStatus(t.ID, task.StatusPending); err != nil {
				log.Printf("%sFailed to reset task #%d: %v", prefix, t.ID, err)
			}
		case task.StatusFinalizing:
			// Re-enter the finalization pipeline rather than demoting to tmux:
			// RunTask is a no-op when all steps are complete, and the agent
			// completion callback re-runs FinalizeTask so an interrupted merge
			// or conflict resolution retries automatically. The previous
			// behavior (demote to tmux) silently dropped the in-flight merge.
			log.Printf("%sRecovering task #%d stuck in finalizing, restarting agent to re-run merge/summarize", prefix, t.ID)
			if err := s.startTaskAgent(t); err != nil {
				log.Printf("%sFailed to restart finalizing task #%d: %v", prefix, t.ID, err)
			}
		case task.StatusSummarizing:
			// Same recovery path as Finalizing: re-enter the agent so the
			// completion callback re-runs FinalizeTask. ResetTaskForRetry
			// would wipe step_index and re-run the whole workflow from
			// scratch (including any tmux step) — wrong if the merge has
			// already happened.
			log.Printf("%sRecovering task #%d stuck in summarizing, restarting agent to re-run summarize", prefix, t.ID)
			if err := s.startTaskAgent(t); err != nil {
				log.Printf("%sFailed to restart summarizing task #%d: %v", prefix, t.ID, err)
			}
		case task.StatusMergeBlocked:
			log.Printf("%sRecovering merge-blocked task #%d, restarting merge agent", prefix, t.ID)
			if err := s.startTaskAgent(t); err != nil {
				log.Printf("%sFailed to restart merge-blocked task #%d: %v", prefix, t.ID, err)
			}
		case task.StatusResolvingConflicts:
			// Conflict resolution was interrupted mid-flight (the conflict
			// resolver was running when the daemon died). Re-enter the agent
			// so the completion callback re-runs FinalizeTask and the merge
			// pipeline retries — the worktree may have a half-applied merge,
			// which the next attempt's refreshFromBase will clean up.
			log.Printf("%sRecovering task #%d stuck in resolving-conflicts, restarting agent to re-run merge", prefix, t.ID)
			if err := s.startTaskAgent(t); err != nil {
				log.Printf("%sFailed to restart resolving-conflicts task #%d: %v", prefix, t.ID, err)
			}
		case task.StatusAwaitingApproval:
			log.Printf("%sTask #%d is awaiting approval (use 'continue' command)", prefix, t.ID)
		case task.StatusAwaitingChildren:
			// No-op recovery: the next checkSuspendedParents tick re-evaluates
			// children terminal status and resumes if appropriate. The
			// task_waits_on edges survived the daemon restart, so the parent
			// will pick up exactly where it left off.
			waits, _ := s.database.GetTaskWaitsOn(t.ID)
			log.Printf("%sTask #%d is awaiting %d children (will resume when all reach terminal status)", prefix, t.ID, len(waits))
		case task.StatusTmux:
			// A hibernated task deliberately has no session: restoring it here
			// would resurrect every idle agent the daemon spent the last run
			// shutting down. It wakes on attach instead.
			if t.HibernatedAt != nil {
				log.Printf("%sTask #%d is hibernated; leaving its tmux session down until attach", prefix, t.ID)
				continue
			}
			tmuxTasksToRestore = append(tmuxTasksToRestore, t)
		case task.StatusPending, task.StatusCompleted, task.StatusFailed, task.StatusMergeFailed:
			// Nothing in flight: the poller claims pending tasks as usual and
			// terminal ones need no recovery.
		}
	}

	// Restore tmux sessions for tasks that had active tmux sessions before daemon restart
	if len(tmuxTasksToRestore) > 0 && tmux.IsAvailable() {
		for _, t := range tmuxTasksToRestore {
			prefix := s.projectLogPrefix(t.ProjectID)
			resumed, err := s.restoreTmuxSession(t)
			if err != nil {
				log.Printf("%sFailed to restore tmux session for task #%d: %v", prefix, t.ID, err)
			} else if resumed {
				// Nobody is typing into a session restored at startup, so
				// once the resumed conversation settles it is parked at its
				// prompt and hibernation-eligible.
				s.markTmuxAtPromptOnIdle(t.ID)
				log.Printf("%sRestored tmux session for task #%d (auto-resumed previous agent session)", prefix, t.ID)
			} else {
				log.Printf("%sRestored tmux session for task #%d (no resumable agent session; started fresh)", prefix, t.ID)
			}
		}
	}

	return nil
}

// resetInterruptedTasks puts every running / summarizing_step task back to
// pending at its current step (db.ResetTaskForResume). reason is for the log.
func (s *Server) resetInterruptedTasks(reason string) {
	allTasks, err := s.database.GetAllTasks()
	if err != nil {
		log.Printf("Warning: failed to list tasks to reset after %s: %v", reason, err)
		return
	}
	for _, t := range allTasks {
		if t.Status != task.StatusRunning && t.Status != task.StatusSummarizingStep {
			continue
		}
		prefix := s.projectLogPrefix(t.ProjectID)
		ok, err := s.database.ResetTaskForResume(t.ID)
		switch {
		case err != nil:
			log.Printf("%sWarning: failed to reset task #%d after %s: %v", prefix, t.ID, reason, err)
		case !ok:
			log.Printf("%sTask #%d moved on from %s before it could be reset after %s", prefix, t.ID, t.Status, reason)
		default:
			log.Printf("%sResuming task #%d at step %d (%s) after %s", prefix, t.ID, t.StepIndex, t.CurrentStep, reason)
		}
	}
}

// adHocSessionLabels are the pseudo-step labels interactive sessions that
// have no owning workflow step run under: continuing a terminal task and
// tmux_direct tasks (see spawnInteractiveSession's callers). They scope the
// session's sentinels and chat rows the same way a step name does.
var adHocSessionLabels = []string{"continue", "tmux-direct"}

// tmuxResumeTarget describes how a tmux task's session would be (re)created:
// the pseudo-step label scoping its artifacts, the agent record that runs it,
// and the recorded chat a resume would pick up.
type tmuxResumeTarget struct {
	// label scopes the prompt file, wrapper script, sentinels and chat row —
	// a real step name for step sessions, else an adHocSessionLabels entry.
	label string
	// isStep is true when label names a workflow step the task is paused on
	// (as opposed to an ad-hoc session).
	isStep bool
	slug   string
	agent  config.AgentConfig
	// chat is the conversation a resume would continue, or nil when none was
	// found.
	chat *db.Chat
	// scoped reports whether chat came from the label-scoped lookup rather
	// than the any-step GetLatestChat fallback. Hibernation and automatic
	// supervision restore require a scoped hit so a session never comes back
	// holding some OTHER step's conversation; startup restore and wake keep
	// the looser fallback because a fresh-but-wrong session is still better
	// than no session.
	scoped bool
}

// resumable reports whether spawning this target would actually resume the
// recorded conversation: there must be a session id to resume AND an agent
// that knows how to resume one.
func (r tmuxResumeTarget) resumable() bool {
	return r.chat != nil && r.chat.SessionID != "" && r.agent.ResumeCommand != ""
}

// resolveTmuxResume works out how a tmux task's interactive session would be
// (re)created from the CURRENT config. It is the single resolver behind
// daemon-restart restore, wake-on-attach and hibernation eligibility, so all
// three agree on which agent runs and which conversation comes back.
//
// The agent is the paused step's when the task sits on a workflow tmux step,
// else the interactive fallback. The chat is looked up label-scoped first
// (the step's own row, or the most recent ad-hoc row), falling back to the
// task's latest chat of any step — see tmuxResumeTarget.scoped.
func (s *Server) resolveTmuxResume(pc *projectContext, t *task.Task) (tmuxResumeTarget, error) {
	var target tmuxResumeTarget

	wf := pc.cfg.GetTaskWorkflow(t.Workflow)
	if step, ok := workflow.PausedStep(t, wf); ok && pc.cfg.StepIsTmux(wf, &step) {
		slug, agentCfg, err := pc.cfg.StepAgent(wf, &step)
		if err != nil {
			return target, err
		}
		target.label, target.isStep, target.slug, target.agent = step.Name, true, slug, agentCfg
	} else {
		slug, agentCfg, err := interactiveAgent(pc.cfg)
		if err != nil {
			return target, err
		}
		target.label, target.slug, target.agent = adHocSessionLabels[0], slug, agentCfg
	}

	// Chat lookup failures are non-fatal: without a chat the caller starts a
	// fresh session (and hibernation declines the task).
	var chat *db.Chat
	var err error
	if target.isStep {
		chat, err = s.database.GetChatByStep(t.ID, target.label)
	} else {
		chat, err = s.database.GetLatestChatForSteps(t.ID, adHocSessionLabels)
	}
	if err != nil {
		log.Printf("%sWarning: failed to look up chat for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
	} else if chat != nil {
		target.chat, target.scoped = chat, true
		if !target.isStep {
			// Restore under the label the conversation was actually recorded
			// under, so a tmux_direct task doesn't come back as "continue".
			target.label = chat.StepName
		}
		return target, nil
	}

	if fallback, err := s.database.GetLatestChat(t.ID); err != nil {
		log.Printf("%sWarning: failed to look up chat for task #%d: %v", s.projectLogPrefix(t.ProjectID), t.ID, err)
	} else if fallback != nil {
		target.chat = fallback
	}
	return target, nil
}

// restoreTmuxSession recreates a tmux session for a task whose session is
// gone — killed by a daemon restart, by hibernation, or by the user. The
// agent, label and resumable conversation are resolved from the CURRENT
// config by resolveTmuxResume; when a session id is recorded AND the agent
// defines a resume_command the conversation is resumed, otherwise a fresh
// session starts (with the still-on-disk step prompt for step restores).
// Returns (resumed, error) where resumed indicates whether a prior session
// was found and resumed.
func (s *Server) restoreTmuxSession(t *task.Task) (bool, error) {
	return s.restoreTmuxSessionWith(t, false)
}

// restoreTmuxStepSession is restoreTmuxSession resuming only a chat scoped to
// the paused step's label; without one it starts fresh with the step prompt.
func (s *Server) restoreTmuxStepSession(t *task.Task) (bool, error) {
	return s.restoreTmuxSessionWith(t, true)
}

func (s *Server) restoreTmuxSessionWith(t *task.Task, requireScoped bool) (bool, error) {
	pc, _ := s.getProjectContext(t.ProjectID)
	projectName := ""
	if pc != nil {
		projectName = pc.cfg.Project.Name
	}

	// Non-worktree tasks may have empty WorktreePath in older DB rows
	// (the engine used to set it in-memory only). Fall back to repo root,
	// matching startTaskAgent's fallback behavior.
	if t.WorktreePath == "" && pc != nil && pc.repoRoot != "" {
		t.WorktreePath = pc.repoRoot
	}
	if t.WorktreePath == "" || !dirExists(t.WorktreePath) {
		return false, fmt.Errorf("worktree path does not exist: %s", t.WorktreePath)
	}

	session := tmux.FindSession(projectName, fmt.Sprintf("%d", t.ID), t.Slug, t.WorktreePath)
	if session.Exists() {
		log.Printf("%sTmux session already exists for task #%d, skipping restore", s.projectLogPrefix(t.ProjectID), t.ID)
		return false, nil
	}
	if pc == nil {
		return false, fmt.Errorf("no project context for task #%d", t.ID)
	}

	target, err := s.resolveTmuxResume(pc, t)
	if err != nil {
		return false, err
	}

	if requireScoped && !target.scoped {
		target.chat = nil
	}
	resumeSessionID := ""
	if target.chat != nil {
		resumeSessionID = target.chat.SessionID
	}

	// For step restores, re-feed the step prompt still on disk so a
	// non-resumed session at least starts with its instructions. Ad-hoc
	// restores start blank.
	prompt := ""
	if target.isStep {
		if data, err := os.ReadFile(workflow.StepPromptFile(t.WorktreePath, target.label)); err == nil {
			prompt = string(data)
		}
	}

	return s.spawnInteractiveSession(pc, t, interactiveSpawnOpts{
		label:           target.label,
		prompt:          prompt,
		resumeSessionID: resumeSessionID,
		slug:            target.slug,
		agent:           target.agent,
		keepSentinels:   true,
	})
}
