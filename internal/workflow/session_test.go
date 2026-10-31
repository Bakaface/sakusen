package workflow

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

const secretMarker = "s3cr3t-env-marker"

func sessionWorkflow() config.WorkflowConfig {
	return config.WorkflowConfig{
		Name:  "default",
		Steps: []config.StepConfig{{Name: "impl", Prompt: "implement the thing"}},
	}
}

// newSessionTestEngine is newFakeRunnerTestEngine with a resumable headless
// "claude" agent.
func newSessionTestEngine(t *testing.T, wf config.WorkflowConfig) (*Engine, *task.Task, *fakeAgentRunner, *db.DB) {
	t.Helper()
	engine, tk, runner, database := newFakeRunnerTestEngine(t, wf)
	engine.cfg.full.Agents["claude"] = config.AgentConfig{
		Command:       "fresh-cmd",
		ResumeCommand: "resume-cmd",
		Env:           map[string]string{"AGENT_TOKEN": secretMarker},
	}
	return engine, tk, runner, database
}

func headlessChat(t *testing.T, database *db.DB, taskID int64, step string) *db.Chat {
	t.Helper()
	c, err := database.GetHeadlessChat(taskID, step)
	if err != nil {
		t.Fatalf("GetHeadlessChat: %v", err)
	}
	return c
}

func seedHeadlessChat(t *testing.T, database *db.DB, taskID int64, step, id string, resumes int, completed bool) {
	t.Helper()
	if err := database.RecordHeadlessSession(taskID, step, id); err != nil {
		t.Fatal(err)
	}
	for i := 0; i < resumes; i++ {
		if err := database.IncrementChatResumeCount(taskID, step); err != nil {
			t.Fatal(err)
		}
	}
	if completed {
		if err := database.MarkChatCompleted(taskID, step); err != nil {
			t.Fatal(err)
		}
	}
}

func readLog(t *testing.T, path string) string {
	t.Helper()
	b, err := os.ReadFile(path)
	if err != nil && !os.IsNotExist(err) {
		t.Fatal(err)
	}
	return string(b)
}

func TestHeadlessSessionFreshRecordsBeforeLaunch(t *testing.T) {
	engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
	var inside *db.Chat
	runner.script("impl", fakeAgentResult{resultText: "ok", onRun: func(rt *task.Task) {
		inside, _ = database.GetHeadlessChat(rt.ID, "impl")
	}})
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}

	call := runner.callsFor("impl")[0]
	id := call.env["SAKUSEN_SESSION_ID"]
	if _, err := uuid.Parse(id); err != nil {
		t.Fatalf("SAKUSEN_SESSION_ID = %q, want a UUID", id)
	}
	if inside == nil || inside.SessionID != id {
		t.Fatalf("row inside the run = %+v, want session %q recorded before launch", inside, id)
	}
	if call.agent.Command != "fresh-cmd" || call.prompt != "implement the thing" {
		t.Errorf("fresh call = %q / %q, want fresh-cmd with the full prompt", call.agent.Command, call.prompt)
	}

	// A second fresh run (the first completed) gets a new id.
	tk.StepIndex = 0
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("second RunTask: %v", err)
	}
	calls := runner.callsFor("impl")
	if len(calls) != 2 || calls[1].env["SAKUSEN_SESSION_ID"] == id {
		t.Errorf("second fresh run reused session id %q", id)
	}
}

func TestHeadlessSessionNonResumableAgentRecordsNothing(t *testing.T) {
	engine, tk, runner, database := newFakeRunnerTestEngine(t, sessionWorkflow())
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	if _, ok := runner.callsFor("impl")[0].env["SAKUSEN_SESSION_ID"]; ok {
		t.Error("SAKUSEN_SESSION_ID set for an agent without resume_command")
	}
	if c := headlessChat(t, database, tk.ID, "impl"); c != nil {
		t.Errorf("chat row recorded for a non-resumable agent: %+v", c)
	}
	if log := readLog(t, ProjectLogPath(engine.dataDir, tk.ID)); strings.Contains(log, "agent session") {
		t.Errorf("session line logged for a non-resumable agent:\n%s", log)
	}
}

