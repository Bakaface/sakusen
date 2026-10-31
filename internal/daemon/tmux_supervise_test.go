package daemon

import (
	"bytes"
	"fmt"
	"log"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
	"github.com/Bakaface/sakusen/internal/workflow"
)

// superviseYML is an autonomous tmux step: no human gate, no explicit
// advance, a resumable agent, and short timers for the tests.
const superviseYML = `on_complete: none
default_agent: interactive
idle_timeout: 2m
retry:
  max_attempts: 3
  backoff_min: 30s
  backoff_max: 1m
agents:
  interactive:
    mode: tmux
    command: 'true'
    resume_command: 'true'
workflows:
  - name: default
    steps:
      - name: implement
        prompt: do it
`

const superviseYMLIdleDisabled = `on_complete: none
default_agent: interactive
idle_timeout: 0s
agents:
  interactive:
    mode: tmux
    command: 'true'
    resume_command: 'true'
workflows:
  - name: default
    steps:
      - name: implement
        prompt: do it
`

const superviseYMLSecret = `on_complete: none
default_agent: interactive
idle_timeout: 2m
agents:
  interactive:
    mode: tmux
    command: 'echo SECRET_TOKEN_XYZ'
    resume_command: 'echo SECRET_TOKEN_XYZ'
    env:
      API_TOKEN: SECRET_TOKEN_XYZ
workflows:
  - name: default
    steps:
      - name: implement
        prompt: do it SECRET_TOKEN_XYZ
`

type fakeSupervisionClock struct {
	mu  sync.Mutex
	now workflow.Reading
}

func newFakeSupervisionClock() *fakeSupervisionClock {
	return &fakeSupervisionClock{now: workflow.Reading{Wall: time.Now().Round(0), Mono: time.Hour}}
}

func (c *fakeSupervisionClock) Now() workflow.Reading {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.now
}

func (c *fakeSupervisionClock) advance(wall, mono time.Duration) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.now.Wall = c.now.Wall.Add(wall)
	c.now.Mono += mono
}

type syncBuffer struct {
	mu  sync.Mutex
	buf bytes.Buffer
}

func (b *syncBuffer) Write(p []byte) (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.Write(p)
}

func (b *syncBuffer) String() string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.String()
}

func captureDaemonLog(t *testing.T) *syncBuffer {
	t.Helper()
	buf := &syncBuffer{}
	prev := log.Writer()
	log.SetOutput(buf)
	t.Cleanup(func() { log.SetOutput(prev) })
	return buf
}

type superviseFixture struct {
	*hibernationFixture
	clock   *fakeSupervisionClock
	monitor *tmux.Monitor
}

func setupSupervise(t *testing.T, yml string) *superviseFixture {
	t.Helper()
	f := setupHibernationFixture(t, yml)
	clock := newFakeSupervisionClock()
	f.server.supervisionClock = clock
	f.server.retryRand = func() float64 { return 0.5 }
	return &superviseFixture{hibernationFixture: f, clock: clock, monitor: tmux.NewMonitor(tmux.DefaultMonitorConfig())}
}

func (f *superviseFixture) tick() { f.server.checkTmuxActivity(f.monitor) }

func (f *superviseFixture) reload(t *testing.T, id int64) *task.Task {
	t.Helper()
	tk, err := f.database.GetTask(id)
	if err != nil {
		t.Fatal(err)
	}
	return tk
}

func (f *superviseFixture) taskLog(tk *task.Task) string {
	data, _ := os.ReadFile(workflow.ProjectLogPath(f.server.getProjectDataDir(tk), tk.ID))
	return string(data)
}

// tmuxSessionID returns tmux's own id for the named session, which changes
// whenever the session is recreated.
func tmuxSessionID(t *testing.T, name string) string {
	t.Helper()
	out, err := exec.Command("tmux", "display-message", "-p", "-t", "="+name+":", "#{session_id}").Output()
	if err != nil {
		t.Fatalf("failed to read tmux session id of %s: %v", name, err)
	}
	return strings.TrimSpace(string(out))
}

