//go:build e2e

package e2e

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
	"time"
)

const (
	continuationFirstLine = "The previous run of this step was interrupted before it finished."
	fullPromptMarker      = "FULL-PROMPT-MARKER"
)

var uuidRe = regexp.MustCompile(`^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`)

// headlessResumeYAML wires resumable.sh as a resumable headless agent; its
// resume_command marks resumed runs with E2E_RESUMED=1. maxResumes < 0 keeps
// the default.
func headlessResumeYAML(script, counterDir string, maxResumes int) string {
	maxLine := ""
	if maxResumes >= 0 {
		maxLine = fmt.Sprintf("\n  max_resumes: %d", maxResumes)
	}
	return fmt.Sprintf(`default_agent: resumable
agents:
  resumable:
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
  backoff_max: 2s%[3]s
workflows:
  - name: resumable
    steps:
      - name: implementing
        prompt: "Implement the task %[4]s"
`, script, counterDir, maxLine, fullPromptMarker)
}

// runFlakyResumable runs one task through resumable.sh (first run fails
// transiently) and returns its implementing calls.
func runFlakyResumable(t *testing.T, maxResumes int) (*Env, []StubCall) {
	t.Helper()
	e := setupE2E(t, "headless_resume")
	script := filepath.Join(repoRoot, "tests", "e2e", "testdata", "headless_resume", "resumable.sh")
	e.WriteSakusenYAML(headlessResumeYAML(script, t.TempDir(), maxResumes))

	e.MustSakusen("create", "--title", "resumable task", "resumable task")
	e.WaitStatus(1, "completed", 30*time.Second)

	calls := stepCalls(e, "implementing")
	if len(calls) != 2 {
		t.Fatalf("implementing calls = %d, want 2: %+v", len(calls), calls)
	}
	return e, calls
}

func stepCalls(e *Env, step string) []StubCall {
	var out []StubCall
	for _, c := range e.StubCalls("step") {
		if c.Step == step {
			out = append(out, c)
		}
	}
	return out
}

func callPrompt(t *testing.T, e *Env, n int) string {
	t.Helper()
	data, err := os.ReadFile(filepath.Join(e.PromptDir, fmt.Sprintf("prompt-1-implementing-%d.txt", n)))
	if err != nil {
		t.Fatalf("read prompt of call %d: %v", n, err)
	}
	return string(data)
}

func firstSessionID(t *testing.T, c StubCall) string {
	t.Helper()
	if _, ok := c.Env["E2E_RESUMED"]; ok {
		t.Errorf("first run has E2E_RESUMED set")
	}
	id := c.Env["SAKUSEN_SESSION_ID"]
	if !uuidRe.MatchString(id) {
		t.Fatalf("first run SAKUSEN_SESSION_ID = %q, want a UUID", id)
	}
	return id
}

// TestHeadlessResume_TransientRetryResumesSession: a transient failure's
// retry resumes the recorded session with the continuation prompt.
func TestHeadlessResume_TransientRetryResumesSession(t *testing.T) {
	e, calls := runFlakyResumable(t, -1)

	id := firstSessionID(t, calls[0])
	if got := calls[1].Env["E2E_RESUMED"]; got != "1" {
		t.Errorf("retry E2E_RESUMED = %q, want 1 (resume_command)", got)
	}
	if got := calls[1].Env["SAKUSEN_SESSION_ID"]; got != id {
		t.Errorf("retry SAKUSEN_SESSION_ID = %q, want %q", got, id)
	}

	if p := callPrompt(t, e, 1); !strings.Contains(p, fullPromptMarker) {
		t.Errorf("first prompt lacks %q:\n%s", fullPromptMarker, p)
	}
	p := callPrompt(t, e, 2)
	if !strings.Contains(p, continuationFirstLine) || strings.Contains(p, fullPromptMarker) {
		t.Errorf("resumed prompt is not the continuation prompt:\n%s", p)
	}

	if got := e.DBQueryString(`SELECT kind FROM chats WHERE task_id = 1 AND step_name = 'implementing'`); got != "headless" {
		t.Errorf("chats kind = %q, want headless", got)
	}
	if got := e.DBQueryInt(`SELECT resume_count FROM chats WHERE task_id = 1 AND step_name = 'implementing'`); got != 1 {
		t.Errorf("chats resume_count = %d, want 1", got)
	}
	if got := e.DBQueryString(`SELECT COALESCE(completed_at, '') FROM chats WHERE task_id = 1 AND step_name = 'implementing'`); got == "" {
		t.Errorf("chats completed_at not set")
	}

	taskLog, err := os.ReadFile(filepath.Join(e.ProjectDir, ".sakusen", "logs", "1", "task.log"))
	if err != nil {
		t.Fatalf("read task log: %v", err)
	}
	if !strings.Contains(string(taskLog), "resuming agent session (resume 1/3)") {
		t.Errorf("task.log lacks the resume line:\n%s", taskLog)
	}
}

// TestHeadlessResume_MaxResumesZeroStartsFresh: with max_resumes 0 the retry
// starts a new session with the full prompt.
func TestHeadlessResume_MaxResumesZeroStartsFresh(t *testing.T) {
	e, calls := runFlakyResumable(t, 0)

	id := firstSessionID(t, calls[0])
	if _, ok := calls[1].Env["E2E_RESUMED"]; ok {
		t.Errorf("retry ran resume_command despite max_resumes 0")
	}
	if got := calls[1].Env["SAKUSEN_SESSION_ID"]; !uuidRe.MatchString(got) || got == id {
		t.Errorf("retry SAKUSEN_SESSION_ID = %q, want a new UUID (first was %q)", got, id)
	}
	if p := callPrompt(t, e, 2); !strings.Contains(p, fullPromptMarker) {
		t.Errorf("fresh retry prompt lacks %q:\n%s", fullPromptMarker, p)
	}
}

// TestHeadlessResume_DaemonCrashResumesSession: a daemon killed mid-step
// resumes the step's recorded session on the next start.
func TestHeadlessResume_DaemonCrashResumesSession(t *testing.T) {
	e := startInterruptedTaskWith(t, func(stub string) string {
		return restartResumeYAML(stub, fmt.Sprintf("\n    resume_command: 'E2E_RESUMED=1 \"%s\"'", stub))
	})

	e.KillDaemon()
	e.waitDaemonExit(5 * time.Second)

	e.startDaemon()
	e.WaitDaemonReady(filepath.Join(e.XDGDir, "sakusen", "daemon.sock"), 5*time.Second)
	e.WaitStatus(1, "completed", 20*time.Second)

	for step, want := range map[string]int{"plan": 1, "finish": 1} {
		if n := len(stepCalls(e, step)); n != want {
			t.Errorf("stub calls for %s = %d, want %d", step, n, want)
		}
	}
	calls := stepCalls(e, "implement")
	if len(calls) != 2 {
		t.Fatalf("implement calls = %d, want 2: %+v", len(calls), calls)
	}
	id := firstSessionID(t, calls[0])
	if got := calls[1].Env["E2E_RESUMED"]; got != "1" {
		t.Errorf("re-run E2E_RESUMED = %q, want 1 (resume_command)", got)
	}
	if got := calls[1].Env["SAKUSEN_SESSION_ID"]; got != id {
		t.Errorf("re-run SAKUSEN_SESSION_ID = %q, want %q", got, id)
	}
	if p := e.CapturedPrompt(1, "implement"); !strings.Contains(p, continuationFirstLine) {
		t.Errorf("re-run implement prompt is not the continuation prompt:\n%s", p)
	}
}
