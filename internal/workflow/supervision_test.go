package workflow

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// fakeClock lets tests move wall and monotonic time independently.
type fakeClock struct {
	mu sync.Mutex
	r  Reading
}

func newFakeClock() *fakeClock {
	return &fakeClock{r: Reading{Wall: time.Date(2026, 10, 31, 12, 0, 0, 0, time.UTC), Mono: time.Hour}}
}

func (c *fakeClock) Now() Reading {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.r
}

func (c *fakeClock) Advance(wall, mono time.Duration) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.r.Wall = c.r.Wall.Add(wall)
	c.r.Mono += mono
}

// tickFor advances clk by d in awake steps below the sleep threshold, ticking
// sup after each, and returns the last tick's result.
func tickFor(sup *stepSupervisor, clk *fakeClock, d time.Duration) (jump time.Duration, idle, deadline bool) {
	const step = 30 * time.Second
	for d > 0 {
		s := min(step, d)
		clk.Advance(s, s)
		d -= s
		var j time.Duration
		j, idle, deadline = sup.Tick(clk.Now())
		jump += j
		if idle || deadline {
			return jump, idle, deadline
		}
	}
	return jump, idle, deadline
}

func TestStepSupervisorIdleExpiry(t *testing.T) {
	clk := newFakeClock()
	sup := newStepSupervisor(clk.Now(), 5*time.Minute, 0)
	if _, idle, _ := tickFor(sup, clk, 4*time.Minute); idle {
		t.Fatal("idle expired before idle_timeout")
	}
	sup.Activity(clk.Now())
	if _, idle, _ := tickFor(sup, clk, 4*time.Minute); idle {
		t.Fatal("activity did not push back the idle deadline")
	}
	if _, idle, _ := tickFor(sup, clk, time.Minute); !idle {
		t.Fatal("idle did not expire after idle_timeout of silence")
	}
}

func TestStepSupervisorIdleDisabled(t *testing.T) {
	clk := newFakeClock()
	sup := newStepSupervisor(clk.Now(), 0, 0)
	if _, idle, deadline := tickFor(sup, clk, 3*time.Hour); idle || deadline {
		t.Fatalf("idle=%v deadline=%v, want neither with both disabled", idle, deadline)
	}
}

func TestIdleTimerSleepJumpResets(t *testing.T) {
	clk := newFakeClock()
	sup := newStepSupervisor(clk.Now(), 5*time.Minute, 0)
	tickFor(sup, clk, 4*time.Minute)

	clk.Advance(2*time.Hour, time.Second)
	jump, idle, _ := sup.Tick(clk.Now())
	if jump < 2*time.Hour-time.Minute || idle {
		t.Fatalf("after a 2h wall jump: jump=%s idle=%v, want a detected jump and no expiry", jump, idle)
	}
	if _, idle, _ := tickFor(sup, clk, 4*time.Minute); idle {
		t.Fatal("idle expired less than idle_timeout after the jump")
	}
	if _, idle, _ := tickFor(sup, clk, time.Minute); !idle {
		t.Fatal("idle did not expire after idle_timeout of monotonic silence")
	}
}

func TestIdleTimerMonotonicGapResets(t *testing.T) {
	clk := newFakeClock()
	sup := newStepSupervisor(clk.Now(), 5*time.Minute, 0)
	tickFor(sup, clk, 4*time.Minute)

	clk.Advance(2*time.Hour, 2*time.Hour)
	jump, idle, _ := sup.Tick(clk.Now())
	if jump != 2*time.Hour || idle {
		t.Fatalf("after a 2h monotonic gap: jump=%s idle=%v, want a 2h jump and no expiry", jump, idle)
	}
	if _, idle, _ := tickFor(sup, clk, 5*time.Minute); !idle {
		t.Fatal("idle did not expire after idle_timeout following the gap")
	}
}

