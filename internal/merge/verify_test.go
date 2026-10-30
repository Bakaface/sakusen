package merge

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/task"
)

// logCapture collects Finalize log lines.
type logCapture struct {
	mu    sync.Mutex
	lines []string
}

func (l *logCapture) logf(format string, args ...any) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.lines = append(l.lines, fmt.Sprintf(format, args...))
}

func (l *logCapture) String() string {
	l.mu.Lock()
	defer l.mu.Unlock()
	return strings.Join(l.lines, "\n")
}

func verifyCoordinator(dir string, cfg Config) *Coordinator {
	cfg.MaxAttempts = 2
	cfg.BlockedPollInterval = 10 * time.Millisecond
	return NewCoordinator(dir, &Lock{}, cfg, nil, nil, nil, nil, nil)
}

func mainHead(t *testing.T, dir string) string {
	t.Helper()
	return strings.TrimSpace(gitOutput(t, dir, "rev-parse", "main"))
}

func TestVerifyCommandPassMerges(t *testing.T) {
	dir := initRepoWithBranch(t, "fv", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fv")
	branchTip := strings.TrimSpace(gitOutput(t, dir, "rev-parse", "fv"))

	// Runs in the worktree root, where the task's file exists.
	coord := verifyCoordinator(dir, Config{VerifyCommand: "test -f feature.txt", VerifyTimeout: time.Minute})
	tk := &task.Task{ID: 1, Title: "verify pass", Branch: "fv", Worktree: true, WorktreePath: wt}
	var logs logCapture
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf); err != nil {
		t.Fatalf("Finalize: %v\nlog:\n%s", err, logs.String())
	}
	if got := mainHead(t, dir); got != branchTip {
		t.Errorf("main = %s, want fast-forwarded to %s", got, branchTip)
	}
	if !strings.Contains(logs.String(), "Verify command passed") {
		t.Errorf("log missing pass line:\n%s", logs.String())
	}
}

func TestVerifyCommandFailureBlocksMerge(t *testing.T) {
	dir := initRepoWithBranch(t, "fx", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fx")
	before := mainHead(t, dir)

	coord := verifyCoordinator(dir, Config{VerifyCommand: "echo first-line; echo tests broke >&2; exit 3"})
	tk := &task.Task{ID: 2, Title: "verify fail", Branch: "fx", Worktree: true, WorktreePath: wt}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if !errors.Is(err, ErrVerifyFailed) {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed", err)
	}
	for _, want := range []string{"exited with code 3", "tests broke"} {
		if !strings.Contains(err.Error(), want) {
			t.Errorf("error %q missing %q", err, want)
		}
	}
	for _, want := range []string{"first-line", "tests broke", "exited with code 3"} {
		if !strings.Contains(logs.String(), want) {
			t.Errorf("log missing %q:\n%s", want, logs.String())
		}
	}
	if got := mainHead(t, dir); got != before {
		t.Errorf("main moved to %s after failed verify, want %s", got, before)
	}
	if _, err := os.Stat(wt); err != nil {
		t.Errorf("worktree removed after failed verify: %v", err)
	}
	if strings.TrimSpace(gitOutput(t, dir, "branch", "--list", "fx")) == "" {
		t.Error("task branch deleted after failed verify")
	}
}

func TestVerifyCommandTimeoutBlocksMerge(t *testing.T) {
	dir := initRepoWithBranch(t, "ft", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "ft")
	before := mainHead(t, dir)

	// The backgrounded sleep holds the output pipe open, so the timeout only
	// returns promptly if the whole process group is killed.
	coord := verifyCoordinator(dir, Config{VerifyCommand: "sleep 30 & sleep 30", VerifyTimeout: 200 * time.Millisecond})
	tk := &task.Task{ID: 3, Title: "verify timeout", Branch: "ft", Worktree: true, WorktreePath: wt}
	start := time.Now()
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil)
	if elapsed := time.Since(start); elapsed > 3*time.Second {
		t.Errorf("Finalize took %s, want the timeout to kill the command promptly", elapsed)
	}
	if !errors.Is(err, ErrVerifyFailed) || !strings.Contains(err.Error(), "timed out after 200ms") {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed timeout", err)
	}
	if got := mainHead(t, dir); got != before {
		t.Errorf("main moved to %s after verify timeout, want %s", got, before)
	}
}

