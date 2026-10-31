package daemon

import (
	"fmt"
	"log"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
	"github.com/Bakaface/sakusen/internal/workflow"
)

// tmuxAutoEligible reports whether t is an autonomous tmux step the daemon
// supervises: paused on a workflow tmux step that is neither a human gate nor
// explicit-advance, not hibernated, not mid-advance, with tmux available and
// the daemon not shutting down. Ad-hoc sessions (continue, tmux_direct) have
// no owning tmux step and are never eligible.
func (s *Server) tmuxAutoEligible(pc *projectContext, t *task.Task) (config.StepConfig, *config.WorkflowConfig, bool) {
	if t.Status != task.StatusTmux || t.HibernatedAt != nil || s.isShuttingDown() || s.ctx.Err() != nil {
		return config.StepConfig{}, nil, false
	}
	wf := pc.cfg.GetTaskWorkflow(t.Workflow)
	step, ok := workflow.PausedStep(t, wf)
	if !ok || !pc.cfg.StepIsTmux(wf, &step) || step.Human || step.ExplicitAdvance() {
		return config.StepConfig{}, nil, false
	}
	s.mu.RLock()
	entry := s.tmuxAutoState[t.ID]
	advancing := entry != nil && entry.advancing
	s.mu.RUnlock()
	if advancing || !tmux.IsAvailable() {
		return config.StepConfig{}, nil, false
	}
	return step, wf, true
}

// supervisedEntry returns t's tmux entry, restarting its supervision state
// when the paused step changed since it was last seen. Callers hold s.mu.
func (s *Server) supervisedEntry(taskID int64, step string, now workflow.Reading) *tmuxAutoEntry {
	e := s.tmuxAutoEntryFor(taskID)
	if e.stepName != step {
		e.stepName = step
		e.activityAt = now
		e.prevTick = now
		e.lastRestoreAt = workflow.Reading{}
		e.restoreDelay = 0
		e.idleLogged = false
	}
	return e
}

// noteTmuxActivity records activity for t's session at the supervision clock.
func (s *Server) noteTmuxActivity(taskID int64) {
	now := s.supervisionClock.Now()
	s.mu.Lock()
	e := s.tmuxAutoEntryFor(taskID)
	e.activityAt = now
	e.idleLogged = false
	s.mu.Unlock()
}

// resetTmuxSupervision drops t's supervision state so the next step starts
// with a fresh idle timer and no restore backoff.
func (s *Server) resetTmuxSupervision(taskID int64) {
	s.mu.Lock()
	if e, ok := s.tmuxAutoState[taskID]; ok {
		e.stepName = ""
		e.activityAt, e.prevTick, e.lastRestoreAt = workflow.Reading{}, workflow.Reading{}, workflow.Reading{}
		e.restoreDelay = 0
		e.idleLogged = false
	}
	s.mu.Unlock()
}

// maybeRestoreVanishedTmux recreates the session of an eligible autonomous
// tmux step, killing the live one first when kill is set. reason completes
// "tmux session for step <s> ..." in the log and failure lines. Each restore
// counts toward the step's retry.max_attempts and successive restores are
// spaced by the retry backoff; at the cap the task fails.
func (s *Server) maybeRestoreVanishedTmux(t *task.Task, reason string, kill bool) {
	taskID := t.ID
	mu := s.taskFlowLock(taskID)
	mu.Lock()
	defer mu.Unlock()

	t, err := s.database.GetTask(taskID)
	if err != nil {
		return
	}
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return
	}
	step, wf, ok := s.tmuxAutoEligible(pc, t)
	if !ok {
		return
	}
	prefix := s.projectLogPrefix(t.ProjectID)
	policy := pc.cfg.StepRetry(wf, &step)
	now := s.supervisionClock.Now()

	s.mu.Lock()
	entry := s.supervisedEntry(t.ID, step.Name, now)
	waiting := !entry.lastRestoreAt.Wall.IsZero() && now.Mono-entry.lastRestoreAt.Mono < entry.restoreDelay
	s.mu.Unlock()
	if waiting {
		return
	}

	session := tmux.FindSession(pc.cfg.Project.Name, fmt.Sprintf("%d", t.ID), t.Slug, t.WorktreePath)

	if t.StepAttempts+1 >= policy.MaxAttempts {
		msg := fmt.Sprintf("tmux session for step %q %s; giving up after %d restore attempts", step.Name, reason, policy.MaxAttempts)
		if session.Exists() {
			if err := session.Kill(); err != nil {
				log.Printf("%sWarning: failed to kill tmux session for task #%d: %v", prefix, t.ID, err)
			}
		}
		s.failTmuxTask(t, msg)
		return
	}

	attempts, ok, err := s.database.IncrementTmuxStepAttempts(t.ID)
	if err != nil {
		log.Printf("%sWarning: failed to count tmux restore for task #%d: %v", prefix, t.ID, err)
		return
	}
	if !ok {
		return
	}

	if kill {
		if err := session.Kill(); err != nil && session.Exists() {
			log.Printf("%sWarning: failed to kill idle tmux session for task #%d: %v", prefix, t.ID, err)
		}
	}

	resumed, restoreErr := s.restoreTmuxStepSession(t)
	suffix := ""
	if resumed {
		suffix = ", resuming session"
	}
	line := fmt.Sprintf("tmux session for step %q %s; restoring (attempt %d/%d%s)", step.Name, reason, attempts, policy.MaxAttempts, suffix)
	log.Printf("%sTask #%d: %s", prefix, t.ID, line)
	s.appendTaskLog(t, "%s", line)
	if restoreErr != nil {
		log.Printf("%sTask #%d: failed to restore tmux session for step %q: %v", prefix, t.ID, step.Name, restoreErr)
		s.appendTaskLog(t, "Failed to restore tmux session for step %q: %v", step.Name, restoreErr)
	}

	restoredAt := s.supervisionClock.Now()
	s.mu.Lock()
	entry = s.supervisedEntry(t.ID, step.Name, restoredAt)
	entry.lastRestoreAt = restoredAt
	entry.restoreDelay = workflow.NextRetryDelay(policy, attempts, s.retryRand)
	entry.activityAt = restoredAt
	entry.prevTick = restoredAt
	entry.idleLogged = false
	entry.atPrompt = false
	s.mu.Unlock()
	s.broadcastTaskUpdate(t.ID)
}

