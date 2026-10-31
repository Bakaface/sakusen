package daemon

import (
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/task"
)

// seedTimeouts records n prior timeout retries of the fixture's task A and
// leaves it running with class timeout.
func (f *retryFixture) seedTimeouts(t *testing.T, n int) {
	t.Helper()
	for range n {
		if _, err := f.s.database.ScheduleTimeoutRetry(f.a.ID, f.now, "seed"); err != nil {
			t.Fatal(err)
		}
		if err := f.s.database.TransitionTaskStatus(f.a.ID, task.StatusPending, task.StatusRunning); err != nil {
			t.Fatal(err)
		}
	}
	if err := f.s.database.SetTaskLastFailureClass(f.a.ID, "timeout"); err != nil {
		t.Fatal(err)
	}
}

func TestRetrySchedulingTimeouts(t *testing.T) {
	const idleErr = "step \"build\" failed: no agent output for 2s: idle timeout"
	const timeoutErr = "step \"build\" failed: step timed out after 3s: context deadline exceeded"
	one := config.DefaultRetryMaxTimeouts
	defaultTimeouts := &config.RetryConfig{MaxTimeouts: &one}

	t.Run("idle timeout requeues as transient", func(t *testing.T) {
		f := newRetryFixture(t, nil, 0, "transient")
		f.fail(t, idleErr)

		got := f.assertRequeued(t, f.now.Add(10*time.Second), 1)
		if got.TimeoutAttempts != 0 {
			t.Errorf("timeout_attempts = %d, want 0", got.TimeoutAttempts)
		}
		if !strings.Contains(got.ErrorMessage, "idle timeout") {
			t.Errorf("error_message = %q, want the idle timeout reason", got.ErrorMessage)
		}
	})

	t.Run("idle timeout at cap gives up", func(t *testing.T) {
		f := newRetryFixture(t, nil, 2, "transient")
		f.fail(t, idleErr)

		got := f.assertFailed(t)
		if !strings.HasSuffix(got.ErrorMessage, "; giving up after 3 attempts") {
			t.Errorf("error_message = %q, want the give-up suffix", got.ErrorMessage)
		}
	})

	t.Run("first timeout requeues without counting a step attempt", func(t *testing.T) {
		f := newRetryFixture(t, defaultTimeouts, 1, "timeout")
		f.fail(t, timeoutErr)

		got := f.assertRequeued(t, f.now.Add(10*time.Second), 1)
		if got.TimeoutAttempts != 1 {
			t.Errorf("timeout_attempts = %d, want 1", got.TimeoutAttempts)
		}
		if got.LastFailureClass != "timeout" {
			t.Errorf("last_failure_class = %q, want timeout", got.LastFailureClass)
		}
		if !strings.HasPrefix(got.ErrorMessage, `timeout in step "build" (attempt 1/2): `) {
			t.Errorf("error_message = %q", got.ErrorMessage)
		}
		if l := f.taskLog(t); !strings.Contains(l, `Step "build" failed (timeout, attempt 1/2): `) || !strings.Contains(l, "; retrying at ") {
			t.Errorf("task log = %q, want the retry line", l)
		}
	})

	t.Run("second timeout fails under the default max_timeouts", func(t *testing.T) {
		f := newRetryFixture(t, defaultTimeouts, 0, "timeout")
		f.seedTimeouts(t, 1)
		f.fail(t, timeoutErr)

		got := f.assertFailed(t)
		if !strings.Contains(got.ErrorMessage, "timed out") {
			t.Errorf("error_message = %q, want it to say timed out", got.ErrorMessage)
		}
		if l := f.taskLog(t); !strings.Contains(l, `Step "build" failed (timeout, attempt 2/2): `) || !strings.Contains(l, "; giving up\n") {
			t.Errorf("task log = %q, want the give-up line", l)
		}
	})

	t.Run("max_timeouts 0 fails at once", func(t *testing.T) {
		zero := 0
		f := newRetryFixture(t, &config.RetryConfig{MaxTimeouts: &zero}, 0, "timeout")
		f.fail(t, timeoutErr)

		got := f.assertFailed(t)
		if !strings.HasSuffix(got.ErrorMessage, "; timed out") {
			t.Errorf("error_message = %q, want the timed out suffix", got.ErrorMessage)
		}
	})
}
