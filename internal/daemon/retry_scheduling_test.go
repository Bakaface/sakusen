package daemon

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/agent"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/notify"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/workflow"
)

type retryFixture struct {
	s        *Server
	rec      *recordingBackend
	a, b     *task.Task
	now      time.Time
	repoRoot string
}

// newRetryFixture builds a server whose project runs workflow "wf"
// (plan → build) with max_attempts 3, a running task A at "build" with a
// completed "plan" step, and a pending task B blocked on A. stepRetry is the
// build step's own retry block. A starts with attempts prior step retries and
// failure class class.
func newRetryFixture(t *testing.T, stepRetry *config.RetryConfig, attempts int, class string) *retryFixture {
	t.Helper()
	database, err := db.Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })

	cfg := &config.Config{
		OnComplete: "none",
		RetryPolicy: config.RetryPolicy{
			MaxAttempts: 3,
			BackoffMin:  10 * time.Second,
			BackoffMax:  time.Minute,
			QuotaWait:   30 * time.Minute,
		},
		Workflows: []config.WorkflowConfig{{
			Name: "wf",
			Steps: []config.StepConfig{
				{Name: "plan", Prompt: "plan"},
				{Name: "build", Prompt: "build", Retry: stepRetry},
			},
		}},
	}

	s := NewServer(&config.Config{}, database)
	t.Cleanup(s.cancel)
	rec := &recordingBackend{}
	base := allOn
	s.notifier = notify.NewWithBackend(&base, rec)
	now := time.Date(2026, 10, 30, 12, 0, 0, 0, time.UTC)
	s.retryNow = func() time.Time { return now }
	s.retryRand = func() float64 { return 0.5 }

	repoRoot := t.TempDir()
	proj, err := database.GetOrCreateProject(repoRoot)
	if err != nil {
		t.Fatal(err)
	}
	s.projectsMu.Lock()
	s.projects[proj.ID] = &projectContext{
		cfg:                     cfg,
		engine:                  workflow.NewEngine(cfg, database, s.notifier, repoRoot),
		repoRoot:                repoRoot,
		tracksFingerprint:       tracksFingerprint(repoRoot),
		globalConfigFingerprint: globalConfigFingerprint(),
		workflowsFingerprint:    workflowsFingerprint(repoRoot),
	}
	s.projectsMu.Unlock()

	a, err := database.CreateTask(proj.ID, "A", "", "a", "wf", "", task.StatusRunning, nil)
	if err != nil {
		t.Fatal(err)
	}
	b, err := database.CreateTask(proj.ID, "B", "", "b", "wf", "", task.StatusPending, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := database.AddTaskDependency(b.ID, a.ID); err != nil {
		t.Fatal(err)
	}
	planCtx := "plan context"
	if err := database.CreateTaskStep(a.ID, "plan"); err != nil {
		t.Fatal(err)
	}
	if err := database.CompleteTaskStep(a.ID, "plan", &planCtx, 0); err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(a.ID, "build"); err != nil {
		t.Fatal(err)
	}
	if err := database.UpdateTaskStep(a.ID, 1, "build"); err != nil {
		t.Fatal(err)
	}
	for range attempts {
		if _, err := database.ScheduleStepRetry(a.ID, now, "transient", true, "seed"); err != nil {
			t.Fatal(err)
		}
		if err := database.TransitionTaskStatus(a.ID, task.StatusPending, task.StatusRunning); err != nil {
			t.Fatal(err)
		}
	}
	if err := database.SetTaskLastFailureClass(a.ID, class); err != nil {
		t.Fatal(err)
	}
	a, err = database.GetTask(a.ID)
	if err != nil {
		t.Fatal(err)
	}
	return &retryFixture{s: s, rec: rec, a: a, b: b, now: now, repoRoot: repoRoot}
}

func (f *retryFixture) fail(t *testing.T, errMsg string) {
	t.Helper()
	ag := agent.New(f.a, 16)
	ag.SetError(errMsg)
	f.s.onAgentStateChange(ag, agent.StateRunning, agent.StateFailed)
}

func (f *retryFixture) task(t *testing.T, id int64) *task.Task {
	t.Helper()
	got, err := f.s.database.GetTask(id)
	if err != nil {
		t.Fatal(err)
	}
	return got
}

func (f *retryFixture) taskLog(t *testing.T) string {
	t.Helper()
	data, err := os.ReadFile(workflow.ProjectLogPath(filepath.Join(f.repoRoot, ".sakusen"), f.a.ID))
	if err != nil && !os.IsNotExist(err) {
		t.Fatal(err)
	}
	return string(data)
}

func (f *retryFixture) assertRequeued(t *testing.T, notBefore time.Time, attempts int) *task.Task {
	t.Helper()
	got := f.task(t, f.a.ID)
	if got.Status != task.StatusPending {
		t.Fatalf("A status = %s, want pending", got.Status)
	}
	if got.NotBefore == nil || !got.NotBefore.Equal(notBefore) {
		t.Errorf("A not_before = %v, want %v", got.NotBefore, notBefore)
	}
	if got.StepAttempts != attempts {
		t.Errorf("A step_attempts = %d, want %d", got.StepAttempts, attempts)
	}
	if got.StepIndex != 1 || got.CurrentStep != "build" {
		t.Errorf("A step = %d/%q, want 1/build", got.StepIndex, got.CurrentStep)
	}
	rows, err := f.s.database.GetTaskStepRows(f.a.ID)
	if err != nil {
		t.Fatal(err)
	}
	if plan := rows["plan"]; plan.Context != "plan context" {
		t.Errorf("plan step row = %+v, want its context kept", plan)
	}
	if b := f.task(t, f.b.ID); b.Status != task.StatusPending {
		t.Errorf("B status = %s, want pending", b.Status)
	}
	if slices.Contains(f.rec.sent(), "Agent Failed") {
		t.Errorf("sent %q, want no failure notification", f.rec.sent())
	}
	return got
}