// setupDivergedBranches returns a repo whose main already contains branch
// fa's a.txt, plus a worktree for fb, which forked before fa landed.
func setupDivergedBranches(t *testing.T) (dir, wtB string) {
	t.Helper()
	dir = initRepoWithBranch(t, "fa", "a.txt", "alpha\n")
	runIn(t, dir, "git", "checkout", "-b", "fb")
	if err := os.WriteFile(filepath.Join(dir, "b.txt"), []byte("beta\n"), 0644); err != nil {
		t.Fatal(err)
	}
	runIn(t, dir, "git", "add", "-A")
	runIn(t, dir, "git", "commit", "-m", "beta commit")
	runIn(t, dir, "git", "checkout", "main")
	runIn(t, dir, "git", "merge", "--ff-only", "fa")
	return dir, makeWorktree(t, dir, "fb")
}

func TestVerifyCommandRerunsAfterRebase(t *testing.T) {
	dir, wtB := setupDivergedBranches(t)
	countFile := filepath.Join(t.TempDir(), "runs")

	coord := verifyCoordinator(dir, Config{VerifyCommand: fmt.Sprintf("echo run >> %q", countFile)})
	tk := &task.Task{ID: 4, Title: "beta", Branch: "fb", Worktree: true, WorktreePath: wtB}
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	data, err := os.ReadFile(countFile)
	if err != nil {
		t.Fatal(err)
	}
	if runs := strings.Count(string(data), "run"); runs != 2 {
		t.Errorf("verify ran %d times, want 2 (before merge and after rebase)", runs)
	}
	if got, want := mainHead(t, dir), strings.TrimSpace(gitOutput(t, wtB, "rev-parse", "HEAD")); got != want {
		t.Errorf("main = %s, want rebased tip %s", got, want)
	}
}

func TestVerifyCommandFailureAfterRebaseBlocksMerge(t *testing.T) {
	dir, wtB := setupDivergedBranches(t)
	before := mainHead(t, dir)

	// Passes on fb's own tip; fails once the rebase brings in a.txt.
	coord := verifyCoordinator(dir, Config{VerifyCommand: "test ! -f a.txt"})
	tk := &task.Task{ID: 5, Title: "beta", Branch: "fb", Worktree: true, WorktreePath: wtB}
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil)
	if !errors.Is(err, ErrVerifyFailed) {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed", err)
	}
	if got := mainHead(t, dir); got != before {
		t.Errorf("main moved to %s after failed re-verify, want %s", got, before)
	}
}

func TestOutputTail(t *testing.T) {
	if got := outputTail("  short\n", 100); got != "short" {
		t.Errorf("outputTail(short) = %q", got)
	}
	got := outputTail("aaaa\nbbbb\ncccc", 7)
	if got != "... (truncated)\ncccc" {
		t.Errorf("outputTail(long) = %q", got)
	}
}

