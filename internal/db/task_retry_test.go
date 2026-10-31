package db

import (
	"path/filepath"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/task"
)

func TestScheduleStepRetry(t *testing.T) {
	database, projID := newDepTestDB(t)

	for _, status := range []task.Status{task.StatusRunning, task.StatusSummarizingStep} {
		t.Run(string(status), func(t *testing.T) {
			created := seedInterruptedTask(t, database, projID, status)
			notBefore := time.Date(2026, 3, 1, 12, 0, 0, 0, time.FixedZone("x", 2*3600))

			ok, err := database.ScheduleStepRetry(created.ID, notBefore, "transient", true, "rate limited")
			if err != nil || !ok {
				t.Fatalf("ScheduleStepRetry: ok=%v err=%v", ok, err)
			}

			got, err := database.GetTask(created.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.Status != task.StatusPending {
				t.Errorf("status = %q, want pending", got.Status)
			}
			if got.NotBefore == nil || !got.NotBefore.Equal(notBefore) || got.NotBefore.Location() != time.UTC {
				t.Errorf("not_before = %v, want %v in UTC", got.NotBefore, notBefore.UTC())
			}
			if got.ErrorMessage != "rate limited" || got.LastFailureClass != "transient" {
				t.Errorf("error/class = %q/%q", got.ErrorMessage, got.LastFailureClass)
			}
			if got.ExitCode != nil || got.CompletedAt != nil {
				t.Errorf("exit_code/completed_at not cleared: %v %v", got.ExitCode, got.CompletedAt)
			}
			if got.StepAttempts != 1 {
				t.Errorf("step_attempts = %d, want 1", got.StepAttempts)
			}
			if got.StepIndex != 2 || got.CurrentStep != "implement" || got.LoopIteration != 1 {
				t.Errorf("position = %d (%q) iter %d, want 2 (implement) iter 1", got.StepIndex, got.CurrentStep, got.LoopIteration)
			}
			ctx, err := database.GetTaskStepContext(created.ID, "design")
			if err != nil || ctx != "ctx-design" {
				t.Errorf("design context = %q (%v), want ctx-design", ctx, err)
			}
		})
	}
}

func TestScheduleStepRetryCountsAttempts(t *testing.T) {
	database, projID := newDepTestDB(t)
	created := mustCreateTask(t, database, projID, "t", task.StatusRunning)
	when := time.Now()

	for i, count := range []bool{true, true, false} {
		ok, err := database.ScheduleStepRetry(created.ID, when, "transient", count, "e")
		if err != nil || !ok {
			t.Fatalf("call %d: ok=%v err=%v", i, ok, err)
		}
		if err := database.TransitionTaskStatus(created.ID, task.StatusPending, task.StatusRunning); err != nil {
			t.Fatal(err)
		}
	}
	got, err := database.GetTask(created.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.StepAttempts != 2 {
		t.Errorf("step_attempts = %d, want 2", got.StepAttempts)
	}

	if err := database.SetTaskLastFailureClass(created.ID, ""); err != nil {
		t.Fatal(err)
	}
	got, err = database.GetTask(created.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.LastFailureClass != "" || got.StepAttempts != 2 {
		t.Errorf("after clear class/attempts = %q/%d, want empty/2", got.LastFailureClass, got.StepAttempts)
	}
}

func TestScheduleStepRetryRejectsOtherStatuses(t *testing.T) {
	database, projID := newDepTestDB(t)

	for _, status := range []task.Status{task.StatusPending, task.StatusFailed, task.StatusCompleted} {
		t.Run(string(status), func(t *testing.T) {
			created := mustCreateTask(t, database, projID, "t-"+string(status), status)
			before, err := database.GetTask(created.ID)
			if err != nil {
				t.Fatal(err)
			}

			ok, err := database.ScheduleStepRetry(created.ID, time.Now().Add(time.Hour), "transient", true, "e")
			if err != nil {
				t.Fatal(err)
			}
			if ok {
				t.Fatal("expected no write")
			}

			got, err := database.GetTask(created.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.Status != status || got.NotBefore != nil || got.StepAttempts != 0 ||
				got.LastFailureClass != "" || got.ErrorMessage != before.ErrorMessage {
				t.Errorf("row changed: %+v", got)
			}
		})
	}
}

func TestScheduleStepRetryDelaysClaim(t *testing.T) {
	database, projID := newDepTestDB(t)
	created := mustCreateTask(t, database, projID, "t", task.StatusRunning)
	notBefore := time.Now().Add(time.Minute)

	if ok, err := database.ScheduleStepRetry(created.ID, notBefore, "transient", true, "e"); err != nil || !ok {
		t.Fatalf("ScheduleStepRetry: ok=%v err=%v", ok, err)
	}

	claimable := func(now time.Time) bool {
		tasks, err := database.GetClaimableTasks(now)
		if err != nil {
			t.Fatal(err)
		}
		for _, tk := range tasks {
			if tk.ID == created.ID {
				return true
			}
		}
		return false
	}
	if claimable(notBefore.Add(-time.Second)) {
		t.Error("claimable before not_before")
	}
	if !claimable(notBefore.Add(time.Second)) {
		t.Error("not claimable after not_before")
	}
}

// seedStepRetry leaves a pending task with a counted retry and a failure class.
func seedStepRetry(t *testing.T, database *DB, projID int64, title string) *task.Task {
	t.Helper()
	created := mustCreateTask(t, database, projID, title, task.StatusRunning)
	if ok, err := database.ScheduleStepRetry(created.ID, time.Now().Add(time.Hour), "transient", true, "e"); err != nil || !ok {
		t.Fatalf("ScheduleStepRetry: ok=%v err=%v", ok, err)
	}
	return created
}

func assertStepAttemptsCleared(t *testing.T, database *DB, id int64) {
	t.Helper()
	got, err := database.GetTask(id)
	if err != nil {
		t.Fatal(err)
	}
	if got.StepAttempts != 0 || got.LastFailureClass != "" {
		t.Errorf("step_attempts/class = %d/%q, want 0/\"\"", got.StepAttempts, got.LastFailureClass)
	}
}

func TestManualResetsClearStepAttempts(t *testing.T) {
	database, projID := newDepTestDB(t)

	cases := map[string]func(id int64) error{
		"retry":           database.ResetTaskForRetry,
		"retry-from-step": database.ResetTaskForRetryFromStep,
		"retry-at-step": func(id int64) error {
			return database.ResetTaskForRetryAtStep(id, 1, []string{"implement"})
		},
		"continue": func(id int64) error { return database.ResetTaskForContinue(id, "wf", "") },
		"continue-with-prompt": func(id int64) error {
			return database.ResetTaskForContinue(id, "wf", "more")
		},
		"reset-step-attempts": database.ResetStepAttempts,
	}
	for name, reset := range cases {
		t.Run(name, func(t *testing.T) {
			created := seedStepRetry(t, database, projID, name)
			if err := reset(created.ID); err != nil {
				t.Fatal(err)
			}
			assertStepAttemptsCleared(t, database, created.ID)
			if name == "reset-step-attempts" {
				return
			}
			got, err := database.GetTask(created.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.NotBefore != nil {
				t.Errorf("not_before = %v, want cleared by a manual reset", got.NotBefore)
			}
		})
	}
}

func TestResetTaskForResumeKeepsStepAttempts(t *testing.T) {
	database, projID := newDepTestDB(t)
	created := seedStepRetry(t, database, projID, "resume")
	if err := database.TransitionTaskStatus(created.ID, task.StatusPending, task.StatusRunning); err != nil {
		t.Fatal(err)
	}

	if ok, err := database.ResetTaskForResume(created.ID); err != nil || !ok {
		t.Fatalf("ResetTaskForResume: ok=%v err=%v", ok, err)
	}
	got, err := database.GetTask(created.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.StepAttempts != 1 {
		t.Errorf("step_attempts = %d, want 1", got.StepAttempts)
	}
}

func TestSetTaskLastFailureClass(t *testing.T) {
	database, projID := newDepTestDB(t)
	created := mustCreateTask(t, database, projID, "t", task.StatusRunning)

	if err := database.SetTaskLastFailureClass(created.ID, "permanent"); err != nil {
		t.Fatal(err)
	}
	got, err := database.GetTask(created.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.LastFailureClass != "permanent" || got.Status != task.StatusRunning {
		t.Errorf("class/status = %q/%q", got.LastFailureClass, got.Status)
	}
}

func TestSetTaskErrorMessage(t *testing.T) {
	database, projID := newDepTestDB(t)
	created := mustCreateTask(t, database, projID, "t", task.StatusTmux)

	if err := database.SetTaskErrorMessage(created.ID, "transient error turn"); err != nil {
		t.Fatal(err)
	}
	got, err := database.GetTask(created.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.ErrorMessage != "transient error turn" || got.Status != task.StatusTmux {
		t.Errorf("error/status = %q/%q", got.ErrorMessage, got.Status)
	}
}

// TestMigrateV28StepAttempts rolls a database back to version 27 by dropping
// the step retry columns, then checks migrate() restores them with defaults.
func TestMigrateV28StepAttempts(t *testing.T) {
	database, err := Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatalf("Open: %v", err)
	}
	defer database.Close()

	pid := mustProject(t, database, "/p")
	seeded := mustCreateTaskForWaits(t, database, pid, "legacy")

	for _, stmt := range []string{
		`ALTER TABLE tasks DROP COLUMN step_attempts`,
		`ALTER TABLE tasks DROP COLUMN last_failure_class`,
		`UPDATE schema_version SET version = 27`,
	} {
		if _, err := database.sqlDB.Exec(stmt); err != nil {
			t.Fatalf("%s: %v", stmt, err)
		}
	}

	if err := database.migrate(); err != nil {
		t.Fatalf("migrate: %v", err)
	}

	for _, col := range []string{"step_attempts", "last_failure_class"} {
		has, err := database.tasksHasColumn(col)
		if err != nil || !has {
			t.Errorf("tasks.%s missing after migrate (err=%v)", col, err)
		}
	}
	got, err := database.GetTask(seeded.ID)
	if err != nil {
		t.Fatalf("GetTask after migrate: %v", err)
	}
	if got.StepAttempts != 0 || got.LastFailureClass != "" {
		t.Errorf("pre-existing row = %d/%q, want column defaults", got.StepAttempts, got.LastFailureClass)
	}

	var version int
	if err := database.sqlDB.QueryRow(`SELECT COALESCE(MAX(version), 0) FROM schema_version`).Scan(&version); err != nil {
		t.Fatal(err)
	}
	if version != latestSchemaVersion {
		t.Errorf("schema_version = %d, want %d", version, latestSchemaVersion)
	}
}

func TestScheduleTimeoutRetry(t *testing.T) {
	database, projID := newDepTestDB(t)

	for _, status := range []task.Status{task.StatusRunning, task.StatusSummarizingStep} {
		t.Run(string(status), func(t *testing.T) {
			created := seedInterruptedTask(t, database, projID, status)
			notBefore := time.Now().Add(time.Minute)

			ok, err := database.ScheduleTimeoutRetry(created.ID, notBefore, "step timed out")
			if err != nil || !ok {
				t.Fatalf("ScheduleTimeoutRetry: ok=%v err=%v", ok, err)
			}
			got, err := database.GetTask(created.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.Status != task.StatusPending {
				t.Errorf("status = %q, want pending", got.Status)
			}
			if got.NotBefore == nil || !got.NotBefore.Equal(notBefore) {
				t.Errorf("not_before = %v, want %v", got.NotBefore, notBefore)
			}
			if got.LastFailureClass != "timeout" || got.ErrorMessage != "step timed out" {
				t.Errorf("class/error = %q/%q", got.LastFailureClass, got.ErrorMessage)
			}
			if got.TimeoutAttempts != 1 || got.StepAttempts != 0 {
				t.Errorf("timeout/step attempts = %d/%d, want 1/0", got.TimeoutAttempts, got.StepAttempts)
			}
			if got.StepIndex != 2 || got.CurrentStep != "implement" {
				t.Errorf("position = %d (%q), want 2 (implement)", got.StepIndex, got.CurrentStep)
			}
		})
	}
}

func TestScheduleTimeoutRetryRejectsOtherStatuses(t *testing.T) {
	database, projID := newDepTestDB(t)

	for _, status := range []task.Status{task.StatusPending, task.StatusTmux, task.StatusFailed} {
		t.Run(string(status), func(t *testing.T) {
			created := mustCreateTask(t, database, projID, "t-"+string(status), status)
			ok, err := database.ScheduleTimeoutRetry(created.ID, time.Now().Add(time.Hour), "e")
			if err != nil {
				t.Fatal(err)
			}
			if ok {
				t.Fatal("expected no write")
			}
			got, err := database.GetTask(created.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.Status != status || got.TimeoutAttempts != 0 || got.NotBefore != nil || got.LastFailureClass != "" {
				t.Errorf("row changed: %+v", got)
			}
		})
	}
}

// seedTimeoutRetry leaves a pending task at step 1 with a counted timeout retry.
func seedTimeoutRetry(t *testing.T, database *DB, projID int64, title string) *task.Task {
	t.Helper()
	created := mustCreateTask(t, database, projID, title, task.StatusRunning)
	if ok, err := database.ScheduleTimeoutRetry(created.ID, time.Now().Add(time.Hour), "e"); err != nil || !ok {
		t.Fatalf("ScheduleTimeoutRetry: ok=%v err=%v", ok, err)
	}
	return created
}

func TestManualResetsClearTimeoutAttempts(t *testing.T) {
	database, projID := newDepTestDB(t)

	cases := map[string]func(id int64) error{
		"retry":           database.ResetTaskForRetry,
		"retry-from-step": database.ResetTaskForRetryFromStep,
		"retry-at-step": func(id int64) error {
			return database.ResetTaskForRetryAtStep(id, 1, []string{"implement"})
		},
		"retry-at-step-resume": func(id int64) error {
			return database.ResetTaskForRetryAtStepResume(id, 1, []string{"implement", "review"})
		},
		"continue": func(id int64) error { return database.ResetTaskForContinue(id, "wf", "") },
		"continue-with-prompt": func(id int64) error {
			return database.ResetTaskForContinue(id, "wf", "more")
		},
		"reset-step-attempts": database.ResetStepAttempts,
	}
	for name, reset := range cases {
		t.Run(name, func(t *testing.T) {
			created := seedTimeoutRetry(t, database, projID, name)
			if err := reset(created.ID); err != nil {
				t.Fatal(err)
			}
			got, err := database.GetTask(created.ID)
			if err != nil {
				t.Fatal(err)
			}
			if got.TimeoutAttempts != 0 || got.LastFailureClass != "" {
				t.Errorf("timeout_attempts/class = %d/%q, want 0/\"\"", got.TimeoutAttempts, got.LastFailureClass)
			}
		})
	}
}

func TestResetTaskForResumeKeepsTimeoutAttempts(t *testing.T) {
	database, projID := newDepTestDB(t)
	created := seedTimeoutRetry(t, database, projID, "resume")
	if err := database.TransitionTaskStatus(created.ID, task.StatusPending, task.StatusRunning); err != nil {
		t.Fatal(err)
	}

	if ok, err := database.ResetTaskForResume(created.ID); err != nil || !ok {
		t.Fatalf("ResetTaskForResume: ok=%v err=%v", ok, err)
	}
	got, err := database.GetTask(created.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.TimeoutAttempts != 1 {
		t.Errorf("timeout_attempts = %d, want 1", got.TimeoutAttempts)
	}
}

func TestIncrementTmuxStepAttempts(t *testing.T) {
	database, projID := newDepTestDB(t)
	tmux := mustCreateTask(t, database, projID, "tmux", task.StatusTmux)

	for want := 1; want <= 2; want++ {
		n, ok, err := database.IncrementTmuxStepAttempts(tmux.ID)
		if err != nil || !ok || n != want {
			t.Fatalf("IncrementTmuxStepAttempts = %d/%v/%v, want %d/true/nil", n, ok, err, want)
		}
	}
	got, err := database.GetTask(tmux.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.StepAttempts != 2 || got.Status != task.StatusTmux {
		t.Errorf("step_attempts/status = %d/%q, want 2/tmux", got.StepAttempts, got.Status)
	}

	running := mustCreateTask(t, database, projID, "running", task.StatusRunning)
	n, ok, err := database.IncrementTmuxStepAttempts(running.ID)
	if err != nil || ok || n != 0 {
		t.Fatalf("non-tmux task = %d/%v/%v, want 0/false/nil", n, ok, err)
	}
	got, err = database.GetTask(running.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.StepAttempts != 0 {
		t.Errorf("non-tmux step_attempts = %d, want 0", got.StepAttempts)
	}
}
