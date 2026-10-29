package daemon

import (
	"context"
	"fmt"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
)

// TestShutdownCompletesBeforeStartReturns covers the sakusen#337 race: the
// MsgShutdown handler runs shutdown() on a connection goroutine, and its first
// act — closing the listener — unblocks Start()'s accept loop. Before the fix,
// Start() could return (and the process exit) while shutdown() was still
// mid-flight, leaving a stale daemon.pid and an unclosed database. Start()
// must not return until shutdown's tail (DB close, pid/socket removal) has
// completed.
func TestShutdownCompletesBeforeStartReturns(t *testing.T) {
	// macOS unix socket paths are limited to 104 bytes and t.TempDir() embeds
	// the full test name, so use a short /tmp dir instead (same reasoning as
	// tests/e2e/env.go).
	dir, err := os.MkdirTemp("/tmp", "s")
	if err != nil {
		t.Fatalf("mkdir temp: %v", err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(dir) })

	dbPath := filepath.Join(dir, "tasks.db")
	database, err := db.Open(dbPath)
	if err != nil {
		t.Fatalf("open db: %v", err)
	}
	// No defer database.Close() — shutdown() owns closing it.

	cfg := &config.Config{
		SocketPath:   filepath.Join(dir, "daemon.sock"),
		PidFile:      filepath.Join(dir, "daemon.pid"),
		DatabasePath: dbPath,
		PollInterval: 50 * time.Millisecond,
	}

	s := NewServer(cfg, database)

	startDone := make(chan error, 1)
	go func() { startDone <- s.Start() }()

	// Wait for the daemon socket to appear.
	deadline := time.Now().Add(5 * time.Second)
	for {
		if _, err := os.Stat(cfg.SocketPath); err == nil {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("daemon socket never appeared")
		}
		time.Sleep(10 * time.Millisecond)
	}

	// Send MsgShutdown over the socket, exactly like `sakusen daemon stop`.
	conn, err := net.Dial("unix", cfg.SocketPath)
	if err != nil {
		t.Fatalf("dial: %v", err)
	}
	defer conn.Close()
	msg, err := NewMessage(MsgShutdown, nil)
	if err != nil {
		t.Fatalf("new message: %v", err)
	}
	data, err := EncodeMessage(msg)
	if err != nil {
		t.Fatalf("encode message: %v", err)
	}
	if _, err := conn.Write(data); err != nil {
		t.Fatalf("write shutdown message: %v", err)
	}

	select {
	case err := <-startDone:
		if err != nil {
			t.Fatalf("Start returned error: %v", err)
		}
	case <-time.After(10 * time.Second):
		t.Fatal("Start did not return after MsgShutdown")
	}

	// By the time Start() has returned, shutdown's tail must have run: the
	// pid file and socket must both be gone.
	if _, err := os.Stat(cfg.PidFile); !os.IsNotExist(err) {
		t.Errorf("pid file still present after Start returned (stat err: %v)", err)
	}
	if _, err := os.Stat(cfg.SocketPath); !os.IsNotExist(err) {
		t.Errorf("socket file still present after Start returned (stat err: %v)", err)
	}
}