// writeRawResult writes a one-line raw stream holding a "type":"result"
// event where runHeadlessAgent would point SAKUSEN_RAW_STREAM for step.
func writeRawResult(t *testing.T, engine *Engine, taskID int64, step string, isError bool, result string) {
	t.Helper()
	path := rawStreamFileFor(engine.dataDir, taskID, step, headlessSpawn{})
	if err := os.MkdirAll(filepath.Dir(path), 0755); err != nil {
		t.Fatal(err)
	}
	line := `{"type":"result","is_error":` + map[bool]string{true: "true", false: "false"}[isError] + `,"result":"` + result + `"}` + "\n"
	if err := os.WriteFile(path, []byte(line), 0644); err != nil {
		t.Fatal(err)
	}
}

// clearRawResult removes the raw stream, as runHeadlessAgent does at the
// start of every run.
func clearRawResult(engine *Engine, taskID int64, step string) {
	_ = os.Remove(rawStreamFileFor(engine.dataDir, taskID, step, headlessSpawn{}))
}

func TestContinuationPromptContent(t *testing.T) {
	lower := strings.ToLower(continuationPrompt)
	for _, want := range []string{"interrupted", "continue the step from where you left off", "git status", "git diff", "final result", "wip(sakusen)", "git log"} {
		if !strings.Contains(lower, want) {
			t.Errorf("continuation prompt lacks %q:\n%s", want, continuationPrompt)
		}
	}
	if strings.Contains(continuationPrompt, "{{") {
		t.Errorf("continuation prompt carries a template placeholder:\n%s", continuationPrompt)
	}
}

func TestHeadlessSessionResumesOpenRow(t *testing.T) {
	engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
	id := uuid.NewString()
	seedHeadlessChat(t, database, tk.ID, "impl", id, 0, false)
	var inside *db.Chat
	runner.script("impl", fakeAgentResult{resultText: "ok", onRun: func(rt *task.Task) {
		inside, _ = database.GetHeadlessChat(rt.ID, "impl")
	}})

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	if inside == nil || inside.ResumeCount != 1 {
		t.Errorf("row inside the resume = %+v, want resume_count 1 before launch", inside)
	}
	calls := runner.callsFor("impl")
	if len(calls) != 1 {
		t.Fatalf("calls = %d, want 1", len(calls))
	}
	c := calls[0]
	if c.agent.Command != "resume-cmd" || c.prompt != continuationPrompt || c.env["SAKUSEN_SESSION_ID"] != id {
		t.Errorf("resume call = %q / %q / %q, want resume-cmd, continuation prompt, %q",
			c.agent.Command, c.prompt, c.env["SAKUSEN_SESSION_ID"], id)
	}
	if strings.Contains(c.prompt, "implement the thing") {
		t.Errorf("resume prompt carries the step prompt:\n%s", c.prompt)
	}
	row := headlessChat(t, database, tk.ID, "impl")
	if row.ResumeCount != 1 || row.SessionID != id || row.CompletedAt == nil {
		t.Errorf("row = %+v, want count 1, same id, completed", row)
	}
	want := "=== Step impl: resuming agent session (resume 1/3) ==="
	if log := readLog(t, ProjectLogPath(engine.dataDir, tk.ID)); !strings.Contains(log, want) {
		t.Errorf("task log missing %q:\n%s", want, log)
	}
}

// failingChatStore makes the headless chat lookup fail.
type failingChatStore struct{ taskStore }

func (failingChatStore) GetHeadlessChat(int64, string) (*db.Chat, error) {
	return nil, errors.New("store down")
}

// failingIncrementStore makes bumping the resume count fail.
type failingIncrementStore struct{ taskStore }