func TestStepDeadlineExtendedBySleep(t *testing.T) {
	clk := newFakeClock()
	sup := newStepSupervisor(clk.Now(), 0, 10*time.Minute)
	tickFor(sup, clk, 9*time.Minute)

	// Monotonic time stood still through the sleep, so the deadline needs no
	// extension: one more awake minute expires it.
	clk.Advance(time.Hour, time.Second)
	if jump, _, deadline := sup.Tick(clk.Now()); jump == 0 || deadline {
		t.Fatalf("jump=%s deadline=%v, want a detected jump and no expiry", jump, deadline)
	}
	if _, _, deadline := tickFor(sup, clk, 30*time.Second); deadline {
		t.Fatal("deadline expired before 10m of monotonic time")
	}
	if _, _, deadline := tickFor(sup, clk, 30*time.Second); !deadline {
		t.Fatal("deadline was extended by a sleep monotonic time already excluded")
	}
}

func TestStepDeadlineExtendedByMonotonicGap(t *testing.T) {
	clk := newFakeClock()
	sup := newStepSupervisor(clk.Now(), 0, 10*time.Minute)
	tickFor(sup, clk, 9*time.Minute)

	clk.Advance(time.Hour, time.Hour)
	if jump, _, deadline := sup.Tick(clk.Now()); jump == 0 || deadline {
		t.Fatalf("jump=%s deadline=%v, want a detected jump and no expiry", jump, deadline)
	}
	if _, _, deadline := tickFor(sup, clk, 30*time.Second); deadline {
		t.Fatal("deadline expired despite being extended by the monotonic gap")
	}
	if _, _, deadline := tickFor(sup, clk, 30*time.Second); !deadline {
		t.Fatal("extended deadline never expired")
	}
}

// supervisedEngine builds an engine with a fake clock whose only workflow
// runs one headless step with the given agent command and idle timeout.
func supervisedEngine(t *testing.T, command string, env map[string]string, idleTimeout string) (*Engine, *task.Task, *db.DB, *fakeClock) {
	t.Helper()
	return supervisedEngineWithWorkflowIdle(t, command, env, "", idleTimeout)
}

// supervisedEngineWithWorkflowIdle is supervisedEngine with a workflow-level
// idle_timeout under the step's.
func supervisedEngineWithWorkflowIdle(t *testing.T, command string, env map[string]string, wfIdle, idleTimeout string) (*Engine, *task.Task, *db.DB, *fakeClock) {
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
	wf := config.WorkflowConfig{Name: "default", IdleTimeout: wfIdle, Steps: []config.StepConfig{{
		Name: "implement", Prompt: "do it", IdleTimeout: idleTimeout, SummarizationStrategy: "last_message",
	}}}
	tk, err := database.CreateTask(proj.ID, "T", "", "t", "default", "", task.StatusRunning, nil)
	if err != nil {
		t.Fatal(err)
	}
	tk.Worktree = false
	tk.WorktreePath = dir
	cfg := &config.Config{
		OnComplete: "none",
		Workflows:  []config.WorkflowConfig{wf},
		Agents:     map[string]config.AgentConfig{"claude": {Command: command, Env: env}},
	}
	e := NewEngine(cfg, database, nil, dir)
	clk := newFakeClock()
	e.clock = clk
	return e, tk, database, clk
}

func runTaskAsync(e *Engine, tk *task.Task) <-chan error {
	done := make(chan error, 1)
	go func() { done <- e.RunTask(context.Background(), tk, nil) }()
	return done
}

// awaitTicks gives the wait loop time to observe the current state.
func awaitTicks() { time.Sleep(3 * processExitPollInterval) }

