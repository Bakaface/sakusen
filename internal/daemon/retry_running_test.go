package daemon

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/agent"
	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/workflow"
)

const runningRetryTimeout = 20 * time.Second

type runningRetryFixture struct {
	s         *Server
	callsFile string
	exitFile  string
	a, b      *task.Task
}

// newRunningRetryFixture runs task A's headless step `inventory` through the
// real agent path, with B blocked on A. Every launch is appended to callsFile
// and blocks; the first one delays its exit on TERM, so a retry that does not
// wait for it would reset the task before it unwinds.
func newRunningRetryFixture(t *testing.T) *runningRetryFixture {
	t.Helper()
	if _, err := exec.LookPath("bash"); err != nil {
		t.Skip("bash not available")
	}
	s, _ := setupServerWithProject(t)
	s.manager.SetStateChangeCallback(s.onAgentStateChange)

	repoRoot := t.TempDir()
	proj, err := s.database.GetOrCreateProject(repoRoot)
	if err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	f := &runningRetryFixture{s: s, callsFile: filepath.Join(dir, "calls"), exitFile: filepath.Join(dir, "first-exited")}
	script := filepath.Join(dir, "agent.sh")
	body := fmt.Sprintf(`#!/usr/bin/env bash
if [[ ! -e %[1]q ]]; then trap 'sleep 0.3; touch %[2]q; exit 143' TERM; fi
echo launched >> %[1]q
sleep 60 &
wait $!
`, f.callsFile, f.exitFile)
	if err := os.WriteFile(script, []byte(body), 0755); err != nil {
		t.Fatal(err)
	}

	cfg := &config.Config{
		OnComplete: "none",
		Workflows: []config.WorkflowConfig{{
			Name: "scan",
			Steps: []config.StepConfig{
				{Name: "prep", Prompt: "prep"},
				{Name: "inventory", Prompt: "inventory"},
			},
		}},
		Agents: map[string]config.AgentConfig{"claude": {
			Mode:          "headless",
			Command:       fmt.Sprintf("%q", script),
			ResumeCommand: fmt.Sprintf("%q", script),
		}},
	}
	s.projectsMu.Lock()
	s.projects[proj.ID] = &projectContext{
		cfg:                     cfg,
		engine:                  workflow.NewEngine(cfg, s.database, s.notifier, repoRoot),
		repoRoot:                repoRoot,
		tracksFingerprint:       tracksFingerprint(repoRoot),
		globalConfigFingerprint: globalConfigFingerprint(),
		workflowsFingerprint:    workflowsFingerprint(repoRoot),
	}
	s.projectsMu.Unlock()

	create := func(title string) *task.Task {
		tk, err := s.database.CreateTaskWithPriority(proj.ID, title, "desc", strings.ToLower(title), "scan", "", "main", "", "", task.StatusPending, task.PriorityMedium, false, nil, nil)
		if err != nil {
			t.Fatal(err)
		}
		return tk
	}
	a, b := create("A"), create("B")
	if err := s.database.AddTaskDependency(b.ID, a.ID); err != nil {
		t.Fatal(err)
	}
	if err := s.database.CreateTaskStep(a.ID, "prep"); err != nil {
		t.Fatal(err)
	}
	prepCtx := "prepared"
	if err := s.database.CompleteTaskStep(a.ID, "prep", &prepCtx, 0); err != nil {
		t.Fatal(err)
	}
	if err := s.database.UpdateTaskStep(a.ID, 1, "inventory"); err != nil {
		t.Fatal(err)
	}
	f.a, f.b = a, b

	t.Cleanup(func() {
		if err := s.manager.StopAgentAndWait(fmt.Sprintf("%d", a.ID), runningRetryTimeout); err != nil {
			t.Errorf("stopping the last run: %v", err)
		}
	})

	claimed, err := s.database.GetTask(a.ID)
	if err != nil {
		t.Fatal(err)
	}
	if err := s.startTaskAgent(claimed); err != nil {
		t.Fatal(err)
	}
	f.waitForLaunches(t, 1)
	return f
}

// launches counts agent launches; the script appends before it blocks.
func (f *runningRetryFixture) launches(t *testing.T) int {
	t.Helper()
	data, err := os.ReadFile(f.callsFile)
	if os.IsNotExist(err) {
		return 0
	}
	if err != nil {
		t.Fatal(err)
	}
	return strings.Count(string(data), "\n")
}

func (f *runningRetryFixture) waitForLaunches(t *testing.T, want int) {
	t.Helper()
	deadline := time.Now().Add(runningRetryTimeout)
	for f.launches(t) < want {
		if time.Now().After(deadline) {
			t.Fatalf("launches = %d, want %d", f.launches(t), want)
		}
		time.Sleep(10 * time.Millisecond)
	}
}

func (f *runningRetryFixture) requireTask(t *testing.T, id int64, status task.Status) *task.Task {
	t.Helper()
	tk, err := f.s.database.GetTask(id)
	if err != nil {
		t.Fatal(err)
	}
	if tk.Status != status || tk.ErrorMessage != "" {
		t.Errorf("task #%d = {%s, error %q}, want {%s, no error}", id, tk.Status, tk.ErrorMessage, status)
	}
	return tk
}