func (failingIncrementStore) IncrementChatResumeCount(int64, string) error {
	return errors.New("store down")
}

func TestHeadlessSessionFreshFallbacks(t *testing.T) {
	zero := 0
	cases := []struct {
		name   string
		seed   func(t *testing.T, database *db.DB, taskID int64) string
		wf     func(wf *config.WorkflowConfig)
		store  func(taskStore) taskStore
		reason string
	}{
		{name: "completed", reason: freshCompleted, seed: func(t *testing.T, d *db.DB, id int64) string {
			s := uuid.NewString()
			seedHeadlessChat(t, d, id, "impl", s, 0, true)
			return s
		}},
		{name: "no row", reason: freshNoSession},
		{name: "limit", reason: freshLimitReached, seed: func(t *testing.T, d *db.DB, id int64) string {
			s := uuid.NewString()
			seedHeadlessChat(t, d, id, "impl", s, 3, false)
			return s
		}},
		{name: "disabled", reason: freshResumeDisabled,
			wf: func(wf *config.WorkflowConfig) { wf.Retry = &config.RetryConfig{MaxResumes: &zero} },
			seed: func(t *testing.T, d *db.DB, id int64) string {
				s := uuid.NewString()
				seedHeadlessChat(t, d, id, "impl", s, 0, false)
				return s
			}},
		{name: "malformed", reason: freshInvalidSession, seed: func(t *testing.T, d *db.DB, id int64) string {
			seedHeadlessChat(t, d, id, "impl", "not-a-uuid", 0, false)
			return "not-a-uuid"
		}},
		{name: "store error", reason: freshNoSession, store: func(s taskStore) taskStore { return failingChatStore{s} },
			seed: func(t *testing.T, d *db.DB, id int64) string {
				s := uuid.NewString()
				seedHeadlessChat(t, d, id, "impl", s, 0, false)
				return s
			}},
		{name: "increment error", reason: freshNoSession, store: func(s taskStore) taskStore { return failingIncrementStore{s} },
			seed: func(t *testing.T, d *db.DB, id int64) string {
				s := uuid.NewString()
				seedHeadlessChat(t, d, id, "impl", s, 0, false)
				return s
			}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			wf := sessionWorkflow()
			if tc.wf != nil {
				tc.wf(&wf)
			}
			engine, tk, runner, database := newSessionTestEngine(t, wf)
			var old string
			if tc.seed != nil {
				old = tc.seed(t, database, tk.ID)
			}
			if tc.store != nil {
				engine.database = tc.store(engine.database)
			}
			if err := engine.RunTask(context.Background(), tk, nil); err != nil {
				t.Fatalf("RunTask: %v", err)
			}
			c := runner.callsFor("impl")[0]
			id := c.env["SAKUSEN_SESSION_ID"]
			if c.agent.Command != "fresh-cmd" || c.prompt != "implement the thing" {
				t.Errorf("call = %q / %q, want a fresh launch", c.agent.Command, c.prompt)
			}
			if _, err := uuid.Parse(id); err != nil || id == old {
				t.Errorf("session id = %q (old %q), want a new UUID", id, old)
			}
			row := headlessChat(t, database, tk.ID, "impl")
			if row == nil || row.SessionID != id || row.ResumeCount != 0 {
				t.Errorf("row = %+v, want the new id with count 0", row)
			}
			want := "=== Step impl: starting fresh agent session (" + tc.reason + ") ==="
			if log := readLog(t, ProjectLogPath(engine.dataDir, tk.ID)); !strings.Contains(log, want) {
				t.Errorf("task log missing %q:\n%s", want, log)
			}
		})
	}
}

