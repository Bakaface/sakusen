//go:build e2e

package e2e

import (
	"fmt"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/daemon"
)

const dynamicResumeYAML = `steps:
  - name: plan
    prompt: "Plan the task"
  - name: implement
    prompt: "Implement based on: {{steps.plan.context}}"
  - name: finish
    prompt: "Finish"
`

// stubProjectYAML has no workflows of its own: only the dynamic definition can
// supply the steps.
func stubProjectYAML(stubPath string) string {
	return fmt.Sprintf(`default_agent: stub
agents:
  stub:
    mode: headless
    command: "%s"
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
`, stubPath)
}

func assertDynamicCopy(t *testing.T, e *Env, id int64, want string) {
	t.Helper()
	got, err := os.ReadFile(filepath.Join(e.ProjectDir, ".sakusen", "logs", fmt.Sprint(id), "workflow.yml"))
	if err != nil {
		t.Fatalf("read debug copy: %v", err)
	}
	if string(got) != want {
		t.Errorf("workflow.yml = %q, want %q", got, want)
	}
}

func TestDynamicWorkflowSurvivesRestartWhilePending(t *testing.T) {
	e := setupE2E(t, "restart_resume")
	e.WriteSakusenYAML(stubProjectYAML(e.StubPath))
	// A prior "started" marker makes the implement hook return at once.
	if err := os.WriteFile(filepath.Join(e.PromptDir, "implement.started"), nil, 0644); err != nil {
		t.Fatal(err)
	}

	notBefore := time.Now().Add(3 * time.Second)
	info := e.CreateDynamicTask(daemon.CreateTaskRequest{Title: "pending", Input: "go", WorkflowYAML: dynamicResumeYAML, NotBefore: &notBefore})
	e.WaitStatus(info.ID, "pending", 5*time.Second)

	e.RestartDaemon()

	e.WaitStatus(info.ID, "completed", 30*time.Second)
	assertDynamicCopy(t, e, info.ID, dynamicResumeYAML)
}

func TestDynamicWorkflowSurvivesRestartMidRun(t *testing.T) {
	e := setupE2E(t, "restart_resume")
	t.Cleanup(func() {
		_ = os.WriteFile(filepath.Join(e.PromptDir, "release"), nil, 0644)
	})
	e.WriteSakusenYAML(stubProjectYAML(e.StubPath))

	info := e.CreateDynamicTask(daemon.CreateTaskRequest{Title: "mid run", Input: "go", WorkflowYAML: dynamicResumeYAML})
	e.WaitFile(filepath.Join(e.PromptDir, "implement.started"), 15*time.Second)

	e.KillDaemon()
	e.waitDaemonExit(5 * time.Second)
	e.startDaemon()
	e.WaitDaemonReady(filepath.Join(e.XDGDir, "sakusen", "daemon.sock"), 5*time.Second)

	assertResumedAtImplement(t, e)
	assertDynamicCopy(t, e, info.ID, dynamicResumeYAML)
}

func TestDynamicWorkflowRetryAfterFailureAndRestart(t *testing.T) {
	e := setupE2E(t, "failure_retry")
	failScript := filepath.Join(repoRoot, "tests", "e2e", "testdata", "failure_retry", "fail.sh")
	e.WriteSakusenYAML(stubProjectYAML(failScript))

	const yaml = "steps:\n  - name: implementing\n    prompt: \"Implement the task\"\n"
	info := e.CreateDynamicTask(daemon.CreateTaskRequest{Title: "failing", Input: "go", WorkflowYAML: yaml})
	e.WaitStatus(info.ID, "failed", 10*time.Second)

	e.SwapResponses("success")
	t.Cleanup(func() { _ = os.Remove(filepath.Join(e.ResponsesDir, ".current-subdir")) })
	e.WriteSakusenYAML(stubProjectYAML(e.StubPath))
	// The restart empties the context cache, so the retry cannot lean on it.
	e.RestartDaemon()

	e.MustSakusen("retry", fmt.Sprint(info.ID))
	e.WaitStatus(info.ID, "completed", 15*time.Second)
}

func TestDynamicWorkflowHumanStep(t *testing.T) {
	e := setupE2E(t, "human_gate")
	e.WriteSakusenYAML(stubProjectYAML(e.StubPath))

	const yaml = "steps:\n  - name: implementing\n    prompt: \"Implement the task\"\n  - name: approve\n    human: true\n    prompt: \"Human review step\"\n"
	info := e.CreateDynamicTask(daemon.CreateTaskRequest{Title: "human", Input: "go", WorkflowYAML: yaml})

	e.WaitStatus(info.ID, "awaiting-approval", 10*time.Second)
	e.MustSakusen("continue", fmt.Sprint(info.ID))
	e.WaitStatus(info.ID, "completed", 10*time.Second)
}

func TestDynamicWorkflowEditedBeforeStart(t *testing.T) {
	e := setupE2E(t, "happy_path")
	e.WriteSakusenYAML(stubProjectYAML(e.StubPath))

	const edited = "steps:\n  - name: implementing\n    prompt: \"Edited prompt\"\n"
	notBefore := time.Now().Add(time.Hour)
	info := e.CreateDynamicTask(daemon.CreateTaskRequest{Title: "editable", Input: "go", WorkflowYAML: dynamicResumeYAML, NotBefore: &notBefore})
	e.WaitStatus(info.ID, "pending", 3*time.Second)

	e.UpdateDynamicWorkflow(info.ID, edited)
	if got := e.StoredDynamicWorkflow(info.ID); got != edited {
		t.Errorf("stored workflow = %q, want %q", got, edited)
	}
	e.ClearNotBefore(info.ID)

	e.WaitStatus(info.ID, "completed", 30*time.Second)
	assertDynamicCopy(t, e, info.ID, edited)
	if _, err := os.Stat(filepath.Join(e.PromptDir, fmt.Sprintf("prompt-%d-implementing.txt", info.ID))); err != nil {
		t.Errorf("edited step did not run: %v", err)
	}
	if _, err := os.Stat(filepath.Join(e.PromptDir, fmt.Sprintf("prompt-%d-plan.txt", info.ID))); !os.IsNotExist(err) {
		t.Errorf("replaced step ran: %v", err)
	}
}
