//go:build e2e

package e2e

import (
	"fmt"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func transientRetryYAML(script, counterDir, mode string, maxAttempts int) string {
	maxLine := ""
	if maxAttempts > 0 {
		maxLine = fmt.Sprintf("\n  max_attempts: %d", maxAttempts)
	}
	return fmt.Sprintf(`default_agent: flaky
agents:
  flaky:
    mode: headless
    command: "%s"
    env:
      E2E_COUNTER_DIR: "%s"
      E2E_FLAKY_MODE: "%s"
      E2E_FLAKY_FAIL_TASK: "1"
poll_interval: 100ms
max_workers: 1
git:
  base_branch: main
retry:
  backoff_min: 1s
  backoff_max: 2s%s
workflows:
  - name: flaky
    steps:
      - name: implementing
        prompt: "Implement the task"
`, script, counterDir, mode, maxLine)
}

// createDependentPair creates task 1 and task 2 (blocked by task 1). Both are
// held back with --not-before so neither can be claimed before the
// dependency exists.
func createDependentPair(e *Env) {
	e.t.Helper()
	hold := time.Now().Add(3 * time.Second).Format(time.RFC3339)
	e.MustSakusen("create", "--title", "flaky task", "--not-before", hold, "flaky task")
	e.MustSakusen("create", "--title", "dependent task", "--not-before", hold, "dependent task")
	e.MustSakusen("depends-on", "add", "2", "1")
}

func taskJSONField(m map[string]any, key string) string {
	switch v := m[key].(type) {
	case string:
		return v
	case nil:
		return ""
	default:
		return fmt.Sprintf("%v", v)
	}
}

// TestTransientRetry_RetriesAndCompletes verifies that an API overload error
// requeues the task at its step with a backoff instead of failing it (and its
// dependent), and that the retried run completes both tasks.
func TestTransientRetry_RetriesAndCompletes(t *testing.T) {
	e := setupE2E(t, "transient_retry")
	script := filepath.Join(repoRoot, "tests", "e2e", "testdata", "transient_retry", "flaky.sh")
	e.WriteSakusenYAML(transientRetryYAML(script, t.TempDir(), "once", 0))

	createDependentPair(e)

	var errMsg string
	e.Eventually(15*time.Second, "task 1 requeued for retry", func() bool {
		m, err := e.SakusenJSON("tasks", "1")
		if err != nil {
			return false
		}
		if taskJSONField(m, "status") != "pending" || taskJSONField(m, "step_attempts") != "1" {
			return false
		}
		if taskJSONField(m, "not_before") == "" {
			t.Fatalf("task 1 requeued without not_before")
		}
		errMsg = taskJSONField(m, "error_message")
		return true
	})
	if s := e.TaskStatus(2); s != "pending" {
		t.Errorf("dependent task status during backoff = %q, want pending", s)
	}
	for _, want := range []string{`transient failure in step "implementing" (attempt 1/5)`, "retrying at"} {
		if !strings.Contains(errMsg, want) {
			t.Errorf("error_message = %q, want it to contain %q", errMsg, want)
		}
	}

	e.WaitStatus(1, "completed", 30*time.Second)
	e.WaitStatus(2, "completed", 30*time.Second)

	if got := e.TaskField(1, "step_attempts"); got != "" && got != "0" {
		t.Errorf("step_attempts after success = %q, want reset", got)
	}
}

// TestTransientRetry_GivesUpAtCap verifies that a transient failure that keeps
// recurring fails the task once max_attempts is reached and cascades the
// failure to its dependent.
func TestTransientRetry_GivesUpAtCap(t *testing.T) {
	e := setupE2E(t, "transient_retry")
	script := filepath.Join(repoRoot, "tests", "e2e", "testdata", "transient_retry", "flaky.sh")
	e.WriteSakusenYAML(transientRetryYAML(script, t.TempDir(), "always", 2))

	createDependentPair(e)

	e.WaitStatus(1, "failed", 30*time.Second)
	if errMsg := e.TaskField(1, "error_message"); !strings.Contains(errMsg, "giving up after 2 attempts") {
		t.Errorf("error_message = %q, want it to contain %q", errMsg, "giving up after 2 attempts")
	}

	e.WaitStatus(2, "failed", 15*time.Second)
}