// settle ticks until the pane reads idle, without moving the fake clock.
func (f *superviseFixture) settle(t *testing.T, id int64) {
	t.Helper()
	for i := 0; i < 30; i++ {
		f.tick()
		f.server.mu.RLock()
		idle := f.server.tmuxActivity[id] == string(tmux.ActivityIdle)
		f.server.mu.RUnlock()
		if idle {
			return
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Fatal("expected the pane to settle into idle")
}

func TestTmuxMonitorRestoresVanishedAutonomousSession(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	logs := captureDaemonLog(t)
	tk := f.newTask(t, 1)

	f.tick()

	if !sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Fatal("expected the vanished session to be restored")
	}
	if got := f.reload(t, tk.ID).StepAttempts; got != 1 {
		t.Errorf("step_attempts = %d, want 1", got)
	}
	want := `tmux session for step "implement" vanished; restoring (attempt 1/3)`
	if !strings.Contains(logs.String(), want) {
		t.Errorf("daemon log missing %q:\n%s", want, logs.String())
	}
	if !strings.Contains(f.taskLog(tk), want) {
		t.Errorf("task log missing %q:\n%s", want, f.taskLog(tk))
	}
}

func TestTmuxMonitorRestoresVanishedSessionResumingChat(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	logs := captureDaemonLog(t)
	tk := f.newTask(t, 1)
	if err := f.database.UpsertChat(tk.ID, "implement", "sess-abc", ""); err != nil {
		t.Fatal(err)
	}

	f.tick()

	if !sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Fatal("expected the vanished session to be restored")
	}
	script := readRestoreScript(t, f.projectDir, "implement")
	if !strings.Contains(script, `export SAKUSEN_SESSION_ID='sess-abc'`) {
		t.Errorf("expected the restore to resume the recorded session\nscript:\n%s", script)
	}
	if !strings.Contains(logs.String(), "restoring (attempt 1/3, resuming session)") {
		t.Errorf("expected the resuming suffix in the log:\n%s", logs.String())
	}
}

func TestTmuxMonitorRestoreIgnoresOtherStepsChat(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	logs := captureDaemonLog(t)
	tk := f.newTask(t, 1)
	if err := f.database.UpsertChat(tk.ID, "plan", "sess-other", ""); err != nil {
		t.Fatal(err)
	}

	f.tick()

	if !sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Fatal("expected the vanished session to be restored")
	}
	script := readRestoreScript(t, f.projectDir, "implement")
	if strings.Contains(script, "sess-other") {
		t.Errorf("restore resumed another step's session\nscript:\n%s", script)
	}
	if !strings.Contains(logs.String(), "restoring (attempt 1/3)") || strings.Contains(logs.String(), ", resuming session") {
		t.Errorf("expected a fresh restore without the resuming suffix:\n%s", logs.String())
	}
	if got := f.reload(t, tk.ID).StepAttempts; got != 1 {
		t.Errorf("step_attempts = %d, want 1", got)
	}
}

func TestTmuxMonitorNoRestoreWhenIneligible(t *testing.T) {
	cases := []struct {
		name      string
		yml       string
		hibernate bool
	}{
		{"human step", hibernateYML, false},
		{"explicit advance", hibernateYMLExplicitAdvance, false},
		{"hibernated", superviseYML, true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			f := setupSupervise(t, tc.yml)
			logs := captureDaemonLog(t)
			tk := f.newTask(t, 1)
			if tc.hibernate {
				now := time.Now()
				if err := f.database.SetTaskHibernatedAt(tk.ID, &now); err != nil {
					t.Fatal(err)
				}
			}
			before := f.reload(t, tk.ID)

			f.tick()
			f.tick()

			if sessionExistsExactly(t, f.session(tk.ID).Name) {
				t.Error("an ineligible task's session must not be restored")
			}
			after := f.reload(t, tk.ID)
			if after.Status != before.Status || after.StepAttempts != before.StepAttempts {
				t.Errorf("task row changed: status %s→%s, step_attempts %d→%d",
					before.Status, after.Status, before.StepAttempts, after.StepAttempts)
			}
			if strings.Contains(logs.String(), "tmux session for step") || f.taskLog(tk) != "" {
				t.Errorf("expected no restore log lines\ndaemon:\n%s\ntask:\n%s", logs.String(), f.taskLog(tk))
			}
		})
	}
}

