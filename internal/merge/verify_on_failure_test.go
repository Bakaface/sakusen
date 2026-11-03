package merge

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/task"
)

// reportRecorder captures every VerifyReport the coordinator emits.
type reportRecorder struct {
	mu      sync.Mutex
	reports []VerifyReport
}

func (r *reportRecorder) record(_ *task.Task, rep VerifyReport) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.reports = append(r.reports, rep)
}

func (r *reportRecorder) all() []VerifyReport {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]VerifyReport(nil), r.reports...)
}

// one returns the single recorded report, failing the test otherwise.
func (r *reportRecorder) one(t *testing.T) VerifyReport {
	t.Helper()
	got := r.all()
	if len(got) != 1 {
		t.Fatalf("got %d verify reports, want 1: %+v", len(got), got)
	}
	return got[0]
}

func reportingCoordinator(dir string, cfg Config, rec *reportRecorder) *Coordinator {
	c := verifyCoordinator(dir, cfg)
	c.SetVerifyReporter(rec.record)
	return c
}

func TestVerifyFailureMergesAnywayWhenNonBlocking(t *testing.T) {
	dir := initRepoWithBranch(t, "fm", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fm")
	branchTip := revParse(t, dir, "fm")
	logsDir := filepath.Join(t.TempDir(), "logs")

	var rec reportRecorder
	coord := reportingCoordinator(dir, Config{
		VerifyCommand:        "echo '--- FAIL: TestX (0.00s)'; exit 1",
		MergeOnVerifyFailure: true,
		TaskLogsDir:          func(int64) string { return logsDir },
	}, &rec)
	tk := &task.Task{ID: 1, Title: "merge anyway", Branch: "fm", Worktree: true, WorktreePath: wt}
	var logs logCapture
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf); err != nil {
		t.Fatalf("Finalize: %v\nlog:\n%s", err, logs.String())
	}
	if got := mainHead(t, dir); got != branchTip {
		t.Errorf("main = %s, want fast-forwarded to %s", got, branchTip)
	}
	if !strings.Contains(logs.String(), "merging anyway") {
		t.Errorf("log missing merge-anyway line:\n%s", logs.String())
	}
	r := rec.one(t)
	if !r.Failed || r.Reason != "exited with code 1" || r.Attempts != 1 {
		t.Errorf("report = %+v, want a failed run exiting with code 1", r)
	}
	if !strings.Contains(r.Salient, "--- FAIL: TestX") {
		t.Errorf("Salient = %q, want the failing test", r.Salient)
	}
	if want := filepath.Join(logsDir, "verify.log"); r.LogPath != want {
		t.Errorf("LogPath = %q, want %q", r.LogPath, want)
	}
	if r.MergedCommit != mainHead(t, dir) || r.BaseBranch != "main" || r.ParentMerge {
		t.Errorf("report = %+v, want merged commit %s on main, not a parent merge", r, mainHead(t, dir))
	}
}

func TestVerifyFailureBlockModeNotReported(t *testing.T) {
	dir := initRepoWithBranch(t, "fbm", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fbm")

	var rec reportRecorder
	coord := reportingCoordinator(dir, Config{VerifyCommand: "exit 1"}, &rec)
	tk := &task.Task{ID: 2, Title: "blocked", Branch: "fbm", Worktree: true, WorktreePath: wt}
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); !errors.Is(err, ErrVerifyFailed) {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed", err)
	}
	if got := rec.all(); len(got) != 0 {
		t.Errorf("got reports %+v, want none", got)
	}
}

func TestVerifyTimeoutMergesAnywayWhenNonBlocking(t *testing.T) {
	dir := initRepoWithBranch(t, "fto2", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fto2")
	branchTip := revParse(t, dir, "fto2")

	var rec reportRecorder
	coord := reportingCoordinator(dir, Config{
		VerifyCommand:        "sleep 30",
		VerifyTimeout:        200 * time.Millisecond,
		MergeOnVerifyFailure: true,
	}, &rec)
	tk := &task.Task{ID: 3, Title: "slow", Branch: "fto2", Worktree: true, WorktreePath: wt}
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	if got := mainHead(t, dir); got != branchTip {
		t.Errorf("main = %s, want fast-forwarded to %s", got, branchTip)
	}
	if r := rec.one(t); !r.Failed || !strings.HasPrefix(r.Reason, "timed out after") {
		t.Errorf("report = %+v, want a timeout", r)
	}
}

func TestVerifyFailureAfterRebaseMergesAnywayWhenNonBlocking(t *testing.T) {
	dir, wtB := setupDivergedBranches(t)

	// Passes on fb's own tip; fails once the rebase brings in a.txt.
	var rec reportRecorder
	coord := reportingCoordinator(dir, Config{VerifyCommand: "test ! -f a.txt", MergeOnVerifyFailure: true}, &rec)
	tk := &task.Task{ID: 4, Title: "beta", Branch: "fb", Worktree: true, WorktreePath: wtB}
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	rebased := revParse(t, wtB, "HEAD")
	if got := mainHead(t, dir); got != rebased {
		t.Errorf("main = %s, want rebased tip %s", got, rebased)
	}
	if r := rec.one(t); !r.Failed || r.MergedCommit != rebased {
		t.Errorf("report = %+v, want a failure on rebased tip %s", r, rebased)
	}
}

func TestVerifyFailureSupersededByPassingReverifyNotReported(t *testing.T) {
	dir, wtB := setupDivergedBranches(t)

	// Fails on fb's own tip; passes once the rebase brings in a.txt.
	var rec reportRecorder
	coord := reportingCoordinator(dir, Config{VerifyCommand: "test -f a.txt", MergeOnVerifyFailure: true}, &rec)
	tk := &task.Task{ID: 5, Title: "beta", Branch: "fb", Worktree: true, WorktreePath: wtB}
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	if got, want := mainHead(t, dir), revParse(t, wtB, "HEAD"); got != want {
		t.Errorf("main = %s, want rebased tip %s", got, want)
	}
	if got := rec.all(); len(got) != 0 {
		t.Errorf("got reports %+v, want none (merged tip passed)", got)
	}
}

func TestVerifyFlakyPassReported(t *testing.T) {
	for _, nonBlocking := range []bool{false, true} {
		name := "block"
		if nonBlocking {
			name = "non-blocking"
		}
		t.Run(name, func(t *testing.T) {
			dir := initRepoWithBranch(t, "ffl", "feature.txt", "feature\n")
			wt := makeWorktree(t, dir, "ffl")
			countFile := filepath.Join(t.TempDir(), "runs")

			var rec reportRecorder
			coord := reportingCoordinator(dir, Config{
				VerifyCommand:        counterCommand(countFile, `if [ "$n" -lt 2 ]; then echo '--- FAIL: TestFlaky (0.00s)'; exit 1; fi`),
				VerifyRetries:        1,
				MergeOnVerifyFailure: nonBlocking,
			}, &rec)
			tk := &task.Task{ID: 6, Title: "flaky", Branch: "ffl", Worktree: true, WorktreePath: wt}
			if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
				t.Fatalf("Finalize: %v", err)
			}
			if r := rec.one(t); r.Failed || r.Attempts != 2 {
				t.Errorf("report = %+v, want a pass on attempt 2", r)
			}
		})
	}
}

