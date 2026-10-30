package daemon

import (
	"fmt"
	"log"
	"os"
	"strings"
	"time"

	"github.com/Bakaface/sakusen/internal/agent"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/workflow"
)

// maybeScheduleStepRetry requeues a failed task at its current step when the
// engine classified the failure as transient (within the step's attempt
// budget) or quota-limited. It reports whether the task was requeued; on
// false the caller fails the task as usual. A transient failure at the cap
// gets "; giving up after N attempts" appended to a.Error first.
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
	if class != workflow.FailureTransient && class != workflow.FailureQuota {
		return false
	}

	policy := s.stepRetryPolicy(t)
	now := s.retryNow()
	f := workflow.ClassifyFailure(workflow.FailureInput{LogTail: a.Error, Now: now})
	reason := f.Reason
	if reason == "" {
		reason = firstLine(a.Error)
	}
	step := t.CurrentStep
	attempt := t.StepAttempts + 1

	var at time.Time
	countAttempt := false
	switch class {
	case workflow.FailureTransient:
		if attempt >= policy.MaxAttempts {
			a.SetError(a.Error + fmt.Sprintf("; giving up after %d attempts", policy.MaxAttempts))
			s.appendTaskLog(t, "Step %q failed (%s, attempt %d/%d): %s; giving up",
				step, class, attempt, policy.MaxAttempts, reason)
			return false
		}
		at = now.Add(workflow.NextRetryDelay(policy, attempt, s.retryRand))
		countAttempt = true
	case workflow.FailureQuota:
		if policy.QuotaWait <= 0 {
			return false
		}
		at = workflow.QuotaRetryAt(policy, f, now)
	case workflow.FailurePermanent:
		return false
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
	dataDir := s.getProjectDataDir(t)
	if err := os.MkdirAll(workflow.ProjectLogsDir(dataDir, t.ID), 0755); err != nil {
		log.Printf("Warning: failed to create log dir for task #%d: %v", t.ID, err)
		return
	}
	f, err := os.OpenFile(workflow.ProjectLogPath(dataDir, t.ID), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0644)
	if err != nil {
		log.Printf("Warning: failed to open task log for task #%d: %v", t.ID, err)
		return
	}
	defer func() { _ = f.Close() }()
	line := fmt.Sprintf("[%s] %s\n", time.Now().Format("15:04:05"), fmt.Sprintf(format, args...))
	if _, err := f.WriteString(line); err != nil {
		log.Printf("Warning: failed to append to task log for task #%d: %v", t.ID, err)
	}
}

func firstLine(s string) string {
	for _, line := range strings.Split(s, "\n") {
		if line = strings.TrimSpace(line); line != "" {
			return line
		}
	}
	return ""
}
