//go:build e2e

package e2e

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

func mainSubjects(e *Env) []string {
	return strings.Split(strings.TrimSpace(gitInDir(e.ProjectDir, "log", "main", "--format=%s")), "\n")
}

func mainFiles(e *Env) []string {
	return strings.Fields(gitInDir(e.ProjectDir, "ls-tree", "--name-only", "main"))
}

// TestCheckpointCommitsSquashedAtMerge verifies a later step sees the earlier
// step's checkpoint commit and that the merge lands one title-derived commit
// with no checkpoint subjects on main.
func TestCheckpointCommitsSquashedAtMerge(t *testing.T) {
	e := setupE2E(t, "checkpoints")
	e.WriteSakusenYAML(fmt.Sprintf(`default_agent: stub
agents:
  stub:
    mode: headless
    command: "%s"
poll_interval: 100ms
git:
  base_branch: main
on_complete: merge
workflows:
  - name: two
    steps:
      - name: first
        prompt: "first"
      - name: second
        prompt: "second"
`, e.StubPath))

	e.MustSakusen("create", "--title", "add both files", "-w", "two", "add both files")
	e.WaitStatus(1, "completed", 20*time.Second)

	log, err := os.ReadFile(filepath.Join(e.PromptDir, "second-log.txt"))
	if err != nil {
		t.Fatalf("read second step's log capture: %v", err)
	}
	if !strings.Contains(string(log), "wip(sakusen): 1 first") {
		t.Errorf("second step started on history without the first step's checkpoint:\n%s", log)
	}

	subjects := mainSubjects(e)
	if len(subjects) != 3 || subjects[0] != "feat: add both files" {
		t.Errorf("main subjects = %q, want setup commits + one title-derived commit", subjects)
	}
	for _, s := range subjects {
		if strings.HasPrefix(s, "wip(sakusen)") {
			t.Errorf("checkpoint subject %q reached main", s)
		}
	}
	files := mainFiles(e)
	for _, f := range []string{"a.txt", "b.txt"} {
		if !slices.Contains(files, f) {
			t.Errorf("main missing %s: %v", f, files)
		}
	}
}

// TestCheckpointsSquashedBeforeTmuxStep verifies a tmux step starts on a
// worktree whose headless checkpoints are folded back into staged changes.
func TestCheckpointsSquashedBeforeTmuxStep(t *testing.T) {
	if _, err := exec.LookPath("tmux"); err != nil {
		t.Skip("tmux not on PATH")
	}
	// A private tmux server, so the session never lands on the user's.
	tmuxDir, err := os.MkdirTemp("/tmp", "t")
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv("TMUX_TMPDIR", tmuxDir)
	t.Setenv("TMUX", "")
	_ = os.Unsetenv("TMUX")
	t.Cleanup(func() {
		sock := filepath.Join(tmuxDir, fmt.Sprintf("tmux-%d", os.Getuid()), "default")
		_ = exec.Command("tmux", "-S", sock, "kill-server").Run()
		_ = os.RemoveAll(tmuxDir)
	})

	e := setupE2E(t, "checkpoints")
	e.WriteSakusenYAML(fmt.Sprintf(`default_agent: stub
agents:
  stub:
    mode: headless
    command: "%s"
  shipper:
    mode: tmux
    command: "sleep 300"
poll_interval: 100ms
git:
  base_branch: main
on_complete: none
workflows:
  - name: gated
    steps:
      - name: first
        prompt: "first"
      - name: second
        prompt: "second"
      - name: ship
        prompt: "ship it"
        agent: shipper
        human: true
`, e.StubPath))
	before := mainSubjects(e)

	e.MustSakusen("create", "--title", "add both files", "-w", "gated", "add both files")
	e.WaitStatus(1, "tmux", 20*time.Second)
	t.Cleanup(func() { _, _ = e.Sakusen("stop", "1") })

	wt := e.DBQueryString("SELECT worktree_path FROM tasks WHERE id = 1")
	for _, s := range strings.Split(gitInDir(wt, "log", "--format=%s"), "\n") {
		if strings.HasPrefix(s, "wip(sakusen)") {
			t.Errorf("checkpoint subject %q still on the branch at the tmux step", s)
		}
	}
	staged := strings.Fields(gitInDir(wt, "diff", "--cached", "--name-only"))
	for _, f := range []string{"a.txt", "b.txt"} {
		if !slices.Contains(staged, f) {
			t.Errorf("%s not staged at the tmux step: %v", f, staged)
		}
	}
	if got := mainSubjects(e); !slices.Equal(got, before) {
		t.Errorf("main subjects = %q, want unchanged %q", got, before)
	}
}