func TestTmuxMonitorNoRestoreWhileShuttingDown(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	tk := f.newTask(t, 1)
	before := f.reload(t, tk.ID)
	f.server.shuttingDown.Store(true)

	f.tick()
	f.tick()

	if sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Error("a vanished session must not be restored while shutting down")
	}
	after := f.reload(t, tk.ID)
	if after.Status != before.Status || after.StepAttempts != 0 {
		t.Errorf("task row changed: status %s→%s, step_attempts %d", before.Status, after.Status, after.StepAttempts)
	}
}

func TestTmuxIdleTimeoutNoRestoreWhileShuttingDown(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	tk := f.newTask(t, 1)
	if err := f.database.UpsertChat(tk.ID, "implement", "sess-idle", ""); err != nil {
		t.Fatal(err)
	}
	f.spawnSession(t, tk, "implement")
	f.settle(t, tk.ID)
	before := f.reload(t, tk.ID)
	f.server.shuttingDown.Store(true)

	if i := f.idleTicks(t, tk, 8); i >= 0 {
		t.Fatalf("an idle session must not be restarted while shutting down (changed at tick %d)", i)
	}
	if !sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Error("an idle session must not be killed while shutting down")
	}
	after := f.reload(t, tk.ID)
	if after.Status != before.Status || after.StepAttempts != 0 {
		t.Errorf("task row changed: status %s→%s, step_attempts %d", before.Status, after.Status, after.StepAttempts)
	}
}

func TestTmuxMonitorRestoreCapFailsTask(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	tk := f.newTask(t, 1)
	for i := 0; i < 2; i++ {
		if _, _, err := f.database.IncrementTmuxStepAttempts(tk.ID); err != nil {
			t.Fatal(err)
		}
	}

	f.tick()

	got := f.reload(t, tk.ID)
	if got.Status != task.StatusFailed {
		t.Fatalf("status = %s, want failed", got.Status)
	}
	want := `tmux session for step "implement" vanished; giving up after 3 restore attempts`
	if got.ErrorMessage != want {
		t.Errorf("error = %q, want %q", got.ErrorMessage, want)
	}
	if sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Error("a task given up on must not get its session back")
	}
}

func TestTmuxMonitorRestoreBackoff(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	tk := f.newTask(t, 1)

	f.tick()
	if got := f.reload(t, tk.ID).StepAttempts; got != 1 {
		t.Fatalf("step_attempts = %d after first vanish, want 1", got)
	}

	// retryRand 0.5 makes the first backoff exactly backoff_min (30s).
	f.session(tk.ID).Kill()
	f.clock.advance(29*time.Second, 29*time.Second)
	f.tick()
	if sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Fatal("a second restore must wait out the backoff")
	}
	if got := f.reload(t, tk.ID).StepAttempts; got != 1 {
		t.Fatalf("step_attempts = %d during backoff, want 1", got)
	}

	f.clock.advance(2*time.Second, 2*time.Second)
	f.tick()
	if !sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Fatal("expected a restore once the backoff elapsed")
	}
	if got := f.reload(t, tk.ID).StepAttempts; got != 2 {
		t.Errorf("step_attempts = %d after second restore, want 2", got)
	}
}