// TestKillTaskSessionsSparesForeignSessions covers sakusen#357: the shutdown
// sweep used to kill every tmux session matching the bare "<project>-" prefix,
// so a project named "nexus" took unrelated user sessions like "nexus-em" down
// with it on every daemon restart. Only sessions whose suffix is a numeric
// task ID may be killed.
func TestKillTaskSessionsSparesForeignSessions(t *testing.T) {
	if !tmux.IsAvailable() {
		t.Skip("tmux is not installed")
	}

	s, _, projID := newAdvanceTestServer(t, oneStepConfigYML)

	// Give the project a name unlikely to collide with the developer's own
	// tmux sessions, since these tests talk to the real tmux server.
	projectName := fmt.Sprintf("sakusen357test%d", os.Getpid())
	s.projectsMu.Lock()
	s.projects[projID].cfg.Project.Name = projectName
	s.projectsMu.Unlock()

	workDir := t.TempDir()
	taskSession := tmux.NewSession(projectName, "42", "", workDir)
	foreignSession := &tmux.Session{Name: projectName + "-em", WorkDir: workDir}
	for _, sess := range []*tmux.Session{taskSession, foreignSession} {
		if err := sess.Create("sleep", "300"); err != nil {
			t.Fatalf("failed to create tmux session %s: %v", sess.Name, err)
		}
		t.Cleanup(func() { _ = sess.Kill() })
	}

	s.killTaskSessions()

	if taskSession.Exists() {
		t.Errorf("task session %s must be killed on shutdown", taskSession.Name)
	}
	if !foreignSession.Exists() {
		t.Errorf("session %s is not a sakusen task session and must survive shutdown", foreignSession.Name)
	}
}

// TestShutdownPreservesMainCheckoutEdits verifies that shutting down with a
// running task leaves it resumable (pending, no error) and leaves uncommitted
// user edits in its project's main checkout untouched.
func TestShutdownPreservesMainCheckoutEdits(t *testing.T) {
	repoDir := initRecoveryTestRepo(t)

	dbPath := filepath.Join(t.TempDir(), "test.db")
	database, err := db.Open(dbPath)
	if err != nil {
		t.Fatalf("open db: %v", err)
	}
	// No defer database.Close() — shutdown() owns closing it.

	s := NewServer(&config.Config{}, database)

	proj, err := database.GetOrCreateProject(repoDir)
	if err != nil {
		t.Fatalf("create project: %v", err)
	}
	tk, err := database.CreateTaskWithPriority(
		proj.ID, "Running task", "desc", "slug", "default", "", "branch", "", "",
		task.StatusRunning, task.PriorityMedium, false, nil, nil,
	)
	if err != nil {
		t.Fatalf("create task: %v", err)
	}

	writeUserEdits(t, repoDir)

	s.Shutdown()

	assertUserEditsIntact(t, repoDir)

	reopened, err := db.Open(dbPath)
	if err != nil {
		t.Fatalf("reopen db: %v", err)
	}
	defer reopened.Close()
	got, err := reopened.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("get task: %v", err)
	}
	if got.Status != task.StatusPending || got.ErrorMessage != "" {
		t.Errorf("status = %s (error %q), want %s with no error", got.Status, got.ErrorMessage, task.StatusPending)
	}
}

