package merge

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	gitpkg "github.com/Bakaface/sakusen/internal/git"
	"github.com/Bakaface/sakusen/internal/task"
)

// advanceMain returns a shell snippet that adds an empty commit to main in
// the repo root, simulating another task merging.
func advanceMain(dir string) string {
	return fmt.Sprintf("git -C %q commit --allow-empty -q -m moved", dir)
}

func assertCleanCheckout(t *testing.T, dir string) {
	t.Helper()
	if dirty, err := gitpkg.NewRepo(dir).HasChanges(); err != nil {
		t.Fatalf("HasChanges: %v", err)
	} else if dirty {
		out, _ := exec.Command("git", "-C", dir, "status", "--porcelain").CombinedOutput()
		t.Fatalf("main checkout dirty:\n%s", out)
	}
}

func TestBaseMovedAfterRebaseOnLastAttemptStillMerges(t *testing.T) {
	dir, wtB := setupDivergedBranches(t)
	countFile := filepath.Join(t.TempDir(), "runs")

	// Run 2 is the verify after attempt 1's rebase: main advances between
	// that successful rebase and attempt 2/2's fast-forward.
	coord := NewCoordinator(dir, &Lock{}, Config{
		MaxAttempts:         2,
		BlockedPollInterval: 10 * time.Millisecond,
		VerifyCommand:       counterCommand(countFile, fmt.Sprintf(`if [ "$n" -eq 2 ]; then %s; fi`, advanceMain(dir))),
	}, nil, nil, nil, nil, nil)
	tk := &task.Task{ID: 40, Title: "beta", Branch: "fb", Worktree: true, WorktreePath: wtB}
	var logs logCapture
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf); err != nil {
		t.Fatalf("Finalize: %v\nlog:\n%s", err, logs.String())
	}

	if got, want := mainHead(t, dir), strings.TrimSpace(gitOutput(t, wtB, "rev-parse", "HEAD")); got != want {
		t.Errorf("main = %s, want task tip %s", got, want)
	}
	moved := strings.TrimSpace(gitOutput(t, dir, "log", "--format=%H", "--grep=^moved$", "main"))
	if moved == "" {
		t.Fatal("moved commit not found on main")
	}
	if ok, err := gitpkg.NewRepo(dir).IsAncestor(dir, moved, "main"); err != nil {
		t.Fatalf("IsAncestor: %v", err)
	} else if !ok {
		t.Errorf("moved commit %s is not on main", moved)
	}
	log := logs.String()
	if !strings.Contains(log, "main moved during rebase; retrying without consuming an attempt (round 1/10)") {
		t.Errorf("log missing the uncounted round:\n%s", log)
	}
	if strings.Contains(log, "round 2/") {
		t.Errorf("log has a second round:\n%s", log)
	}
	assertCleanCheckout(t, dir)
}

func TestBaseKeepsMovingFailsAfterMaxRebaseRounds(t *testing.T) {
	dir, wtB := setupDivergedBranches(t)

	coord := NewCoordinator(dir, &Lock{}, Config{
		MaxAttempts:         2,
		MaxRebaseRounds:     3,
		BlockedPollInterval: 10 * time.Millisecond,
		VerifyCommand:       advanceMain(dir),
	}, nil, nil, nil, nil, nil)
	tk := &task.Task{ID: 41, Title: "beta", Branch: "fb", Worktree: true, WorktreePath: wtB}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if !errors.Is(err, ErrBaseKeptMoving) {
		t.Fatalf("Finalize err = %v, want ErrBaseKeptMoving\nlog:\n%s", err, logs.String())
	}
	if !strings.Contains(err.Error(), "main advanced after each of 3 successful rebases") {
		t.Errorf("error should name the base and the round cap: %v", err)
	}

	log := logs.String()
	for _, round := range []string{"round 1/3", "round 2/3", "round 3/3"} {
		if !strings.Contains(log, round) {
			t.Errorf("log missing %q:\n%s", round, log)
		}
	}
	if strings.Contains(log, "round 4/3") {
		t.Errorf("log exceeds the round cap:\n%s", log)
	}

	if strings.Contains(gitOutput(t, dir, "ls-tree", "--name-only", "main"), "b.txt") {
		t.Error("task's b.txt landed on main despite the failure")
	}
	gitDir := strings.TrimSpace(gitOutput(t, wtB, "rev-parse", "--absolute-git-dir"))
	if _, err := os.Stat(filepath.Join(gitDir, "rebase-merge")); !os.IsNotExist(err) {
		t.Error("worktree left mid-rebase")
	}
	assertCleanCheckout(t, dir)
}

