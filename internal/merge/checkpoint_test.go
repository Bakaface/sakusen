package merge

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	gitpkg "github.com/Bakaface/sakusen/internal/git"
	"github.com/Bakaface/sakusen/internal/task"
)

func TestFinalizeSquashesBeforeCommitMessage(t *testing.T) {
	for _, action := range []string{ActionCommit, ActionMerge} {
		t.Run(action, func(t *testing.T) {
			fake := &fakeGitRepo{root: "/fake/repo", lastCommitHash: "abc"}
			coord := newCoordinator(fake, &Lock{}, Config{MaxAttempts: 1, CommitMessageCommand: "echo 'feat: x'"}, nil, nil, nil, nil, nil)
			tk := &task.Task{ID: 1, Title: "t", Branch: "b", Worktree: true, WorktreePath: t.TempDir()}
			if err := coord.Finalize(context.Background(), tk, "main", action, nil); err != nil {
				t.Fatalf("Finalize: %v", err)
			}
			want := []string{"SquashTrailingCheckpoints", "StageAll", "StagedDiff", "Commit"}
			if len(fake.calls) < len(want) || !slices.Equal(fake.calls[:len(want)], want) {
				t.Errorf("calls = %v, want prefix %v", fake.calls, want)
			}
		})
	}
}

func TestFinalizeMergeSquashErrorSkipsVerify(t *testing.T) {
	fake := &fakeGitRepo{root: "/fake/repo", squashErr: errors.New("boom")}
	wt := t.TempDir()
	marker := filepath.Join(wt, "verified")
	coord := newCoordinator(fake, &Lock{}, Config{MaxAttempts: 1, VerifyCommand: "touch verified", VerifyTimeout: time.Minute}, nil, nil, nil, nil, nil)
	tk := &task.Task{ID: 1, Title: "t", Branch: "b", Worktree: true, WorktreePath: wt}
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil)
	if err == nil || !strings.Contains(err.Error(), "checkpoint squash failed") {
		t.Fatalf("Finalize err = %v, want checkpoint squash failure", err)
	}
	if _, err := os.Stat(marker); !os.IsNotExist(err) {
		t.Errorf("verify ran after a failed squash (stat err = %v)", err)
	}
	if slices.Contains(fake.calls, "Commit") || fake.mergeCalls != 0 {
		t.Errorf("commit/merge ran after a failed squash: calls=%v merges=%d", fake.calls, fake.mergeCalls)
	}
}

func TestFinalizeCommitSquashErrorSkipsCommit(t *testing.T) {
	fake := &fakeGitRepo{root: "/fake/repo", squashErr: errors.New("boom")}
	coord := newCoordinator(fake, &Lock{}, Config{MaxAttempts: 1}, nil, nil, nil, nil, nil)
	tk := &task.Task{ID: 1, Title: "t", Branch: "b", Worktree: true, WorktreePath: t.TempDir()}
	if err := coord.Finalize(context.Background(), tk, "main", ActionCommit, nil); err == nil || !strings.Contains(err.Error(), "boom") {
		t.Fatalf("Finalize err = %v, want the squash error", err)
	}
	if slices.Contains(fake.calls, "Commit") {
		t.Errorf("commit ran after a failed squash: calls=%v", fake.calls)
	}
}

func gitIn(t *testing.T, dir string, args ...string) {
	t.Helper()
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("git %v: %v\n%s", args, err, out)
	}
}

// checkpointFixture is a task worktree whose branch carries two checkpoint
// commits of task id on top of its feature commit, plus one dirty file.
func checkpointFixture(t *testing.T, branch string, id int64) (repo, wt string) {
	t.Helper()
	repo = initRepoWithBranch(t, branch, "feature.txt", "feature\n")
	wt = makeWorktree(t, repo, branch)
	for _, step := range []string{"s1", "s2"} {
		if err := os.WriteFile(filepath.Join(wt, step+".txt"), []byte(step+"\n"), 0644); err != nil {
			t.Fatal(err)
		}
		gitIn(t, wt, "add", "-A")
		gitIn(t, wt, "commit", "-m", gitpkg.CheckpointMessage(id, step, false))
	}
	if err := os.WriteFile(filepath.Join(wt, "dirty.txt"), []byte("dirty\n"), 0644); err != nil {
		t.Fatal(err)
	}
	return repo, wt
}

