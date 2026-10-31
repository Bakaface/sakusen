package db

import (
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/task"
)

func mustListAgentProcesses(t *testing.T, database *DB) []AgentProcess {
	t.Helper()
	got, err := database.ListAgentProcesses()
	if err != nil {
		t.Fatalf("ListAgentProcesses: %v", err)
	}
	return got
}

func TestAgentProcessUpsertAndList(t *testing.T) {
	database, projID := newDepTestDB(t)
	a := mustCreateTask(t, database, projID, "a", task.StatusRunning)
	b := mustCreateTask(t, database, projID, "b", task.StatusRunning)

	recorded := time.Date(2026, 5, 1, 10, 0, 0, 0, time.UTC)
	for _, p := range []AgentProcess{
		{TaskID: b.ID, StepName: "impl", PID: 30, PGID: 30, StartTime: "s3"},
		{TaskID: a.ID, StepName: "review", PID: 20, PGID: 20, StartTime: "s2", RecordedAt: recorded},
		{TaskID: a.ID, StepName: "impl", PID: 10, PGID: 10, StartTime: "s1"},
	} {
		if err := database.UpsertAgentProcess(p); err != nil {
			t.Fatalf("UpsertAgentProcess: %v", err)
		}
	}
	if err := database.UpsertAgentProcess(AgentProcess{TaskID: a.ID, StepName: "impl", PID: 11, PGID: 12, StartTime: "s1b", RecordedAt: recorded}); err != nil {
		t.Fatalf("UpsertAgentProcess replace: %v", err)
	}

	got := mustListAgentProcesses(t, database)
	if len(got) != 3 {
		t.Fatalf("rows = %d, want 3: %+v", len(got), got)
	}
	want := []AgentProcess{
		{TaskID: a.ID, StepName: "impl", PID: 11, PGID: 12, StartTime: "s1b", RecordedAt: recorded},
		{TaskID: a.ID, StepName: "review", PID: 20, PGID: 20, StartTime: "s2", RecordedAt: recorded},
	}
	for i, w := range want {
		g := got[i]
		if g.TaskID != w.TaskID || g.StepName != w.StepName || g.PID != w.PID || g.PGID != w.PGID ||
			g.StartTime != w.StartTime || !g.RecordedAt.Equal(w.RecordedAt) {
			t.Errorf("row %d = %+v, want %+v", i, g, w)
		}
	}
	if got[2].TaskID != b.ID || got[2].RecordedAt.IsZero() {
		t.Errorf("row 2 = %+v, want task %d with recorded_at stamped", got[2], b.ID)
	}
}

func TestDeleteAgentProcess(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusRunning)
	for _, step := range []string{"impl", "review"} {
		if err := database.UpsertAgentProcess(AgentProcess{TaskID: tk.ID, StepName: step, PID: 1, PGID: 1, StartTime: "s"}); err != nil {
			t.Fatal(err)
		}
	}

	if err := database.DeleteAgentProcess(tk.ID, "impl"); err != nil {
		t.Fatalf("DeleteAgentProcess: %v", err)
	}
	if err := database.DeleteAgentProcess(tk.ID, "impl"); err != nil {
		t.Errorf("deleting a missing row: %v", err)
	}
	got := mustListAgentProcesses(t, database)
	if len(got) != 1 || got[0].StepName != "review" {
		t.Errorf("rows = %+v, want only review", got)
	}
}

func TestDeleteTaskCascadesAgentProcesses(t *testing.T) {
	database, projID := newDepTestDB(t)
	tk := mustCreateTask(t, database, projID, "t", task.StatusRunning)
	other := mustCreateTask(t, database, projID, "other", task.StatusRunning)
	for _, id := range []int64{tk.ID, other.ID} {
		if err := database.UpsertAgentProcess(AgentProcess{TaskID: id, StepName: "impl", PID: 1, PGID: 1, StartTime: "s"}); err != nil {
			t.Fatal(err)
		}
	}

	if err := database.DeleteTask(tk.ID); err != nil {
		t.Fatalf("DeleteTask: %v", err)
	}
	got := mustListAgentProcesses(t, database)
	if len(got) != 1 || got[0].TaskID != other.ID {
		t.Errorf("rows = %+v, want only task %d", got, other.ID)
	}
}
