//go:build e2e

package e2e

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/daemon"
)

const editBaseYAML = `steps:
  - name: implement
    prompt: "Implement"
  - name: finish
    prompt: "Finish"
`

const editTailYAML = `steps:
  - name: implement
    prompt: "Implement"
  - name: extra
    agent: stub:fast:deep
    prompt: "Extra"
`

func promptPath(e *Env, id int64, step string) string {
	return filepath.Join(e.PromptDir, fmt.Sprintf("prompt-%d-%s.txt", id, step))
}

func stepRan(e *Env, id int64, step string) bool {
	_, err := os.Stat(promptPath(e, id, step))
	return err == nil
}

func startHeldTask(t *testing.T, e *Env, yaml string) int64 {
	t.Helper()
	info := e.CreateDynamicTask(daemon.CreateTaskRequest{Title: "edit", Input: "go", WorkflowYAML: yaml})
	e.WaitFile(filepath.Join(e.PromptDir, fmt.Sprintf("implement-%d.started", info.ID)), 15*time.Second)
	return info.ID
}

func release(t *testing.T, e *Env, id int64) {
	t.Helper()
	if err := os.WriteFile(filepath.Join(e.PromptDir, fmt.Sprintf("release-%d", id)), nil, 0644); err != nil {
		t.Fatal(err)
	}
}

func countStepCalls(e *Env, step string) int {
	n := 0
	for _, c := range e.StubCalls("step") {
		if c.Step == step {
			n++
		}
	}
	return n
}

func setupEdit(t *testing.T) *Env {
	t.Helper()
	e := setupE2E(t, "dynamic_edit")
	e.WriteSakusenYAML(fmt.Sprintf(`default_agent: stub
agents:
  stub:
    mode: headless
    command: "%s"
    variants:
      fast:
        env: {E2E_FAST: "1"}
      deep:
        env: {E2E_DEEP: "1"}
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
`, e.StubPath))
	return e
}

func TestDynamicEditLaterStepsWhileRunning(t *testing.T) {
	e := setupEdit(t)
	id := startHeldTask(t, e, editBaseYAML)

	e.UpdateDynamicWorkflow(id, editTailYAML)
	release(t, e, id)

	e.WaitStatus(id, "completed", 30*time.Second)
	pids, err := os.ReadFile(filepath.Join(e.PromptDir, fmt.Sprintf("implement-%d.pid", id)))
	if err != nil {
		t.Fatal(err)
	}
	if n := len(strings.Fields(string(pids))); n != 1 {
		t.Errorf("implement started %d times: %q", n, pids)
	}
	if got := countStepCalls(e, "implement"); got != 1 {
		t.Errorf("implement calls = %d", got)
	}
	if !stepRan(e, id, "extra") {
		t.Error("the added step did not run")
	}
	if stepRan(e, id, "finish") {
		t.Error("the removed step ran")
	}
	assertDynamicCopy(t, e, id, editTailYAML)
}

func TestDynamicEditInsideLoop(t *testing.T) {
	e := setupEdit(t)
	const loopYAML = `steps:
  - name: implement
    prompt: "Implement"
  - name: review
    prompt: "Review"
    loop: {goto: implement, max_iterations: 1}
  - name: finish
    prompt: "Finish"
`
	id := startHeldTask(t, e, loopYAML)

	violating := strings.Replace(loopYAML, `prompt: "Review"`, `prompt: "Edited"`, 1)
	err := e.TryUpdateDynamicWorkflow(id, violating)
	if err == nil || !strings.Contains(err.Error(), `step "review" at position 2 is frozen`) {
		t.Fatalf("loop edit error = %v", err)
	}
	afterLoop := strings.Replace(loopYAML, "- name: finish", "- name: wrapup", 1)
	e.UpdateDynamicWorkflow(id, afterLoop)
	release(t, e, id)

	e.WaitStatus(id, "completed", 30*time.Second)
	if got := countStepCalls(e, "implement"); got != 2 {
		t.Errorf("implement calls = %d, want 2 (one loop-back)", got)
	}
	if !stepRan(e, id, "wrapup") || stepRan(e, id, "finish") {
		t.Errorf("wrapup ran = %v, finish ran = %v", stepRan(e, id, "wrapup"), stepRan(e, id, "finish"))
	}
}