func subjects(t *testing.T, dir, rev string) []string {
	t.Helper()
	return strings.Split(strings.TrimSpace(gitOutput(t, dir, "log", "--format=%s", rev)), "\n")
}

func TestFinalizeMergeSquashesCheckpoints(t *testing.T) {
	repo, wt := checkpointFixture(t, "cp", 9)
	stdin := filepath.Join(t.TempDir(), "stdin.txt")
	t.Setenv("OUT", stdin)
	var recorded []string
	coord := NewCoordinator(repo, &Lock{}, Config{MaxAttempts: 1, CommitMessageCommand: `cat > "$OUT"; echo "feat: widget"`}, nil, nil,
		func(id int64, hash string) error { recorded = append(recorded, hash); return nil }, nil, nil)
	tk := &task.Task{ID: 9, Title: "Add widget", Branch: "cp", Worktree: true, WorktreePath: wt}
	var logs logCapture
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf); err != nil {
		t.Fatalf("Finalize: %v\nlog:\n%s", err, logs.String())
	}

	want := []string{"feat: widget", "feature commit", "init"}
	if got := subjects(t, repo, "main"); !slices.Equal(got, want) {
		t.Errorf("main subjects = %v, want %v", got, want)
	}
	files := strings.Fields(gitOutput(t, repo, "ls-tree", "--name-only", "main"))
	for _, f := range []string{"s1.txt", "s2.txt", "dirty.txt", "feature.txt"} {
		if !slices.Contains(files, f) {
			t.Errorf("main tree missing %s: %v", f, files)
		}
	}
	data, err := os.ReadFile(stdin)
	if err != nil {
		t.Fatal(err)
	}
	for _, f := range []string{"s1.txt", "s2.txt", "dirty.txt"} {
		if !strings.Contains(string(data), "b/"+f) {
			t.Errorf("commit message command diff missing %s", f)
		}
	}
	head := strings.TrimSpace(gitOutput(t, repo, "rev-parse", "main"))
	if !slices.Contains(recorded, head) {
		t.Errorf("recorded commits %v, want the final hash %s", recorded, head)
	}
	if !strings.Contains(logs.String(), "Squashed 2 checkpoint commit(s)") {
		t.Errorf("log missing squash line:\n%s", logs.String())
	}
}

func TestFinalizeCommitSquashesCheckpoints(t *testing.T) {
	repo, wt := checkpointFixture(t, "cpc", 9)
	coord := NewCoordinator(repo, &Lock{}, Config{}, nil, nil, nil, nil, nil)
	tk := &task.Task{ID: 9, Title: "Add widget", Branch: "cpc", Worktree: true, WorktreePath: wt}
	if err := coord.Finalize(context.Background(), tk, "main", ActionCommit, nil); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	want := []string{"feat: add widget", "feature commit", "init"}
	if got := subjects(t, wt, "HEAD"); !slices.Equal(got, want) {
		t.Errorf("worktree subjects = %v, want %v", got, want)
	}
	if status := strings.TrimSpace(gitOutput(t, wt, "status", "--porcelain")); status != "" {
		t.Errorf("worktree not clean after commit:\n%s", status)
	}
}

func TestFinalizeKeepsNonTrailingCheckpoints(t *testing.T) {
	repo := initRepoWithBranch(t, "cpk", "feature.txt", "feature\n")
	wt := makeWorktree(t, repo, "cpk")
	commit := func(file, msg string) {
		if err := os.WriteFile(filepath.Join(wt, file), []byte(file), 0644); err != nil {
			t.Fatal(err)
		}
		gitIn(t, wt, "add", "-A")
		gitIn(t, wt, "commit", "-m", msg)
	}
	commit("a.txt", gitpkg.CheckpointMessage(9, "s1", false))
	commit("child.txt", "feat: child")
	commit("b.txt", gitpkg.CheckpointMessage(9, "s2", false))

	coord := verifyCoordinator(repo, Config{})
	tk := &task.Task{ID: 9, Title: "Add widget", Branch: "cpk", Worktree: true, WorktreePath: wt}
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	want := []string{"feat: add widget", "feat: child", gitpkg.CheckpointMessage(9, "s1", false), "feature commit", "init"}
	if got := subjects(t, repo, "main"); !slices.Equal(got, want) {
		t.Errorf("main subjects = %v, want %v", got, want)
	}
}
