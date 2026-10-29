package daemon

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// runGit runs a git command in dir and fails the test on error.
func runGit(t *testing.T, dir string, args ...string) {
	t.Helper()
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("git %v in %s failed: %v\n%s", args, dir, err, out)
	}
}

// writeFailingAgentStub returns the path to an executable that stands in for
// the headless agent command and always exits non-zero, so the merge
// pipeline's conflict resolver fails and the merge genuinely cannot land.
func writeFailingAgentStub(t *testing.T) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "agent-stub")
	script := "#!/bin/sh\necho 'stub conflict resolver refuses to resolve' >&2\nexit 1\n"
	if err := os.WriteFile(path, []byte(script), 0755); err != nil {
		t.Fatalf("failed to write agent stub: %v", err)
	}
	return path
}

// mergeFailureFixture is a finalizing task whose branch conflicts with base
// and whose conflict-resolver agent fails, so FinalizeTask always errors.
type mergeFailureFixture struct {
	s            *Server
	pc           *projectContext
	database     *db.DB
	tk           *task.Task
	repoDir      string
	branch       string
	worktreePath string
}

func newMergeFailureFixture(t *testing.T) *mergeFailureFixture {
	t.Helper()
	if runtime.GOOS == "windows" {
		t.Skip("the agent stub is a /bin/sh script")
	}

	// Isolate config loading from the developer's real global config: the
	// failing conflict-resolver agent must come from the project .sakusen.yml.
	t.Setenv("HOME", t.TempDir())
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())

	repoDir := initRecoveryTestRepo(t)
	sakusenYML := fmt.Sprintf(`on_complete: merge
git:
  base_branch: main
agents:
  claude:
    command: %q
workflows:
  - name: default
    steps:
      - name: implement
        prompt: implement
`, writeFailingAgentStub(t))
	if err := os.WriteFile(filepath.Join(repoDir, ".sakusen.yml"), []byte(sakusenYML), 0644); err != nil {
		t.Fatalf("failed to write .sakusen.yml: %v", err)
	}
	// With HOME isolated there are no global excludes, so ignore sakusen's own
	// runtime artifacts (.sakusen/ logs etc.) in-repo — an untracked file on the
	// target branch would park the merge coordinator in merge-blocked instead
	// of reaching the conflict this test needs.
	if err := os.WriteFile(filepath.Join(repoDir, ".gitignore"), []byte(".sakusen/\n"), 0644); err != nil {
		t.Fatalf("failed to write .gitignore: %v", err)
	}
	// -f: redundant (neither file matches the .sakusen/ ignore pattern) but harmless.
	runGit(t, repoDir, "add", "-f", "--", ".sakusen.yml", ".gitignore")
	runGit(t, repoDir, "commit", "-q", "-m", "add sakusen config")

	// Task branch forks here, then base diverges with a change to the same
	// file — so the fast-forward merge fails and the rebase-onto-base retry
	// hits a real conflict.
	const branch = "sakusen-merge-failure"
	worktreePath := filepath.Join(t.TempDir(), "wt")
	runGit(t, repoDir, "worktree", "add", "-q", "-b", branch, worktreePath, "main")
	t.Cleanup(func() {
		cmd := exec.Command("git", "worktree", "remove", "--force", worktreePath)
		cmd.Dir = repoDir
		cmd.Run() // best-effort
	})

	if err := os.WriteFile(filepath.Join(repoDir, "README.md"), []byte("base side\n"), 0644); err != nil {
		t.Fatalf("failed to write base change: %v", err)
	}
	runGit(t, repoDir, "commit", "-q", "-am", "base diverges")

	if err := os.WriteFile(filepath.Join(worktreePath, "README.md"), []byte("task side\n"), 0644); err != nil {
		t.Fatalf("failed to write task change: %v", err)
	}

	database, err := db.Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatalf("failed to open test database: %v", err)
	}
	t.Cleanup(func() { database.Close() })

	s := NewServer(&config.Config{}, database)
	t.Cleanup(func() { s.cancel() })
	t.Cleanup(func() { s.manager.Shutdown(2 * time.Second) })

	proj, err := database.GetOrCreateProject(repoDir)
	if err != nil {
		t.Fatalf("failed to create project: %v", err)
	}
	pc, err := s.getProjectContext(proj.ID)
	if err != nil {
		t.Fatalf("failed to load project context: %v", err)
	}

	tk, err := database.CreateTaskWithPriority(
		proj.ID, "Test task", "desc", "slug", "default", "", branch, "", "",
		task.StatusFinalizing, task.PriorityMedium, true, nil, nil,
	)
	if err != nil {
		t.Fatalf("failed to create task: %v", err)
	}
	if err := database.UpdateTaskWorktreePath(tk.ID, worktreePath); err != nil {
		t.Fatalf("failed to set worktree path: %v", err)
	}
	tk.WorktreePath = worktreePath

	return &mergeFailureFixture{s: s, pc: pc, database: database, tk: tk, repoDir: repoDir, branch: branch, worktreePath: worktreePath}
}

