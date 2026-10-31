package workflow

import (
	"path/filepath"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// tmuxStepEndEngine builds an engine whose workflow is a tmux step, a headless
// `human:` step and a final headless step, with a task paused after pausedAfter
// (that step's row completed at spawn, as the pause path leaves it).
func tmuxStepEndEngine(t *testing.T, pausedAfter string, stepIndex int) (*Engine, *task.Task, *db.DB) {
	t.Helper()
	dir := t.TempDir()
	database, err := db.Open(filepath.Join(dir, "test.db"))
	if err != nil {
		t.Fatalf("db.Open: %v", err)
	}
	t.Cleanup(func() { database.Close() })
	proj, err := database.GetOrCreateProject(dir)
	if err != nil {
		t.Fatal(err)
	}
	cfg := &config.Config{
		OnComplete: "none",
		Workflows: []config.WorkflowConfig{{Name: "default", Steps: []config.StepConfig{
			{Name: "grill", Prompt: "grill", Agent: "interactive"},
			{Name: "review", Prompt: "review", Human: true},
			{Name: "implement", Prompt: "implement"},
		}}},
		Agents: map[string]config.AgentConfig{
			"claude":      {Command: "true"},
			"interactive": {Mode: config.AgentModeTmux, Command: "true"},
		},
	}
	tk, err := database.CreateTask(proj.ID, "T", "", "t", "default", "", task.StatusTmux, nil)
	if err != nil {
		t.Fatal(err)
	}
	tk.StepIndex = stepIndex
	if pausedAfter != "" {
		if err := database.CreateTaskStep(tk.ID, pausedAfter); err != nil {
			t.Fatal(err)
		}
		ctx := "ctx"
		if err := database.CompleteTaskStep(tk.ID, pausedAfter, &ctx, 0); err != nil {
			t.Fatal(err)
		}
	}
	return NewEngine(cfg, database, nil, dir), tk, database
}

func stepRow(t *testing.T, database *db.DB, taskID int64, name string) db.TaskStepRow {
	t.Helper()
	rows, err := database.GetTaskStepRows(taskID)
	if err != nil {
		t.Fatal(err)
	}
	row, ok := rows[name]
	if !ok {
		t.Fatalf("no task_steps row for %q", name)
	}
	return row
}

func TestRecordPausedTmuxStepEnd_StampsTmuxStep(t *testing.T) {
	e, tk, database := tmuxStepEndEngine(t, "grill", 1)

	const delay = 300 * time.Millisecond
	time.Sleep(delay)
	e.RecordPausedTmuxStepEnd(tk)

	row := stepRow(t, database, tk.ID, "grill")
	if d := row.CompletedAt.Time.Sub(row.StartedAt.Time); d < delay || d > delay+5*time.Second {
		t.Errorf("completed_at - started_at = %v, want about %v", d, delay)
	}
	if row.Status != "completed" || row.Context != "ctx" {
		t.Errorf("status/context changed: %q / %q", row.Status, row.Context)
	}
}

func TestRecordPausedTmuxStepEnd_LeavesOtherRowsAlone(t *testing.T) {
	tests := []struct {
		name        string
		pausedAfter string
		stepIndex   int
		mutate      func(*task.Task)
	}{
		{name: "headless human step", pausedAfter: "review", stepIndex: 2},
		{name: "finished task", pausedAfter: "grill", stepIndex: 1, mutate: func(tk *task.Task) {
			now := time.Now()
			tk.CompletedAt = &now
		}},
		{name: "unresolvable workflow", pausedAfter: "grill", stepIndex: 1, mutate: func(tk *task.Task) {
			tk.Workflow = "gone"
		}},
		{name: "nothing paused", pausedAfter: "grill", stepIndex: 0},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			e, tk, database := tmuxStepEndEngine(t, tt.pausedAfter, tt.stepIndex)
			if tt.mutate != nil {
				tt.mutate(tk)
			}
			before := stepRow(t, database, tk.ID, tt.pausedAfter)
			time.Sleep(50 * time.Millisecond)
			e.RecordPausedTmuxStepEnd(tk)
			after := stepRow(t, database, tk.ID, tt.pausedAfter)
			if !after.CompletedAt.Time.Equal(before.CompletedAt.Time) {
				t.Errorf("completed_at changed: %v -> %v", before.CompletedAt.Time, after.CompletedAt.Time)
			}
		})
	}
}