func TestDynamicEditDuringRetryBackoff(t *testing.T) {
	e := setupE2E(t, "transient_retry")
	script := filepath.Join(repoRoot, "tests", "e2e", "testdata", "transient_retry", "flaky.sh")
	e.WriteSakusenYAML(fmt.Sprintf(`default_agent: flaky
agents:
  flaky:
    mode: headless
    command: "%s"
    env:
      E2E_COUNTER_DIR: "%s"
      E2E_FLAKY_MODE: "once"
      E2E_FLAKY_FAIL_TASK: "1"
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
retry:
  backoff_min: 5m
  backoff_max: 10m
`, script, t.TempDir()))

	const original = "steps:\n  - name: implementing\n    prompt: \"Implement\"\n  - name: later\n    prompt: \"Later\"\n"
	info := e.CreateDynamicTask(daemon.CreateTaskRequest{Title: "retry", Input: "go", WorkflowYAML: original})
	e.Eventually(15*time.Second, "requeued for retry", func() bool {
		return e.TaskStatus(info.ID) == "pending" && e.DBQueryInt("SELECT step_attempts FROM tasks WHERE id = ?", info.ID) > 0
	})

	changedCurrent := strings.Replace(original, `"Implement"`, `"Edited"`, 1)
	if err := e.TryUpdateDynamicWorkflow(info.ID, changedCurrent); err == nil || !strings.Contains(err.Error(), "is frozen") {
		t.Fatalf("frozen edit error = %v", err)
	}
	e.UpdateDynamicWorkflow(info.ID, strings.Replace(original, "- name: later", "- name: replacement", 1))
	e.ClearNotBefore(info.ID)

	e.WaitStatus(info.ID, "completed", 15*time.Second)
	if got := countStepCalls(e, "replacement"); got != 1 {
		t.Errorf("replacement calls = %d", got)
	}
	if got := countStepCalls(e, "later"); got != 0 {
		t.Errorf("later calls = %d", got)
	}
}

func TestDynamicEditRemovesRemainingSteps(t *testing.T) {
	e := setupEdit(t)
	id := startHeldTask(t, e, editBaseYAML)

	e.UpdateDynamicWorkflow(id, "steps:\n  - name: implement\n    prompt: \"Implement\"\n")
	release(t, e, id)

	e.WaitStatus(id, "completed", 30*time.Second)
	if stepRan(e, id, "finish") {
		t.Error("the removed step ran")
	}
	e.AssertMergedFor(id)
}

func TestDynamicEditRacingStepAdvance(t *testing.T) {
	e := setupEdit(t)
	for run := range 6 {
		id := startHeldTask(t, e, editBaseYAML)

		release(t, e, id)
		// The hook polls for the release every 50ms, so these straddle the
		// step boundary. The exact interleaving is covered by the store tests.
		time.Sleep(time.Duration(run) * 15 * time.Millisecond)
		editErr := e.TryUpdateDynamicWorkflow(id, editTailYAML)

		e.WaitStatus(id, "completed", 30*time.Second)
		extra, finish := stepRan(e, id, "extra"), stepRan(e, id, "finish")
		t.Logf("run %d: edit error = %v", run, editErr)
		switch {
		case editErr == nil && (!extra || finish):
			t.Errorf("run %d: accepted edit, but extra=%v finish=%v", run, extra, finish)
		case editErr != nil && (extra || !finish):
			t.Errorf("run %d: rejected edit (%v), but extra=%v finish=%v", run, editErr, extra, finish)
		}
	}
}

func TestDynamicEditAppendAtLastGate(t *testing.T) {
	e := setupEdit(t)
	const gated = "steps:\n  - name: approve\n    human: true\n    prompt: \"Approve\"\n"
	info := e.CreateDynamicTask(daemon.CreateTaskRequest{Title: "gate", Input: "go", WorkflowYAML: gated})
	e.WaitStatus(info.ID, "awaiting-approval", 15*time.Second)

	e.UpdateDynamicWorkflow(info.ID, gated+"  - name: appended\n    prompt: \"Appended\"\n")
	e.MustSakusen("continue", fmt.Sprint(info.ID))

	e.WaitStatus(info.ID, "completed", 30*time.Second)
	if !stepRan(e, info.ID, "appended") {
		t.Error("the step appended at the gate did not run")
	}
}