func TestSalientVerifyLines(t *testing.T) {
	spam := strings.Repeat("2026/10/29 12:00:00 daemon: reloading project context\n", 400)
	manyFails := ""
	for i := range 200 {
		manyFails += fmt.Sprintf("--- FAIL: TestNumber%03d (0.00s)\n", i)
	}
	tests := []struct {
		name    string
		output  string
		want    []string // must appear, in this order
		notWant []string
	}{
		{
			name: "go test failure buried in log spam",
			output: spam + "--- FAIL: TestReal (0.01s)\n    x_test.go:12: want 1 got 2\n" + spam +
				"FAIL\nFAIL\tgithub.com/x/pkg\t1.2s\n",
			want:    []string{"--- FAIL: TestReal (0.01s)", "    x_test.go:12: want 1 got 2", "FAIL\tgithub.com/x/pkg\t1.2s"},
			notWant: []string{"reloading project context"},
		},
		{
			name:   "nested subtest",
			output: "--- FAIL: TestA (0.00s)\n    --- FAIL: TestA/sub (0.00s)\n        a_test.go:5: boom\nok\n",
			want:   []string{"--- FAIL: TestA (0.00s)", "    --- FAIL: TestA/sub (0.00s)", "        a_test.go:5: boom"},
		},
		{
			name: "panic with goroutine lines",
			output: "noise\npanic: runtime error: index out of range [3] with length 3\n\ngoroutine 7 [running]:\n" +
				"pkg.f(...)\n\t/x/f.go:10\npkg.g()\n\t/x/g.go:20\nbeyond-context\n",
			want:    []string{"panic: runtime error: index out of range", "goroutine 7 [running]:", "pkg.f(...)", "\t/x/f.go:10", "pkg.g()"},
			notWant: []string{"noise", "beyond-context"},
		},
		{
			name:    "data race",
			output:  "noise\n==================\nWARNING: DATA RACE\nWrite at 0x00c by goroutine 8:\n  pkg.h()\n      /x/h.go:3 +0x44\n\nPrevious read at 0x00c by goroutine 7:\n  later\n",
			want:    []string{"WARNING: DATA RACE", "Write at 0x00c by goroutine 8:", "  pkg.h()", "Previous read at 0x00c by goroutine 7:"},
			notWant: []string{"noise", "later"},
		},
		{
			name:   "duplicate package FAIL lines",
			output: "FAIL\tgithub.com/x/pkg\t1.2s\nFAIL\tgithub.com/x/pkg\t1.2s\n",
			want:   []string{"FAIL\tgithub.com/x/pkg\t1.2s"},
		},
		{
			name:    "verbose layout puts the assertion first",
			output:  "=== RUN   TestV\n    v_test.go:9: expected thing\n--- FAIL: TestV (0.00s)\n",
			want:    []string{"    v_test.go:9: expected thing", "--- FAIL: TestV (0.00s)"},
			notWant: []string{"=== RUN"},
		},
		{
			name: "verbose layout keeps at most three preceding assertions",
			output: "=== RUN   TestW\n    w_test.go:1: first\n    w_test.go:2: second\n    w_test.go:3: third\n" +
				"    w_test.go:4: fourth\n--- FAIL: TestW (0.00s)\n",
			want:    []string{"second", "third", "fourth", "--- FAIL: TestW"},
			notWant: []string{"first", "=== RUN"},
		},
		{
			name:    "preceding context stops at a non-assertion line",
			output:  "    w_test.go:1: early\nlog spam\n--- FAIL: TestX (0.00s)\n",
			want:    []string{"--- FAIL: TestX"},
			notWant: []string{"early", "log spam"},
		},
		{
			name: "following context is capped",
			output: "--- FAIL: TestY (0.00s)\n    y_test.go:1: line1\n    y_test.go:2: line2\n    y_test.go:3: line3\n" +
				"    y_test.go:4: line4\n    y_test.go:5: line5\n    y_test.go:6: line6\n    y_test.go:7: line7\n",
			want:    []string{"--- FAIL: TestY", "line1", "line2", "line3", "line4", "line5"},
			notWant: []string{"line6", "line7"},
		},
		{
			name: "mise task prefixes",
			output: "[lint] $ echo lint-ok\n[test] --- FAIL: TestReal (0.01s)\n[test]     a_test.go:5: boom\n" +
				"[lint] lint-ok\n[test] panic: oops\n[test] goroutine 1 [running]:\n[test] FAIL\tsalcheck\t0.3s\n",
			want:    []string{"[test] --- FAIL: TestReal (0.01s)", "[test]     a_test.go:5: boom", "[test] panic: oops", "goroutine 1", "[test] FAIL\tsalcheck\t0.3s"},
			notWant: []string{"lint-ok"},
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			got := salientVerifyLines(tt.output)
			pos := 0
			for _, w := range tt.want {
				i := strings.Index(got[pos:], w)
				if i < 0 {
					t.Fatalf("missing %q (in order) in:\n%s", w, got)
				}
				pos += i + len(w)
			}
			for _, nw := range tt.notWant {
				if strings.Contains(got, nw) {
					t.Errorf("unexpected %q in:\n%s", nw, got)
				}
			}
		})
	}

	t.Run("duplicates appear once", func(t *testing.T) {
		got := salientVerifyLines("FAIL\tpkg\t1s\nFAIL\tpkg\t1s\n")
		if n := strings.Count(got, "FAIL\tpkg"); n != 1 {
			t.Errorf("FAIL\\tpkg appears %d times in %q", n, got)
		}
	})
	t.Run("bare FAIL is not a marker", func(t *testing.T) {
		if got := salientVerifyLines("ok\nFAIL\n"); got != "" {
			t.Errorf("salientVerifyLines = %q, want empty", got)
		}
	})
	t.Run("capped", func(t *testing.T) {
		got := salientVerifyLines(manyFails)
		note := got[strings.LastIndexByte(got, '\n')+1:]
		if !strings.HasSuffix(got, "more salient lines)") {
			t.Fatalf("result does not end with the cap note:\n%s", got)
		}
		if body := len(got) - len(note); body > maxVerifySalientBytes {
			t.Errorf("salient body is %d bytes, want <= %d", body, maxVerifySalientBytes)
		}
	})
	t.Run("no markers", func(t *testing.T) {
		if got := salientVerifyLines(spam); got != "" {
			t.Errorf("salientVerifyLines = %q, want empty", got)
		}
	})
}