func (f *retryFixture) assertFailed(t *testing.T) *task.Task {
	t.Helper()
	got := f.task(t, f.a.ID)
	if got.Status != task.StatusFailed {
		t.Fatalf("A status = %s, want failed", got.Status)
	}
	if b := f.task(t, f.b.ID); b.Status != task.StatusFailed {
		t.Errorf("B status = %s, want cascade-failed", b.Status)
	}
	if !slices.Contains(f.rec.sent(), "Agent Failed") {
		t.Errorf("sent %q, want a failure notification", f.rec.sent())
	}
	return got
}

func TestRetryScheduling(t *testing.T) {
	const overloaded = "step \"build\" exited with code 1\nAPI Error: 529 {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\"}}"

	t.Run("transient under budget", func(t *testing.T) {
		f := newRetryFixture(t, nil, 0, "transient")
		f.fail(t, overloaded)

		at := f.now.Add(10 * time.Second)
		got := f.assertRequeued(t, at, 1)
		stamp := at.Format(time.RFC3339)
		want := regexp.MustCompile(`^transient failure in step "build" \(attempt 1/3\): API Error: 529 .+; retrying at ` + regexp.QuoteMeta(stamp) + `$`)
		if !want.MatchString(got.ErrorMessage) {
			t.Errorf("error_message = %q, want match %s", got.ErrorMessage, want)
		}
		if l := f.taskLog(t); !strings.Contains(l, `Step "build" failed (transient, attempt 1/3): API Error: 529`) || !strings.Contains(l, "; retrying at "+stamp) {
			t.Errorf("task log = %q, want the retry line", l)
		}
	})

	t.Run("transient at cap", func(t *testing.T) {
		f := newRetryFixture(t, nil, 2, "transient")
		f.fail(t, overloaded)

		got := f.assertFailed(t)
		if !strings.HasSuffix(got.ErrorMessage, "giving up after 3 attempts") {
			t.Errorf("error_message = %q, want it to end with the give-up suffix", got.ErrorMessage)
		}
		if l := f.taskLog(t); !strings.Contains(l, `Step "build" failed (transient, attempt 3/3): API Error: 529`) || !strings.Contains(l, "; giving up\n") {
			t.Errorf("task log = %q, want the give-up line", l)
		}
	})

	t.Run("quota with parsed reset", func(t *testing.T) {
		f := newRetryFixture(t, nil, 1, "quota")
		reset := f.now.Add(2 * time.Hour)
		f.fail(t, fmt.Sprintf("step \"build\" exited with code 1\nClaude AI usage limit reached|%d", reset.Unix()))

		at := reset.Add(time.Minute)
		got := f.assertRequeued(t, at, 1)
		if !strings.HasPrefix(got.ErrorMessage, `quota failure in step "build" (attempt 2/3): `) ||
			!strings.HasSuffix(got.ErrorMessage, "; retrying at "+at.Format(time.RFC3339)) {
			t.Errorf("error_message = %q", got.ErrorMessage)
		}
	})

	t.Run("quota without reset", func(t *testing.T) {
		f := newRetryFixture(t, nil, 0, "quota")
		f.fail(t, "step \"build\" exited with code 1\nClaude AI usage limit reached")

		f.assertRequeued(t, f.now.Add(30*time.Minute), 0)
	})

	t.Run("quota_wait 0", func(t *testing.T) {
		f := newRetryFixture(t, &config.RetryConfig{QuotaWait: "0"}, 0, "quota")
		errMsg := "step \"build\" exited with code 1\nClaude AI usage limit reached"
		f.fail(t, errMsg)

		if got := f.assertFailed(t); got.ErrorMessage != errMsg {
			t.Errorf("error_message = %q, want %q", got.ErrorMessage, errMsg)
		}
		if l := f.taskLog(t); !strings.Contains(l, `Step "build" failed (quota, `) || !strings.Contains(l, "; giving up\n") {
			t.Errorf("task log = %q, want the give-up line", l)
		}
	})

	for _, class := range []string{"permanent", ""} {
		t.Run(fmt.Sprintf("permanent class %q", class), func(t *testing.T) {
			f := newRetryFixture(t, nil, 0, class)
			errMsg := "step \"build\" exited with code 1\nboom"
			f.fail(t, errMsg)

			if got := f.assertFailed(t); got.ErrorMessage != errMsg {
				t.Errorf("error_message = %q, want %q", got.ErrorMessage, errMsg)
			}
			l := f.taskLog(t)
			if class == "" && l != "" {
				t.Errorf("task log = %q, want no failure line", l)
			}
			if class != "" && (!strings.Contains(l, `Step "build" failed (permanent, attempt 1/3): `) || !strings.Contains(l, "; giving up\n")) {
				t.Errorf("task log = %q, want the give-up line", l)
			}
		})
	}

	// The decision comes from the persisted class, not from re-matching the
	// error text.
	t.Run("empty class with transient-looking error", func(t *testing.T) {
		f := newRetryFixture(t, nil, 1, "")
		f.fail(t, overloaded)

		if got := f.assertFailed(t); got.ErrorMessage != overloaded {
			t.Errorf("error_message = %q, want %q", got.ErrorMessage, overloaded)
		}
	})
}