// failTmuxTask fails a tmux task through the same side effects as any
// failed agent run: error write, notification and dependent cascade.
func (s *Server) failTmuxTask(t *task.Task, msg string) {
	prefix := s.projectLogPrefix(t.ProjectID)
	log.Printf("%sTask #%d: %s", prefix, t.ID, msg)
	s.appendTaskLog(t, "%s", msg)
	if err := s.database.UpdateTaskError(t.ID, msg); err != nil {
		log.Printf("%sFailed to update task error: %v", prefix, err)
		return
	}
	s.broadcastTaskUpdate(t.ID)

	title := t.Title
	if title == "" {
		title = t.Input
	}
	eff := s.taskNotifications(t)
	if err := s.notifier.AgentFailed(fmt.Sprintf("%d", t.ID), title, msg, eff.OnFailed); err != nil {
		log.Printf("%sWarning: notification failed: %v", prefix, err)
	}
	s.cascadeFailDependents(t.ID)
	s.checkProjectTasksDone(t.ProjectID, eff.OnFailedOverridden && !eff.OnFailed)
}

// checkTmuxIdle restarts an eligible autonomous tmux step whose session has
// shown no activity for its idle_timeout, resuming the step's recorded
// conversation. Without a resumable step-scoped conversation a restart would
// throw the work away, so the session is left running instead. A detected
// sleep restarts the idle timer.
func (s *Server) checkTmuxIdle(pc *projectContext, t *task.Task, step config.StepConfig, wf *config.WorkflowConfig) {
	prefix := s.projectLogPrefix(t.ProjectID)
	now := s.supervisionClock.Now()

	s.mu.Lock()
	entry := s.supervisedEntry(t.ID, step.Name, now)
	jump := workflow.DetectClockJump(entry.prevTick, now)
	if jump > 0 {
		entry.activityAt = now
	}
	entry.prevTick = now
	idleFor := now.Mono - entry.activityAt.Mono
	idleLogged := entry.idleLogged
	s.mu.Unlock()

	if jump > 0 {
		log.Printf("%sTask #%d: detected clock jump of %s (sleep?); resetting idle timer", prefix, t.ID, jump.Round(time.Second))
		s.appendTaskLog(t, "detected clock jump of %s (sleep?); resetting idle timer", jump.Round(time.Second))
	}

	d := pc.cfg.StepIdleTimeout(wf, &step)
	if d == 0 || idleFor < d {
		return
	}

	if target, err := s.resolveTmuxResume(pc, t); err == nil && target.scoped && target.resumable() {
		s.maybeRestoreVanishedTmux(t, fmt.Sprintf("idle for %s (idle timeout)", d), true)
		return
	}
	if idleLogged {
		return
	}
	s.mu.Lock()
	s.tmuxAutoEntryFor(t.ID).idleLogged = true
	s.mu.Unlock()
	log.Printf("%sTask #%d: idle timeout reached for step %q but no resumable session; leaving it running", prefix, t.ID, step.Name)
	s.appendTaskLog(t, "idle timeout reached for step %q but no resumable session; leaving it running", step.Name)
}