func TestVerifyFailureErrorLeadsWithFailingTest(t *testing.T) {
	dir := initRepoWithBranch(t, "fs", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fs")

	cmd := `echo "--- FAIL: TestReal (0.01s)"; echo "    real_test.go:42: want ready got stale"; ` +
		`i=0; while [ $i -lt 2000 ]; do echo "log line $i padding padding padding padding"; i=$((i+1)); done; ` +
		`printf 'FAIL\tgithub.com/x/pkg\t1.2s\n'; exit 1`
	coord := verifyCoordinator(dir, Config{VerifyCommand: cmd})
	tk := &task.Task{ID: 6, Title: "salient", Branch: "fs", Worktree: true, WorktreePath: wt}
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil)
	if !errors.Is(err, ErrVerifyFailed) {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed", err)
	}
	msg := err.Error()
	for _, want := range []string{"TestReal", "want ready got stale", "exited with code 1", "Output tail:"} {
		if !strings.Contains(msg, want) {
			t.Errorf("error missing %q:\n%s", want, msg)
		}
	}
	if strings.Index(msg, "TestReal") > strings.Index(msg, "Output tail:") {
		t.Errorf("failing test is not listed before the output tail:\n%s", msg)
	}
	if len(msg) > 5<<10 {
		t.Errorf("error is %d bytes, want under 5 KB", len(msg))
	}
}

func TestVerifyFailureDetailBounded(t *testing.T) {
	var b strings.Builder
	for i := range 200 {
		fmt.Fprintf(&b, "--- FAIL: TestNumber%03d (0.00s)\n    n_test.go:%d: some assertion text\n", i, i)
	}
	b.WriteString(strings.Repeat("tail filler line padding padding padding\n", 1000))
	detail := verifyFailureDetail("mise run check", "exited with code 1", 3, b.String(), "/x/.sakusen/logs/1/verify.log")
	if limit := maxVerifySalientBytes + maxVerifyDetailBytes + 512; len(detail) > limit {
		t.Errorf("detail is %d bytes, want <= %d", len(detail), limit)
	}
	for _, want := range []string{"more salient lines", "Output tail:", "after 3 attempts"} {
		if !strings.Contains(detail, want) {
			t.Errorf("detail missing %q", want)
		}
	}
}

func readVerifyLog(t *testing.T, path string) string {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("read verify.log: %v", err)
	}
	return string(data)
}

