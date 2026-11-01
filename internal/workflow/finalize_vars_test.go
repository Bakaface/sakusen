package workflow

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/merge"
	"github.com/Bakaface/sakusen/internal/task"
)

const finalizeVarsTmpl = "{{task.worktree}}|{{task.finalize}}|{{git.verify_command}}|{{git.verify_applies}}"

const noWorktreeFinalize = "nothing (no-worktree mode: changes are left uncommitted in the working tree)"

func TestResolveFinalizeVars(t *testing.T) {
	cases := []struct {
		name string
		ctx  TemplateContext
		want string
	}{
		{"zero", TemplateContext{}, "false|||false"},
		{
			"set",
			TemplateContext{
				Task: TaskVars{Worktree: true, Finalize: "commit and merge into main"},
				Git:  GitVars{VerifyCommand: "make test", VerifyApplies: true},
			},
			"true|commit and merge into main|make test|true",
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := mustResolveTemplate(t, finalizeVarsTmpl, &tc.ctx); got != tc.want {
				t.Errorf("got %q, want %q", got, tc.want)
			}
		})
	}
}

func TestFinalizeDescription(t *testing.T) {
	cases := []struct {
		name   string
		plan   merge.Plan
		branch string
		want   string
	}{
		{"none", merge.Plan{Action: merge.ActionNone}, "b", "nothing (on_complete: none)"},
		{"no worktree", merge.Plan{Action: merge.ActionMerge, NoWorktree: true}, "b", noWorktreeFinalize},
		{"commit", merge.Plan{Action: merge.ActionCommit}, "b", "commit to the task branch b (no merge)"},
		{"commit without branch", merge.Plan{Action: merge.ActionCommit}, "", "commit to the task branch (no merge)"},
		{"merge", merge.Plan{Action: merge.ActionMerge}, "b", "commit and merge into main"},
		{"parent merge", merge.Plan{Action: merge.ActionMerge, ParentMerge: true}, "b", "commit and merge into the parent task's branch main"},
		{"unknown", merge.Plan{Action: "squash"}, "b", "nothing (unknown on_complete: squash)"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := FinalizeDescription(tc.plan, tc.branch, "main"); got != tc.want {
				t.Errorf("got %q, want %q", got, tc.want)
			}
		})
	}
}

// finalizeVarsEngine builds an engine with a real coordinator (no worktree
// lister, so no merge is a parent merge).
func finalizeVarsEngine(t *testing.T, onComplete, verify string) *Engine {
	t.Helper()
	cfg := &config.Config{
		OnComplete: onComplete,
		Git:        config.GitConfig{BaseBranch: "main", VerifyCommand: verify},
		Workflows:  []config.WorkflowConfig{{Name: "wf", Steps: []config.StepConfig{{Name: "s", Prompt: "p"}}}},
	}
	return NewEngine(cfg, newFakeTaskStore(), nil, t.TempDir())
}

func TestBuildTemplateContextFinalizeVars(t *testing.T) {
	cases := []struct {
		name       string
		onComplete string
		verify     string
		task       task.Task
		want       string
	}{
		{"worktree merge with verify", "merge", "make test",
			task.Task{Worktree: true, Branch: "b"}, "true|commit and merge into main|make test|true"},
		{"worktree merge without verify", "merge", "",
			task.Task{Worktree: true, Branch: "b"}, "true|commit and merge into main||false"},
		{"no-worktree merge", "merge", "make test",
			task.Task{Worktree: false}, "false|" + noWorktreeFinalize + "|make test|false"},
		{"no-worktree commit", "commit", "make test",
			task.Task{Worktree: false}, "false|" + noWorktreeFinalize + "|make test|false"},
		{"worktree commit", "commit", "make test",
			task.Task{Worktree: true, Branch: "b"}, "true|commit to the task branch b (no merge)|make test|false"},
		{"none", "none", "",
			task.Task{Worktree: true, Branch: "b"}, "true|nothing (on_complete: none)||false"},
		{"target branch override", "merge", "make test",
			task.Task{Worktree: true, Branch: "b", TargetBranch: "release"}, "true|commit and merge into release|make test|true"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			e := finalizeVarsEngine(t, tc.onComplete, tc.verify)
			tk := tc.task
			tk.ID = 1
			tk.Workflow = "wf"
			tmplCtx := e.buildTemplateContext(&tk, TaskVars{ID: tk.ID}, nil, LoopVars{})
			if got := mustResolveTemplate(t, finalizeVarsTmpl, tmplCtx); got != tc.want {
				t.Errorf("got %q, want %q", got, tc.want)
			}
		})
	}
}

