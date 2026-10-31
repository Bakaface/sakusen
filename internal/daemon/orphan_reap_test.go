package daemon

import (
	"bytes"
	"errors"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/runner"
	"github.com/Bakaface/sakusen/internal/task"
)

// orphanGroup is a real process group standing in for an orphaned agent.
type orphanGroup struct {
	pid  int
	done chan struct{}
}

func startOrphanGroup(t *testing.T, script string, env ...string) *orphanGroup {
	t.Helper()
	cmd := exec.Command("sh", "-c", script)
	cmd.Env = append(os.Environ(), env...)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	if err := cmd.Start(); err != nil {
		t.Fatalf("start group: %v", err)
	}
	g := &orphanGroup{pid: cmd.Process.Pid, done: make(chan struct{})}
	go func() {
		_ = cmd.Wait()
		close(g.done)
	}()
	t.Cleanup(func() {
		_ = syscall.Kill(-g.pid, syscall.SIGKILL)
		<-g.done
	})
	return g
}

func (g *orphanGroup) alive() bool {
	select {
	case <-g.done:
		return false
	default:
		return true
	}
}

func (g *orphanGroup) record(t *testing.T) db.AgentProcess {
	t.Helper()
	st, err := runner.ProcessStartTime(g.pid)
	if err != nil {
		t.Fatalf("start time: %v", err)
	}
	return db.AgentProcess{PID: g.pid, PGID: g.pid, StartTime: st}
}

func newReapTestServer(t *testing.T, store taskStore) (*Server, *db.DB, *task.Task) {
	t.Helper()
	dir := t.TempDir()
	database, err := db.Open(filepath.Join(dir, "test.db"))
	if err != nil {
		t.Fatalf("open db: %v", err)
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
	if store == nil {
		store = database
	}
	cfg := &config.Config{
		OnComplete: "none",
		Workflows:  []config.WorkflowConfig{{Name: "default", Steps: []config.StepConfig{{Name: "implement", Prompt: "p"}}}},
	}
	s := NewServer(cfg, store)
	t.Cleanup(s.cancel)
	return s, database, tk
}

func insertRow(t *testing.T, database *db.DB, p db.AgentProcess) {
	t.Helper()
	if err := database.UpsertAgentProcess(p); err != nil {
		t.Fatalf("upsert: %v", err)
	}
}

func assertNoRows(t *testing.T, database *db.DB) {
	t.Helper()
	rows, err := database.ListAgentProcesses()
	if err != nil {
		t.Fatal(err)
	}
	if len(rows) != 0 {
		t.Errorf("agent_processes rows = %+v, want none", rows)
	}
}

func captureLog(t *testing.T) *bytes.Buffer {
	t.Helper()
	var buf bytes.Buffer
	log.SetOutput(&buf)
	t.Cleanup(func() { log.SetOutput(os.Stderr) })
	return &buf
}

func TestReapKillsMatchingOrphanGroup(t *testing.T) {
	s, database, tk := newReapTestServer(t, nil)
	g := startOrphanGroup(t, "sleep 300; : SECRET_TOKEN_XYZ", "SECRET_TOKEN_XYZ=SECRET_TOKEN_XYZ")
	p := g.record(t)
	p.TaskID, p.StepName = tk.ID, "implement"
	insertRow(t, database, p)
	logs := captureLog(t)

	s.reapOrphanedAgentProcesses()

	select {
	case <-g.done:
	case <-time.After(5 * time.Second):
		t.Fatal("orphan group still running after reap")
	}
	if err := syscall.Kill(-g.pid, 0); !errors.Is(err, syscall.ESRCH) {
		t.Errorf("kill(-pgid, 0) = %v, want ESRCH", err)
	}
	assertNoRows(t, database)
	if !strings.Contains(logs.String(), "killed orphaned agent process group") {
		t.Errorf("log lacks kill line:\n%s", logs)
	}
	if strings.Contains(logs.String(), "SECRET_TOKEN_XYZ") {
		t.Errorf("log leaks the agent command or env:\n%s", logs)
	}
}

// TestReapEscalatesToSigkillWithOneSharedGrace verifies groups that ignore
// SIGTERM are SIGKILLed after the stop grace, and that several of them share
// one grace rather than waiting it out row by row.
func TestReapEscalatesToSigkillWithOneSharedGrace(t *testing.T) {
	s, database, tk := newReapTestServer(t, nil)
	var groups []*orphanGroup
	for _, step := range []string{"a", "b", "c"} {
		g := startOrphanGroup(t, "trap '' TERM; sleep 300 & wait; sleep 300")
		p := g.record(t)
		p.TaskID, p.StepName = tk.ID, step
		insertRow(t, database, p)
		groups = append(groups, g)
	}
	// Let each shell install its trap before the reaper signals it.
	time.Sleep(200 * time.Millisecond)

	start := time.Now()
	s.reapOrphanedAgentProcesses()
	if elapsed := time.Since(start); elapsed > 5*time.Second+2*time.Second {
		t.Errorf("reap took %s, want one shared grace", elapsed)
	}
	for _, g := range groups {
		select {
		case <-g.done:
		case <-time.After(2 * time.Second):
			t.Fatal("TERM-ignoring orphan group survived the reap")
		}
		if err := syscall.Kill(-g.pid, 0); err == nil {
			t.Errorf("group %d still has live members", g.pid)
		}
	}
	assertNoRows(t, database)
}

func TestReapSparesMismatchedOrUnverifiableGroup(t *testing.T) {
	tests := []struct {
		name   string
		setup  func(s *Server)
		reason string
	}{
		{"start time differs", func(s *Server) {
			s.procStartTime = func(int) (string, error) { return "Mon Jan  1 00:00:00 2001", nil }
		}, "pid reused"},
		{"pgid differs", func(s *Server) {
			s.procPgid = func(int) (int, error) { return 424242, nil }
		}, "pid reused"},
		{"pgid probe error", func(s *Server) {
			s.procPgid = func(int) (int, error) { return 0, errors.New("probe failed") }
		}, "cannot verify"},
		{"start time probe error", func(s *Server) {
			s.procStartTime = func(int) (string, error) { return "", errors.New("probe failed") }
		}, "cannot verify"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			s, database, tk := newReapTestServer(t, nil)
			tt.setup(s)
			g := startOrphanGroup(t, "sleep 300")
			p := g.record(t)
			p.TaskID, p.StepName = tk.ID, "implement"
			insertRow(t, database, p)
			logs := captureLog(t)

			s.reapOrphanedAgentProcesses()

			time.Sleep(200 * time.Millisecond)
			if !g.alive() {
				t.Error("group was signalled despite a mismatch")
			}
			assertNoRows(t, database)
			if !strings.Contains(logs.String(), tt.reason) {
				t.Errorf("log lacks %q:\n%s", tt.reason, logs)
			}
		})
	}
}

