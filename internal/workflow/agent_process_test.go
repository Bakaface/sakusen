package workflow

import (
	"context"
	"errors"
	"path/filepath"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// failingUpsertStore rejects every agent-process upsert.
type failingUpsertStore struct{ *db.DB }

func (failingUpsertStore) UpsertAgentProcess(db.AgentProcess) error {
	return errors.New("disk full")
}

func newAgentProcessTestEngine(t *testing.T, wrap func(*db.DB) taskStore) (*Engine, *task.Task, *db.DB) {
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
	tk, err := database.CreateTask(proj.ID, "T", "", "t", "default", "", task.StatusRunning, nil)
	if err != nil {
		t.Fatal(err)
	}
	tk.Worktree = false
	tk.WorktreePath = dir
	var store taskStore = database
	if wrap != nil {
		store = wrap(database)
	}
	return NewEngine(&config.Config{OnComplete: "none"}, store, nil, dir), tk, database
}

func agentProcessRows(t *testing.T, database *db.DB, taskID int64) []db.AgentProcess {
	t.Helper()
	rows, err := database.ListAgentProcesses()
	if err != nil {
		t.Fatalf("ListAgentProcesses: %v", err)
	}
	var out []db.AgentProcess
	for _, r := range rows {
		if r.TaskID == taskID {
			out = append(out, r)
		}
	}
	return out
}

type agentRun struct {
	code int
	err  error
}

// runAgentAsync runs command through runHeadlessAgent and returns a channel
// carrying its outcome.
func runAgentAsync(ctx context.Context, e *Engine, tk *task.Task, command string) <-chan agentRun {
	done := make(chan agentRun, 1)
	go func() {
		code, _, _, err := e.runHeadlessAgent(ctx, tk, config.StepConfig{Name: "implement"},
			config.AgentConfig{Command: command}, "prompt", nil, nil, headlessSpawn{})
		done <- agentRun{code, err}
	}()
	return done
}

func waitForAgentRow(t *testing.T, database *db.DB, tk *task.Task) db.AgentProcess {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for time.Now().Before(deadline) {
		if rows := agentProcessRows(t, database, tk.ID); len(rows) == 1 {
			return rows[0]
		}
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatal("no agent process row recorded while the step ran")
	return db.AgentProcess{}
}

func TestRunHeadlessAgentRecordsProcessWhileRunning(t *testing.T) {
	e, tk, database := newAgentProcessTestEngine(t, nil)
	done := runAgentAsync(context.Background(), e, tk, "sleep 1; echo ok")

	row := waitForAgentRow(t, database, tk)
	if row.StepName != "implement" || row.PID <= 0 || row.PGID != row.PID || row.StartTime == "" {
		t.Errorf("row = %+v, want step implement with pid == pgid and a start time", row)
	}

	res := <-done
	if res.code != 0 || res.err != nil {
		t.Fatalf("runHeadlessAgent = (%d, %v), want (0, nil)", res.code, res.err)
	}
	if rows := agentProcessRows(t, database, tk.ID); len(rows) != 0 {
		t.Errorf("rows after exit = %+v, want none", rows)
	}
}

func TestRunHeadlessAgentDeletesProcessRowOnCancel(t *testing.T) {
	e, tk, database := newAgentProcessTestEngine(t, nil)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	done := runAgentAsync(ctx, e, tk, "sleep 30")

	waitForAgentRow(t, database, tk)
	cancel()

	select {
	case res := <-done:
		if !errors.Is(res.err, context.Canceled) {
			t.Errorf("err = %v, want context.Canceled", res.err)
		}
	case <-time.After(15 * time.Second):
		t.Fatal("runHeadlessAgent did not return after cancel")
	}
	if rows := agentProcessRows(t, database, tk.ID); len(rows) != 0 {
		t.Errorf("rows after cancel = %+v, want none", rows)
	}
}

func TestRunHeadlessAgentSurvivesRecordFailure(t *testing.T) {
	e, tk, database := newAgentProcessTestEngine(t, func(d *db.DB) taskStore { return failingUpsertStore{d} })
	res := <-runAgentAsync(context.Background(), e, tk, "echo ok")
	if res.code != 0 || res.err != nil {
		t.Fatalf("runHeadlessAgent = (%d, %v), want (0, nil)", res.code, res.err)
	}
	if rows := agentProcessRows(t, database, tk.ID); len(rows) != 0 {
		t.Errorf("rows = %+v, want none", rows)
	}
}
