package workflow

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/merge"
	"github.com/Bakaface/sakusen/internal/task"
)

// fakeVerifyFixHost records EnsureVerifyFixTask calls and returns a scripted
// result.
type fakeVerifyFixHost struct {
	calls   []VerifyFixRequest
	id      int64
	created bool
	err     error
}

func (h *fakeVerifyFixHost) EnsureVerifyFixTask(_ *task.Task, req VerifyFixRequest) (int64, bool, error) {
	h.calls = append(h.calls, req)
	return h.id, h.created, h.err
}

func verifyReportEngine(t *testing.T, git config.GitConfig) (*Engine, *fakeTaskStore, *fakeVerifyFixHost) {
	t.Helper()
	store := newFakeTaskStore()
	e := NewEngine(&config.Config{Git: git}, store, nil, t.TempDir())
	host := &fakeVerifyFixHost{id: 9, created: true}
	e.SetVerifyFixHost(host)
	return e, store, host
}

func failedReport() merge.VerifyReport {
	return merge.VerifyReport{
		Command:      "mise run check",
		Failed:       true,
		Reason:       "exited with code 1",
		Attempts:     2,
		Salient:      "--- FAIL: TestFlaky (0.00s)\n    x_test.go:12: boom",
		LogPath:      "/proj/.sakusen/logs/7/verify.log",
		MergedCommit: "0123456789abcdef0123",
		BaseBranch:   "main",
	}
}

func mergedTask() *task.Task {
	return &task.Task{ID: 7, Title: "add widgets", TargetBranch: "release"}
}

func TestRecordVerifyReportIgnore(t *testing.T) {
	e, store, host := verifyReportEngine(t, config.GitConfig{VerifyOnFailure: config.GitVerifyOnFailureIgnore})
	tk := mergedTask()
	e.recordVerifyReport(tk, failedReport())

	if len(host.calls) != 0 {
		t.Errorf("host called %d times in ignore mode, want 0", len(host.calls))
	}
	note := store.verifyNotes[7]
	if note == "" || tk.VerifyNote != note {
		t.Fatalf("persisted note %q, task note %q; want the same non-empty note", note, tk.VerifyNote)
	}
	for _, want := range []string{
		"Verify note: `mise run check` exited with code 1 after 2 attempts on merged commit 0123456789ab; merged anyway (git.verify_on_failure: ignore).",
		"Full output: /proj/.sakusen/logs/7/verify.log",
		"Failures:\n--- FAIL: TestFlaky",
	} {
		if !strings.Contains(note, want) {
			t.Errorf("note missing %q:\n%s", want, note)
		}
	}
	if strings.Contains(note, "Fix task") {
		t.Errorf("ignore-mode note mentions a fix task:\n%s", note)
	}
}

func TestRecordVerifyReportFixTaskCreates(t *testing.T) {
	e, store, host := verifyReportEngine(t, config.GitConfig{
		VerifyOnFailure:   config.GitVerifyOnFailureFixTask,
		VerifyFixWorkflow: "fixer",
	})
	e.recordVerifyReport(mergedTask(), failedReport())

	if len(host.calls) != 1 {
		t.Fatalf("host called %d times, want 1", len(host.calls))
	}
	req := host.calls[0]
	for _, want := range []string{
		"mise run check",
		"--- FAIL: TestFlaky (0.00s)\n    x_test.go:12: boom",
		"/proj/.sakusen/logs/7/verify.log",
		"#7", "add widgets", "0123456789ab",
		"Reproduces on main before this merge: unknown (not checked)",
		"make it deterministic rather than deleting",
	} {
		if !strings.Contains(req.Input, want) {
			t.Errorf("fix task input missing %q:\n%s", want, req.Input)
		}
	}
	if req.Priority != task.PriorityHigh || req.Workflow != "fixer" || req.TargetBranch != "release" {
		t.Errorf("request priority/workflow/target = %q/%q/%q, want high/fixer/release", req.Priority, req.Workflow, req.TargetBranch)
	}
	if req.Title != "Fix failing verify after #7" {
		t.Errorf("Title = %q", req.Title)
	}
	if !strings.Contains(req.Addendum, "--- FAIL: TestFlaky") || !strings.HasPrefix(req.Addendum, "\n\n") {
		t.Errorf("Addendum = %q, want the failure after a blank line", req.Addendum)
	}
	if req.DedupeKey != failedReport().Salient {
		t.Errorf("DedupeKey = %q, want the salient lines", req.DedupeKey)
	}
	if note := store.verifyNotes[7]; !strings.Contains(note, "Fix task: #9 created.") {
		t.Errorf("note missing created line:\n%s", note)
	}
}