// A finalization whose merge cannot land must NOT report the task as
// completed: `completed` means "the branch landed", so a poller reading
// TaskInfo would otherwise report a silent merge failure as success. The task
// must end in the distinct terminal merge-failed status, carry the failure
// reason, and keep its worktree/branch so the work is recoverable.
//
// This drives the shared runFinalization, which is the single funnel for both
// the agent-completion and tmux-advance finalization paths.
func TestRunFinalization_MergeFailureIsNotCompleted(t *testing.T) {
	f := newMergeFailureFixture(t)
	s, pc, database, tk := f.s, f.pc, f.database, f.tk
	repoDir, branch, worktreePath := f.repoDir, f.branch, f.worktreePath

	s.runFinalization(tk, pc)

	refreshed, err := database.GetTask(tk.ID)
	if err != nil {
		t.Fatalf("failed to get task: %v", err)
	}
	if refreshed.Status == task.StatusCompleted {
		t.Fatalf("merge failed but task was marked completed (the bug)")
	}
	if refreshed.Status != task.StatusMergeFailed {
		t.Fatalf("expected status %s, got %s (error: %q)", task.StatusMergeFailed, refreshed.Status, refreshed.ErrorMessage)
	}

	info := s.taskToInfo(refreshed)
	// Substring check, not just non-empty: it pins the surfaced reason to the
	// conflict this test engineered, so an unrelated early failure elsewhere in
	// finalization can't masquerade as coverage of the merge path.
	if !strings.Contains(info.ErrorMessage, "conflict") {
		t.Errorf("TaskInfo.ErrorMessage does not surface the merge failure reason: %q", info.ErrorMessage)
	}
	if info.WorktreePath == "" {
		t.Error("worktree path was cleared: the recoverable failed-merge worktree was discarded")
	}
	if _, statErr := os.Stat(worktreePath); statErr != nil {
		t.Errorf("worktree directory was removed: %v", statErr)
	}
	verify := exec.Command("git", "rev-parse", "--verify", branch)
	verify.Dir = repoDir
	if out, err := verify.CombinedOutput(); err != nil {
		t.Errorf("task branch %s was deleted: %v\n%s", branch, err, out)
	}
}

// TestRunFinalization_ShutdownLeavesTaskRefinalizable verifies that a
// finalization failing during daemon shutdown leaves the task in a
// finalization status, with no error and its worktree kept, so startup
// recovery re-finalizes it instead of it landing in merge-failed.
func TestRunFinalization_ShutdownLeavesTaskRefinalizable(t *testing.T) {
	f := newMergeFailureFixture(t)
	f.s.shuttingDown.Store(true)
	f.s.cancel()

	if !f.s.runFinalization(f.tk, f.pc) {
		t.Fatal("runFinalization did not report the shutdown interruption")
	}

	got, err := f.database.GetTask(f.tk.ID)
	if err != nil {
		t.Fatalf("failed to get task: %v", err)
	}
	switch got.Status {
	case task.StatusFinalizing, task.StatusMergeBlocked, task.StatusResolvingConflicts:
	default:
		t.Errorf("status = %s, want a re-finalizable finalization status", got.Status)
	}
	if got.ErrorMessage != "" {
		t.Errorf("error_message = %q, want empty", got.ErrorMessage)
	}
	if _, statErr := os.Stat(f.worktreePath); statErr != nil {
		t.Errorf("worktree directory was removed: %v", statErr)
	}
}

// TestRunFinalization_ShutdownSkipsRequiredContextFailure verifies that a
// required-context capture failure during shutdown neither fails the task nor
// cascades to its dependent; the control case shows the same fixture does
// both when the daemon is not shutting down.
func TestRunFinalization_ShutdownSkipsRequiredContextFailure(t *testing.T) {
	for _, shuttingDown := range []bool{true, false} {
		t.Run(fmt.Sprint(shuttingDown), func(t *testing.T) {
			// A human tmux last step that requires its context, whose agent has
			// no chat_log_command, so the capture always fails.
			cfg := &config.Config{
				OnComplete: "none",
				Agents: map[string]config.AgentConfig{
					"claude-tmux": {Mode: config.AgentModeTmux, Command: "true"},
				},
				Workflows: []config.WorkflowConfig{{
					Name:  "wf",
					Agent: "claude-tmux",
					Steps: []config.StepConfig{{
						Name:                  "grill",
						SummarizationStrategy: config.SummarizationStrategySummarizeChat,
						Human:                 true,
						RequireContext:        true,
					}},
				}},
			}
			s, _, projID := newNotifyTestServer(t, config.NotificationsConfig{}, cfg)
			pc, err := s.getProjectContext(projID)
			if err != nil {
				t.Fatal(err)
			}
			a, err := s.database.CreateTask(projID, "A", "", "a", "wf", "", task.StatusFinalizing, nil)
			if err != nil {
				t.Fatal(err)
			}
			b, err := s.database.CreateTask(projID, "B", "", "b", "wf", "", task.StatusPending, nil)
			if err != nil {
				t.Fatal(err)
			}
			if err := s.database.AddTaskDependency(b.ID, a.ID); err != nil {
				t.Fatal(err)
			}
			if err := s.database.CreateTaskStep(a.ID, "grill"); err != nil {
				t.Fatal(err)
			}
			if err := s.database.CompleteTaskStep(a.ID, "grill", nil, 0); err != nil {
				t.Fatal(err)
			}
			a.Worktree = false
			a.StepIndex = 1 // past the paused tmux step, as the engine leaves it

			s.shuttingDown.Store(shuttingDown)
			if got := s.runFinalization(a, pc); got != shuttingDown {
				t.Errorf("runFinalization interrupted = %v, want %v", got, shuttingDown)
			}

			gotA, err := s.database.GetTask(a.ID)
			if err != nil {
				t.Fatal(err)
			}
			gotB, err := s.database.GetTask(b.ID)
			if err != nil {
				t.Fatal(err)
			}
			if shuttingDown {
				if gotA.Status != task.StatusFinalizing || gotA.ErrorMessage != "" {
					t.Errorf("A = %s %q, want finalizing with no error", gotA.Status, gotA.ErrorMessage)
				}
				if gotB.Status != task.StatusPending {
					t.Errorf("B = %s, want pending (no cascade)", gotB.Status)
				}
			} else if gotA.Status != task.StatusFailed || gotB.Status != task.StatusFailed {
				t.Errorf("A = %s, B = %s, want both failed", gotA.Status, gotB.Status)
			}
		})
	}
}