func TestTmuxMonitorRestoreErrorCountsAttempt(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	logs := captureDaemonLog(t)
	tk := f.newTask(t, 1)
	missing := filepath.Join(t.TempDir(), "gone")
	if err := f.database.UpdateTaskWorktreePath(tk.ID, missing); err != nil {
		t.Fatal(err)
	}

	f.tick()

	if got := f.reload(t, tk.ID).StepAttempts; got != 1 {
		t.Errorf("step_attempts = %d, want 1", got)
	}
	if !strings.Contains(logs.String(), "failed to restore tmux session for step \"implement\": worktree path does not exist") {
		t.Errorf("expected the restore error in the log:\n%s", logs.String())
	}
}

func TestTmuxAdvanceResetsRestoreCounters(t *testing.T) {
	if !tmux.IsAvailable() {
		t.Skip("tmux is not installed")
	}
	s, database, projID := newAdvanceTestServer(t, tmuxStepConfigYML)
	s.supervisionClock = newFakeSupervisionClock()
	tk := newTmuxPausedTask(t, database, projID)
	pc, err := s.getProjectContext(projID)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { tmux.KillSessionsForTask(pc.cfg.Project.Name, fmt.Sprintf("%d", tk.ID), tk.Slug) })

	s.maybeRestoreVanishedTmux(tk, "vanished", false)
	got, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.StepAttempts != 1 {
		t.Fatalf("step_attempts = %d after restore, want 1", got.StepAttempts)
	}

	writeStepSentinel(t, tk.WorktreePath, "implement")
	s.maybeAutoAdvance(got)

	deadline := time.Now().Add(5 * time.Second)
	for {
		got, err = database.GetTask(tk.ID)
		if err != nil {
			t.Fatal(err)
		}
		if got.Status != task.StatusTmux {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("task never left tmux")
		}
		time.Sleep(20 * time.Millisecond)
	}
	if got.StepAttempts != 0 || got.TimeoutAttempts != 0 {
		t.Errorf("after advance step_attempts=%d timeout_attempts=%d, want 0/0", got.StepAttempts, got.TimeoutAttempts)
	}
}

// idleTicks advances the fake clock in 30s steps (under the sleep threshold),
// ticking after each, and reports the tick at which the session id changed,
// or -1.
func (f *superviseFixture) idleTicks(t *testing.T, tk *task.Task, n int) int {
	t.Helper()
	name := f.session(tk.ID).Name
	start := tmuxSessionID(t, name)
	for i := 1; i <= n; i++ {
		f.clock.advance(30*time.Second, 30*time.Second)
		f.tick()
		if sessionExistsExactly(t, name) && tmuxSessionID(t, name) != start {
			return i
		}
	}
	return -1
}

func TestTmuxIdleTimeoutRestoresResumableSession(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	logs := captureDaemonLog(t)
	tk := f.newTask(t, 1)
	if err := f.database.UpsertChat(tk.ID, "implement", "sess-idle", ""); err != nil {
		t.Fatal(err)
	}
	f.spawnSession(t, tk, "implement")
	f.settle(t, tk.ID)

	if f.idleTicks(t, tk, 8) < 0 {
		t.Fatal("expected the idle session to be restarted")
	}
	if got := f.reload(t, tk.ID).StepAttempts; got != 1 {
		t.Errorf("step_attempts = %d, want 1", got)
	}
	want := `tmux session for step "implement" idle for 2m0s (idle timeout); restoring (attempt 1/3, resuming session)`
	if !strings.Contains(logs.String(), want) {
		t.Errorf("daemon log missing %q:\n%s", want, logs.String())
	}
}