func TestBaseMovedDuringConflictResolverStillMerges(t *testing.T) {
	dir := initRepoWithBranch(t, "feat", "shared.txt", "from-feature\n")
	if err := os.WriteFile(filepath.Join(dir, "shared.txt"), []byte("from-main\n"), 0644); err != nil {
		t.Fatal(err)
	}
	runIn(t, dir, "git", "add", "-A")
	runIn(t, dir, "git", "commit", "-m", "main edit")
	wt := makeWorktree(t, dir, "feat")

	resolveCalls := 0
	resolver := func(ctx context.Context, tk *task.Task, conflictFiles []string) error {
		resolveCalls++
		if err := os.WriteFile(filepath.Join(tk.WorktreePath, "shared.txt"), []byte("resolved\n"), 0644); err != nil {
			return err
		}
		if out, err := exec.Command("git", "-C", tk.WorktreePath, "add", "shared.txt").CombinedOutput(); err != nil {
			return fmt.Errorf("git add: %v: %s", err, out)
		}
		if resolveCalls == 1 {
			// Another task lands on main while the resolver runs.
			if err := os.WriteFile(filepath.Join(dir, "other.txt"), []byte("other\n"), 0644); err != nil {
				return err
			}
			for _, args := range [][]string{{"add", "other.txt"}, {"commit", "-q", "-m", "other"}} {
				if out, err := exec.Command("git", append([]string{"-C", dir}, args...)...).CombinedOutput(); err != nil {
					return fmt.Errorf("git %v: %v: %s", args, err, out)
				}
			}
		}
		return nil
	}

	coord := NewCoordinator(dir, &Lock{}, Config{
		MaxAttempts:         2,
		BlockedPollInterval: 10 * time.Millisecond,
	}, resolver, nil, nil, nil, nil)
	tk := &task.Task{ID: 42, Title: "conflicting feature", Branch: "feat", Worktree: true, WorktreePath: wt}
	var logs logCapture
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf); err != nil {
		t.Fatalf("Finalize: %v\nlog:\n%s", err, logs.String())
	}

	if resolveCalls != 1 {
		t.Errorf("resolver called %d times, want 1", resolveCalls)
	}
	log := logs.String()
	resolved := strings.Index(log, "Conflicts resolved, continuing rebase...")
	round := strings.Index(log, "round 1/10")
	if resolved < 0 || round < resolved {
		t.Errorf("log should show the resolver finishing, then an uncounted round:\n%s", log)
	}
	if got := gitOutput(t, dir, "show", "main:shared.txt"); got != "resolved\n" {
		t.Errorf("main:shared.txt = %q, want resolved", got)
	}
	if got := gitOutput(t, dir, "show", "main:other.txt"); got != "other\n" {
		t.Errorf("main:other.txt = %q, want other", got)
	}
	if got, want := mainHead(t, dir), strings.TrimSpace(gitOutput(t, wt, "rev-parse", "HEAD")); got != want {
		t.Errorf("main = %s, want task tip %s", got, want)
	}
	assertCleanCheckout(t, dir)
}