func TestHeadlessSessionCompletionMarking(t *testing.T) {
	t.Run("failure leaves row open", func(t *testing.T) {
		engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
		runner.script("impl", fakeAgentResult{exitCode: 1, outputTail: "boom"})
		if err := engine.RunTask(context.Background(), tk, nil); err == nil {
			t.Fatal("RunTask succeeded, want the exit-1 failure")
		}
		if row := headlessChat(t, database, tk.ID, "impl"); row == nil || row.CompletedAt != nil {
			t.Errorf("row = %+v, want open", row)
		}
	})
	t.Run("cancellation leaves row open", func(t *testing.T) {
		engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
		runner.script("impl", fakeAgentResult{block: true})
		ctx, cancel := context.WithCancel(context.Background())
		go func() {
			time.Sleep(50 * time.Millisecond)
			cancel()
		}()
		if err := engine.RunTask(ctx, tk, nil); err == nil {
			t.Fatal("RunTask succeeded, want the cancellation")
		}
		if row := headlessChat(t, database, tk.ID, "impl"); row == nil || row.CompletedAt != nil {
			t.Errorf("row = %+v, want open", row)
		}
	})
	t.Run("exit-0 error result leaves row open", func(t *testing.T) {
		engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
		runner.script("impl", fakeAgentResult{resultText: "partial", onRun: func(rt *task.Task) {
			writeRawResult(t, engine, rt.ID, "impl", true, "API Error: 500 internal")
		}})
		if err := engine.RunTask(context.Background(), tk, nil); err == nil {
			t.Fatal("RunTask succeeded, want the error-result failure")
		}
		if row := headlessChat(t, database, tk.ID, "impl"); row == nil || row.CompletedAt != nil {
			t.Errorf("row = %+v, want open", row)
		}
	})
	t.Run("success completes row", func(t *testing.T) {
		engine, tk, _, database := newSessionTestEngine(t, sessionWorkflow())
		if err := engine.RunTask(context.Background(), tk, nil); err != nil {
			t.Fatalf("RunTask: %v", err)
		}
		if row := headlessChat(t, database, tk.ID, "impl"); row == nil || row.CompletedAt == nil {
			t.Errorf("row = %+v, want completed", row)
		}
	})
}

func TestHeadlessSessionNotFoundFallsBackOnce(t *testing.T) {
	engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
	id := uuid.NewString()
	seedHeadlessChat(t, database, tk.ID, "impl", id, 0, false)
	runner.script("impl", fakeAgentResult{exitCode: 1, resultText: "No conversation found with session ID: x"})
	runner.script("impl", fakeAgentResult{resultText: "done"})

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	calls := runner.callsFor("impl")
	if len(calls) != 2 {
		t.Fatalf("calls = %d, want 2", len(calls))
	}
	fresh := calls[1]
	newID := fresh.env["SAKUSEN_SESSION_ID"]
	if fresh.agent.Command != "fresh-cmd" || fresh.prompt != "implement the thing" || newID == id {
		t.Errorf("fallback call = %q / %q / %q, want fresh-cmd, full prompt, new id", fresh.agent.Command, fresh.prompt, newID)
	}
	row := headlessChat(t, database, tk.ID, "impl")
	if row.SessionID != newID || row.CompletedAt == nil {
		t.Errorf("row = %+v, want the fallback's id, completed", row)
	}
	want := "=== Step impl: starting fresh agent session (session not found on resume) ==="
	if log := readLog(t, ProjectLogPath(engine.dataDir, tk.ID)); !strings.Contains(log, want) {
		t.Errorf("task log missing %q:\n%s", want, log)
	}
}

