//go:build e2e

package e2e

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

func orphanReapYAML(stubPath string) string {
	return fmt.Sprintf(`default_agent: stub
agents:
  stub:
    mode: headless
    command: "%s"
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
workflows:
  - name: reap
    steps:
      - name: work
        prompt: "Work"
`, stubPath)
}

func fileSize(t *testing.T, path string) int64 {
	t.Helper()
	fi, err := os.Stat(path)
	if err != nil {
		t.Fatalf("stat %s: %v", path, err)
	}
	return fi.Size()
}

// TestDaemonCrashKillsOrphanedAgentGroup: an agent whose daemon was SIGKILLed
// keeps running with its whole process group; the next daemon start kills
// that group before the step resumes.
func TestDaemonCrashKillsOrphanedAgentGroup(t *testing.T) {
	e := setupE2E(t, "orphan_reap")
	pidFile := filepath.Join(e.PromptDir, "heartbeat.pid")
	beatFile := filepath.Join(e.PromptDir, "heartbeat")
	t.Cleanup(func() {
		data, err := os.ReadFile(pidFile)
		if err != nil {
			return
		}
		pid, _ := strconv.Atoi(strings.TrimSpace(string(data)))
		if pgid, err := syscall.Getpgid(pid); err == nil && pgid > 1 && pgid != syscall.Getpgrp() {
			_ = syscall.Kill(-pgid, syscall.SIGKILL)
		}
	})

	e.WriteSakusenYAML(orphanReapYAML(e.StubPath))
	e.MustSakusen("create", "--title", "orphan reap", "orphan reap task")
	e.WaitFile(filepath.Join(e.PromptDir, "work.started"), 15*time.Second)
	e.WaitFile(beatFile, 5*time.Second)

	data, err := os.ReadFile(pidFile)
	if err != nil {
		t.Fatalf("read heartbeat pid: %v", err)
	}
	pid, err := strconv.Atoi(strings.TrimSpace(string(data)))
	if err != nil {
		t.Fatalf("parse heartbeat pid %q: %v", data, err)
	}

	e.KillDaemon()
	e.waitDaemonExit(5 * time.Second)

	// The orphan outlives its daemon.
	before := fileSize(t, beatFile)
	time.Sleep(time.Second)
	if after := fileSize(t, beatFile); after <= before {
		t.Fatalf("heartbeat stopped before restart (%d -> %d bytes)", before, after)
	}

	e.startDaemon()
	e.WaitDaemonReady(filepath.Join(e.XDGDir, "sakusen", "daemon.sock"), 5*time.Second)
	e.WaitStatus(1, "completed", 20*time.Second)

	deadline := time.Now().Add(3 * time.Second)
	for !errors.Is(syscall.Kill(pid, 0), syscall.ESRCH) {
		if time.Now().After(deadline) {
			t.Fatalf("heartbeat pid %d still exists after restart", pid)
		}
		time.Sleep(50 * time.Millisecond)
	}

	raw, err := os.ReadFile(filepath.Join(e.PromptDir, "heartbeat.size-at-resume"))
	if err != nil {
		t.Fatalf("read heartbeat size at resume: %v", err)
	}
	atResume, err := strconv.ParseInt(strings.TrimSpace(string(raw)), 10, 64)
	if err != nil {
		t.Fatalf("parse heartbeat size %q: %v", raw, err)
	}
	time.Sleep(600 * time.Millisecond)
	if final := fileSize(t, beatFile); final != atResume {
		t.Errorf("heartbeat grew after the step resumed (%d -> %d bytes)", atResume, final)
	}

	if got := e.DBQueryInt(`SELECT COUNT(*) FROM agent_processes`); got != 0 {
		t.Errorf("agent_processes rows = %d, want 0", got)
	}
	log, err := os.ReadFile(e.DaemonLogPath())
	if err != nil {
		t.Fatalf("read daemon log: %v", err)
	}
	if !strings.Contains(string(log), "killed orphaned agent process group") {
		t.Errorf("daemon log lacks the reap line:\n%s", log)
	}
}