func TestNonDivergenceMergeFailureStillCounts(t *testing.T) {
	dir := initRepoWithBranch(t, "fs", "f.txt", "f\n")
	wt := makeWorktree(t, dir, "fs")
	if err := os.MkdirAll(filepath.Join(wt, "scratch"), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(wt, "scratch", "x.txt"), []byte("task\n"), 0644); err != nil {
		t.Fatal(err)
	}
	runIn(t, wt, "git", "add", "-A")
	runIn(t, wt, "git", "commit", "-q", "-m", "add scratch")

	// Ignored by the readiness check, but the fast-forward refuses to
	// overwrite it while main is still an ancestor of the task branch.
	untracked := filepath.Join(dir, "scratch", "x.txt")
	if err := os.MkdirAll(filepath.Dir(untracked), 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(untracked, []byte("user\n"), 0644); err != nil {
		t.Fatal(err)
	}

	coord := NewCoordinator(dir, &Lock{}, Config{
		MaxAttempts:         2,
		BlockedPollInterval: 10 * time.Millisecond,
		IgnorePaths:         []string{"scratch/**"},
	}, nil, nil, nil, nil, nil)
	tk := &task.Task{ID: 43, Title: "scratch", Branch: "fs", Worktree: true, WorktreePath: wt}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if err == nil || !strings.Contains(err.Error(), "merge failed after 2 attempts") {
		t.Fatalf("Finalize err = %v, want merge failed after 2 attempts\nlog:\n%s", err, logs.String())
	}
	if errors.Is(err, ErrBaseKeptMoving) {
		t.Errorf("non-divergence failure reported as ErrBaseKeptMoving: %v", err)
	}
	log := logs.String()
	if strings.Contains(log, "without consuming an attempt") {
		t.Errorf("non-divergence failure was not counted:\n%s", log)
	}
	if n := strings.Count(log, "failed (counted)"); n != 2 {
		t.Errorf("counted failures = %d, want 2:\n%s", n, log)
	}
	if data, err := os.ReadFile(untracked); err != nil || string(data) != "user\n" {
		t.Errorf("untracked file changed: %q, %v", data, err)
	}
}

func TestVerifyFailureInUncountedRoundEndsMerge(t *testing.T) {
	dir, wtB := setupDivergedBranches(t)
	countFile := filepath.Join(t.TempDir(), "runs")

	// Run 2 (after attempt 1's rebase) advances main; run 3, the verify
	// inside the uncounted round, fails.
	coord := NewCoordinator(dir, &Lock{}, Config{
		MaxAttempts:         2,
		BlockedPollInterval: 10 * time.Millisecond,
		VerifyCommand: counterCommand(countFile,
			fmt.Sprintf(`if [ "$n" -eq 2 ]; then %s; fi; if [ "$n" -eq 3 ]; then exit 1; fi`, advanceMain(dir))),
	}, nil, nil, nil, nil, nil)
	tk := &task.Task{ID: 44, Title: "beta", Branch: "fb", Worktree: true, WorktreePath: wtB}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if !errors.Is(err, ErrVerifyFailed) {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed\nlog:\n%s", err, logs.String())
	}
	if errors.Is(err, ErrBaseKeptMoving) {
		t.Errorf("verify failure reported as ErrBaseKeptMoving: %v", err)
	}
	log := logs.String()
	if !strings.Contains(log, "round 1/10") || strings.Contains(log, "round 2/") {
		t.Errorf("want exactly one uncounted round:\n%s", log)
	}
	if strings.Contains(gitOutput(t, dir, "ls-tree", "--name-only", "main"), "b.txt") {
		t.Error("task's b.txt landed on main despite the verify failure")
	}
	assertCleanCheckout(t, dir)
}

func TestVerifyInUncountedRoundReportsMergedTip(t *testing.T) {
	for _, tc := range []struct {
		name       string
		script     string
		wantReport bool
	}{
		// Run 2 (after attempt 1's rebase) advances main; run 3, the verify
		// inside the uncounted round, decides the merged tip's outcome.
		{"fails in round", `if [ "$n" -eq 2 ]; then %s; fi; if [ "$n" -eq 3 ]; then exit 1; fi`, true},
		{"passes in round", `if [ "$n" -eq 2 ]; then %s; exit 1; fi`, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			dir, wtB := setupDivergedBranches(t)
			countFile := filepath.Join(t.TempDir(), "runs")
			var rec reportRecorder
			coord := NewCoordinator(dir, &Lock{}, Config{
				MaxAttempts:          2,
				BlockedPollInterval:  10 * time.Millisecond,
				VerifyCommand:        counterCommand(countFile, fmt.Sprintf(tc.script, advanceMain(dir))),
				MergeOnVerifyFailure: true,
			}, nil, nil, nil, nil, nil)
			coord.SetVerifyReporter(rec.record)
			tk := &task.Task{ID: 45, Title: "beta", Branch: "fb", Worktree: true, WorktreePath: wtB}
			var logs logCapture
			if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf); err != nil {
				t.Fatalf("Finalize: %v\nlog:\n%s", err, logs.String())
			}
			if !strings.Contains(logs.String(), "round 1/10") {
				t.Fatalf("want an uncounted round:\n%s", logs.String())
			}
			head := mainHead(t, dir)
			if want := strings.TrimSpace(gitOutput(t, wtB, "rev-parse", "HEAD")); head != want {
				t.Errorf("main = %s, want task tip %s", head, want)
			}
			got := rec.all()
			if !tc.wantReport {
				if len(got) != 0 {
					t.Errorf("got reports %+v, want none (merged tip passed)", got)
				}
				return
			}
			if r := rec.one(t); !r.Failed || r.MergedCommit != head {
				t.Errorf("report = %+v, want a failure on merged tip %s", r, head)
			}
		})
	}
}