// TestShutdownLeavesRunningTaskResumable verifies that a graceful shutdown
// cancels a running task's agent and puts the task back to pending at the
// step it was on (contexts, chats and loop_iteration kept), never failing it
// or cascading to a dependent, and that the next start's recovery resumes it
// at that step even if a late runner set it running again.
func TestShutdownLeavesRunningTaskResumable(t *testing.T) {
	dir := t.TempDir()
	dbPath := filepath.Join(dir, "test.db")
	database, err := db.Open(dbPath)
	if err != nil {
		t.Fatalf("open db: %v", err)
	}
	// No defer database.Close() — shutdown() owns closing it.

	cfg := &config.Config{
		OnComplete: "none",
		Workflows: []config.WorkflowConfig{{Name: "default", Steps: []config.StepConfig{
			{Name: "plan", Prompt: "p"}, {Name: "implement", Prompt: "i"},
		}}},
	}
	s := NewServer(cfg, database)
	s.manager.SetStateChangeCallback(s.onAgentStateChange)

	proj, err := database.GetOrCreateProject(dir)
	if err != nil {
		t.Fatalf("create project: %v", err)
	}
	a, err := database.CreateTask(proj.ID, "A", "", "a", "default", "", task.StatusPending, nil)
	if err != nil {
		t.Fatal(err)
	}
	b, err := database.CreateTask(proj.ID, "B", "", "b", "default", "", task.StatusPending, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := database.AddTaskDependency(b.ID, a.ID); err != nil {
		t.Fatal(err)
	}
	if ok, err := database.ClaimTask(a.ID); err != nil || !ok {
		t.Fatalf("claim A: ok=%v err=%v", ok, err)
	}
	if err := database.CreateTaskStep(a.ID, "plan"); err != nil {
		t.Fatal(err)
	}
	planCtx := "ctx-plan"
	if err := database.CompleteTaskStep(a.ID, "plan", &planCtx, 0); err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(a.ID, "implement"); err != nil {
		t.Fatal(err)
	}
	if err := database.UpsertChat(a.ID, "plan", "sid-plan", ""); err != nil {
		t.Fatal(err)
	}
	if err := database.UpdateTaskStep(a.ID, 1, "implement"); err != nil {
		t.Fatal(err)
	}
	if err := database.UpdateTaskLoopIteration(a.ID, 1); err != nil {
		t.Fatal(err)
	}
	running, err := database.GetTask(a.ID)
	if err != nil {
		t.Fatal(err)
	}
	// A task mid-summarization has no agent of its own to cancel; the sweep
	// alone must re-queue it.
	c, err := database.CreateTask(proj.ID, "C", "", "c", "default", "", task.StatusPending, nil)
	if err != nil {
		t.Fatal(err)
	}
	if ok, err := database.ClaimTask(c.ID); err != nil || !ok {
		t.Fatalf("claim C: ok=%v err=%v", ok, err)
	}
	if err := database.UpdateTaskStatus(c.ID, task.StatusSummarizingStep); err != nil {
		t.Fatal(err)
	}

	started := make(chan struct{})
	if _, err := s.manager.StartAgent(running, dir, func(ctx context.Context) error {
		close(started)
		<-ctx.Done()
		return ctx.Err()
	}); err != nil {
		t.Fatalf("start agent: %v", err)
	}
	<-started

	s.Shutdown()

	reopened, err := db.Open(dbPath)
	if err != nil {
		t.Fatalf("reopen db: %v", err)
	}
	defer reopened.Close()

	assertResumable := func(when string) {
		t.Helper()
		got, err := reopened.GetTask(a.ID)
		if err != nil {
			t.Fatal(err)
		}
		if got.Status != task.StatusPending || got.StepIndex != 1 || got.LoopIteration != 1 || got.ErrorMessage != "" {
			t.Errorf("%s: A status=%s step=%d loop=%d error=%q, want pending/1/1 with no error",
				when, got.Status, got.StepIndex, got.LoopIteration, got.ErrorMessage)
		}
		if ctx, err := reopened.GetTaskStepContext(a.ID, "plan"); err != nil || ctx != planCtx {
			t.Errorf("%s: plan context = %q (err %v), want preserved", when, ctx, err)
		}
		if c, err := reopened.GetChatByStep(a.ID, "plan"); err != nil || c == nil {
			t.Errorf("%s: plan chat not preserved (err %v)", when, err)
		}
		gotB, err := reopened.GetTask(b.ID)
		if err != nil {
			t.Fatal(err)
		}
		if gotB.Status != task.StatusPending {
			t.Errorf("%s: B status = %s, want pending (no cascade)", when, gotB.Status)
		}
	}
	assertResumable("after shutdown")
	if got, err := reopened.GetTask(c.ID); err != nil || got.Status != task.StatusPending {
		t.Errorf("C after shutdown = %v (err %v), want pending", got.Status, err)
	}

	// A runner that outlived the grace period writes the task back to running
	// after the sweep; the next start must still resume it at the same step.
	if err := reopened.UpdateTaskStatus(a.ID, task.StatusRunning); err != nil {
		t.Fatal(err)
	}
	restarted := NewServer(cfg, reopened)
	defer restarted.cancel()
	if err := restarted.recoverOrphanedTasks(); err != nil {
		t.Fatal(err)
	}
	assertResumable("after restart recovery")
}