// TestBuildTemplateContextFinalizeVarsWithoutCoordinator covers engines built
// without a coordinator, which fall back to the same rules minus parent merges.
func TestBuildTemplateContextFinalizeVarsWithoutCoordinator(t *testing.T) {
	cfg := &config.Config{OnComplete: "merge", Git: config.GitConfig{VerifyCommand: "make test"}}
	e := &Engine{cfg: newEngineConfig(cfg, t.TempDir()), database: newFakeTaskStore()}
	for _, tc := range []struct {
		worktree bool
		want     string
	}{
		{true, "true|commit and merge into main|make test|true"},
		{false, "false|" + noWorktreeFinalize + "|make test|false"},
	} {
		tk := &task.Task{ID: 1, Worktree: tc.worktree}
		if got := mustResolveTemplate(t, finalizeVarsTmpl, e.buildTemplateContext(tk, TaskVars{}, nil, LoopVars{})); got != tc.want {
			t.Errorf("worktree=%v: got %q, want %q", tc.worktree, got, tc.want)
		}
	}
}

func TestSummarizerPromptFinalizeVars(t *testing.T) {
	for _, tc := range []struct {
		worktree bool
		want     string
	}{
		{true, "true|commit and merge into main|make test|true"},
		{false, "false|" + noWorktreeFinalize + "|make test|false"},
	} {
		t.Run(fmt.Sprintf("worktree=%v", tc.worktree), func(t *testing.T) {
			promptFile := filepath.Join(t.TempDir(), "prompt.txt")
			cfg := &config.Config{
				OnComplete: "merge",
				Git:        config.GitConfig{VerifyCommand: "make test"},
				Summarizer: config.SummarizerConfig{Command: fmt.Sprintf(`cat > %q; echo THE-SUMMARY`, promptFile)},
			}
			store := newFakeTaskStore()
			e := NewEngine(cfg, store, nil, t.TempDir())

			tk := &task.Task{ID: 7, Worktree: tc.worktree, Branch: "b", WorktreePath: t.TempDir()}
			store.stepContexts[7] = map[string]string{"implementing": "did the thing"}
			wf := &config.WorkflowConfig{
				Name:             "wf",
				Steps:            []config.StepConfig{{Name: "implementing"}},
				SummarizerPrompt: finalizeVarsTmpl,
			}
			if err := e.runSummarizer(context.Background(), tk, wf, "", nil); err != nil {
				t.Fatalf("runSummarizer: %v", err)
			}
			data, err := os.ReadFile(promptFile)
			if err != nil {
				t.Fatalf("read recorded prompt: %v", err)
			}
			if got := strings.TrimSpace(string(data)); got != tc.want {
				t.Errorf("summarizer prompt = %q, want %q", got, tc.want)
			}
		})
	}
}

func TestSummarizationPromptFinalizeVars(t *testing.T) {
	e := finalizeVarsEngine(t, "merge", "make test")
	tk := &task.Task{ID: 7, Worktree: true, Branch: "b", Workflow: "wf"}
	got, err := e.buildSummarizePrompt(tk, "s", finalizeVarsTmpl, "CHAT")
	if err != nil {
		t.Fatalf("buildSummarizePrompt: %v", err)
	}
	if want := "true|commit and merge into main|make test|true\n"; !strings.HasPrefix(got, want) {
		t.Errorf("prompt = %q, want prefix %q", got, want)
	}
}

func TestFinalizeTaskNotesSkippedMerge(t *testing.T) {
	for _, onComplete := range []string{"merge", "commit"} {
		t.Run(onComplete, func(t *testing.T) {
			dir := t.TempDir()
			cfg := &config.Config{
				OnComplete: onComplete,
				Workflows:  []config.WorkflowConfig{{Name: "wf", Steps: []config.StepConfig{{Name: "s", Prompt: "p"}}}},
			}
			store := newFakeTaskStore()
			e := NewEngine(cfg, store, nil, dir)
			store.stepContexts[1] = map[string]string{"s": "did the thing"}
			tk := &task.Task{ID: 1, Workflow: "wf", WorktreePath: dir}

			if err := e.FinalizeTask(context.Background(), tk); err != nil {
				t.Fatalf("FinalizeTask: %v", err)
			}
			// A retry whose summarizer writes nothing keeps the noted context.
			delete(store.stepContexts, 1)
			if err := e.FinalizeTask(context.Background(), tk); err != nil {
				t.Fatalf("second FinalizeTask: %v", err)
			}

			got := store.taskContexts[1]
			if onComplete == "commit" {
				if strings.Contains(got, skippedMergeNote) {
					t.Fatalf("on_complete: commit must not get the skipped-merge note, got %q", got)
				}
				return
			}
			want := "did the thing\n\n" + skippedMergeNote
			if got != want {
				t.Errorf("task context = %q, want %q", got, want)
			}
		})
	}
}

func TestMergeSkippedNoWorktree(t *testing.T) {
	for _, tc := range []struct {
		onComplete string
		worktree   bool
		want       bool
	}{
		{"merge", false, true},
		{"merge", true, false},
		{"commit", false, false},
		{"none", false, false},
	} {
		e := &Engine{cfg: newEngineConfig(&config.Config{OnComplete: tc.onComplete}, t.TempDir())}
		if got := e.mergeSkippedNoWorktree(&task.Task{Worktree: tc.worktree}); got != tc.want {
			t.Errorf("on_complete=%s worktree=%v: got %v, want %v", tc.onComplete, tc.worktree, got, tc.want)
		}
	}
}