func TestTmuxIdleTimeoutWithoutChatLeavesSessionRunning(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	logs := captureDaemonLog(t)
	tk := f.newTask(t, 1)
	f.spawnSession(t, tk, "implement")
	f.settle(t, tk.ID)

	if i := f.idleTicks(t, tk, 12); i >= 0 {
		t.Fatalf("a session without a resumable chat must not be restarted (changed at tick %d)", i)
	}
	if got := f.reload(t, tk.ID).StepAttempts; got != 0 {
		t.Errorf("step_attempts = %d, want 0", got)
	}
	line := `idle timeout reached for step "implement" but no resumable session; leaving it running`
	if n := strings.Count(logs.String(), line); n != 1 {
		t.Errorf("daemon log has %d %q lines, want 1:\n%s", n, line, logs.String())
	}
	if n := strings.Count(f.taskLog(tk), line); n != 1 {
		t.Errorf("task log has %d lines, want 1", n)
	}
}

func TestTmuxIdleTimeoutDisabled(t *testing.T) {
	f := setupSupervise(t, superviseYMLIdleDisabled)
	tk := f.newTask(t, 1)
	if err := f.database.UpsertChat(tk.ID, "implement", "sess-idle", ""); err != nil {
		t.Fatal(err)
	}
	f.spawnSession(t, tk, "implement")
	f.settle(t, tk.ID)

	if i := f.idleTicks(t, tk, 20); i >= 0 {
		t.Fatalf("idle_timeout: 0 must never restart a session (changed at tick %d)", i)
	}
	if got := f.reload(t, tk.ID).StepAttempts; got != 0 {
		t.Errorf("step_attempts = %d, want 0", got)
	}
}

func TestTmuxIdleTimeoutSleepGuard(t *testing.T) {
	cases := []struct {
		name       string
		wall, mono time.Duration
	}{
		{"wall jump", 2 * time.Hour, 40 * time.Second},
		{"mono gap", 90 * time.Second, 90 * time.Second},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			f := setupSupervise(t, superviseYML)
			logs := captureDaemonLog(t)
			tk := f.newTask(t, 1)
			if err := f.database.UpsertChat(tk.ID, "implement", "sess-sleep", ""); err != nil {
				t.Fatal(err)
			}
			f.spawnSession(t, tk, "implement")
			f.settle(t, tk.ID)

			// 90s idle, then a sleep that would push it past 2m if counted.
			if i := f.idleTicks(t, tk, 3); i >= 0 {
				t.Fatalf("restarted before the timeout (tick %d)", i)
			}
			name := f.session(tk.ID).Name
			id := tmuxSessionID(t, name)
			f.clock.advance(tc.wall, tc.mono)
			f.tick()
			if tmuxSessionID(t, name) != id {
				t.Fatal("a detected sleep must reset the idle timer, not expire it")
			}
			if !strings.Contains(logs.String(), "(sleep?); resetting idle timer") {
				t.Errorf("expected the clock-jump line:\n%s", logs.String())
			}

			// 2m of mono silence after the reset does expire.
			i := f.idleTicks(t, tk, 5)
			if i != 4 {
				t.Errorf("expected the restart after 4 ticks (2m) of silence, got %d", i)
			}
		})
	}
}

func TestTmuxSupervisionNeverLogsSecrets(t *testing.T) {
	f := setupSupervise(t, superviseYMLSecret)
	logs := captureDaemonLog(t)
	tk := f.newTask(t, 1)

	// Vanish restore.
	f.tick()
	if !sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Fatal("expected the vanished session to be restored")
	}

	// Idle without a chat, then idle restore with one.
	f.settle(t, tk.ID)
	f.idleTicks(t, tk, 6)
	if err := f.database.UpsertChat(tk.ID, "implement", "sess-secret", ""); err != nil {
		t.Fatal(err)
	}
	if f.idleTicks(t, tk, 8) < 0 {
		t.Fatal("expected the idle session to be restarted")
	}

	if !strings.Contains(logs.String(), "idle for 2m0s (idle timeout); restoring") {
		t.Fatalf("expected the idle restore to run:\n%s", logs.String())
	}
	if strings.Contains(logs.String(), "SECRET_TOKEN_XYZ") {
		t.Errorf("daemon log leaked the secret:\n%s", logs.String())
	}
	if strings.Contains(f.taskLog(tk), "SECRET_TOKEN_XYZ") {
		t.Errorf("task log leaked the secret:\n%s", f.taskLog(tk))
	}
}

