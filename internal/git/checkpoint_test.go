package git

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

func gitOut(t *testing.T, dir string, args ...string) string {
	t.Helper()
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("git %v: %v\n%s", args, err, out)
	}
	return strings.TrimSpace(string(out))
}

func commitFile(t *testing.T, dir, name, content, msg string) {
	t.Helper()
	if err := os.WriteFile(filepath.Join(dir, name), []byte(content), 0644); err != nil {
		t.Fatal(err)
	}
	gitOut(t, dir, "add", "-A")
	gitOut(t, dir, "commit", "-m", msg)
}

func TestCheckpointMessageFormat(t *testing.T) {
	if got := CheckpointMessage(714, "implement", false); got != "wip(sakusen): 714 implement" {
		t.Errorf("success message = %q", got)
	}
	if got := CheckpointMessage(714, "implement", true); got != "wip(sakusen): 714 implement interrupted" {
		t.Errorf("interrupted message = %q", got)
	}
	if strings.HasPrefix("wip(sakusen): 7140 x", CheckpointPrefix(714)) {
		t.Error("prefix of task 714 must not match task 7140")
	}
	if strings.HasPrefix("wip(sakusen): 714 x", CheckpointPrefix(71)) {
		t.Error("prefix of task 71 must not match task 714")
	}
}

func TestSquashTrailingCheckpoints_SquashesRun(t *testing.T) {
	dir := initTestRepo(t)
	base := gitOut(t, dir, "rev-parse", "HEAD")
	commitFile(t, dir, "a.txt", "a", CheckpointMessage(7, "a", false))
	commitFile(t, dir, "b.txt", "b", CheckpointMessage(7, "b", true))
	if err := os.WriteFile(filepath.Join(dir, "c.txt"), []byte("c"), 0644); err != nil {
		t.Fatal(err)
	}

	r := NewRepo(dir)
	n, err := r.SquashTrailingCheckpoints(dir, 7)
	if err != nil || n != 2 {
		t.Fatalf("SquashTrailingCheckpoints = %d, %v; want 2, nil", n, err)
	}
	if head := gitOut(t, dir, "rev-parse", "HEAD"); head != base {
		t.Errorf("HEAD = %s, want base %s", head, base)
	}
	if staged := gitOut(t, dir, "diff", "--cached", "--name-only"); staged != "a.txt\nb.txt" {
		t.Errorf("staged = %q, want a.txt and b.txt", staged)
	}
	if untracked := gitOut(t, dir, "status", "--porcelain", "c.txt"); untracked != "?? c.txt" {
		t.Errorf("c.txt status = %q, want untracked", untracked)
	}

	n, err = r.SquashTrailingCheckpoints(dir, 7)
	if err != nil || n != 0 {
		t.Errorf("second call = %d, %v; want 0, nil", n, err)
	}
}

func TestSquashTrailingCheckpoints_StopsAtOtherCommit(t *testing.T) {
	dir := initTestRepo(t)
	commitFile(t, dir, "a.txt", "a", CheckpointMessage(7, "a", false))
	commitFile(t, dir, "agent.txt", "x", "feat: agent")
	agent := gitOut(t, dir, "rev-parse", "HEAD")
	commitFile(t, dir, "b.txt", "b", CheckpointMessage(7, "b", false))

	n, err := NewRepo(dir).SquashTrailingCheckpoints(dir, 7)
	if err != nil || n != 1 {
		t.Fatalf("SquashTrailingCheckpoints = %d, %v; want 1, nil", n, err)
	}
	if head := gitOut(t, dir, "rev-parse", "HEAD"); head != agent {
		t.Errorf("HEAD = %s, want the agent commit %s", head, agent)
	}
}

func TestSquashTrailingCheckpoints_IgnoresOtherTask(t *testing.T) {
	dir := initTestRepo(t)
	commitFile(t, dir, "a.txt", "a", CheckpointMessage(8, "a", false))
	head := gitOut(t, dir, "rev-parse", "HEAD")

	n, err := NewRepo(dir).SquashTrailingCheckpoints(dir, 7)
	if err != nil || n != 0 {
		t.Fatalf("SquashTrailingCheckpoints = %d, %v; want 0, nil", n, err)
	}
	if got := gitOut(t, dir, "rev-parse", "HEAD"); got != head {
		t.Errorf("HEAD moved to %s", got)
	}
}

func TestSquashTrailingCheckpoints_StopsAtMerge(t *testing.T) {
	dir := initTestRepo(t)
	gitOut(t, dir, "checkout", "-b", "side")
	commitFile(t, dir, "side.txt", "s", "feat: side")
	gitOut(t, dir, "checkout", "main")
	commitFile(t, dir, "main.txt", "m", "feat: main")
	gitOut(t, dir, "merge", "--no-ff", "-m", CheckpointMessage(7, "merge", false), "side")
	head := gitOut(t, dir, "rev-parse", "HEAD")

	n, err := NewRepo(dir).SquashTrailingCheckpoints(dir, 7)
	if err != nil || n != 0 {
		t.Fatalf("SquashTrailingCheckpoints = %d, %v; want 0, nil", n, err)
	}
	if got := gitOut(t, dir, "rev-parse", "HEAD"); got != head {
		t.Errorf("HEAD moved to %s", got)
	}
}
