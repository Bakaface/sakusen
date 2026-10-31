package workflow

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/google/uuid"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	gitpkg "github.com/Bakaface/sakusen/internal/git"
	"github.com/Bakaface/sakusen/internal/runner"
	"github.com/Bakaface/sakusen/internal/task"
)

// newCheckpointTestEngine is newIsolatedTestEngine with checkpoint commits on.
func newCheckpointTestEngine(t *testing.T, wf config.WorkflowConfig) (*Engine, *task.Task, *fakeAgentRunner, *db.DB) {
	t.Helper()
	engine, tk, fake, database := newIsolatedTestEngine(t, wf)
	engine.cfg.GitCheckpointCommits = true
	return engine, tk, fake, database
}

func writeIn(t *testing.T, dir, name, content string) {
	t.Helper()
	if err := os.WriteFile(filepath.Join(dir, name), []byte(content), 0644); err != nil {
		t.Error(err)
	}
}

func writesFile(name string) fakeAgentResult {
	return fakeAgentResult{resultText: "done", onRun: func(rt *task.Task) {
		_ = os.WriteFile(filepath.Join(rt.WorktreePath, name), []byte(name), 0644)
	}}
}

func headSubject(t *testing.T, dir string) string {
	t.Helper()
	return gitOutput(t, dir, "log", "-1", "--format=%s")
}

func checkpointSubjects(t *testing.T, dir string, id int64) []string {
	t.Helper()
	var out []string
	for _, s := range strings.Split(gitOutput(t, dir, "log", "--format=%s"), "\n") {
		if strings.HasPrefix(s, gitpkg.CheckpointPrefix(id)) {
			out = append(out, s)
		}
	}
	return out
}

func TestCheckpointAfterSuccessfulStep(t *testing.T) {
	engine, tk, fake, _ := newCheckpointTestEngine(t, sessionWorkflow())
	fake.script("impl", writesFile("a.txt"))
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	if got, want := headSubject(t, tk.WorktreePath), gitpkg.CheckpointMessage(tk.ID, "impl", false); got != want {
		t.Errorf("HEAD subject = %q, want %q", got, want)
	}
	if status := gitOutput(t, tk.WorktreePath, "status", "--porcelain"); status != "" {
		t.Errorf("worktree dirty after checkpoint:\n%s", status)
	}
	if log := readLog(t, ProjectLogPath(engine.dataDir, tk.ID)); !strings.Contains(log, "=== Step impl: checkpoint commit ") {
		t.Errorf("task log missing checkpoint line:\n%s", log)
	}
}

func TestCheckpointSkipped(t *testing.T) {
	cases := []struct {
		name  string
		setup func(t *testing.T, engine *Engine, tk *task.Task, fake *fakeAgentRunner, database *db.DB)
		// wantErr is a substring of the expected RunTask error.
		wantErr string
	}{
		{"no changes", func(*testing.T, *Engine, *task.Task, *fakeAgentRunner, *db.DB) {}, ""},
		{"output log only", func(t *testing.T, engine *Engine, _ *task.Task, fake *fakeAgentRunner, _ *db.DB) {
			writeIn(t, engine.repoRoot, runner.OutputLogFileName, "base")
			runFastTrackGit(t, engine.repoRoot, "add", "-f", runner.OutputLogFileName)
			runFastTrackGit(t, engine.repoRoot, "commit", "-m", "track the output log")
			fake.script("impl", fakeAgentResult{resultText: "ok", onRun: func(rt *task.Task) {
				writeIn(t, rt.WorktreePath, runner.OutputLogFileName, "noise")
			}})
		}, ""},
		{"flag off", func(_ *testing.T, engine *Engine, _ *task.Task, fake *fakeAgentRunner, _ *db.DB) {
			engine.cfg.GitCheckpointCommits = false
			fake.script("impl", writesFile("a.txt"))
		}, ""},
		{"waits-on suspend", func(t *testing.T, _ *Engine, tk *task.Task, fake *fakeAgentRunner, database *db.DB) {
			child, err := database.CreateTask(tk.ProjectID, "child", "", "child", "default", "", task.StatusPending, nil)
			if err != nil {
				t.Fatal(err)
			}
			fake.script("impl", fakeAgentResult{resultText: "spawned", onRun: func(rt *task.Task) {
				writeIn(t, rt.WorktreePath, "a.txt", "a")
				if err := database.AddTaskWaitsOn(rt.ID, child.ID); err != nil {
					t.Error(err)
				}
			}})
		}, ""},
		{"no output", func(t *testing.T, engine *Engine, _ *task.Task, fake *fakeAgentRunner, _ *db.DB) {
			// A noise-only HEAD commit, so the HEAD~1 fallback finds nothing.
			writeIn(t, engine.repoRoot, runner.OutputLogFileName, "base")
			runFastTrackGit(t, engine.repoRoot, "add", "-f", runner.OutputLogFileName)
			runFastTrackGit(t, engine.repoRoot, "commit", "-m", "noise")
			fake.script("impl", fakeAgentResult{resultText: "", onRun: func(rt *task.Task) {
				writeIn(t, rt.WorktreePath, runner.OutputLogFileName, "noise")
			}})
		}, "produced no output or code changes"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			engine, tk, fake, database := newCheckpointTestEngine(t, sessionWorkflow())
			tc.setup(t, engine, tk, fake, database)
			err := engine.RunTask(context.Background(), tk, nil)
			if tc.wantErr == "" && err != nil {
				t.Fatalf("RunTask: %v", err)
			}
			if tc.wantErr != "" && (err == nil || !strings.Contains(err.Error(), tc.wantErr)) {
				t.Fatalf("RunTask err = %v, want %q", err, tc.wantErr)
			}
			if got := checkpointSubjects(t, tk.WorktreePath, tk.ID); len(got) != 0 {
				t.Errorf("checkpoints = %v, want none", got)
			}
		})
	}
}

