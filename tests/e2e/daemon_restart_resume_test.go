//go:build e2e

package e2e

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func restartResumeWorkflowYAML(stubPath string) string {
	return restartResumeYAML(stubPath, "")
}

// restartResumeYAML is restartResumeWorkflowYAML with agentExtra appended to
// the stub agent record.
func restartResumeYAML(stubPath, agentExtra string) string {
	return fmt.Sprintf(`default_agent: stub
agents:
  stub:
    mode: headless
    command: "%s"%s
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
workflows:
  - name: resume
    steps:
      - name: plan
        prompt: "Plan the task"
      - name: implement
        prompt: "Implement based on: {{steps.plan.context}}"
      - name: finish
        prompt: "Finish"
`, stubPath, agentExtra)
}

// startInterruptedTask creates a task and waits until its implement step's
// agent is running (blocked in the hook). Cleanup releases the blocked hook,
// which outlives a killed daemon.
func startInterruptedTask(t *testing.T) *Env {
	t.Helper()
	return startInterruptedTaskWith(t, restartResumeWorkflowYAML)
}

// startInterruptedTaskWith is startInterruptedTask with the config built by
// yaml from the stub path.
func startInterruptedTaskWith(t *testing.T, yaml func(stubPath string) string) *Env {
	t.Helper()
	e := setupE2E(t, "restart_resume")
	t.Cleanup(func() {
		_ = os.WriteFile(filepath.Join(e.PromptDir, "release"), nil, 0644)
	})
	e.WriteSakusenYAML(yaml(e.StubPath))
	e.MustSakusen("create", "--title", "restart resume", "restart resume task")
	e.WaitFile(filepath.Join(e.PromptDir, "implement.started"), 15*time.Second)
	return e
}

// waitDaemonExit waits for the current daemon process to exit.
func (e *Env) waitDaemonExit(d time.Duration) {
	e.t.Helper()
	done := make(chan struct{})
	go func() {
		_ = e.daemonCmd.Wait()
		close(done)
	}()
	select {
	case <-done:
	case <-time.After(d):
		e.logDaemonOutput(e.t)
		e.t.Fatalf("daemon did not exit within %s", d)
	}
}

// assertResumedAtImplement checks that the restarted task completed without
// re-running plan, and that the re-run implement still saw plan's context.
func assertResumedAtImplement(t *testing.T, e *Env) {
	t.Helper()
	e.WaitStatus(1, "completed", 20*time.Second)

	counts := map[string]int{}
	for _, c := range e.StubCalls("step") {
		counts[c.Step]++
	}
	want := map[string]int{"plan": 1, "implement": 2, "finish": 1}
	for step, n := range want {
		if counts[step] != n {
			t.Errorf("stub calls for %s = %d, want %d (all: %v)", step, counts[step], n, counts)
		}
	}
	if p := e.CapturedPrompt(1, "implement"); !strings.Contains(p, "PLAN-CONTEXT-MARKER") {
		t.Errorf("resumed implement prompt lacks plan's context:\n%s", p)
	}
	if msg := e.DBQueryString(`SELECT COALESCE(error_message, '') FROM tasks WHERE id = 1`); msg != "" {
		t.Errorf("error_message = %q, want empty", msg)
	}
}

// TestDaemonRestartResumesAtRunningStep: a graceful stop mid-step leaves the
// task pending at that step (never failed), and the next start resumes it
// there.
func TestDaemonRestartResumesAtRunningStep(t *testing.T) {
	e := startInterruptedTask(t)

	e.MustSakusen("daemon", "stop")
	e.waitDaemonExit(15 * time.Second)

	if got := e.DBQueryString(`SELECT status FROM tasks WHERE id = 1`); got != "pending" {
		t.Errorf("status after graceful stop = %q, want pending", got)
	}
	if got := e.DBQueryInt(`SELECT step_index FROM tasks WHERE id = 1`); got != 1 {
		t.Errorf("step_index after graceful stop = %d, want 1", got)
	}
	if got := e.DBQueryInt(`SELECT COUNT(*) FROM agent_processes`); got != 0 {
		t.Errorf("agent_processes rows after graceful stop = %d, want 0", got)
	}
	data, err := os.ReadFile(e.DaemonLogPath())
	if err != nil {
		t.Fatalf("read daemon log: %v", err)
	}
	if strings.Contains(string(data), "as failed (daemon shutdown)") {
		t.Errorf("daemon log shows the task failed by shutdown:\n%s", data)
	}

	e.startDaemon()
	e.WaitDaemonReady(filepath.Join(e.XDGDir, "sakusen", "daemon.sock"), 5*time.Second)
	assertResumedAtImplement(t, e)
}

// TestDaemonCrashResumesAtRunningStep: a daemon killed mid-step is recovered
// on the next start at the step that was running.
func TestDaemonCrashResumesAtRunningStep(t *testing.T) {
	e := startInterruptedTask(t)

	e.KillDaemon()
	e.waitDaemonExit(5 * time.Second)

	e.startDaemon()
	e.WaitDaemonReady(filepath.Join(e.XDGDir, "sakusen", "daemon.sock"), 5*time.Second)
	assertResumedAtImplement(t, e)
}