func TestIdleTimeoutStopsSilentAgent(t *testing.T) {
	e, tk, database, clk := supervisedEngine(t, "sleep 30", nil, "5s")
	done := runTaskAsync(e, tk)
	row := waitForAgentRow(t, database, tk)

	clk.Advance(10*time.Second, 10*time.Second)
	var err error
	select {
	case err = <-done:
	case <-time.After(15 * time.Second):
		t.Fatal("silent agent was not stopped by its idle timeout")
	}
	if err == nil || !strings.Contains(err.Error(), "idle timeout") || !errors.Is(err, ErrIdleTimeout) {
		t.Fatalf("RunTask err = %v, want an idle timeout", err)
	}
	logData, _ := os.ReadFile(ProjectLogPath(e.dataDir, tk.ID))
	if !strings.Contains(string(logData), `Step "implement": no agent output for 5s (idle timeout); stopping agent`) {
		t.Errorf("task log missing the stop line:\n%s", logData)
	}
	got, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.LastFailureClass != string(FailureTransient) {
		t.Errorf("last_failure_class = %q, want transient", got.LastFailureClass)
	}
	if rows := agentProcessRows(t, database, tk.ID); len(rows) != 0 {
		t.Errorf("agent_processes rows = %+v, want none", rows)
	}
	if err := syscall.Kill(-row.PGID, 0); !errors.Is(err, syscall.ESRCH) {
		t.Errorf("kill(-pgid, 0) = %v after the idle stop, want ESRCH", err)
	}
}

// A detected sleep mid-step is logged and restarts the idle timer instead of
// expiring the step.
func TestIdleTimeoutSleepJumpLoggedNotExpired(t *testing.T) {
	e, tk, database, clk := supervisedEngine(t, "sleep 30", nil, "5s")
	done := runTaskAsync(e, tk)
	waitForAgentRow(t, database, tk)

	clk.Advance(4*time.Second, 4*time.Second)
	awaitTicks()
	clk.Advance(2*time.Hour, time.Second)
	awaitTicks()
	select {
	case err := <-done:
		t.Fatalf("step expired across a sleep: %v", err)
	default:
	}
	logData, _ := os.ReadFile(ProjectLogPath(e.dataDir, tk.ID))
	if !strings.Contains(string(logData), `Step "implement": detected clock jump of 1h59m59s (sleep?); resetting idle timer`) {
		t.Errorf("task log missing the clock-jump line:\n%s", logData)
	}

	clk.Advance(10*time.Second, 10*time.Second)
	select {
	case err := <-done:
		if !errors.Is(err, ErrIdleTimeout) {
			t.Fatalf("RunTask err = %v, want an idle timeout", err)
		}
	case <-time.After(15 * time.Second):
		t.Fatal("idle timeout never fired after the sleep")
	}
}

// An explicit step idle_timeout of 0 must override an inherited one and let
// a silent agent run past it.
func TestIdleTimeoutZeroLetsSilentStepComplete(t *testing.T) {
	goFile := filepath.Join(t.TempDir(), "go")
	cmd := fmt.Sprintf(`while [ ! -f %q ]; do sleep 0.05; done`, goFile)
	e, tk, database, clk := supervisedEngineWithWorkflowIdle(t, cmd, nil, "5s", "0")
	done := runTaskAsync(e, tk)
	waitForAgentRow(t, database, tk)

	clk.Advance(50*time.Second, 50*time.Second)
	awaitTicks()
	select {
	case err := <-done:
		t.Fatalf("silent step ended despite idle_timeout: 0: %v", err)
	default:
	}
	if err := os.WriteFile(goFile, nil, 0644); err != nil {
		t.Fatal(err)
	}
	select {
	case err := <-done:
		if err != nil {
			t.Fatalf("RunTask: %v", err)
		}
	case <-time.After(15 * time.Second):
		t.Fatal("step did not complete")
	}
	got, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.LastFailureClass != "" {
		t.Errorf("last_failure_class = %q, want unset", got.LastFailureClass)
	}
	if got.StepAttempts != 0 {
		t.Errorf("step_attempts = %d, want 0", got.StepAttempts)
	}
}