func TestHeadlessSessionNotFoundInputs(t *testing.T) {
	cases := []struct {
		name   string
		resume func(engine *Engine) fakeAgentResult
	}{
		{"session pattern in output tail", func(*Engine) fakeAgentResult {
			return fakeAgentResult{exitCode: 1, outputTail: "Error: Session abc not found"}
		}},
		{"upper case result", func(*Engine) fakeAgentResult {
			return fakeAgentResult{exitCode: 1, resultText: "NO CONVERSATION FOUND"}
		}},
		{"raw stream only", func(e *Engine) fakeAgentResult {
			return fakeAgentResult{exitCode: 1, onRun: func(rt *task.Task) {
				writeRawResult(t, e, rt.ID, "impl", true, "No conversation found with session ID: x")
			}}
		}},
		{"stderr capture only", func(*Engine) fakeAgentResult {
			return fakeAgentResult{exitCode: 1, onRun: func(rt *task.Task) {
				if err := os.WriteFile(rawCaptureFile(rt, headlessSpawn{}), []byte("No conversation found with session ID: x\n"), 0644); err != nil {
					t.Fatal(err)
				}
			}}
		}},
		{"exit 0 with error result", func(e *Engine) fakeAgentResult {
			return fakeAgentResult{resultText: "No conversation found with session ID: x", onRun: func(rt *task.Task) {
				writeRawResult(t, e, rt.ID, "impl", true, "No conversation found with session ID: x")
			}}
		}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
			seedHeadlessChat(t, database, tk.ID, "impl", uuid.NewString(), 0, false)
			runner.script("impl", tc.resume(engine))
			runner.script("impl", fakeAgentResult{resultText: "done", onRun: func(rt *task.Task) {
				clearRawResult(engine, rt.ID, "impl")
			}})

			if err := engine.RunTask(context.Background(), tk, nil); err != nil {
				t.Fatalf("RunTask: %v", err)
			}
			calls := runner.callsFor("impl")
			if len(calls) != 2 || calls[1].agent.Command != "fresh-cmd" || calls[1].prompt != "implement the thing" {
				t.Fatalf("calls = %+v, want a resume then one fresh fallback", calls)
			}
		})
	}
}

func TestHeadlessSessionNotFoundFallbackOutcomeReplacesResume(t *testing.T) {
	t.Run("fallback not found too", func(t *testing.T) {
		engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
		seedHeadlessChat(t, database, tk.ID, "impl", uuid.NewString(), 0, false)
		runner.script("impl", fakeAgentResult{exitCode: 1, resultText: "No conversation found with session ID: x"})
		runner.script("impl", fakeAgentResult{exitCode: 1, resultText: "No conversation found with session ID: y"})

		if err := engine.RunTask(context.Background(), tk, nil); err == nil {
			t.Fatal("RunTask succeeded, want the fallback's failure")
		}
		if n := len(runner.callsFor("impl")); n != 2 {
			t.Errorf("calls = %d, want 2 (one fallback per attempt)", n)
		}
	})
	t.Run("fallback classified on its own output", func(t *testing.T) {
		engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
		seedHeadlessChat(t, database, tk.ID, "impl", uuid.NewString(), 0, false)
		runner.script("impl", fakeAgentResult{exitCode: 1, resultText: "No conversation found with session ID: x"})
		runner.script("impl", fakeAgentResult{exitCode: 1, outputTail: "API Error: 529 overloaded"})

		if err := engine.RunTask(context.Background(), tk, nil); err == nil {
			t.Fatal("RunTask succeeded, want the fallback's failure")
		}
		got, err := database.GetTask(tk.ID)
		if err != nil {
			t.Fatal(err)
		}
		if got.LastFailureClass != string(FailureTransient) {
			t.Errorf("last_failure_class = %q, want %q", got.LastFailureClass, FailureTransient)
		}
	})
}

