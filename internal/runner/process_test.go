// Run with: go test -tags integration ./internal/runner/
//go:build integration

package runner

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"
)

// waitExit polls until the process exits or the deadline passes.
func waitExit(t *testing.T, proc *Process, d time.Duration) {
	t.Helper()
	deadline := time.Now().Add(d)
	for time.Now().Before(deadline) {
		if proc.HasExited() {
			return
		}
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatalf("process did not exit within %s", d)
}

func TestProcessResultFile(t *testing.T) {
	workDir := t.TempDir()
	resultFile := filepath.Join(workDir, "result.txt")

	proc := NewProcess("test", workDir, `echo working; printf 'final result' > "$SAKUSEN_RESULT_FILE"`, resultFile)
	proc.SetEnv(map[string]string{"SAKUSEN_RESULT_FILE": resultFile})

	var mu sync.Mutex
	var captured []string
	proc.OutputFunc = func(lines []string) {
		mu.Lock()
		captured = append(captured, lines...)
		mu.Unlock()
	}

	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	waitExit(t, proc, 10*time.Second)

	if !proc.IsSuccess() {
		t.Errorf("expected success, exit=%d", proc.ExitCode())
	}
	if got := proc.ResultText(); got != "final result" {
		t.Errorf("ResultText = %q, want %q", got, "final result")
	}

	mu.Lock()
	defer mu.Unlock()
	if len(captured) == 0 || !strings.Contains(captured[0], "working") {
		t.Errorf("OutputFunc lines = %v, want a timestamped 'working' line", captured)
	}

	// Raw capture lands in .sakusen-output.log.
	data, err := os.ReadFile(filepath.Join(workDir, OutputLogFileName))
	if err != nil {
		t.Fatalf("read output log: %v", err)
	}
	if !strings.Contains(string(data), "working") {
		t.Errorf("output log missing stdout capture: %q", string(data))
	}
}

func TestProcessStdoutTailFallback(t *testing.T) {
	workDir := t.TempDir()
	resultFile := filepath.Join(workDir, "result.txt") // never written

	proc := NewProcess("test", workDir, `echo line one; echo line two`, resultFile)
	proc.SetEnv(nil)
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	waitExit(t, proc, 10*time.Second)

	if got := proc.ResultText(); got != "line one\nline two" {
		t.Errorf("ResultText fallback = %q, want stdout tail", got)
	}
}

func TestProcessNonZeroExit(t *testing.T) {
	workDir := t.TempDir()
	proc := NewProcess("test", workDir, `echo boom >&2; exit 3`, "")
	proc.SetEnv(nil)
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	waitExit(t, proc, 10*time.Second)

	if proc.ExitCode() != 3 {
		t.Errorf("exit code = %d, want 3", proc.ExitCode())
	}
	data, _ := os.ReadFile(filepath.Join(workDir, OutputLogFileName))
	if !strings.Contains(string(data), "boom") {
		t.Errorf("stderr not captured in output log: %q", string(data))
	}
}

func TestProcessStop(t *testing.T) {
	workDir := t.TempDir()
	proc := NewProcess("test", workDir, `sleep 30`, "")
	proc.SetEnv(nil)
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	if err := proc.Stop(); err != nil {
		t.Fatalf("stop: %v", err)
	}
	waitExit(t, proc, 10*time.Second)
	if proc.IsSuccess() {
		t.Errorf("expected non-success after Stop")
	}
}

// TestProcessStop_EscalatesToSigkill verifies the force-kill half of Stop: a
// command that traps (ignores) SIGTERM must still be terminated after the 5s
// grace period via SIGKILL. This is the primary reason Stop exists — without
// the escalation, a wedged agent would outlive its task forever.
func TestProcessStop_EscalatesToSigkill(t *testing.T) {
	workDir := t.TempDir()
	proc := NewProcess("test", workDir, `trap '' TERM; sleep 60`, "")
	proc.SetEnv(nil)
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	// Give sh a moment to install the trap before signalling.
	time.Sleep(200 * time.Millisecond)

	start := time.Now()
	if err := proc.Stop(); err != nil {
		t.Fatalf("stop: %v", err)
	}
	elapsed := time.Since(start)

	// Stop must have waited out the grace period (10 * 500ms) before killing.
	if elapsed < 4*time.Second {
		t.Errorf("Stop returned after %s; expected it to exhaust the ~5s SIGTERM grace before SIGKILL", elapsed)
	}
	waitExit(t, proc, 10*time.Second)
	if proc.IsSuccess() {
		t.Errorf("expected non-success after forced kill")
	}
}

// TestProcessStdoutTailBounded verifies the stdout tail ring keeps only the
// last stdoutTailLines lines, oldest dropped first — an off-by-one in the
// ring trim would silently corrupt the crude ResultText fallback.
func TestProcessStdoutTailBounded(t *testing.T) {
	workDir := t.TempDir()
	proc := NewProcess("test", workDir, `i=1; while [ $i -le 60 ]; do echo "line-$i"; i=$((i+1)); done`, "")
	proc.SetEnv(nil)
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	waitExit(t, proc, 10*time.Second)

	lines := strings.Split(proc.ResultText(), "\n")
	if len(lines) != stdoutTailLines {
		t.Fatalf("tail has %d lines, want exactly %d", len(lines), stdoutTailLines)
	}
	if lines[0] != "line-11" {
		t.Errorf("oldest retained line = %q, want %q", lines[0], "line-11")
	}
	if lines[len(lines)-1] != "line-60" {
		t.Errorf("newest retained line = %q, want %q", lines[len(lines)-1], "line-60")
	}
}

func TestProcessStartsInOwnGroup(t *testing.T) {
	proc := NewProcess("test", t.TempDir(), `sleep 30`, "")
	proc.SetEnv(nil)
	if proc.PGID() != 0 {
		t.Errorf("PGID before Start = %d, want 0", proc.PGID())
	}
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	t.Cleanup(func() { _ = proc.Stop() })

	pid := proc.PID()
	pgid, err := syscall.Getpgid(pid)
	if err != nil {
		t.Fatalf("getpgid: %v", err)
	}
	if pgid != pid {
		t.Errorf("Getpgid(%d) = %d, want the pid", pid, pgid)
	}
	if proc.PGID() != pid {
		t.Errorf("PGID() = %d, want %d", proc.PGID(), pid)
	}
	if pgid == syscall.Getpgrp() {
		t.Error("agent shares the test's process group")
	}
}

func TestProcessStopKillsGrandchild(t *testing.T) {
	workDir := t.TempDir()
	pidFile := filepath.Join(workDir, "pid")
	proc := NewProcess("test", workDir, `sleep 300 & echo $! > "$PIDFILE"; wait`, "")
	proc.SetEnv(map[string]string{"PIDFILE": pidFile})
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	pid := waitForPidFile(t, pidFile)

	if err := proc.Stop(); err != nil {
		t.Fatalf("stop: %v", err)
	}
	if !pidGoneWithin(pid, time.Second) {
		t.Errorf("grandchild %d survived Stop", pid)
	}
	if !proc.HasExited() {
		t.Error("HasExited() = false after Stop returned")
	}
}

func TestProcessStopEscalatesToGroupSigkill(t *testing.T) {
	workDir := t.TempDir()
	pidFile := filepath.Join(workDir, "pid")
	proc := NewProcess("test", workDir, `sh -c 'trap "" TERM; sleep 300' & echo $! > "$PIDFILE"; wait`, "")
	proc.SetEnv(map[string]string{"PIDFILE": pidFile})
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	pid := waitForPidFile(t, pidFile)
	// Give the grandchild a moment to install its trap.
	time.Sleep(200 * time.Millisecond)

	start := time.Now()
	if err := proc.Stop(); err != nil {
		t.Fatalf("stop: %v", err)
	}
	if elapsed := time.Since(start); elapsed > stopGracePollAttempts*stopPollInterval+2*time.Second {
		t.Errorf("Stop took %s", elapsed)
	}
	if !pidGoneWithin(pid, time.Second) {
		t.Errorf("TERM-ignoring grandchild %d survived Stop", pid)
	}
	if !proc.HasExited() {
		t.Error("HasExited() = false after Stop returned")
	}
}

// TestProcessLeaderExitReapsGroup verifies a descendant still holding stdout
// after the shell exits is reaped instead of hanging the exit notification.
func TestProcessLeaderExitReapsGroup(t *testing.T) {
	workDir := t.TempDir()
	pidFile := filepath.Join(workDir, "pid")
	proc := NewProcess("test", workDir, `(sleep 300 & echo $! > "$PIDFILE"); echo done; exit 0`, "")
	proc.SetEnv(map[string]string{"PIDFILE": pidFile})
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	waitExit(t, proc, 10*time.Second)
	pid := waitForPidFile(t, pidFile)

	if !pidGoneWithin(pid, time.Second) {
		t.Errorf("orphaned sleep %d survived the leader's exit", pid)
	}
	if !proc.IsSuccess() {
		t.Errorf("exit code = %d, want 0", proc.ExitCode())
	}
	if got := proc.ResultText(); got != "done" {
		t.Errorf("ResultText = %q, want %q", got, "done")
	}
}

// TestProcessLeaderExitReapsTermIgnoringSurvivor verifies a survivor that
// ignores SIGTERM delays exit by one grace period, not by the grace plus the
// drain bound, even while a process outside the group keeps stdout open.
func TestProcessLeaderExitReapsTermIgnoringSurvivor(t *testing.T) {
	if _, err := exec.LookPath("perl"); err != nil {
		t.Skip("perl is not installed")
	}
	workDir := t.TempDir()
	pidFile := filepath.Join(workDir, "pid")
	holderFile := filepath.Join(workDir, "holder")
	proc := NewProcess("test", workDir,
		`perl -MPOSIX -e 'setsid(); open(F, ">", $ENV{HOLDERFILE}); print F $$; close F; sleep 300' & `+
			`while [ ! -s "$HOLDERFILE" ]; do sleep 0.05; done; `+
			`(trap "" TERM; exec sleep 300) & echo $! > "$PIDFILE"; exit 0`, "")
	proc.SetEnv(map[string]string{"PIDFILE": pidFile, "HOLDERFILE": holderFile})
	if err := proc.Start(); err != nil {
		t.Fatalf("start: %v", err)
	}
	waitForPidFile(t, holderFile)
	pid := waitForPidFile(t, pidFile)
	leaderExit := time.Now()

	waitExit(t, proc, 15*time.Second)
	if elapsed := time.Since(leaderExit); elapsed > stopGracePollAttempts*stopPollInterval+2*time.Second {
		t.Errorf("exit took %s after the leader exited", elapsed)
	}
	if err := syscall.Kill(pid, 0); err != syscall.ESRCH {
		t.Errorf("TERM-ignoring survivor %d still exists after exit: %v", pid, err)
	}
}