func TestAncestryCheckErrorStillCounts(t *testing.T) {
	fake := &fakeGitRepo{root: "/fake/repo", mergeFailCount: 5, isAncestorErr: errors.New("simulated merge-base failure")}
	coord := newCoordinator(fake, &Lock{}, Config{MaxAttempts: 2, BlockedPollInterval: 10 * time.Millisecond},
		func(context.Context, *task.Task, []string) error { return nil }, nil, nil, nil, nil)
	tk := &task.Task{ID: 45, Branch: "fb", Worktree: true, WorktreePath: "/fake/wt"}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if err == nil || !strings.Contains(err.Error(), "merge failed after 2 attempts") {
		t.Fatalf("Finalize err = %v, want merge failed after 2 attempts\nlog:\n%s", err, logs.String())
	}
	if errors.Is(err, ErrBaseKeptMoving) {
		t.Errorf("ancestry check error reported as ErrBaseKeptMoving: %v", err)
	}
	if strings.Contains(logs.String(), "without consuming an attempt") {
		t.Errorf("ancestry check error took an uncounted round:\n%s", logs.String())
	}
}

func TestReadinessCheckErrorAfterRebaseStillCounts(t *testing.T) {
	// ChangedPathsIn: call 1 is the pre-loop wait, call 2 attempt 1's
	// under-lock check (ff then fails); from call 3 the check itself errors
	// while base has moved past the task branch.
	fake := &fakeGitRepo{root: "/fake/repo", mergeFailCount: 1, changedErrFrom: 3, notAncestor: true}
	coord := newCoordinator(fake, &Lock{}, Config{MaxAttempts: 2, BlockedPollInterval: 10 * time.Millisecond},
		func(context.Context, *task.Task, []string) error { return nil }, nil, nil, nil, nil)
	tk := &task.Task{ID: 46, Branch: "fb", Worktree: true, WorktreePath: "/fake/wt"}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if err == nil || !strings.Contains(err.Error(), "merge failed after 2 attempts") {
		t.Fatalf("Finalize err = %v, want merge failed after 2 attempts\nlog:\n%s", err, logs.String())
	}
	if strings.Contains(logs.String(), "without consuming an attempt") {
		t.Errorf("readiness check error took an uncounted round:\n%s", logs.String())
	}
}