// TestPreResumeCheckpoint verifies a transiently failed attempt's edits are
// committed as an interrupted checkpoint before the retry runs, and squashed
// out of main at merge.
func TestPreResumeCheckpoint(t *testing.T) {
	e := setupE2E(t, "transient_retry")
	script := filepath.Join(repoRoot, "tests", "e2e", "testdata", "transient_retry", "flaky.sh")
	counterDir := t.TempDir()
	yaml := transientRetryYAML(script, counterDir, "once", 0)
	yaml = strings.Replace(yaml, `E2E_FLAKY_FAIL_TASK: "1"`, "E2E_FLAKY_FAIL_TASK: \"1\"\n      E2E_FLAKY_WRITE: \"1\"", 1)
	e.WriteSakusenYAML(yaml + "on_complete: merge\n")

	e.MustSakusen("create", "--title", "flaky task", "flaky task")
	e.WaitStatus(1, "completed", 30*time.Second)

	head, err := os.ReadFile(filepath.Join(counterDir, "observed-head"))
	if err != nil {
		t.Fatalf("retried run did not record HEAD: %v", err)
	}
	if got := strings.TrimSpace(string(head)); got != "wip(sakusen): 1 implementing interrupted" {
		t.Errorf("retried run started on HEAD %q, want the interrupted checkpoint", got)
	}
	status, _ := os.ReadFile(filepath.Join(counterDir, "observed-status"))
	for _, line := range strings.Split(strings.TrimSpace(string(status)), "\n") {
		if line != "" && !strings.HasSuffix(line, ".sakusen-output.log") {
			t.Errorf("retried run started on a dirty tree: %q", line)
		}
	}

	subjects := mainSubjects(e)
	if len(subjects) != 3 || subjects[0] != "feat: flaky task" {
		t.Errorf("main subjects = %q, want setup commits + one title-derived commit", subjects)
	}
	if !slices.Contains(mainFiles(e), "interrupted.txt") {
		t.Errorf("main missing the interrupted attempt's file: %v", mainFiles(e))
	}
}

// TestCreateTasksAndWaitIdempotentOnRerun verifies the spawn step's second
// create_tasks_and_wait call (same spec, after the child finished) reuses the
// child instead of spawning another, and the parent completes.
func TestCreateTasksAndWaitIdempotentOnRerun(t *testing.T) {
	e := setupE2E(t, "idempotent_children")
	e.WriteSakusenYAML(fmt.Sprintf(`default_agent: stub
agents:
  stub:
    mode: headless
    command: "%s"
poll_interval: 100ms
git:
  base_branch: main
on_complete: commit
workflows:
  - name: parent
    steps:
      - name: spawn
        prompt: "Spawn the child and wait"
  - name: child
    steps:
      - name: do-work
        prompt: "Do the work for child task #{{task.id}}"
`, e.StubPath))

	e.MustSakusen("create", "--title", "parent task", "-w", "parent", "parent task work")
	e.WaitStatus(1, "awaiting-children", 20*time.Second)
	e.WaitStatus(2, "completed", 20*time.Second)
	e.WaitStatus(1, "completed", 20*time.Second)

	if got := e.DBQueryInt("SELECT COUNT(*) FROM tasks"); got != 2 {
		t.Errorf("task count = %d, want the parent and one child", got)
	}
	if n := len(stubStepCallsFor(e, "spawn")); n != 2 {
		t.Errorf("spawn step ran %d times, want 2 (initial + resume)", n)
	}
	second, err := os.ReadFile(filepath.Join(e.PromptDir, "call-2.json"))
	if err != nil {
		t.Fatalf("read second call: %v", err)
	}
	if got := reusedIDs(t, second); !slices.Equal(got, []int64{2}) {
		t.Errorf("second call reused %v, want [2]:\n%s", got, second)
	}
}

// reusedIDs extracts reused_child_ids from a JSON-RPC session transcript's
// tools/call (id 2) response.
func reusedIDs(t *testing.T, transcript []byte) []int64 {
	t.Helper()
	for _, line := range strings.Split(string(transcript), "\n") {
		var rpc struct {
			ID     int `json:"id"`
			Result struct {
				Content []struct {
					Text string `json:"text"`
				} `json:"content"`
			} `json:"result"`
		}
		if json.Unmarshal([]byte(line), &rpc) != nil || rpc.ID != 2 || len(rpc.Result.Content) == 0 {
			continue
		}
		var res struct {
			Reused []int64 `json:"reused_child_ids"`
		}
		if err := json.Unmarshal([]byte(rpc.Result.Content[0].Text), &res); err != nil {
			t.Fatalf("decode tool result: %v", err)
		}
		return res.Reused
	}
	t.Fatalf("no tools/call response in:\n%s", transcript)
	return nil
}