func TestVerifyLogWritesFullOutput(t *testing.T) {
	dir := initRepoWithBranch(t, "fl", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fl")
	logsRoot := t.TempDir()
	logsDir := func(id int64) string { return filepath.Join(logsRoot, fmt.Sprint(id)) }

	cmd := `printf "BEGIN-%s\n" MARK; i=0; while [ $i -lt 1000 ]; do echo "filler line $i padding padding padding"; i=$((i+1)); done; printf "END-%s\n" MARK; exit 2`
	coord := verifyCoordinator(dir, Config{VerifyCommand: cmd, TaskLogsDir: logsDir})
	tk := &task.Task{ID: 7, Title: "verify log", Branch: "fl", Worktree: true, WorktreePath: wt}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if !errors.Is(err, ErrVerifyFailed) {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed", err)
	}
	path := filepath.Join(logsRoot, "7", "verify.log")
	got := readVerifyLog(t, path)
	for _, want := range []string{"BEGIN-MARK", "END-MARK", "=== verify attempt 1/1 ", "=== verify attempt 1/1: exited with code 2 ==="} {
		if !strings.Contains(got, want) {
			t.Errorf("verify.log missing %q", want)
		}
	}
	if strings.Contains(logs.String(), "BEGIN-MARK") {
		t.Error("task log holds the head of the output, want only the tail")
	}
	if !strings.Contains(logs.String(), "Full verify output: "+path) {
		t.Errorf("task log missing pointer line:\n%s", outputTail(logs.String(), 500))
	}
	if !strings.Contains(err.Error(), path) {
		t.Errorf("error missing verify.log path %s", path)
	}

	// A passing verify also records its output.
	dir2 := initRepoWithBranch(t, "fp", "feature.txt", "feature\n")
	wt2 := makeWorktree(t, dir2, "fp")
	coord = verifyCoordinator(dir2, Config{VerifyCommand: "echo all-good", TaskLogsDir: logsDir})
	tk = &task.Task{ID: 8, Title: "verify log pass", Branch: "fp", Worktree: true, WorktreePath: wt2}
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	got = readVerifyLog(t, filepath.Join(logsRoot, "8", "verify.log"))
	if n := strings.Count(got, "=== verify attempt 1/1 "); n != 1 {
		t.Errorf("verify.log has %d headers, want 1:\n%s", n, got)
	}
	for _, want := range []string{"all-good", "=== verify attempt 1/1: passed ==="} {
		if !strings.Contains(got, want) {
			t.Errorf("verify.log missing %q:\n%s", want, got)
		}
	}
}

func TestVerifyNoLogsDirWritesNothing(t *testing.T) {
	dir := initRepoWithBranch(t, "fn", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fn")

	coord := verifyCoordinator(dir, Config{VerifyCommand: "echo nope; exit 1"})
	tk := &task.Task{ID: 9, Title: "no logs dir", Branch: "fn", Worktree: true, WorktreePath: wt}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if !errors.Is(err, ErrVerifyFailed) {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed", err)
	}
	if strings.Contains(logs.String(), "Full verify output") || strings.Contains(err.Error(), "Full output") {
		t.Errorf("pointer present without a logs dir:\nlog:\n%s\nerr: %v", logs.String(), err)
	}

	coord = verifyCoordinator(dir, Config{VerifyCommand: "echo nope; exit 1", TaskLogsDir: func(int64) string { return "" }})
	logs = logCapture{}
	err = coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if !errors.Is(err, ErrVerifyFailed) {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed", err)
	}
	if strings.Contains(logs.String(), "Full verify output") || strings.Contains(err.Error(), "Full output") {
		t.Errorf("pointer present with an empty logs dir:\nlog:\n%s\nerr: %v", logs.String(), err)
	}
}

func TestVerifyLogWriteFailureDoesNotFailMerge(t *testing.T) {
	blocker := filepath.Join(t.TempDir(), "blocker")
	if err := os.WriteFile(blocker, nil, 0644); err != nil {
		t.Fatal(err)
	}
	logsDir := func(int64) string { return filepath.Join(blocker, "x") }

	dir := initRepoWithBranch(t, "fw", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fw")
	coord := verifyCoordinator(dir, Config{VerifyCommand: "echo nope; exit 1", TaskLogsDir: logsDir})
	tk := &task.Task{ID: 13, Title: "unwritable fail", Branch: "fw", Worktree: true, WorktreePath: wt}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if !errors.Is(err, ErrVerifyFailed) {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed", err)
	}
	if strings.Contains(logs.String(), "Full verify output") || strings.Contains(err.Error(), "Full output") {
		t.Errorf("pointer present although verify.log was not written:\nlog:\n%s\nerr: %v", logs.String(), err)
	}
	if !strings.Contains(logs.String(), "Warning: could not write verify log") {
		t.Errorf("log missing write warning:\n%s", logs.String())
	}

	dir2 := initRepoWithBranch(t, "fw2", "feature.txt", "feature\n")
	wt2 := makeWorktree(t, dir2, "fw2")
	branchTip := strings.TrimSpace(gitOutput(t, dir2, "rev-parse", "fw2"))
	coord = verifyCoordinator(dir2, Config{VerifyCommand: "true", TaskLogsDir: logsDir})
	tk = &task.Task{ID: 14, Title: "unwritable pass", Branch: "fw2", Worktree: true, WorktreePath: wt2}
	logs = logCapture{}
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	if got := mainHead(t, dir2); got != branchTip {
		t.Errorf("main = %s, want fast-forwarded to %s", got, branchTip)
	}
	if !strings.Contains(logs.String(), "Warning: could not write verify log") {
		t.Errorf("log missing write warning:\n%s", logs.String())
	}
}

// counterCommand appends a line to countFile on every run, then runs then.
func counterCommand(countFile, then string) string {
	return fmt.Sprintf("echo run >> %q; n=$(wc -l < %q); %s", countFile, countFile, then)
}

func countRuns(t *testing.T, countFile string) int {
	t.Helper()
	data, err := os.ReadFile(countFile)
	if err != nil {
		t.Fatal(err)
	}
	return strings.Count(string(data), "run")
}

func TestVerifyRetriesFailThenPass(t *testing.T) {
	dir := initRepoWithBranch(t, "fr", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fr")
	branchTip := strings.TrimSpace(gitOutput(t, dir, "rev-parse", "fr"))
	tmp := t.TempDir()
	countFile := filepath.Join(tmp, "runs")

	coord := verifyCoordinator(dir, Config{
		VerifyCommand: counterCommand(countFile, `if [ "$n" -lt 2 ]; then echo flaky; exit 1; fi`),
		VerifyRetries: 2,
		TaskLogsDir:   func(int64) string { return filepath.Join(tmp, "logs") },
	})
	tk := &task.Task{ID: 10, Title: "flaky", Branch: "fr", Worktree: true, WorktreePath: wt}
	var logs logCapture
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf); err != nil {
		t.Fatalf("Finalize: %v\nlog:\n%s", err, logs.String())
	}
	if got := mainHead(t, dir); got != branchTip {
		t.Errorf("main = %s, want fast-forwarded to %s", got, branchTip)
	}
	if runs := countRuns(t, countFile); runs != 2 {
		t.Errorf("verify ran %d times, want 2", runs)
	}
	for _, want := range []string{"exited with code 1 (attempt 1/3); retrying on the same tip", "Verify command passed on attempt 2/3"} {
		if !strings.Contains(logs.String(), want) {
			t.Errorf("log missing %q:\n%s", want, logs.String())
		}
	}
	got := readVerifyLog(t, filepath.Join(tmp, "logs", "verify.log"))
	if n := strings.Count(got, "=== verify attempt "); n != 4 {
		t.Errorf("verify.log has %d header/footer lines, want 4 (two attempts):\n%s", n, got)
	}
	if n := strings.Count(got, " tip "+branchTip[:12]+" : "); n != 2 {
		t.Errorf("verify.log names tip %s in %d headers, want 2:\n%s", branchTip[:12], n, got)
	}
	header := strings.Fields(got[:strings.IndexByte(got, '\n')])
	if len(header) < 5 {
		t.Fatalf("malformed header %q", header)
	}
	if _, err := time.Parse(time.RFC3339, header[4]); err != nil {
		t.Errorf("header timestamp %q: %v", header[4], err)
	}
}

func TestVerifyRetriesAllFail(t *testing.T) {
	dir := initRepoWithBranch(t, "fa2", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fa2")
	before := mainHead(t, dir)
	tmp := t.TempDir()
	countFile := filepath.Join(tmp, "runs")

	coord := verifyCoordinator(dir, Config{
		VerifyCommand: counterCommand(countFile, "echo still-broken; exit 1"),
		VerifyRetries: 2,
		TaskLogsDir:   func(int64) string { return filepath.Join(tmp, "logs") },
	})
	tk := &task.Task{ID: 11, Title: "broken", Branch: "fa2", Worktree: true, WorktreePath: wt}
	var logs logCapture
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, logs.logf)
	if !errors.Is(err, ErrVerifyFailed) || !strings.Contains(err.Error(), "after 3 attempts") {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed after 3 attempts", err)
	}
	if runs := countRuns(t, countFile); runs != 3 {
		t.Errorf("verify ran %d times, want 3", runs)
	}
	for _, want := range []string{"(attempt 1/3)", "(attempt 2/3)", "(attempt 3/3)", "Verify command exited with code 1 after 3 attempts"} {
		if !strings.Contains(logs.String(), want) {
			t.Errorf("log missing %q:\n%s", want, logs.String())
		}
	}
	if n := strings.Count(logs.String(), "Verify command output (tail):"); n != 1 {
		t.Errorf("task log holds %d output tails, want 1 (final failure only)", n)
	}
	if n := strings.Count(logs.String(), "; retrying on the same tip"); n != 2 {
		t.Errorf("task log holds %d retry lines, want 2", n)
	}
	got := readVerifyLog(t, filepath.Join(tmp, "logs", "verify.log"))
	for i := 1; i <= 3; i++ {
		if !strings.Contains(got, fmt.Sprintf("=== verify attempt %d/3 ", i)) {
			t.Errorf("verify.log missing attempt %d header:\n%s", i, got)
		}
	}
	if got := mainHead(t, dir); got != before {
		t.Errorf("main moved to %s after failed verify, want %s", got, before)
	}
	if _, err := os.Stat(wt); err != nil {
		t.Errorf("worktree removed after failed verify: %v", err)
	}
	if strings.TrimSpace(gitOutput(t, dir, "branch", "--list", "fa2")) == "" {
		t.Error("task branch deleted after failed verify")
	}
}

func TestVerifyTimeoutNotRetried(t *testing.T) {
	dir := initRepoWithBranch(t, "fto", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fto")
	countFile := filepath.Join(t.TempDir(), "runs")

	coord := verifyCoordinator(dir, Config{
		VerifyCommand: counterCommand(countFile, "sleep 30"),
		VerifyRetries: 2,
		VerifyTimeout: 200 * time.Millisecond,
	})
	tk := &task.Task{ID: 12, Title: "slow", Branch: "fto", Worktree: true, WorktreePath: wt}
	err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil)
	if !errors.Is(err, ErrVerifyFailed) || !strings.Contains(err.Error(), "timed out after 200ms") {
		t.Fatalf("Finalize err = %v, want ErrVerifyFailed timeout", err)
	}
	if runs := countRuns(t, countFile); runs != 1 {
		t.Errorf("verify ran %d times, want 1 (timeouts are not retried)", runs)
	}
}

func TestVerifyCancelNotRetried(t *testing.T) {
	dir := initRepoWithBranch(t, "fc", "feature.txt", "feature\n")
	wt := makeWorktree(t, dir, "fc")
	countFile := filepath.Join(t.TempDir(), "runs")

	coord := verifyCoordinator(dir, Config{
		VerifyCommand: counterCommand(countFile, "sleep 30"),
		VerifyRetries: 2,
	})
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
	tk := &task.Task{ID: 15, Title: "cancelled", Branch: "fc", Worktree: true, WorktreePath: wt}
	err := coord.Finalize(ctx, tk, "main", ActionMerge, nil)
	if err == nil || errors.Is(err, ErrVerifyFailed) || !strings.Contains(err.Error(), "verify command interrupted") {
		t.Fatalf("Finalize err = %v, want an interrupted (not failed) verify", err)
	}
	if runs := countRuns(t, countFile); runs != 1 {
		t.Errorf("verify ran %d times, want 1 (cancellation is not retried)", runs)
	}
}

func TestVerifyRetriesApplyAfterRebase(t *testing.T) {
	dir, wtB := setupDivergedBranches(t)
	countFile := filepath.Join(t.TempDir(), "runs")

	// Passes before the rebase, fails its first re-verify, then passes.
	coord := verifyCoordinator(dir, Config{
		VerifyCommand: counterCommand(countFile, `if [ "$n" -eq 2 ]; then exit 1; fi`),
		VerifyRetries: 1,
	})
	tk := &task.Task{ID: 16, Title: "beta", Branch: "fb", Worktree: true, WorktreePath: wtB}
	if err := coord.Finalize(context.Background(), tk, "main", ActionMerge, nil); err != nil {
		t.Fatalf("Finalize: %v", err)
	}
	if runs := countRuns(t, countFile); runs != 3 {
		t.Errorf("verify ran %d times, want 3", runs)
	}
	if got, want := mainHead(t, dir), strings.TrimSpace(gitOutput(t, wtB, "rev-parse", "HEAD")); got != want {
		t.Errorf("main = %s, want rebased tip %s", got, want)
	}
}

func TestCappedWriterKeepsHeadAndCountsDropped(t *testing.T) {
	w := &cappedWriter{max: 5}
	for _, s := range []string{"abc", "defg", "hij"} {
		if n, err := w.Write([]byte(s)); n != len(s) || err != nil {
			t.Fatalf("Write(%q) = %d, %v", s, n, err)
		}
	}
	if got, want := w.String(), "abcde\n... (output truncated: 5 bytes over the 50 MB cap)\n"; got != want {
		t.Errorf("String() = %q, want %q", got, want)
	}
}