// sendKeys types a command into the task's pane.
func (f *superviseFixture) sendKeys(t *testing.T, tk *task.Task, keys ...string) {
	t.Helper()
	args := append([]string{"send-keys", "-t", "=" + f.session(tk.ID).Name + ":"}, keys...)
	if out, err := exec.Command("tmux", args...).CombinedOutput(); err != nil {
		t.Fatalf("tmux send-keys: %v: %s", err, out)
	}
}

// A busy pane restarts the idle timer: the session expires a full
// idle_timeout after its last activity, not after the session start.
func TestTmuxIdleTimeoutPushedBackByPaneActivity(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	logs := captureDaemonLog(t)
	tk := f.newTask(t, 1)
	if err := f.database.UpsertChat(tk.ID, "implement", "sess-busy", ""); err != nil {
		t.Fatal(err)
	}
	f.spawnSession(t, tk, "implement")
	f.settle(t, tk.ID)

	if i := f.idleTicks(t, tk, 3); i >= 0 {
		t.Fatalf("restarted before the timeout (tick %d)", i)
	}

	// Make the pane busy at this fake time, until the monitor reads it as wip.
	f.sendKeys(t, tk, "for i in $(seq 1 15); do echo busy $i; sleep 0.1; done", "Enter")
	sawWIP := false
	for i := 0; i < 60 && !sawWIP; i++ {
		f.tick()
		f.server.mu.RLock()
		sawWIP = f.server.tmuxActivity[tk.ID] == string(tmux.ActivityWIP)
		f.server.mu.RUnlock()
		time.Sleep(50 * time.Millisecond)
	}
	if !sawWIP {
		t.Fatal("expected the monitor to read the busy pane as wip")
	}
	f.settle(t, tk.ID)

	// Without the activity the next tick (2m since start) would expire it.
	if i := f.idleTicks(t, tk, 5); i != 4 {
		t.Errorf("expected the restart 4 ticks (2m) after the pane activity, got %d", i)
	}
	if !strings.Contains(logs.String(), "idle for 2m0s (idle timeout); restoring") {
		t.Errorf("expected an idle restore:\n%s", logs.String())
	}
}

// The "leaving it running" line is logged once per idle period: activity
// starts a new period, which logs again.
func TestTmuxIdleTimeoutNoChatLogsOncePerIdlePeriod(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	logs := captureDaemonLog(t)
	tk := f.newTask(t, 1)
	f.spawnSession(t, tk, "implement")
	f.settle(t, tk.ID)
	line := `idle timeout reached for step "implement" but no resumable session; leaving it running`

	f.idleTicks(t, tk, 6)
	if n := strings.Count(logs.String(), line); n != 1 {
		t.Fatalf("daemon log has %d lines after the first idle period, want 1", n)
	}
	f.server.noteTmuxActivity(tk.ID)
	f.idleTicks(t, tk, 6)
	if n := strings.Count(logs.String(), line); n != 2 {
		t.Errorf("daemon log has %d lines after a second idle period, want 2", n)
	}
}

func TestTmuxIdleTimeoutRestoreResumesStepChat(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	tk := f.newTask(t, 1)
	if err := f.database.UpsertChat(tk.ID, "implement", "sess-idle", ""); err != nil {
		t.Fatal(err)
	}
	f.spawnSession(t, tk, "implement")
	f.settle(t, tk.ID)
	// Drop the spawn's script so the one read below is the restore's.
	_ = os.Remove(filepath.Join(f.projectDir, ".sakusen", "run-implement.sh"))

	if f.idleTicks(t, tk, 8) < 0 {
		t.Fatal("expected the idle session to be restarted")
	}
	script := readRestoreScript(t, f.projectDir, "implement")
	if !strings.Contains(script, `export SAKUSEN_SESSION_ID='sess-idle'`) {
		t.Errorf("expected the idle restore to resume the step's session\nscript:\n%s", script)
	}
}

