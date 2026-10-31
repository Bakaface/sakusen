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

// supervisionYAML wires stall.sh as a resumable headless agent; stepExtra
// and retryExtra are appended to the step and the retry block.
func supervisionYAML(script, counterDir, stepExtra, retryExtra string) string {
	return fmt.Sprintf(`default_agent: stall
agents:
  stall:
    mode: headless
    command: "%[1]s"
    resume_command: 'E2E_RESUMED=1 "%[1]s"'
    env:
      E2E_COUNTER_DIR: "%[2]s"
poll_interval: 100ms
max_workers: 1
git:
  base_branch: main
retry:
  backoff_min: 1s
  backoff_max: 2s%[4]s
workflows:
  - name: stall
    steps:
      - name: implementing
        prompt: "Implement the task"%[3]s
`, script, counterDir, stepExtra, retryExtra)
}

func setupSupervision(t *testing.T, stepExtra, retryExtra string) *Env {
	t.Helper()
	e := setupE2E(t, "supervision")
	script := filepath.Join(repoRoot, "tests", "e2e", "testdata", "supervision", "stall.sh")
	e.WriteSakusenYAML(supervisionYAML(script, t.TempDir(), stepExtra, retryExtra))
	e.MustSakusen("create", "--title", "stalling task", "stalling task")
	return e
}

func readTaskLog(t *testing.T, e *Env) string {
	t.Helper()
	data, err := os.ReadFile(filepath.Join(e.ProjectDir, ".sakusen", "logs", "1", "task.log"))
	if err != nil {
		t.Fatalf("read task log: %v", err)
	}
	return string(data)
}

// TestIdleTimeoutRetriesAndResumes: a silent agent is stopped by its idle
// timeout, retried as a transient failure, and the retry resumes its session.
func TestIdleTimeoutRetriesAndResumes(t *testing.T) {
	e := setupSupervision(t, "\n        idle_timeout: 2s", "")
	e.WaitStatus(1, "completed", 45*time.Second)

	calls := stepCalls(e, "implementing")
	if len(calls) != 2 {
		t.Fatalf("implementing calls = %d, want 2: %+v", len(calls), calls)
	}
	id := firstSessionID(t, calls[0])
	if got := calls[1].Env["E2E_RESUMED"]; got != "1" {
		t.Errorf("retry E2E_RESUMED = %q, want 1 (resume_command)", got)
	}
	if got := calls[1].Env["SAKUSEN_SESSION_ID"]; got != id {
		t.Errorf("retry SAKUSEN_SESSION_ID = %q, want %q", got, id)
	}
	if l := readTaskLog(t, e); !strings.Contains(l, "idle timeout") {
		t.Errorf("task log lacks the idle timeout:\n%s", l)
	}
}

// TestWallClockTimeoutRetries: a step stopped by its wall-clock timeout is
// retried up to retry.max_timeouts.
func TestWallClockTimeoutRetries(t *testing.T) {
	const stepExtra = "\n        timeout: 3s\n        idle_timeout: 0"

	t.Run("retries and completes", func(t *testing.T) {
		e := setupSupervision(t, stepExtra, "")
		e.WaitStatus(1, "completed", 45*time.Second)

		if calls := stepCalls(e, "implementing"); len(calls) != 2 {
			t.Fatalf("implementing calls = %d, want 2: %+v", len(calls), calls)
		}
		if got := e.DBQueryInt(`SELECT step_attempts FROM tasks WHERE id = 1`); got != 0 {
			t.Errorf("step_attempts = %d, want 0", got)
		}
	})

	t.Run("max_timeouts 0 fails", func(t *testing.T) {
		e := setupSupervision(t, stepExtra, "\n  max_timeouts: 0")
		e.WaitStatus(1, "failed", 30*time.Second)

		if errMsg := e.TaskField(1, "error_message"); !strings.Contains(errMsg, "timed out") {
			t.Errorf("error_message = %q, want it to contain %q", errMsg, "timed out")
		}
		if calls := stepCalls(e, "implementing"); len(calls) != 1 {
			t.Errorf("implementing calls = %d, want 1", len(calls))
		}
	})
}