func TestRecordVerifyReportDedupeKeyWithoutSalientLines(t *testing.T) {
	e, _, host := verifyReportEngine(t, config.GitConfig{VerifyOnFailure: config.GitVerifyOnFailureFixTask})
	r := failedReport()
	r.Salient = ""
	e.recordVerifyReport(mergedTask(), r)
	if len(host.calls) != 1 {
		t.Fatalf("host called %d times, want 1", len(host.calls))
	}
	req := host.calls[0]
	if req.DedupeKey != "Result: exited with code 1" {
		t.Errorf("DedupeKey = %q, want the result line", req.DedupeKey)
	}
	if !strings.Contains(req.Input, req.DedupeKey) || !strings.Contains(req.Addendum, req.DedupeKey) {
		t.Errorf("dedupe key %q not in input/addendum, so a repeat would not be recognised", req.DedupeKey)
	}
}

func TestRecordVerifyReportPersistFailureKeepsNote(t *testing.T) {
	e, store, _ := verifyReportEngine(t, config.GitConfig{VerifyOnFailure: config.GitVerifyOnFailureIgnore})
	store.setVerifyNoteErr = errors.New("db down")
	tk := mergedTask()
	e.recordVerifyReport(tk, failedReport())
	if !strings.Contains(tk.VerifyNote, "merged anyway") {
		t.Errorf("task note = %q, want it set despite the persist error", tk.VerifyNote)
	}
}

func TestRecordVerifyReportFlakyNoteInBlockMode(t *testing.T) {
	e, store, host := verifyReportEngine(t, config.GitConfig{})
	r := failedReport()
	r.Failed = false
	e.recordVerifyReport(mergedTask(), r)
	if len(host.calls) != 0 {
		t.Errorf("host called %d times, want 0", len(host.calls))
	}
	if note := store.verifyNotes[7]; !strings.Contains(note, "passed on attempt 2 after failing (flaky)") {
		t.Errorf("note = %q, want a flaky note", note)
	}
}

func TestRecordVerifyReportFixTaskPriority(t *testing.T) {
	e, _, host := verifyReportEngine(t, config.GitConfig{
		VerifyOnFailure:   config.GitVerifyOnFailureFixTask,
		VerifyFixPriority: "urgent",
	})
	e.recordVerifyReport(mergedTask(), failedReport())
	if len(host.calls) != 1 || host.calls[0].Priority != task.PriorityUrgent {
		t.Errorf("calls = %+v, want one with priority urgent", host.calls)
	}
}

func TestRecordVerifyReportFixTaskOutcomes(t *testing.T) {
	for _, tc := range []struct {
		name    string
		id      int64
		created bool
		err     error
		want    string
	}{
		{"reused", 9, false, nil, "Fix task: #9 already open; failure recorded"},
		{"error", 0, false, errors.New("db down"), "Fix task: could not be created: db down."},
		{"created with error", 9, true, errors.New("mark failed"), "Fix task: #9 created with an error: mark failed."},
		{"append error", 9, false, errors.New("db down"), "Fix task: #9 already open; recording the failure in its input failed: db down."},
	} {
		t.Run(tc.name, func(t *testing.T) {
			e, store, host := verifyReportEngine(t, config.GitConfig{VerifyOnFailure: config.GitVerifyOnFailureFixTask})
			host.id, host.created, host.err = tc.id, tc.created, tc.err
			e.recordVerifyReport(mergedTask(), failedReport())
			if note := store.verifyNotes[7]; !strings.Contains(note, tc.want) {
				t.Errorf("note missing %q:\n%s", tc.want, note)
			}
		})
	}
}

func TestRecordVerifyReportNoFixTask(t *testing.T) {
	for _, tc := range []struct {
		name   string
		mutate func(*task.Task, *merge.VerifyReport)
		want   string
	}{
		{"fix task itself", func(tk *task.Task, _ *merge.VerifyReport) { tk.VerifyFixFor = 3 }, "itself a verify fix task (for #3)"},
		{"parent merge", func(_ *task.Task, r *merge.VerifyReport) { r.ParentMerge = true }, "merged into parent task branch main"},
		{"flaky pass", func(_ *task.Task, r *merge.VerifyReport) { r.Failed = false }, "passed on attempt 2 after failing (flaky)"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			e, store, host := verifyReportEngine(t, config.GitConfig{VerifyOnFailure: config.GitVerifyOnFailureFixTask})
			tk, r := mergedTask(), failedReport()
			tc.mutate(tk, &r)
			e.recordVerifyReport(tk, r)
			if len(host.calls) != 0 {
				t.Errorf("host called %d times, want 0", len(host.calls))
			}
			if note := store.verifyNotes[7]; !strings.Contains(note, tc.want) {
				t.Errorf("note missing %q:\n%s", tc.want, note)
			}
		})
	}
}

func TestRecordVerifyReportNoHost(t *testing.T) {
	store := newFakeTaskStore()
	e := NewEngine(&config.Config{Git: config.GitConfig{VerifyOnFailure: config.GitVerifyOnFailureFixTask}}, store, nil, t.TempDir())
	e.recordVerifyReport(mergedTask(), failedReport())
	if note := store.verifyNotes[7]; !strings.Contains(note, "Fix task: not spawned — no task host.") {
		t.Errorf("note missing no-host line:\n%s", note)
	}
}