func TestCheckpointSkippedForTmuxResult(t *testing.T) {
	engine, tk, _, _ := newCheckpointTestEngine(t, sessionWorkflow())
	if _, _, err := engine.EnsureWorktree(tk, false); err != nil {
		t.Fatal(err)
	}
	writeIn(t, tk.WorktreePath, "a.txt", "a")
	wf := engine.cfg.GetTaskWorkflow(tk.Workflow)
	if _, err := engine.applyStepResult(context.Background(), tk, wf, wf.Steps, 0, stepResult{step: wf.Steps[0], useTmux: true}); err != nil {
		t.Fatalf("applyStepResult: %v", err)
	}
	if got := checkpointSubjects(t, tk.WorktreePath, tk.ID); len(got) != 0 {
		t.Errorf("tmux step checkpointed: %v", got)
	}
	if status := gitOutput(t, tk.WorktreePath, "status", "--porcelain"); !strings.Contains(status, "a.txt") {
		t.Errorf("status = %q, want a.txt still uncommitted", status)
	}
}

func TestCheckpointSkippedForNoWorktreeTask(t *testing.T) {
	engine, tk, fake, _ := newIsolatedTestEngine(t, sessionWorkflow())
	engine.cfg.GitCheckpointCommits = true
	tk.Worktree = false
	tk.WorktreePath = engine.repoRoot
	root := engine.repoRoot

	fake.script("impl", fakeAgentResult{exitCode: 1, onRun: func(rt *task.Task) {
		writeIn(t, rt.WorktreePath, "a.txt", "a")
	}})
	if err := engine.RunTask(context.Background(), tk, nil); err == nil {
		t.Fatal("first attempt succeeded, want a failure")
	}
	// The retry re-enters with the step row still running (pre-resume path),
	// then succeeds (success path).
	fake.script("impl", writesFile("b.txt"))
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("retry: %v", err)
	}
	if got := headSubject(t, root); got != "initial commit" {
		t.Errorf("project root HEAD = %q, want the initial commit", got)
	}
	status := gitOutput(t, root, "status", "--porcelain")
	if !strings.Contains(status, "a.txt") || !strings.Contains(status, "b.txt") {
		t.Errorf("status = %q, want a.txt and b.txt uncommitted", status)
	}
}