func TestHeadlessSessionOtherResumeFailureDoesNotFallBack(t *testing.T) {
	engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
	seedHeadlessChat(t, database, tk.ID, "impl", uuid.NewString(), 0, false)
	runner.script("impl", fakeAgentResult{exitCode: 1, outputTail: "API Error: 529 overloaded"})

	err := engine.RunTask(context.Background(), tk, nil)
	if err == nil {
		t.Fatal("RunTask succeeded, want the failure")
	}
	if strings.Contains(err.Error(), secretMarker) {
		t.Errorf("error leaks the agent env: %v", err)
	}
	if n := len(runner.callsFor("impl")); n != 1 {
		t.Errorf("calls = %d, want 1", n)
	}
	if row := headlessChat(t, database, tk.ID, "impl"); row == nil || row.ResumeCount != 1 || row.CompletedAt != nil {
		t.Errorf("row = %+v, want the failed resume counted and left open", row)
	}
	got, gErr := database.GetTask(tk.ID)
	if gErr != nil {
		t.Fatal(gErr)
	}
	if got.LastFailureClass == "" {
		t.Error("last_failure_class not persisted")
	}
	if log := readLog(t, ProjectLogPath(engine.dataDir, tk.ID)); strings.Contains(log, secretMarker) {
		t.Errorf("task log leaks the agent env:\n%s", log)
	}
}

func TestHeadlessSessionParallelResumesOnlyLosingBranch(t *testing.T) {
	engine, tk, runner, database := newSessionTestEngine(t, twoBranchWorkflow(""))
	prior := "A prior"
	if err := database.CreateTaskStep(tk.ID, "review-a"); err != nil {
		t.Fatal(err)
	}
	if err := database.CompleteTaskStep(tk.ID, "review-a", &prior, 0); err != nil {
		t.Fatal(err)
	}
	seedHeadlessChat(t, database, tk.ID, "review-a", uuid.NewString(), 0, true)
	if err := database.CreateTaskStep(tk.ID, "review-b"); err != nil {
		t.Fatal(err)
	}
	id := uuid.NewString()
	seedHeadlessChat(t, database, tk.ID, "review-b", id, 0, false)

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	if n := len(runner.callsFor("review-a")); n != 0 {
		t.Errorf("completed branch re-run %d time(s)", n)
	}
	b := runner.callsFor("review-b")
	if len(b) != 1 || b[0].agent.Command != "resume-cmd" || b[0].prompt != continuationPrompt || b[0].env["SAKUSEN_SESSION_ID"] != id {
		t.Fatalf("review-b calls = %+v, want one resume of %q", b, id)
	}
	want := "=== Step review-b: resuming agent session (resume 1/3) ==="
	if log := readLog(t, BranchLogPath(engine.dataDir, tk.ID, "review-b")); !strings.Contains(log, want) {
		t.Errorf("branch log missing %q:\n%s", want, log)
	}
	if log := readLog(t, ProjectLogPath(engine.dataDir, tk.ID)); strings.Contains(log, "Step review-b:") {
		t.Errorf("branch session line leaked into task.log:\n%s", log)
	}
}

func TestHeadlessSessionIsolatedBranchResumes(t *testing.T) {
	engine, tk, runner, database := newIsolatedTestEngine(t, isolatedWorkflow("", "impl-a", "impl-b"))
	prior := "A prior"
	if err := database.CreateTaskStep(tk.ID, "impl-a"); err != nil {
		t.Fatal(err)
	}
	if err := database.CompleteTaskStep(tk.ID, "impl-a", &prior, 0); err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, "impl-b"); err != nil {
		t.Fatal(err)
	}
	engine.cfg.full.Agents["claude"] = config.AgentConfig{Command: "fresh-cmd", ResumeCommand: "resume-cmd"}
	id := uuid.NewString()
	seedHeadlessChat(t, database, tk.ID, "impl-b", id, 0, false)

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	if n := len(runner.callsFor("impl-a")); n != 0 {
		t.Errorf("completed branch re-run %d time(s)", n)
	}
	b := runner.callsFor("impl-b")
	if len(b) != 1 || b[0].agent.Command != "resume-cmd" || b[0].env["SAKUSEN_SESSION_ID"] != id {
		t.Fatalf("impl-b calls = %+v, want one resume of %q", b, id)
	}
	if b[0].worktreePath == tk.WorktreePath {
		t.Errorf("isolated branch ran in the task worktree %q", b[0].worktreePath)
	}
	if row := headlessChat(t, database, tk.ID, "impl-b"); row == nil || row.SessionID != id || row.CompletedAt == nil {
		t.Errorf("row = %+v, want the shared task's impl-b row resumed and completed", row)
	}
}