var runningRetryPaths = []struct {
	name       string
	req        func(id int64) RetryTaskRequest
	wantCursor int
}{
	{"full", func(id int64) RetryTaskRequest { return RetryTaskRequest{TaskID: id} }, 0},
	{"per-step first step", func(id int64) RetryTaskRequest { return RetryTaskRequest{TaskID: id, StepName: "prep"} }, 0},
	{"per-step", func(id int64) RetryTaskRequest { return RetryTaskRequest{TaskID: id, StepName: "inventory"} }, 1},
	{"resume", func(id int64) RetryTaskRequest { return RetryTaskRequest{TaskID: id, Resume: true} }, 1},
}

func TestRetryDuringRunningHeadlessStep(t *testing.T) {
	for _, tt := range runningRetryPaths {
		t.Run(tt.name, func(t *testing.T) {
			f := newRunningRetryFixture(t)
			f.s.markEnginePaused(f.a.ID)

			requireRetryOK(t, retry(t, f.s, tt.req(f.a.ID)))

			if _, err := os.Stat(f.exitFile); err != nil {
				t.Errorf("retry returned before the cancelled run exited: %v", err)
			}
			if f.s.consumeEnginePaused(f.a.ID) {
				t.Error("the cancelled run's pause signal survived the retry")
			}
			if got := f.requireTask(t, f.a.ID, task.StatusPending); got.StepIndex != tt.wantCursor {
				t.Errorf("step_index = %d, want %d", got.StepIndex, tt.wantCursor)
			}
			f.requireTask(t, f.b.ID, task.StatusPending)

			f.s.checkPendingTasks()
			f.waitForLaunches(t, 2)
			f.requireTask(t, f.a.ID, task.StatusRunning)
			f.requireTask(t, f.b.ID, task.StatusPending)
		})
	}
}

func TestRetryStopTimeoutDoesNotReset(t *testing.T) {
	for _, tt := range runningRetryPaths {
		t.Run(tt.name, func(t *testing.T) {
			f := newRunningRetryFixture(t)
			f.s.retryStopWait = 20 * time.Millisecond

			requireRetryError(t, retry(t, f.s, tt.req(f.a.ID)), "still stopping")
			if got := f.requireTask(t, f.a.ID, task.StatusRunning); got.StepIndex != 1 {
				t.Errorf("step_index = %d, want the original cursor", got.StepIndex)
			}
			f.requireTask(t, f.b.ID, task.StatusPending)

			if err := f.s.manager.StopAgentAndWait(fmt.Sprintf("%d", f.a.ID), runningRetryTimeout); err != nil {
				t.Fatalf("waiting for the cancelled run: %v", err)
			}
			// The unwinding engine records its exit info on the row, so only
			// the status is asserted until the reset clears it.
			unwound, err := f.s.database.GetTask(f.a.ID)
			if err != nil {
				t.Fatal(err)
			}
			if unwound.Status != task.StatusRunning {
				t.Errorf("status after the late unwind = %s, want running", unwound.Status)
			}
			f.requireTask(t, f.b.ID, task.StatusPending)

			requireRetryOK(t, retry(t, f.s, tt.req(f.a.ID)))
			if got := f.requireTask(t, f.a.ID, task.StatusPending); got.StepIndex != tt.wantCursor {
				t.Errorf("step_index = %d, want %d", got.StepIndex, tt.wantCursor)
			}
			f.requireTask(t, f.b.ID, task.StatusPending)
		})
	}
}

func TestRetryKeepsBranchCompletedDuringUnwind(t *testing.T) {
	s, tk := newResumeTask(t, 2)
	started := make(chan struct{})
	_, err := s.manager.StartAgent(tk, t.TempDir(), func(ctx context.Context) error {
		close(started)
		<-ctx.Done()
		branchCtx := "reviewed"
		if err := s.database.CompleteTaskStep(tk.ID, "review-a", &branchCtx, 0); err != nil {
			t.Error(err)
		}
		return ctx.Err()
	})
	if err != nil {
		t.Fatal(err)
	}
	<-started

	requireRetryOK(t, retry(t, s, RetryTaskRequest{TaskID: tk.ID, StepName: "review"}))

	rows, err := s.database.GetTaskStepRows(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if row, ok := rows["review-a"]; !ok || row.Status != "completed" {
		t.Errorf("review-a row = %+v (present %v), want the completed row kept", row, ok)
	}
	if _, ok := rows["review-b"]; ok {
		t.Error("review-b row kept, want the unfinished branch reset")
	}
}

func TestRetryUnknownStepLeavesRunRunning(t *testing.T) {
	f := newRunningRetryFixture(t)

	requireRetryError(t, retry(t, f.s, RetryTaskRequest{TaskID: f.a.ID, StepName: "nope"}), `step "nope" not found`)

	f.requireTask(t, f.a.ID, task.StatusRunning)
	if !f.s.manager.IsTaskKnown(f.a.ID) {
		t.Error("rejected retry stopped the run")
	}
	a, ok := f.s.manager.GetAgentByTaskID(f.a.ID)
	if !ok || a.GetState() != agent.StateRunning {
		t.Errorf("agent found=%v, want it still running", ok)
		if ok {
			t.Errorf("agent state = %s", a.GetState())
		}
	}
	if got := f.launches(t); got != 1 {
		t.Errorf("launches = %d, want the first run untouched", got)
	}
}