func TestCheckpointFailureDoesNotFailStep(t *testing.T) {
	engine, tk, fake, _ := newCheckpointTestEngine(t, sessionWorkflow())
	// An explicit hooksPath overrides any global one; worktrees share it.
	hooks := t.TempDir()
	if err := os.WriteFile(filepath.Join(hooks, "pre-commit"), []byte("#!/bin/sh\nexit 1\n"), 0755); err != nil {
		t.Fatal(err)
	}
	runFastTrackGit(t, engine.repoRoot, "config", "core.hooksPath", hooks)
	fake.script("impl", writesFile("a.txt"))
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	if got := checkpointSubjects(t, tk.WorktreePath, tk.ID); len(got) != 0 {
		t.Errorf("checkpoints = %v, want none (hook rejects commits)", got)
	}
	if status := gitOutput(t, tk.WorktreePath, "status", "--porcelain"); !strings.Contains(status, "a.txt") {
		t.Errorf("status = %q, want a.txt still uncommitted", status)
	}
	if log := readLog(t, ProjectLogPath(engine.dataDir, tk.ID)); strings.Contains(log, "checkpoint commit") {
		t.Errorf("task log has a checkpoint line for a failed commit:\n%s", log)
	}
}

func TestCheckpointOnMaxIterationsFail(t *testing.T) {
	wf := config.WorkflowConfig{
		Name: "default",
		Steps: []config.StepConfig{{
			Name:   "impl",
			Prompt: "work",
			Loop: &config.LoopConfig{
				Goto: "impl", MaxIterations: 1, OnMaxIterations: config.LoopOnMaxIterationsFail,
				ExitCondition: &config.LoopExitCondition{StepContextContains: "impl", Marker: "DONE"},
			},
		}},
	}
	engine, tk, fake, _ := newCheckpointTestEngine(t, wf)
	fake.script("impl", writesFile("a.txt"))
	fake.script("impl", writesFile("b.txt"))
	err := engine.RunTask(context.Background(), tk, nil)
	if err == nil || !strings.Contains(err.Error(), "max_iterations") {
		t.Fatalf("RunTask err = %v, want the max_iterations failure", err)
	}
	// Only the loop-back pass is checkpointed; the failing pass is not.
	if got := checkpointSubjects(t, tk.WorktreePath, tk.ID); len(got) != 1 {
		t.Errorf("checkpoints = %v, want one (the loop-back pass)", got)
	}
	if status := gitOutput(t, tk.WorktreePath, "status", "--porcelain"); !strings.Contains(status, "b.txt") {
		t.Errorf("status = %q, want the failing pass's b.txt uncommitted", status)
	}
}

func TestCheckpointBeforeHumanPause(t *testing.T) {
	wf := config.WorkflowConfig{
		Name:  "default",
		Steps: []config.StepConfig{{Name: "impl", Prompt: "work", Human: true}, {Name: "next", Prompt: "more"}},
	}
	engine, tk, fake, database := newCheckpointTestEngine(t, wf)
	fake.script("impl", writesFile("a.txt"))
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	got, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != task.StatusAwaitingApproval {
		t.Fatalf("status = %s, want awaiting approval", got.Status)
	}
	if head, want := headSubject(t, tk.WorktreePath), gitpkg.CheckpointMessage(tk.ID, "impl", false); head != want {
		t.Errorf("HEAD = %q, want %q", head, want)
	}
}

func TestEngineConfigCarriesCheckpointFlag(t *testing.T) {
	for _, on := range []bool{true, false} {
		if got := newEngineConfig(&config.Config{GitCheckpointCommits: on}, t.TempDir()).GitCheckpointCommits; got != on {
			t.Errorf("GitCheckpointCommits = %v, want %v", got, on)
		}
	}
}

func TestCheckpointPerLoopIterationKeepsExitCommandView(t *testing.T) {
	wf := config.WorkflowConfig{
		Name: "default",
		Steps: []config.StepConfig{{
			Name:   "impl",
			Prompt: "work",
			Loop: &config.LoopConfig{Goto: "impl", MaxIterations: 3, ExitCondition: &config.LoopExitCondition{
				// Exit only once a pass leaves the tree clean: the step's own
				// changes must still be uncommitted here.
				Command: `test -z "$(git status --porcelain)"`,
			}},
		}},
	}
	engine, tk, fake, _ := newCheckpointTestEngine(t, wf)
	fake.script("impl", writesFile("one.txt"))
	fake.script("impl", writesFile("two.txt"))
	fake.script("impl", fakeAgentResult{resultText: "nothing left"})
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	if n := len(fake.callsFor("impl")); n != 3 {
		t.Fatalf("impl ran %d times, want 3 (the exit command saw each pass's changes)", n)
	}
	if got := checkpointSubjects(t, tk.WorktreePath, tk.ID); len(got) != 2 {
		t.Errorf("checkpoints = %v, want one per changing iteration", got)
	}
}