func TestNoteSkippedMerge(t *testing.T) {
	logFn := func(string, ...any) {}

	t.Run("empty context gets the note alone", func(t *testing.T) {
		store := newFakeTaskStore()
		e := &Engine{database: store}
		tk := &task.Task{ID: 1}
		e.noteSkippedMerge(tk, logFn)
		if store.taskContexts[1] != skippedMergeNote || tk.Context != skippedMergeNote {
			t.Errorf("stored %q, task %q, want the note alone", store.taskContexts[1], tk.Context)
		}
	})

	t.Run("store failure leaves the context unchanged", func(t *testing.T) {
		store := newFakeTaskStore()
		store.updateTaskContextErr = fmt.Errorf("simulated write failure")
		e := &Engine{database: store}
		tk := &task.Task{ID: 1, Context: "summary"}
		e.noteSkippedMerge(tk, logFn)
		if tk.Context != "summary" {
			t.Errorf("task context = %q, want it unchanged", tk.Context)
		}
	})

	t.Run("context already holding the note is not rewritten", func(t *testing.T) {
		store := newFakeTaskStore()
		e := &Engine{database: store}
		tk := &task.Task{ID: 1, Context: "summary\n\n" + skippedMergeNote}
		e.noteSkippedMerge(tk, logFn)
		if _, written := store.taskContexts[1]; written {
			t.Error("UpdateTaskContext should not have been called")
		}
	})
}

// TestBuildTemplateContextFinalizeVarsParentMerge drives Plan through the
// engine: the child's target branch is checked out in the parent task's
// worktree, so it is a parent merge and verify_parent_merges: false skips verify.
func TestBuildTemplateContextFinalizeVarsParentMerge(t *testing.T) {
	parentWT := t.TempDir()
	for _, args := range [][]string{
		{"init", "-q", "-b", "parent"},
		{"-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init"},
	} {
		cmd := exec.Command("git", args...)
		cmd.Dir = parentWT
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v\n%s", args, err, out)
		}
	}

	cfg := &config.Config{
		OnComplete:            "merge",
		Git:                   config.GitConfig{BaseBranch: "main", VerifyCommand: "make test"},
		GitVerifyParentMerges: false,
		Workflows:             []config.WorkflowConfig{{Name: "wf", Steps: []config.StepConfig{{Name: "s", Prompt: "p"}}}},
	}
	store := newFakeTaskStore()
	store.worktreeTasks = map[string][]*task.Task{
		"parent": {{ID: 1, Worktree: true, WorktreePath: parentWT, Status: task.StatusAwaitingChildren}},
	}
	e := NewEngine(cfg, store, nil, t.TempDir())

	child := &task.Task{ID: 2, Workflow: "wf", Worktree: true, Branch: "child", TargetBranch: "parent"}
	got := mustResolveTemplate(t, finalizeVarsTmpl, e.buildTemplateContext(child, TaskVars{ID: 2}, nil, LoopVars{}))
	if want := "true|commit and merge into the parent task's branch parent|make test|false"; got != want {
		t.Errorf("got %q, want %q", got, want)
	}
}

func TestResolveConflictsFinalizeVars(t *testing.T) {
	worktree := t.TempDir()
	cfg := &config.Config{
		OnComplete:     "merge",
		Git:            config.GitConfig{BaseBranch: "main", VerifyCommand: "make test"},
		Agents:         map[string]config.AgentConfig{"claude": {Command: "true"}},
		Workflows:      []config.WorkflowConfig{{Name: "wf", Steps: []config.StepConfig{{Name: "s", Prompt: "p"}}}},
		MergeConflicts: config.MergeConflictsConfig{Prompt: finalizeVarsTmpl},
	}
	database, err := db.Open(":memory:")
	if err != nil {
		t.Fatalf("db.Open: %v", err)
	}
	t.Cleanup(func() { database.Close() })
	e := &Engine{
		cfg:      newEngineConfig(cfg, ""),
		database: database,
		dataDir:  filepath.Join(t.TempDir(), "data"),
		repoRoot: worktree,
	}
	tk := &task.Task{ID: 7, Workflow: "wf", Worktree: true, Branch: "sakusen/7", WorktreePath: worktree}
	if err := e.resolveConflicts(context.Background(), tk, []string{"main.go"}, nil); err != nil {
		t.Fatalf("resolveConflicts: %v", err)
	}
	prompt, err := os.ReadFile(StepPromptFile(worktree, "resolve-conflicts"))
	if err != nil {
		t.Fatalf("read resolved prompt: %v", err)
	}
	if got, want := strings.TrimSpace(string(prompt)), "true|commit and merge into main|make test|true"; got != want {
		t.Errorf("merge-conflict prompt = %q, want %q", got, want)
	}
}