// Each activity source must push back the idle deadline: the agent waits for
// a go-file, produces output on one source, then stays silent.
func TestIdleTimeoutActivitySources(t *testing.T) {
	sources := map[string]string{
		"stdout":      `echo hi`,
		"stderr":      `echo hi >&2`,
		"raw stream":  `echo '{}' >> "$SAKUSEN_RAW_STREAM"`,
		"result file": `echo partial >> "$SAKUSEN_RESULT_FILE"`,
	}
	for name, emit := range sources {
		t.Run(name, func(t *testing.T) {
			goFile := filepath.Join(t.TempDir(), "go")
			cmd := fmt.Sprintf(`while [ ! -f %q ]; do sleep 0.05; done; %s; sleep 30`, goFile, emit)
			e, tk, database, clk := supervisedEngine(t, cmd, nil, "10s")
			done := runTaskAsync(e, tk)
			waitForAgentRow(t, database, tk)

			clk.Advance(8*time.Second, 8*time.Second)
			awaitTicks()
			if err := os.WriteFile(goFile, nil, 0644); err != nil {
				t.Fatal(err)
			}
			awaitTicks()
			clk.Advance(8*time.Second, 8*time.Second)
			awaitTicks()
			select {
			case err := <-done:
				t.Fatalf("step ended %s after the start despite %s activity: %v", 16*time.Second, name, err)
			default:
			}

			clk.Advance(3*time.Second, 3*time.Second)
			select {
			case err := <-done:
				if !errors.Is(err, ErrIdleTimeout) {
					t.Fatalf("RunTask err = %v, want an idle timeout", err)
				}
			case <-time.After(15 * time.Second):
				t.Fatal("idle timeout never fired after the activity")
			}
		})
	}
}

func TestIdleTimeoutLogsCarryNoSecrets(t *testing.T) {
	const secret = "SECRET_TOKEN_XYZ"
	var buf bytes.Buffer
	var bufMu sync.Mutex
	log.SetOutput(writerFunc(func(p []byte) (int, error) {
		bufMu.Lock()
		defer bufMu.Unlock()
		return buf.Write(p)
	}))
	t.Cleanup(func() { log.SetOutput(os.Stderr) })

	e, tk, database, clk := supervisedEngine(t, "TOKEN="+secret+" sleep 30", map[string]string{"API_TOKEN": secret}, "5s")
	done := runTaskAsync(e, tk)
	waitForAgentRow(t, database, tk)
	clk.Advance(10*time.Second, 10*time.Second)
	select {
	case err := <-done:
		if !errors.Is(err, ErrIdleTimeout) {
			t.Fatalf("RunTask err = %v, want an idle timeout", err)
		}
	case <-time.After(15 * time.Second):
		t.Fatal("silent agent was not stopped")
	}

	logData, _ := os.ReadFile(ProjectLogPath(e.dataDir, tk.ID))
	bufMu.Lock()
	daemonLog := buf.String()
	bufMu.Unlock()
	if !strings.Contains(daemonLog, "idle timeout") {
		t.Fatalf("daemon log has no idle timeout line:\n%s", daemonLog)
	}
	if strings.Contains(daemonLog, secret) {
		t.Errorf("daemon log leaks the secret:\n%s", daemonLog)
	}
	if strings.Contains(string(logData), secret) {
		t.Errorf("task log leaks the secret:\n%s", logData)
	}
}

type writerFunc func([]byte) (int, error)

func (f writerFunc) Write(p []byte) (int, error) { return f(p) }

func TestParallelBranchIdleTimeoutReason(t *testing.T) {
	wf := config.WorkflowConfig{
		Name: "default",
		Steps: []config.StepConfig{{
			Name:        "review",
			IdleTimeout: "5m",
			Parallel: &config.ParallelConfig{
				Require: "any",
				Branches: []config.StepConfig{
					{Name: "quiet", Prompt: "q"},
					{Name: "chatty", Prompt: "c"},
				},
			},
		}},
	}
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
	runner.script("quiet", fakeAgentResult{err: fmt.Errorf("no agent output for 5m0s: %w", ErrIdleTimeout)})
	runner.script("chatty", fakeAgentResult{resultText: "findings"})

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	if s := runner.callsFor("quiet")[0].spawn; s.IdleTimeout != 5*time.Minute {
		t.Errorf("branch spawn idle timeout = %s, want the group's 5m", s.IdleTimeout)
	}
	rows, err := database.GetTaskStepRows(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(rows["review"].Context, "## quiet (claude) (failed: idle timeout after 5m0s)") {
		t.Errorf("aggregate = %q, want the idle timeout reason", rows["review"].Context)
	}
}