func TestCheckpointSharedParallelGroup(t *testing.T) {
	engine, tk, fake, _ := newCheckpointTestEngine(t, twoBranchWorkflow("all"))
	fake.script("review-a", writesFile("a.txt"))
	fake.script("review-b", writesFile("b.txt"))
	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
	got := checkpointSubjects(t, tk.WorktreePath, tk.ID)
	if len(got) != 1 || got[0] != gitpkg.CheckpointMessage(tk.ID, "review", false) {
		t.Errorf("checkpoints = %v, want one for the group", got)
	}
}

// failDirty runs the step once, leaving a.txt uncommitted and the step row
// running, as an interrupted attempt does.
func failDirty(t *testing.T, engine *Engine, tk *task.Task, fake *fakeAgentRunner) {
	t.Helper()
	fake.script("impl", fakeAgentResult{exitCode: 1, onRun: func(rt *task.Task) {
		writeIn(t, rt.WorktreePath, "a.txt", "a")
	}})
	if err := engine.RunTask(context.Background(), tk, nil); err == nil {
		t.Fatal("first attempt succeeded, want a failure")
	}
}

// observeRun scripts the next impl run to record HEAD's subject and the
// worktree status the agent starts on.
func observeRun(t *testing.T, fake *fakeAgentRunner) (head, status *string) {
	var h, s string
	fake.script("impl", fakeAgentResult{resultText: "ok", onRun: func(rt *task.Task) {
		h = headSubject(t, rt.WorktreePath)
		s = gitOutput(t, rt.WorktreePath, "status", "--porcelain")
	}})
	return &h, &s
}

func TestPreResumeCheckpoint(t *testing.T) {
	t.Run("running row", func(t *testing.T) {
		engine, tk, fake, _ := newCheckpointTestEngine(t, sessionWorkflow())
		failDirty(t, engine, tk, fake)
		head, status := observeRun(t, fake)
		if err := engine.RunTask(context.Background(), tk, nil); err != nil {
			t.Fatalf("retry: %v", err)
		}
		if want := gitpkg.CheckpointMessage(tk.ID, "impl", true); *head != want {
			t.Errorf("agent started on HEAD %q, want %q", *head, want)
		}
		if *status != "" {
			t.Errorf("agent started on a dirty tree:\n%s", *status)
		}
		if log := readLog(t, ProjectLogPath(engine.dataDir, tk.ID)); !strings.Contains(log, "(interrupted) ===") {
			t.Errorf("task log missing interrupted checkpoint line:\n%s", log)
		}
	})

	t.Run("open headless session", func(t *testing.T) {
		engine, tk, fake, database := newCheckpointTestEngine(t, sessionWorkflow())
		failDirty(t, engine, tk, fake)
		if err := database.DeleteTaskStepsFrom(tk.ID, []string{"impl"}); err != nil {
			t.Fatal(err)
		}
		if err := database.RecordHeadlessSession(tk.ID, "impl", uuid.NewString()); err != nil {
			t.Fatal(err)
		}
		head, _ := observeRun(t, fake)
		if err := engine.RunTask(context.Background(), tk, nil); err != nil {
			t.Fatalf("retry: %v", err)
		}
		if want := gitpkg.CheckpointMessage(tk.ID, "impl", true); *head != want {
			t.Errorf("agent started on HEAD %q, want %q", *head, want)
		}
	})

	t.Run("not interrupted", func(t *testing.T) {
		engine, tk, fake, database := newCheckpointTestEngine(t, sessionWorkflow())
		failDirty(t, engine, tk, fake)
		if err := database.DeleteTaskStepsFrom(tk.ID, []string{"impl"}); err != nil {
			t.Fatal(err)
		}
		_, status := observeRun(t, fake)
		if err := engine.RunTask(context.Background(), tk, nil); err != nil {
			t.Fatalf("retry: %v", err)
		}
		if !strings.Contains(*status, "a.txt") {
			t.Errorf("agent status = %q, want a.txt still uncommitted", *status)
		}
		for _, s := range checkpointSubjects(t, tk.WorktreePath, tk.ID) {
			if strings.HasSuffix(s, " interrupted") {
				t.Errorf("unexpected pre-resume checkpoint %q", s)
			}
		}
	})

	t.Run("clean tree", func(t *testing.T) {
		engine, tk, fake, _ := newCheckpointTestEngine(t, sessionWorkflow())
		fake.script("impl", fakeAgentResult{exitCode: 1})
		if err := engine.RunTask(context.Background(), tk, nil); err == nil {
			t.Fatal("first attempt succeeded, want a failure")
		}
		head, _ := observeRun(t, fake)
		if err := engine.RunTask(context.Background(), tk, nil); err != nil {
			t.Fatalf("retry: %v", err)
		}
		if *head != "initial commit" {
			t.Errorf("agent started on HEAD %q, want the initial commit", *head)
		}
	})

	t.Run("tmux step", func(t *testing.T) {
		engine, tk, fake, _ := newCheckpointTestEngine(t, sessionWorkflow())
		failDirty(t, engine, tk, fake)
		engine.cfg.full.Agents["claude"] = config.AgentConfig{Mode: config.AgentModeTmux, Command: "true"}
		wf := engine.cfg.GetTaskWorkflow(tk.Workflow)
		engine.checkpointInterrupted(tk, wf)
		if got := checkpointSubjects(t, tk.WorktreePath, tk.ID); len(got) != 0 {
			t.Errorf("tmux step checkpointed: %v", got)
		}
	})
}