func TestVerifyNotReportedWhenNothingToSay(t *testing.T) {
	t.Run("first-attempt pass", func(t *testing.T) {
		dir := initRepoWithBranch(t, "fp", "feature.txt", "feature\n")
		wt := makeWorktree(t, dir, "fp")
		var rec reportRecorder
		coord := reportingCoordinator(dir, Config{VerifyCommand: "true", MergeOnVerifyFailure: true}, &rec)
		tk := &task.Task{ID: 7, Title: "pass", Branch: "fp", Worktree: true, WorktreePath: wt}
		if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
			t.Fatalf("Finalize: %v", err)
		}
		if got := rec.all(); len(got) != 0 {
			t.Errorf("got reports %+v, want none", got)
		}
	})
	t.Run("verify unset", func(t *testing.T) {
		dir := initRepoWithBranch(t, "fu", "feature.txt", "feature\n")
		wt := makeWorktree(t, dir, "fu")
		var rec reportRecorder
		coord := reportingCoordinator(dir, Config{MergeOnVerifyFailure: true}, &rec)
		tk := &task.Task{ID: 8, Title: "unset", Branch: "fu", Worktree: true, WorktreePath: wt}
		if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
			t.Fatalf("Finalize: %v", err)
		}
		if got := rec.all(); len(got) != 0 {
			t.Errorf("got reports %+v, want none", got)
		}
	})
	t.Run("parent merge skipped", func(t *testing.T) {
		f := newParentFixture(t)
		child := f.child(t, 9, "child-s", "s.txt")
		var rec reportRecorder
		c := f.coordinator(Config{VerifyCommand: "exit 1", SkipVerifyParentMerges: true, MergeOnVerifyFailure: true}, nil)
		c.SetVerifyReporter(rec.record)
		if err := c.Finalize(context.Background(), child, "parent", ActionMerge, nil); err != nil {
			t.Fatalf("Finalize: %v", err)
		}
		if got := rec.all(); len(got) != 0 {
			t.Errorf("got reports %+v, want none", got)
		}
	})
}

func TestVerifyInterruptedFailsWhenNonBlocking(t *testing.T) {
	dir := initRepoWithBranch(t, "fi", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fi")
	before := mainHead(t, dir)
	countFile := filepath.Join(t.TempDir(), "runs")

	var rec reportRecorder
	coord := reportingCoordinator(dir, Config{
		VerifyCommand:        counterCommand(countFile, "sleep 30"),
		MergeOnVerifyFailure: true,
	}, &rec)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go func() {
		for {
			if _, err := os.Stat(countFile); err == nil {
				cancel()
				return
			}
			select {
			case <-ctx.Done():
				return
			case <-time.After(10 * time.Millisecond):
			}
		}
	}()
	tk := &task.Task{ID: 10, Title: "cancelled", Branch: "fi", Worktree: true, WorktreePath: wt}
	err := coord.Finalize(ctx, tk, "main", ActionMerge, nil)
	if err == nil || !strings.Contains(err.Error(), "verify command interrupted") {
		t.Fatalf("Finalize err = %v, want an interrupted verify", err)
	}
	if got := mainHead(t, dir); got != before {
		t.Errorf("main moved to %s after interrupted verify, want %s", got, before)
	}
	if got := rec.all(); len(got) != 0 {
		t.Errorf("got reports %+v, want none", got)
	}
}

func TestVerifyFailureParentMergeMergesAnyway(t *testing.T) {
	f := newParentFixture(t)
	child := f.child(t, 11, "child-f", "f.txt")
	var rec reportRecorder
	c := f.coordinator(Config{VerifyCommand: "exit 1", MergeOnVerifyFailure: true}, nil)
	c.SetVerifyReporter(rec.record)

	if err := c.Finalize(context.Background(), child, "parent", ActionMerge, nil); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	if got, want := revParse(t, f.parentWT, "HEAD"), revParse(t, child.WorktreePath, "HEAD"); got != want {
		t.Errorf("parent worktree HEAD = %s, want child tip %s", got, want)
	}
	if r := rec.one(t); !r.Failed || !r.ParentMerge || r.BaseBranch != "parent" {
		t.Errorf("report = %+v, want a failed parent merge into parent", r)
	}
}