// initVerifyMergeRepo returns a repo on main (ignoring .sakusen/) and a task
// worktree on branch task-1 with one committed change.
func initVerifyMergeRepo(t *testing.T) (repo, wt string) {
	t.Helper()
	repo = initFastTrackTestRepo(t)
	if err := os.WriteFile(filepath.Join(repo, ".gitignore"), []byte(".sakusen/\n"), 0644); err != nil {
		t.Fatal(err)
	}
	runFastTrackGit(t, repo, "add", "-A")
	runFastTrackGit(t, repo, "commit", "-m", "ignore sakusen")
	wt = filepath.Join(t.TempDir(), "wt")
	runFastTrackGit(t, repo, "worktree", "add", "-b", "task-1", wt)
	if err := os.WriteFile(filepath.Join(wt, "feature.txt"), []byte("feature\n"), 0644); err != nil {
		t.Fatal(err)
	}
	runFastTrackGit(t, wt, "add", "-A")
	runFastTrackGit(t, wt, "commit", "-m", "feature")
	return repo, wt
}

func TestFinalizeTaskRecordsVerifyNoteAfterSummarizer(t *testing.T) {
	repo, wt := initVerifyMergeRepo(t)
	cfg := &config.Config{
		OnComplete: "merge",
		Git: config.GitConfig{
			BaseBranch:      "main",
			VerifyCommand:   "echo '--- FAIL: TestX (0.00s)'; exit 1",
			VerifyOnFailure: config.GitVerifyOnFailureIgnore,
		},
		Workflows: []config.WorkflowConfig{{Name: "wf", Steps: []config.StepConfig{{Name: "s", Prompt: "p"}}}},
	}
	store := newFakeTaskStore()
	e := NewEngine(cfg, store, nil, repo)
	store.stepContexts[1] = map[string]string{"s": "did the thing"}
	tk := &task.Task{ID: 1, Title: "feature", Workflow: "wf", Worktree: true, WorktreePath: wt, Branch: "task-1", VerifyNote: "Verify note: stale"}

	if err := e.FinalizeTask(context.Background(), tk); err != nil {
		t.Fatalf("FinalizeTask: %v", err)
	}
	if got := gitOutput(t, repo, "rev-parse", "main"); got == "" || !strings.Contains(gitOutput(t, repo, "log", "--format=%s", "main"), "feature") {
		t.Errorf("main = %s, want the task merged", got)
	}
	note := store.verifyNotes[1]
	if !strings.Contains(note, "merged anyway (git.verify_on_failure: ignore)") || !strings.Contains(note, filepath.Join(repo, ".sakusen", "logs", "1", "verify.log")) {
		t.Fatalf("verify note = %q, want a merged-anyway note with the verify.log path", note)
	}
	got := store.taskContexts[1]
	if !strings.HasPrefix(got, "did the thing\n\n") || strings.Count(got, note) != 1 || strings.Contains(got, "stale") {
		t.Errorf("task context = %q, want the summary followed by the new note once", got)
	}
	if tk.VerifyNote != note {
		t.Errorf("task note = %q, want the new note %q", tk.VerifyNote, note)
	}
}

func TestAppendVerifyNoteOnce(t *testing.T) {
	store := newFakeTaskStore()
	e := &Engine{database: store}
	note := verifyNote(failedReport(), config.GitVerifyOnFailureIgnore)
	tk := &task.Task{ID: 1, Context: "summary"}
	for i := 0; i < 2; i++ {
		e.appendContextNote(tk, note, "verify note", func(string, ...any) {})
	}
	if got := store.taskContexts[1]; got != "summary\n\n"+note || strings.Count(tk.Context, note) != 1 {
		t.Errorf("stored %q, task %q; want the note appended once", got, tk.Context)
	}
}

func TestFinalizeTaskClearsStaleVerifyNote(t *testing.T) {
	cfg := &config.Config{
		OnComplete: "none",
		Workflows:  []config.WorkflowConfig{{Name: "wf", Steps: []config.StepConfig{{Name: "s", Prompt: "p"}}}},
	}
	store := newFakeTaskStore()
	dir := t.TempDir()
	e := NewEngine(cfg, store, nil, dir)
	store.stepContexts[1] = map[string]string{"s": "did the thing"}
	tk := &task.Task{ID: 1, Workflow: "wf", WorktreePath: dir, VerifyNote: "Verify note: stale"}

	if err := e.FinalizeTask(context.Background(), tk); err != nil {
		t.Fatalf("FinalizeTask: %v", err)
	}
	if note, ok := store.verifyNotes[1]; !ok || note != "" || tk.VerifyNote != "" {
		t.Errorf("verify note stored %q (written %v), task %q; want it cleared", note, ok, tk.VerifyNote)
	}
	if strings.Contains(store.taskContexts[1], "stale") {
		t.Errorf("task context %q kept the stale note", store.taskContexts[1])
	}
}