func TestFanoutSourceKeepsItemsWhenSessionResumes(t *testing.T) {
	zero := 0
	cases := []struct {
		name string
		// seed prepares the plan step's session; keep is whether its
		// published list must survive the step start.
		seed func(t *testing.T, engine *Engine, wf *config.WorkflowConfig, database *db.DB, id int64)
		keep bool
	}{
		{"open session resumes", func(t *testing.T, _ *Engine, _ *config.WorkflowConfig, database *db.DB, id int64) {
			seedHeadlessChat(t, database, id, "plan", uuid.NewString(), 0, false)
		}, true},
		{"no session", func(*testing.T, *Engine, *config.WorkflowConfig, *db.DB, int64) {}, false},
		{"completed session", func(t *testing.T, _ *Engine, _ *config.WorkflowConfig, database *db.DB, id int64) {
			seedHeadlessChat(t, database, id, "plan", uuid.NewString(), 0, true)
		}, false},
		{"max_resumes 0", func(t *testing.T, _ *Engine, wf *config.WorkflowConfig, database *db.DB, id int64) {
			wf.Retry = &config.RetryConfig{MaxResumes: &zero}
			seedHeadlessChat(t, database, id, "plan", uuid.NewString(), 0, false)
		}, false},
		{"agent without resume_command", func(t *testing.T, engine *Engine, _ *config.WorkflowConfig, database *db.DB, id int64) {
			engine.cfg.full.Agents["claude"] = config.AgentConfig{Command: "true"}
			seedHeadlessChat(t, database, id, "plan", uuid.NewString(), 0, false)
		}, false},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			engine, tk, _, database := newSessionTestEngine(t, fanoutWorkflow(""))
			engine.SetFanoutHost(&fakeFanoutHost{database: database})
			wf := &engine.cfg.full.Workflows[0]
			tc.seed(t, engine, wf, database, tk.ID)
			if err := database.PublishItems(tk.ID, "plan", items("a", "b")); err != nil {
				t.Fatal(err)
			}

			err := engine.RunTask(context.Background(), tk, nil)
			if tc.keep {
				if err != nil {
					t.Fatalf("RunTask: %v", err)
				}
				list, published, gerr := database.GetPublishedItems(tk.ID, "plan")
				if gerr != nil || !published || len(list) != 2 {
					t.Errorf("published = %v %v %v, want the 2 kept items", list, published, gerr)
				}
				return
			}
			if err == nil || !strings.Contains(err.Error(), "completed without publishing items") {
				t.Errorf("RunTask err = %v, want the list cleared at step start", err)
			}
		})
	}
}
