package db

import (
	"path/filepath"
	"testing"
	"time"
)

// stepContext reads back the raw context value for a step, regardless of
// status. The package-public GetTaskStepContext gates on 'completed', which
// isn't useful when testing running-step writes.
func stepContext(t *testing.T, database *DB, taskID int64, stepName string) string {
	t.Helper()
	rows, err := database.GetTaskStepRows(taskID)
	if err != nil {
		t.Fatalf("GetTaskStepRows: %v", err)
	}
	row, ok := rows[stepName]
	if !ok {
		t.Fatalf("no task_steps row for %q", stepName)
	}
	return row.Context
}

func TestUpdateTaskStepContext(t *testing.T) {
	dbPath := filepath.Join(t.TempDir(), "test.db")
	database, err := Open(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	proj, err := database.GetOrCreateProject("/home/user/myproject")
	if err != nil {
		t.Fatal(err)
	}

	task, err := database.CreateTask(proj.ID, "Test", "Test task", "test", "", "", "running", nil)
	if err != nil {
		t.Fatal(err)
	}

	// Create and complete a step with initial context
	if err := database.CreateTaskStep(task.ID, "implement"); err != nil {
		t.Fatal(err)
	}
	initial := "initial last_message context"
	if err := database.CompleteTaskStep(task.ID, "implement", &initial, 0); err != nil {
		t.Fatal(err)
	}

	// Verify initial context
	ctx, err := database.GetTaskStepContext(task.ID, "implement")
	if err != nil {
		t.Fatal(err)
	}
	if ctx != initial {
		t.Fatalf("expected initial context %q, got %q", initial, ctx)
	}

	// Update context (simulates background summarize_chat)
	updated := "summarized chat log context"
	if err := database.UpdateTaskStepContext(task.ID, "implement", updated); err != nil {
		t.Fatal(err)
	}

	// Verify updated context
	ctx, err = database.GetTaskStepContext(task.ID, "implement")
	if err != nil {
		t.Fatal(err)
	}
	if ctx != updated {
		t.Fatalf("expected updated context %q, got %q", updated, ctx)
	}
}

func TestUpdateRunningTaskStepContext_Replace(t *testing.T) {
	dbPath := filepath.Join(t.TempDir(), "test.db")
	database, err := Open(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	proj, err := database.GetOrCreateProject("/home/user/myproject")
	if err != nil {
		t.Fatal(err)
	}
	tk, err := database.CreateTask(proj.ID, "Test", "Test task", "test", "", "", "running", nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, "implement"); err != nil {
		t.Fatal(err)
	}

	rows, err := database.UpdateRunningTaskStepContext(tk.ID, "implement", "first value", false)
	if err != nil {
		t.Fatalf("first replace: %v", err)
	}
	if rows != 1 {
		t.Fatalf("expected 1 row affected, got %d", rows)
	}
	if got := stepContext(t, database, tk.ID, "implement"); got != "first value" {
		t.Fatalf("after first replace: got %q", got)
	}

	rows, err = database.UpdateRunningTaskStepContext(tk.ID, "implement", "second value", false)
	if err != nil {
		t.Fatalf("second replace: %v", err)
	}
	if rows != 1 {
		t.Fatalf("expected 1 row affected, got %d", rows)
	}
	if got := stepContext(t, database, tk.ID, "implement"); got != "second value" {
		t.Fatalf("after second replace: got %q", got)
	}
}

func TestUpdateRunningTaskStepContext_AppendBuildsUpWithNewline(t *testing.T) {
	dbPath := filepath.Join(t.TempDir(), "test.db")
	database, err := Open(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	proj, err := database.GetOrCreateProject("/home/user/myproject")
	if err != nil {
		t.Fatal(err)
	}
	tk, err := database.CreateTask(proj.ID, "Test", "Test task", "test", "", "", "running", nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, "implement"); err != nil {
		t.Fatal(err)
	}

	// First append against empty context should NOT prepend a newline.
	if _, err := database.UpdateRunningTaskStepContext(tk.ID, "implement", "alpha", true); err != nil {
		t.Fatal(err)
	}
	if got := stepContext(t, database, tk.ID, "implement"); got != "alpha" {
		t.Fatalf("first append: got %q, want %q", got, "alpha")
	}

	// Second append should add newline + value.
	if _, err := database.UpdateRunningTaskStepContext(tk.ID, "implement", "beta", true); err != nil {
		t.Fatal(err)
	}
	if got := stepContext(t, database, tk.ID, "implement"); got != "alpha\nbeta" {
		t.Fatalf("second append: got %q, want %q", got, "alpha\nbeta")
	}

	// Third append.
	if _, err := database.UpdateRunningTaskStepContext(tk.ID, "implement", "gamma", true); err != nil {
		t.Fatal(err)
	}
	if got := stepContext(t, database, tk.ID, "implement"); got != "alpha\nbeta\ngamma" {
		t.Fatalf("third append: got %q, want %q", got, "alpha\nbeta\ngamma")
	}
}

func TestUpdateRunningTaskStepContext_IgnoresCompletedStep(t *testing.T) {
	dbPath := filepath.Join(t.TempDir(), "test.db")
	database, err := Open(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	proj, err := database.GetOrCreateProject("/home/user/myproject")
	if err != nil {
		t.Fatal(err)
	}
	tk, err := database.CreateTask(proj.ID, "Test", "Test task", "test", "", "", "running", nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, "implement"); err != nil {
		t.Fatal(err)
	}

	initial := "completed-context"
	if err := database.CompleteTaskStep(tk.ID, "implement", &initial, 0); err != nil {
		t.Fatal(err)
	}

	rows, err := database.UpdateRunningTaskStepContext(tk.ID, "implement", "should not stick", false)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if rows != 0 {
		t.Fatalf("expected 0 rows affected (step is completed), got %d", rows)
	}
	if got := stepContext(t, database, tk.ID, "implement"); got != initial {
		t.Fatalf("completed context should be untouched, got %q", got)
	}
}

func TestUpdateRunningTaskStepContext_UnknownStep(t *testing.T) {
	dbPath := filepath.Join(t.TempDir(), "test.db")
	database, err := Open(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	proj, err := database.GetOrCreateProject("/home/user/myproject")
	if err != nil {
		t.Fatal(err)
	}
	tk, err := database.CreateTask(proj.ID, "Test", "Test task", "test", "", "", "running", nil)
	if err != nil {
		t.Fatal(err)
	}

	rows, err := database.UpdateRunningTaskStepContext(tk.ID, "never-created", "value", false)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if rows != 0 {
		t.Fatalf("expected 0 rows affected for unknown step, got %d", rows)
	}
}

// TestUpdatePausedTmuxStepContext targets a 'completed' step row — the state of
// a tmux/human step paused at its approval gate — and confirms it writes there
// (replace and append) while leaving a still-running step untouched.
func TestUpdatePausedTmuxStepContext(t *testing.T) {
	dbPath := filepath.Join(t.TempDir(), "test.db")
	database, err := Open(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	proj, err := database.GetOrCreateProject("/home/user/myproject")
	if err != nil {
		t.Fatal(err)
	}
	tk, err := database.CreateTask(proj.ID, "Test", "Test task", "test", "", "", "tmux", nil)
	if err != nil {
		t.Fatal(err)
	}

	// "grilling" is the paused tmux step (completed); "implement" is still running.
	if err := database.CreateTaskStep(tk.ID, "grilling"); err != nil {
		t.Fatal(err)
	}
	if err := database.CompleteTaskStep(tk.ID, "grilling", nil, 0); err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, "implement"); err != nil {
		t.Fatal(err)
	}

	rows, err := database.UpdatePausedTmuxStepContext(tk.ID, "grilling", "folded plan", false)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if rows != 1 {
		t.Fatalf("expected 1 row affected for completed step, got %d", rows)
	}
	if got := stepContext(t, database, tk.ID, "grilling"); got != "folded plan" {
		t.Errorf("completed step context: got %q", got)
	}

	if _, err := database.UpdatePausedTmuxStepContext(tk.ID, "grilling", "addendum", true); err != nil {
		t.Fatalf("append: %v", err)
	}
	if got := stepContext(t, database, tk.ID, "grilling"); got != "folded plan\naddendum" {
		t.Errorf("after append: got %q", got)
	}

	// A running step must NOT be matched by the paused (completed) writer.
	running, err := database.UpdatePausedTmuxStepContext(tk.ID, "implement", "nope", false)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if running != 0 {
		t.Fatalf("expected 0 rows affected for a running step, got %d", running)
	}
}

func TestGetRunningTaskStepContext(t *testing.T) {
	dbPath := filepath.Join(t.TempDir(), "test.db")
	database, err := Open(dbPath)
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	proj, err := database.GetOrCreateProject("/home/user/myproject")
	if err != nil {
		t.Fatal(err)
	}
	tk, err := database.CreateTask(proj.ID, "Test", "Test task", "test", "", "", "running", nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, "implement"); err != nil {
		t.Fatal(err)
	}

	// A freshly-created running step has no context.
	got, err := database.GetRunningTaskStepContext(tk.ID, "implement")
	if err != nil {
		t.Fatalf("GetRunningTaskStepContext: %v", err)
	}
	if got != "" {
		t.Fatalf("expected empty context for fresh step, got %q", got)
	}

	// A manual MCP write on the running step is visible.
	if _, err := database.UpdateRunningTaskStepContext(tk.ID, "implement", "manual override", false); err != nil {
		t.Fatal(err)
	}
	got, err = database.GetRunningTaskStepContext(tk.ID, "implement")
	if err != nil {
		t.Fatalf("GetRunningTaskStepContext: %v", err)
	}
	if got != "manual override" {
		t.Fatalf("expected %q, got %q", "manual override", got)
	}

	// Once completed, the running-status query no longer returns it.
	if err := database.CompleteTaskStep(tk.ID, "implement", nil, 0); err != nil {
		t.Fatal(err)
	}
	got, err = database.GetRunningTaskStepContext(tk.ID, "implement")
	if err != nil {
		t.Fatalf("GetRunningTaskStepContext: %v", err)
	}
	if got != "" {
		t.Fatalf("expected empty context once step completed, got %q", got)
	}

	// Unknown step returns empty, no error.
	got, err = database.GetRunningTaskStepContext(tk.ID, "never-created")
	if err != nil {
		t.Fatalf("GetRunningTaskStepContext for unknown step: %v", err)
	}
	if got != "" {
		t.Fatalf("expected empty context for unknown step, got %q", got)
	}
}

func TestStampTaskStepCompletedAt(t *testing.T) {
	database, err := Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	proj, err := database.GetOrCreateProject("/home/user/myproject")
	if err != nil {
		t.Fatal(err)
	}
	tk, err := database.CreateTask(proj.ID, "Test", "Test task", "test", "", "", "running", nil)
	if err != nil {
		t.Fatal(err)
	}

	if err := database.CreateTaskStep(tk.ID, "grill"); err != nil {
		t.Fatal(err)
	}
	ctx := "ctx"
	if err := database.CompleteTaskStep(tk.ID, "grill", &ctx, 0); err != nil {
		t.Fatal(err)
	}

	const delay = 300 * time.Millisecond
	time.Sleep(delay)
	n, err := database.StampTaskStepCompletedAt(tk.ID, "grill")
	if err != nil {
		t.Fatal(err)
	}
	if n != 1 {
		t.Fatalf("rows affected = %d, want 1", n)
	}

	rows, err := database.GetTaskStepRows(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	row := rows["grill"]
	if !row.StartedAt.Valid || !row.CompletedAt.Valid {
		t.Fatalf("started_at/completed_at not populated: %+v", row)
	}
	if d := row.CompletedAt.Time.Sub(row.StartedAt.Time); d < delay || d > delay+5*time.Second {
		t.Errorf("completed_at - started_at = %v, want about %v", d, delay)
	}
	if row.Status != "completed" || row.Context != "ctx" {
		t.Errorf("status/context changed: %q / %q", row.Status, row.Context)
	}

	// The paused-step context writer still finds the row.
	if n, err := database.UpdatePausedTmuxStepContext(tk.ID, "grill", "new", false); err != nil || n != 1 {
		t.Errorf("UpdatePausedTmuxStepContext after stamp: n=%d err=%v", n, err)
	}
}

func TestStampTaskStepCompletedAt_IgnoresNonCompletedRows(t *testing.T) {
	database, err := Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatal(err)
	}
	defer database.Close()

	proj, err := database.GetOrCreateProject("/home/user/myproject")
	if err != nil {
		t.Fatal(err)
	}
	tk, err := database.CreateTask(proj.ID, "Test", "Test task", "test", "", "", "running", nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, "running-step"); err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, "failed-step"); err != nil {
		t.Fatal(err)
	}
	if err := database.FailTaskStep(tk.ID, "failed-step", 1); err != nil {
		t.Fatal(err)
	}
	before, err := database.GetTaskStepRows(tk.ID)
	if err != nil {
		t.Fatal(err)
	}

	for _, name := range []string{"running-step", "failed-step", "missing-step"} {
		n, err := database.StampTaskStepCompletedAt(tk.ID, name)
		if err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		if n != 0 {
			t.Errorf("%s: rows affected = %d, want 0", name, n)
		}
	}

	after, err := database.GetTaskStepRows(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	for name, b := range before {
		a := after[name]
		if a.Status != b.Status || a.CompletedAt != b.CompletedAt {
			t.Errorf("%s changed: before %+v, after %+v", name, b, a)
		}
	}
	if _, ok := after["missing-step"]; ok {
		t.Error("stamping a missing step created a row")
	}
}