func TestTmuxIdleTimeoutRestoreCapFailsTask(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	tk := f.newTask(t, 1)
	if err := f.database.UpsertChat(tk.ID, "implement", "sess-idle", ""); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 2; i++ {
		if _, _, err := f.database.IncrementTmuxStepAttempts(tk.ID); err != nil {
			t.Fatal(err)
		}
	}
	f.spawnSession(t, tk, "implement")
	f.settle(t, tk.ID)

	f.idleTicks(t, tk, 8)

	got := f.reload(t, tk.ID)
	if got.Status != task.StatusFailed {
		t.Fatalf("status = %s, want failed", got.Status)
	}
	want := `tmux session for step "implement" idle for 2m0s (idle timeout); giving up after 3 restore attempts`
	if got.ErrorMessage != want {
		t.Errorf("error = %q, want %q", got.ErrorMessage, want)
	}
	if sessionExistsExactly(t, f.session(tk.ID).Name) {
		t.Error("a task given up on must not keep its session")
	}
}

// A step whose turn ended on an error is parked for the user: the idle
// watchdog must not cycle (and eventually fail) it.
func TestTmuxIdleTimeoutSkipsErrorTurnParkedStep(t *testing.T) {
	f := setupSupervise(t, superviseYML)
	tk := f.newTask(t, 1)
	if err := f.database.UpsertChat(tk.ID, "implement", "sess-err", ""); err != nil {
		t.Fatal(err)
	}
	if err := f.database.SetTaskLastFailureClass(tk.ID, string(workflow.FailureTransient)); err != nil {
		t.Fatal(err)
	}
	f.spawnSession(t, tk, "implement")
	f.settle(t, tk.ID)

	if i := f.idleTicks(t, tk, 12); i >= 0 {
		t.Fatalf("an error-turn-parked session must not be restarted (changed at tick %d)", i)
	}
	if got := f.reload(t, tk.ID); got.StepAttempts != 0 || got.Status != task.StatusTmux {
		t.Errorf("task row changed: status %s, step_attempts %d", got.Status, got.StepAttempts)
	}
}

func TestTmuxSupervisionSkipsAdHocAndAdvancing(t *testing.T) {
	t.Run("ad-hoc session", func(t *testing.T) {
		f := setupSupervise(t, superviseYML)
		// Step index 0: no finished workflow step owns the session.
		tk := f.newTask(t, 0)
		if err := f.database.UpsertChat(tk.ID, "continue", "sess-adhoc", ""); err != nil {
			t.Fatal(err)
		}
		f.tick()
		f.tick()
		if sessionExistsExactly(t, f.session(tk.ID).Name) {
			t.Fatal("an ad-hoc session must not be restored")
		}

		f.spawnSession(t, tk, "continue")
		f.settle(t, tk.ID)
		if i := f.idleTicks(t, tk, 8); i >= 0 {
			t.Fatalf("an ad-hoc session must not be restarted (changed at tick %d)", i)
		}
		if got := f.reload(t, tk.ID).StepAttempts; got != 0 {
			t.Errorf("step_attempts = %d, want 0", got)
		}
	})
	t.Run("mid-advance", func(t *testing.T) {
		f := setupSupervise(t, superviseYML)
		tk := f.newTask(t, 1)
		f.server.mu.Lock()
		f.server.tmuxAutoEntryFor(tk.ID).advancing = true
		f.server.mu.Unlock()

		f.tick()
		f.tick()

		if sessionExistsExactly(t, f.session(tk.ID).Name) {
			t.Error("a task mid-advance must not be restored")
		}
		if got := f.reload(t, tk.ID).StepAttempts; got != 0 {
			t.Errorf("step_attempts = %d, want 0", got)
		}
	})
}