// failingRecordStore makes recording a new headless session fail.
type failingRecordStore struct{ taskStore }

func (failingRecordStore) RecordHeadlessSession(int64, string, string) error {
	return errors.New("store down")
}

func TestHeadlessSessionNotFoundFallbackRecordFailureLeavesOldRowOpen(t *testing.T) {
	engine, tk, runner, database := newSessionTestEngine(t, sessionWorkflow())
	id := uuid.NewString()
	seedHeadlessChat(t, database, tk.ID, "impl", id, 0, false)
	engine.database = failingRecordStore{engine.database}
	runner.script("impl", fakeAgentResult{exitCode: 1, resultText: "No conversation found with session ID: x"})
	runner.script("impl", fakeAgentResult{resultText: "done"})

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	calls := runner.callsFor("impl")
	if len(calls) != 2 {
		t.Fatalf("calls = %d, want 2", len(calls))
	}
	if _, ok := calls[1].env["SAKUSEN_SESSION_ID"]; ok {
		t.Errorf("fallback exported SAKUSEN_SESSION_ID %q without a recorded row", calls[1].env["SAKUSEN_SESSION_ID"])
	}
	row := headlessChat(t, database, tk.ID, "impl")
	if row == nil || row.SessionID != id || row.CompletedAt != nil {
		t.Errorf("row = %+v, want the old session %q left open", row, id)
	}
}

func TestHeadlessSessionExplicitRestartLoggedOnce(t *testing.T) {
	engine, tk, _, database := newSessionTestEngine(t, sessionWorkflow())
	seedHeadlessChat(t, database, tk.ID, "impl", uuid.NewString(), 0, false)
	if err := database.ResetTaskForRetry(tk.ID); err != nil {
		t.Fatal(err)
	}

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	restart := "=== Step impl: starting fresh agent session (explicit restart) ==="
	logPath := ProjectLogPath(engine.dataDir, tk.ID)
	if log := readLog(t, logPath); strings.Count(log, restart) != 1 {
		t.Fatalf("task log has %d %q lines, want 1:\n%s", strings.Count(log, restart), restart, log)
	}

	tk.StepIndex = 0
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("second RunTask: %v", err)
	}
	log := readLog(t, logPath)
	if n := strings.Count(log, restart); n != 1 {
		t.Errorf("explicit restart logged %d times after a second run, want 1:\n%s", n, log)
	}
	if want := "=== Step impl: starting fresh agent session (previous run completed) ==="; !strings.Contains(log, want) {
		t.Errorf("task log missing %q:\n%s", want, log)
	}
}

func TestHeadlessSessionExplicitRestartFakeStore(t *testing.T) {
	store := newFakeTaskStore()
	store.restarts[1] = map[string]bool{"impl": true}
	e := &Engine{database: store}
	agent := config.AgentConfig{Command: "fresh-cmd", ResumeCommand: "resume-cmd"}
	tk := &task.Task{ID: 1}

	if d := e.decideHeadlessSession(tk, "impl", agent, 3); d.reason != freshExplicitRestart {
		t.Errorf("first reason = %q, want %q", d.reason, freshExplicitRestart)
	}
	if d := e.decideHeadlessSession(tk, "impl", agent, 3); d.reason != freshNoSession {
		t.Errorf("second reason = %q, want %q", d.reason, freshNoSession)
	}
	store.restarts[1] = map[string]bool{"impl": true}
	if d := e.decideHeadlessSession(tk, "impl", agent, 0); d.reason != freshResumeDisabled {
		t.Errorf("max_resumes 0 reason = %q, want %q", d.reason, freshResumeDisabled)
	}
	if !store.restarts[1]["impl"] {
		t.Error("max_resumes 0 consumed the restart tombstone")
	}
}
