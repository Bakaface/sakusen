package daemon

import (
	"fmt"
	"log"
	"time"

	"github.com/Bakaface/sakusen/internal/agent"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/workflow"
)

// maybeScheduleStepRetry requeues a failed task at its current step when the
// engine classified the failure as transient (within the step's attempt
// budget) or quota-limited. It reports whether the task was requeued; on
// false the caller fails the task as usual. Every classified final failure
// logs a "giving up" line; a transient failure at the cap also gets
// "; giving up after N attempts" appended to a.Error.
func (s *Server) maybeScheduleStepRetry(a *agent.Agent, prefix string) bool {
	t, err := s.database.GetTask(a.Task.ID)
	if err != nil {
		log.Printf("%sWarning: failed to re-read task #%d for retry: %v", prefix, a.Task.ID, err)
		return false
	}
	if t.Status != task.StatusRunning && t.Status != task.StatusSummarizingStep {
		return false
	}
	class := workflow.FailureClass(t.LastFailureClass)
	if class == "" {
		return false
	}

	policy := s.stepRetryPolicy(t)
	now := s.retryNow()
	f := workflow.ClassifyFailure(workflow.FailureInput{LogTail: a.Error, Now: now})
	reason := f.Reason
	if reason == "" {
		reason = workflow.FirstLine(a.Error)
	}
	step := t.CurrentStep
	attempt := t.StepAttempts + 1

	giveUp := func() bool {
		s.appendTaskLog(t, "Step %q failed (%s, attempt %d/%d): %s; giving up",
			step, class, attempt, policy.MaxAttempts, reason)
		return false
	}

	var at time.Time
	countAttempt := false
	switch class {
	case workflow.FailureTransient:
		if attempt >= policy.MaxAttempts {
			a.SetError(a.Error + fmt.Sprintf("; giving up after %d attempts", policy.MaxAttempts))
			return giveUp()
		}
		at = now.Add(workflow.NextRetryDelay(policy, attempt, s.retryRand))
		countAttempt = true
	case workflow.FailureQuota:
		if policy.QuotaWait <= 0 {
			return giveUp()
		}
		at = workflow.QuotaRetryAt(policy, f, now)
	default:
		return giveUp()
	}

	stamp := at.UTC().Format(time.RFC3339)
	msg := fmt.Sprintf("%s failure in step %q (attempt %d/%d): %s; retrying at %s",
		class, step, attempt, policy.MaxAttempts, reason, stamp)
	ok, err := s.database.ScheduleStepRetry(t.ID, at, string(class), countAttempt, msg)
	if err != nil {
		log.Printf("%sWarning: failed to schedule retry for task #%d: %v", prefix, t.ID, err)
		return false
	}
	if !ok {
		return false
	}

	log.Printf("%sTask #%d: %s", prefix, t.ID, msg)
	s.appendTaskLog(t, "Step %q failed (%s, attempt %d/%d): %s; retrying at %s",
		step, class, attempt, policy.MaxAttempts, reason, stamp)
	s.broadcastTaskUpdate(t.ID)
	return true
}

// stepRetryPolicy resolves the retry policy for t's current step, falling
// back to the defaults when the project config cannot be loaded.
func (s *Server) stepRetryPolicy(t *task.Task) config.RetryPolicy {
	pc, err := s.getProjectContext(t.ProjectID)
	if err != nil {
		return config.DefaultRetryPolicy()
	}
	wf := pc.cfg.GetWorkflow(t.Workflow)
	var step *config.StepConfig
	if wf != nil {
		for i := range wf.Steps {
			if t.CurrentStep != "" && wf.Steps[i].Name == t.CurrentStep {
				step = &wf.Steps[i]
				break
			}
		}
		if step == nil && t.StepIndex >= 0 && t.StepIndex < len(wf.Steps) {
			step = &wf.Steps[t.StepIndex]
		}
	}
	return pc.cfg.StepRetry(wf, step)
}

// appendTaskLog appends one timestamped line to t's unified task log, in the
// engine's format. Best-effort.
func (s *Server) appendTaskLog(t *task.Task, format string, args ...any) {
	workflow.AppendTaskLog(s.getProjectDataDir(t), t.ID, format, args...)
}