func TestReapDropsRowOfDeadPID(t *testing.T) {
	s, database, tk := newReapTestServer(t, nil)
	g := startOrphanGroup(t, "exit 0")
	<-g.done
	insertRow(t, database, db.AgentProcess{TaskID: tk.ID, StepName: "implement", PID: g.pid, PGID: g.pid, StartTime: "x"})
	logs := captureLog(t)

	s.reapOrphanedAgentProcesses()

	assertNoRows(t, database)
	if !strings.Contains(logs.String(), "not running") {
		t.Errorf("log lacks %q:\n%s", "not running", logs)
	}
}

// statusAtDeleteStore records the task's status when its agent-process row is
// deleted, which happens right after the group is signalled.
type statusAtDeleteStore struct {
	*db.DB
	seen []task.Status
}

func (s *statusAtDeleteStore) DeleteAgentProcess(taskID int64, stepName string) error {
	if t, err := s.GetTask(taskID); err == nil {
		s.seen = append(s.seen, t.Status)
	}
	return s.DB.DeleteAgentProcess(taskID, stepName)
}

func TestRecoverReapsBeforeResettingTasks(t *testing.T) {
	store := &statusAtDeleteStore{}
	s, database, tk := newReapTestServer(t, store)
	store.DB = database
	g := startOrphanGroup(t, "sleep 300")
	p := g.record(t)
	p.TaskID, p.StepName = tk.ID, "implement"
	insertRow(t, database, p)

	if err := s.recoverOrphanedTasks(); err != nil {
		t.Fatal(err)
	}

	select {
	case <-g.done:
	case <-time.After(5 * time.Second):
		t.Fatal("orphan group still running after recovery")
	}
	if len(store.seen) != 1 || store.seen[0] != task.StatusRunning {
		t.Errorf("task status when reaped = %v, want [running]", store.seen)
	}
	got, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != task.StatusPending {
		t.Errorf("status after recovery = %s, want pending", got.Status)
	}
	assertNoRows(t, database)
}
