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

// verifyWorkflowYAML is simpleWorkflowYAML with git.verify_command set.
func verifyWorkflowYAML(stubPath, verifyCommand string) string {
	return fmt.Sprintf(`default_agent: stub
agents:
  stub:
    mode: headless
    command: "%s"
poll_interval: 100ms
git:
  base_branch: main
  verify_command: %q
on_complete: merge
workflows:
  - name: simple
    steps:
      - name: implementing
        prompt: "Implement the task"
`, stubPath, verifyCommand)
}

// TestVerifyCommandPassMerges: a passing verify command, run in the task
// worktree (where the stub created hello.txt), lets the merge proceed.
func TestVerifyCommandPassMerges(t *testing.T) {
	e := setupE2E(t, "happy_path")
	e.WriteSakusenYAML(verifyWorkflowYAML(e.StubPath, "test -f hello.txt"))

	e.MustSakusen("create", "--title", "do thing", "do thing")

	e.WaitStatus(1, "completed", 10*time.Second)
	e.AssertMergedFor(1)
}

// TestVerifyCommandFailureBlocksMerge: a failing verify command leaves the
// task merge-failed with the output in its error, main untouched, and the
// task worktree and branch kept.
func TestVerifyCommandFailureBlocksMerge(t *testing.T) {
	e := setupE2E(t, "happy_path")
	e.WriteSakusenYAML(verifyWorkflowYAML(e.StubPath, "echo verify-broke; exit 1"))
	mainBefore := strings.TrimSpace(gitInDir(e.ProjectDir, "rev-parse", "main"))

	e.MustSakusen("create", "--title", "do thing", "do thing")

	e.WaitStatus(1, "merge-failed", 10*time.Second)

	errMsg := e.TaskField(1, "error_message")
	for _, want := range []string{"verify command failed", "exited with code 1", "verify-broke"} {
		if !strings.Contains(errMsg, want) {
			t.Errorf("error_message %q missing %q", errMsg, want)
		}
	}
	verifyLog, err := os.ReadFile(filepath.Join(e.ProjectDir, ".sakusen", "logs", "1", "verify.log"))
	if err != nil {
		t.Errorf("read verify.log: %v", err)
	} else if !strings.Contains(string(verifyLog), "verify-broke") {
		t.Errorf("verify.log missing the verify output:\n%s", verifyLog)
	}
	if got := strings.TrimSpace(gitInDir(e.ProjectDir, "rev-parse", "main")); got != mainBefore {
		t.Errorf("main moved to %s after failed verify, want %s", got, mainBefore)
	}
	branch := e.TaskField(1, "branch")
	if branch == "" {
		t.Fatal("task has no branch")
	}
	e.AssertBranchExists(branch)
	if wt := e.TaskField(1, "worktree_path"); wt == "" {
		t.Error("worktree_path cleared after failed verify")
	} else if _, err := os.Stat(wt); err != nil {
		t.Errorf("worktree removed after failed verify: %v", err)
	}
}

// verifyOnFailureYAML is verifyWorkflowYAML with git.verify_on_failure set.
func verifyOnFailureYAML(stubPath, verifyCommand, mode string) string {
	return strings.Replace(verifyWorkflowYAML(stubPath, verifyCommand),
		"  verify_command:", fmt.Sprintf("  verify_on_failure: %s\n  verify_command:", mode), 1)
}

const failingVerifyCommand = "echo '--- FAIL: TestFlaky (0.00s)'; exit 1"

// TestVerifyOnFailureIgnoreMerges: under verify_on_failure: ignore a failing
// verify still merges; the failure is recorded on the task and nothing else
// is spawned.
func TestVerifyOnFailureIgnoreMerges(t *testing.T) {
	e := setupE2E(t, "verify_fix")
	e.WriteSakusenYAML(verifyOnFailureYAML(e.StubPath, failingVerifyCommand, "ignore"))

	e.MustSakusen("create", "--title", "do thing", "do thing")

	e.WaitStatus(1, "completed", 10*time.Second)
	e.AssertMergedFor(1)

	note := e.TaskField(1, "verify_note")
	for _, want := range []string{"merged anyway", filepath.Join(".sakusen", "logs", "1", "verify.log")} {
		if !strings.Contains(note, want) {
			t.Errorf("verify_note %q missing %q", note, want)
		}
	}
	if ctx := e.TaskField(1, "context"); !strings.Contains(ctx, "Verify note:") {
		t.Errorf("context %q missing the verify note", ctx)
	}
	time.Sleep(500 * time.Millisecond)
	if n := e.DBQueryInt(`SELECT COUNT(*) FROM tasks`); n != 1 {
		t.Errorf("task count = %d, want 1", n)
	}
}

// TestVerifyOnFailureFixTaskSpawnsOneFixTask: under verify_on_failure:
// fix_task a failing verify merges and spawns one fix task; that fix task's
// own failing verify merges too but spawns nothing.
func TestVerifyOnFailureFixTaskSpawnsOneFixTask(t *testing.T) {
	e := setupE2E(t, "verify_fix")
	e.WriteSakusenYAML(verifyOnFailureYAML(e.StubPath, failingVerifyCommand, "fix_task"))

	e.MustSakusen("create", "--title", "do thing", "do thing")

	e.WaitStatus(1, "completed", 10*time.Second)
	e.AssertMergedFor(1)
	if note := e.TaskField(1, "verify_note"); !strings.Contains(note, "Fix task: #2 created") {
		t.Errorf("task 1 verify_note %q missing the fix task", note)
	}

	if p := e.TaskField(2, "priority"); p != "high" {
		t.Errorf("fix task priority = %q, want high", p)
	}
	input := e.TaskField(2, "input")
	for _, want := range []string{failingVerifyCommand, "--- FAIL: TestFlaky", filepath.Join("logs", "1", "verify.log"), "#1"} {
		if !strings.Contains(input, want) {
			t.Errorf("fix task input missing %q:\n%s", want, input)
		}
	}

	e.WaitStatus(2, "completed", 15*time.Second)
	if files := gitInDir(e.ProjectDir, "ls-tree", "--name-only", "main"); !strings.Contains(files, "task-1.txt") || !strings.Contains(files, "task-2.txt") {
		t.Errorf("main files %q, want both tasks' changes merged", files)
	}
	if v := e.TaskField(2, "verify_fix_for"); v != "1" {
		t.Errorf("fix task verify_fix_for = %q, want 1", v)
	}
	if out := e.MustSakusen("tasks", "1"); !strings.Contains(out, "  Verify:      Verify note:") ||
		!strings.Contains(out, "\n               Fix task: #2 created.") {
		t.Errorf("tasks 1 detail missing the indented Verify lines:\n%s", out)
	}
	if note := e.TaskField(2, "verify_note"); !strings.Contains(note, "itself a verify fix task") {
		t.Errorf("task 2 verify_note %q, want the no-recursion note", note)
	}
	time.Sleep(500 * time.Millisecond)
	if n := e.DBQueryInt(`SELECT COUNT(*) FROM tasks`); n != 2 {
		t.Errorf("task count = %d, want 2 (no fix task for the fix task)", n)
	}
}
