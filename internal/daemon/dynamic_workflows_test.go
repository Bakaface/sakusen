package daemon

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
	"github.com/Bakaface/sakusen/internal/tmux"
)

const dynamicProjectYAML = `agents:
  stub:
    command: "true"
    variants:
      fast:
        env:
          A: "1"
      deep:
        env:
          B: "2"
  claude-tmux:
    mode: tmux
    command: "true"
default_agent: stub
git:
  base_branch: main
workflows:
  - name: named
    steps:
      - name: only
        prompt: go
`

const twoStepYAML = `steps:
  - name: one
    prompt: first
  - name: two
    prompt: second
`

type dynamicFixture struct {
	s    *Server
	db   *db.DB
	proj *db.Project
	repo string
}

func newDynamicFixture(t *testing.T, projectYAML string) *dynamicFixture {
	t.Helper()
	isolateGlobalConfig(t)
	repo := t.TempDir()
	if err := os.WriteFile(filepath.Join(repo, ".sakusen.yml"), []byte(projectYAML), 0644); err != nil {
		t.Fatal(err)
	}
	return newDynamicFixtureAt(t, repo, &config.Config{})
}

func newDynamicFixtureAt(t *testing.T, repo string, cfg *config.Config) *dynamicFixture {
	t.Helper()
	database, err := db.Open(filepath.Join(t.TempDir(), "test.db"))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	proj, err := database.GetOrCreateProject(repo)
	if err != nil {
		t.Fatal(err)
	}
	s := NewServer(cfg, database)
	t.Cleanup(func() { s.cancel() })
	t.Cleanup(func() { s.manager.Shutdown(2 * time.Second) })
	return &dynamicFixture{s: s, db: database, proj: proj, repo: repo}
}

func (f *dynamicFixture) create(t *testing.T, yaml string) *task.Task {
	t.Helper()
	tk, _, err := f.s.createTaskFromRequest(CreateTaskRequest{Input: "do it", ProjectPath: f.repo, WorkflowYAML: yaml})
	if err != nil {
		t.Fatalf("create: %v", err)
	}
	return tk
}

// store writes a dynamic task directly, bypassing create-time validation.
func (f *dynamicFixture) store(t *testing.T, status task.Status, worktree bool, yaml string) *task.Task {
	t.Helper()
	tk, err := f.db.CreateDynamicWorkflowTask(f.proj.ID, "t", "in", "t", "", "", "", "", status, task.PriorityMedium, worktree, nil, nil, yaml, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	return tk
}

func (f *dynamicFixture) context(t *testing.T) *projectContext {
	t.Helper()
	pc, err := f.s.getProjectContext(f.proj.ID)
	if err != nil {
		t.Fatal(err)
	}
	return pc
}

func (f *dynamicFixture) taskCount(t *testing.T) int {
	t.Helper()
	tasks, err := f.db.GetTasksByProject(f.proj.ID)
	if err != nil {
		t.Fatal(err)
	}
	return len(tasks)
}

func TestDynamicCreate_InjectsHiddenEntry(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	before := f.context(t)

	tk := f.create(t, "agent: stub:fast:deep\nsteps:\n  - name: one\n    prompt: go\n")

	if want := fmt.Sprintf("dynamic:%d", tk.ID); tk.Workflow != want {
		t.Fatalf("workflow = %q, want %q", tk.Workflow, want)
	}
	pc := f.context(t)
	if pc == before {
		t.Fatal("project context was not rebuilt after the create")
	}
	wf := pc.cfg.GetTaskWorkflow(tk.Workflow)
	if wf == nil {
		t.Fatal("dynamic entry not injected")
	}
	if !wf.Hidden || wf.Source != "dynamic" {
		t.Errorf("Hidden=%v Source=%q", wf.Hidden, wf.Source)
	}
	if _, agent, err := pc.cfg.StepAgent(wf, &wf.Steps[0]); err != nil {
		t.Errorf("composed agent does not resolve: %v", err)
	} else if agent.Env["A"] != "1" || agent.Env["B"] != "2" {
		t.Errorf("composed env = %v", agent.Env)
	}
	if pc.baseCfg.GetTaskWorkflow(tk.Workflow) != nil {
		t.Error("baseCfg must not hold dynamic entries")
	}
}

func TestDynamicCreate_FallbackBranchLeavesDaemonConfigClean(t *testing.T) {
	isolateGlobalConfig(t)
	good := t.TempDir()
	if err := os.WriteFile(filepath.Join(good, ".sakusen.yml"), []byte(dynamicProjectYAML), 0644); err != nil {
		t.Fatal(err)
	}
	cfg, err := config.LoadForProject(good)
	if err != nil {
		t.Fatal(err)
	}
	repo := t.TempDir()
	if err := os.WriteFile(filepath.Join(repo, ".sakusen.yml"), []byte("workflows: [\n"), 0644); err != nil {
		t.Fatal(err)
	}
	prompts := filepath.Join(repo, ".sakusen", "prompts")
	if err := os.MkdirAll(prompts, 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(prompts, "local.md"), []byte("from the project"), 0644); err != nil {
		t.Fatal(err)
	}
	f := newDynamicFixtureAt(t, repo, cfg)
	wfCount, agentCount := len(cfg.Workflows), len(cfg.Agents)

	tk := f.create(t, "agent: stub:fast:deep\nsteps:\n  - name: one\n    prompt: \"{{prompt.local}}\"\n")

	pc := f.context(t)
	if pc.loadErr == nil {
		t.Fatal("expected the fallback branch")
	}
	if pc.cfg.GetTaskWorkflow(tk.Workflow) == nil {
		t.Error("dynamic entry not injected on the fallback branch")
	}
	if len(cfg.Workflows) != wfCount || len(cfg.Agents) != agentCount {
		t.Errorf("shared config mutated: workflows %d->%d, agents %d->%d", wfCount, len(cfg.Workflows), agentCount, len(cfg.Agents))
	}
	if cfg.GetTaskWorkflow(tk.Workflow) != nil {
		t.Error("shared config holds the dynamic entry")
	}
}

func TestDynamicInjection_DropsOnlyInvalidDefinitions(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	bad := f.store(t, task.StatusRunning, false, "agent: gone\nsteps:\n  - name: one\n    prompt: go\n")
	good := f.store(t, task.StatusPending, false, twoStepYAML)

	pc := f.context(t)

	if pc.cfg.GetTaskWorkflow(good.Workflow) == nil {
		t.Error("a valid definition was dropped")
	}
	if pc.cfg.GetTaskWorkflow(bad.Workflow) != nil {
		t.Fatal("an invalid definition was injected")
	}
	err := pc.engine.RunTask(context.Background(), bad, nil)
	if err == nil || !strings.Contains(err.Error(), "is not available") {
		t.Errorf("RunTask err = %v, want the not-available failure", err)
	}
}

func TestDynamicCreate_ValidationFailureReturnsEveryError(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	yaml := "name: x\nbogus: 1\nagent: gone\nsteps:\n  - name: one\n    prompt: go\n    wat: 2\n"
	want := parseDynamic(f.context(t).baseCfg, f.repo, []byte(yaml)).Errors
	if len(want) < 3 {
		t.Fatalf("fixture yields only %d errors", len(want))
	}

	_, _, err := f.s.createTaskFromRequest(CreateTaskRequest{Input: "x", ProjectPath: f.repo, WorkflowYAML: yaml})

	if err == nil {
		t.Fatal("expected a validation error")
	}
	for _, we := range want {
		if !strings.Contains(err.Error(), we.Error()) {
			t.Errorf("error lacks %q:\n%v", we.Error(), err)
		}
	}
	if n := f.taskCount(t); n != 0 {
		t.Errorf("tasks = %d, want none", n)
	}
}

func TestDynamicCreate_ReturnsWarnings(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	_, _, warnings, err := f.s.createTaskWithWarnings(CreateTaskRequest{
		Input: "x", ProjectPath: f.repo,
		WorkflowYAML: "steps:\n  - name: one\n    prompt: \"{{steps.nope.context}}\"\n",
	})
	if err != nil {
		t.Fatal(err)
	}
	if len(warnings) != 1 || !strings.Contains(warnings[0].Message, "nope") {
		t.Errorf("warnings = %+v", warnings)
	}
}

func TestDynamicCreate_Rejections(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	other := f.store(t, task.StatusRunning, false, twoStepYAML)
	if _, err := f.db.CreateTrack(&f.proj.ID, "Borrower", "borrower", other.Workflow, "", "", nil); err != nil {
		t.Fatal(err)
	}

	cases := []struct {
		name string
		req  CreateTaskRequest
		want []string
	}{
		{"with workflow", CreateTaskRequest{Input: "x", ProjectPath: f.repo, Workflow: "named", WorkflowYAML: twoStepYAML}, []string{"workflow", "workflow_yaml"}},
		{"with tmux_direct", CreateTaskRequest{Input: "x", ProjectPath: f.repo, TmuxDirect: true, WorkflowYAML: twoStepYAML}, []string{"workflow_yaml", "tmux_direct"}},
		{"reserved name", CreateTaskRequest{Input: "x", ProjectPath: f.repo, Workflow: other.Workflow}, []string{"unknown workflow", other.Workflow}},
		{"track holding a reserved name", CreateTaskRequest{Input: "x", ProjectPath: f.repo, Track: "borrower"}, []string{"unknown workflow", other.Workflow}},
		{"fan-out to another task", CreateTaskRequest{Input: "x", ProjectPath: f.repo, WorkflowYAML: fmt.Sprintf(`steps:
  - name: plan
    prompt: go
  - name: fan
    fanout:
      from: plan
      workflow: %q
`, other.Workflow)}, []string{other.Workflow}},
	}
	count := f.taskCount(t)
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			_, _, err := f.s.createTaskFromRequest(tc.req)
			if err == nil {
				t.Fatal("expected a rejection")
			}
			for _, want := range tc.want {
				if !strings.Contains(err.Error(), want) {
					t.Errorf("error %q lacks %q", err, want)
				}
			}
			if n := f.taskCount(t); n != count {
				t.Errorf("tasks = %d, want %d", n, count)
			}
		})
	}
}

func TestListWorkflows_OmitsDynamicEntries(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	f.create(t, twoStepYAML)

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleListWorkflows(serverConn, ListWorkflowsRequest{ProjectPath: f.repo})
	msg := readOneMessage(t, clientConn)

	var resp ListWorkflowsResponse
	if err := msg.DecodePayload(&resp); err != nil {
		t.Fatal(err)
	}
	if len(resp.Workflows) != 1 || resp.Workflows[0].Name != "named" {
		t.Errorf("workflows = %+v, want only named", resp.Workflows)
	}
}

// Every path from a terminal status back to live must make the next project
// context carry the entry, which the cached one lacks.
func TestDynamicReactivation_InjectsEntry(t *testing.T) {
	cases := []struct {
		name   string
		status task.Status
		tmux   bool
	}{
		{name: "full retry", status: task.StatusFailed},
		{name: "retry step 0", status: task.StatusFailed},
		{name: "retry step N", status: task.StatusFailed},
		{name: "resume retry", status: task.StatusFailed},
		{name: "continue failed", status: task.StatusFailed},
		{name: "continue own name", status: task.StatusCompleted},
		{name: "continue to tmux", status: task.StatusCompleted, tmux: true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if tc.tmux && !tmux.IsAvailable() {
				t.Skip("tmux not installed")
			}
			f := newDynamicFixture(t, dynamicProjectYAML)
			tk := f.store(t, tc.status, false, twoStepYAML)
			if tc.tmux {
				t.Cleanup(func() { _ = tmux.KillSessionsForTask(f.context(t).cfg.Project.Name, fmt.Sprintf("%d", tk.ID), tk.Slug) })
			}
			if f.context(t).cfg.GetTaskWorkflow(tk.Workflow) != nil {
				t.Fatal("terminal task must start out absent from the context")
			}

			clientConn, serverConn := pipeForHandler(t)
			switch tc.name {
			case "full retry":
				go f.s.handleRetryTask(serverConn, RetryTaskRequest{TaskID: tk.ID})
			case "retry step 0":
				go f.s.handleRetryTask(serverConn, RetryTaskRequest{TaskID: tk.ID, StepName: "one"})
			case "retry step N":
				go f.s.handleRetryTask(serverConn, RetryTaskRequest{TaskID: tk.ID, StepName: "two"})
			case "resume retry":
				go f.s.handleRetryTask(serverConn, RetryTaskRequest{TaskID: tk.ID, Resume: true})
			case "continue failed":
				go f.s.handleContinueTask(serverConn, ContinueTaskRequest{TaskID: tk.ID})
			case "continue own name":
				go f.s.handleContinueTask(serverConn, ContinueTaskRequest{TaskID: tk.ID, Workflow: tk.Workflow, Prompt: "again"})
			case "continue to tmux":
				go f.s.handleContinueTask(serverConn, ContinueTaskRequest{TaskID: tk.ID})
			}
			if msg := readOneMessage(t, clientConn); msg.Type == MsgError {
				t.Fatalf("handler error: %s", msg.Payload)
			}

			if f.context(t).cfg.GetTaskWorkflow(tk.Workflow) == nil {
				t.Error("entry not injected after reactivation")
			}
		})
	}
}

func TestContinue_RejectsAnotherTasksDynamicWorkflow(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusCompleted, false, twoStepYAML)
	other := f.store(t, task.StatusCompleted, false, twoStepYAML)

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleContinueTask(serverConn, ContinueTaskRequest{TaskID: tk.ID, Workflow: other.Workflow})

	if msg := readOneMessage(t, clientConn); msg.Type != MsgError {
		t.Fatalf("expected an error, got %s", msg.Type)
	}
	got, err := f.db.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != task.StatusCompleted || got.Workflow != tk.Workflow {
		t.Errorf("task changed: %s %s", got.Status, got.Workflow)
	}
}

func TestGetTaskSteps_TerminalDynamicTask(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusCompleted, false, twoStepYAML)
	if f.context(t).cfg.GetTaskWorkflow(tk.Workflow) != nil {
		t.Fatal("terminal task must start out absent from the context")
	}

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleGetTaskSteps(serverConn, GetTaskStepsRequest{TaskID: tk.ID})
	msg := readOneMessage(t, clientConn)

	var resp GetTaskStepsResponse
	if err := msg.DecodePayload(&resp); err != nil {
		t.Fatal(err)
	}
	if len(resp.Steps) != 2 || resp.Steps[1].Name != "two" {
		t.Errorf("steps = %+v", resp.Steps)
	}
}

// retryMergeFixture leaves a merge-failed dynamic task whose branch adds
// feature.txt, in a project with the given top-level on_complete.
func retryMergeFixture(t *testing.T, projectOnComplete, yaml string) (*dynamicFixture, *task.Task) {
	t.Helper()
	isolateGlobalConfig(t)
	repo := initRecoveryTestRepo(t)
	sakusenYML := fmt.Sprintf("on_complete: %s\ngit:\n  base_branch: main\nagents:\n  claude:\n    command: \"true\"\nworkflows:\n  - name: default\n    steps:\n      - name: implement\n        prompt: go\n", projectOnComplete)
	if err := os.WriteFile(filepath.Join(repo, ".sakusen.yml"), []byte(sakusenYML), 0644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(repo, ".gitignore"), []byte(".sakusen/\n"), 0644); err != nil {
		t.Fatal(err)
	}
	runGit(t, repo, "add", "--", ".sakusen.yml", ".gitignore")
	runGit(t, repo, "commit", "-q", "-m", "add config")

	const branch = "sakusen-dyn"
	wt := filepath.Join(t.TempDir(), "wt")
	runGit(t, repo, "worktree", "add", "-q", "-b", branch, wt, "main")
	t.Cleanup(func() {
		cmd := exec.Command("git", "worktree", "remove", "--force", wt)
		cmd.Dir = repo
		_ = cmd.Run()
	})
	if err := os.WriteFile(filepath.Join(wt, "feature.txt"), []byte("work\n"), 0644); err != nil {
		t.Fatal(err)
	}
	runGit(t, wt, "add", "feature.txt")
	runGit(t, wt, "commit", "-q", "-m", "task work")

	f := newDynamicFixtureAt(t, repo, &config.Config{})
	tk, err := f.db.CreateDynamicWorkflowTask(f.proj.ID, "t", "in", "t", "", branch, "", "", task.StatusMergeFailed, task.PriorityMedium, true, nil, nil, yaml, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := f.db.UpdateTaskWorktreePath(tk.ID, wt); err != nil {
		t.Fatal(err)
	}
	if f.context(t).cfg.GetTaskWorkflow(tk.Workflow) != nil {
		t.Fatal("terminal task must start out absent from the context")
	}
	return f, tk
}

func TestRetryMerge_UsesTheDynamicWorkflowsOnComplete(t *testing.T) {
	cases := []struct {
		name, project, own string
		merged             bool
	}{
		{"none overrides project merge", "merge", "none", false},
		{"merge overrides project none", "none", "merge", true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			f, tk := retryMergeFixture(t, tc.project, "on_complete: "+tc.own+"\nsteps:\n  - name: one\n    prompt: go\n")

			clientConn, serverConn := pipeForHandler(t)
			go f.s.handleRetryMerge(serverConn, RetryMergeRequest{TaskID: tk.ID})
			if msg := readOneMessage(t, clientConn); msg.Type != MsgRetryMerge {
				t.Fatalf("got %s: %s", msg.Type, msg.Payload)
			}
			waitForTaskStatus(t, f.db, tk.ID, task.StatusCompleted, 30*time.Second)

			_, err := os.Stat(filepath.Join(f.repo, "feature.txt"))
			if merged := err == nil; merged != tc.merged {
				t.Errorf("merged = %v, want %v", merged, tc.merged)
			}
		})
	}
}

func TestRetryMerge_InvalidDefinitionStaysMergeFailed(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusMergeFailed, false, "agent: gone\nsteps:\n  - name: one\n    prompt: go\n")

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleRetryMerge(serverConn, RetryMergeRequest{TaskID: tk.ID})

	msg := readOneMessage(t, clientConn)
	if msg.Type != MsgError || !strings.Contains(string(msg.Payload), "is not available") {
		t.Fatalf("got %s: %s", msg.Type, msg.Payload)
	}
	got, err := f.db.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != task.StatusMergeFailed {
		t.Errorf("status = %s, want merge-failed", got.Status)
	}
}

func TestStartTaskAgent_WritesDebugCopy(t *testing.T) {
	isolateGlobalConfig(t)
	repo := initRecoveryTestRepo(t)
	if err := os.WriteFile(filepath.Join(repo, ".sakusen.yml"), []byte(dynamicProjectYAML), 0644); err != nil {
		t.Fatal(err)
	}
	f := newDynamicFixtureAt(t, repo, &config.Config{})
	worktree := false
	tk, _, err := f.s.createTaskFromRequest(CreateTaskRequest{Input: "x", Title: "x", Slug: "x", ProjectPath: repo, WorkflowYAML: twoStepYAML, Worktree: &worktree})
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(repo, ".sakusen", "logs", fmt.Sprint(tk.ID), "workflow.yml")
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("workflow.yml present at creation: %v", err)
	}

	if err := f.db.UpdateTaskStatus(tk.ID, task.StatusPending); err != nil {
		t.Fatal(err)
	}
	pending, err := f.db.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if err := f.s.startTaskAgent(pending); err != nil {
		t.Fatal(err)
	}

	got, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("workflow.yml after start: %v", err)
	}
	if string(got) != twoStepYAML {
		t.Errorf("workflow.yml = %q", got)
	}
}

func TestDynamicCreate_SendsWarningsToClient(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	worktree := false

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleCreateTask(serverConn, CreateTaskRequest{
		Input: "x", Title: "x", Slug: "x", ProjectPath: f.repo, Worktree: &worktree,
		WorkflowYAML: "steps:\n  - name: one\n    prompt: \"{{steps.nope.context}}\"\n",
	})
	msg := readOneMessage(t, clientConn)

	var resp CreateTaskResponse
	if err := msg.DecodePayload(&resp); err != nil {
		t.Fatal(err)
	}
	if len(resp.Warnings) != 1 || !strings.Contains(resp.Warnings[0].Message, "nope") {
		t.Errorf("warnings = %+v", resp.Warnings)
	}
}

func TestDynamicCreate_AppliesTheSubmittedWorkflowsPins(t *testing.T) {
	const steps = "steps:\n  - name: one\n    prompt: go\n"
	const noWorktree = "input: pinned input\nworktree: false\n" + steps
	const branched = "branch: feat/pinned\n" + steps
	f := newDynamicFixture(t, dynamicProjectYAML)
	create := func(req CreateTaskRequest) *task.Task {
		t.Helper()
		req.ProjectPath = f.repo
		tk, _, err := f.s.createTaskFromRequest(req)
		if err != nil {
			t.Fatal(err)
		}
		return tk
	}

	if tk := create(CreateTaskRequest{WorkflowYAML: noWorktree}); tk.Input != "pinned input" || tk.Worktree {
		t.Errorf("pins not applied: input=%q worktree=%v", tk.Input, tk.Worktree)
	}
	if tk := create(CreateTaskRequest{Input: "x", WorkflowYAML: branched}); tk.BranchName != "feat/pinned" {
		t.Errorf("branch pin not applied: %q", tk.BranchName)
	}

	worktree := true
	if tk := create(CreateTaskRequest{WorkflowYAML: noWorktree, Input: "mine", Worktree: &worktree}); tk.Input != "mine" || !tk.Worktree {
		t.Errorf("explicit values lost: input=%q worktree=%v", tk.Input, tk.Worktree)
	}
	if tk := create(CreateTaskRequest{Input: "x", WorkflowYAML: branched, BranchName: "feat/mine"}); tk.BranchName != "feat/mine" {
		t.Errorf("explicit branch lost: %q", tk.BranchName)
	}
}

func TestDynamicCreate_EmptyInputFollowsTheSubmittedFirstStep(t *testing.T) {
	const project = `agents:
  stub:
    command: "true"
  pane:
    mode: tmux
    command: "true"
    variants:
      a:
        env:
          A: "1"
      b:
        env:
          B: "2"
default_agent: stub
git:
  base_branch: main
`
	cases := []struct {
		name, agent string
		allowed     bool
	}{
		{"headless needs input", "stub", false},
		{"tmux agent", "pane", true},
		{"composed tmux variant", "pane:a:b", true},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			f := newDynamicFixture(t, project)
			_, _, err := f.s.createTaskFromRequest(CreateTaskRequest{
				ProjectPath:  f.repo,
				WorkflowYAML: fmt.Sprintf("agent: %s\nsteps:\n  - name: one\n    prompt: go\n", tc.agent),
			})
			if tc.allowed && err != nil {
				t.Errorf("create: %v", err)
			}
			if !tc.allowed && (err == nil || !strings.Contains(err.Error(), "input cannot be empty")) {
				t.Errorf("err = %v, want the empty-input rejection", err)
			}
		})
	}
}

func TestWithDynamicWorkflows_InjectedEntryBeatsCollidingName(t *testing.T) {
	collision := config.WorkflowConfig{Name: "dynamic:7", Steps: []config.StepConfig{{Name: "from-track", Prompt: "x"}}}
	base := &config.Config{Workflows: []config.WorkflowConfig{collision}}

	out := withDynamicWorkflows("", base, t.TempDir(), []db.DynamicWorkflowRow{{TaskID: 7, YAML: twoStepYAML}})

	var found []config.WorkflowConfig
	for _, wf := range out.Workflows {
		if wf.Name == "dynamic:7" {
			found = append(found, wf)
		}
	}
	if len(found) != 1 || found[0].Source != "dynamic" || found[0].Steps[0].Name != "one" {
		t.Errorf("entries named dynamic:7 = %+v", found)
	}
	if len(base.Workflows) != 1 || base.Workflows[0].Steps[0].Name != "from-track" {
		t.Errorf("base mutated: %+v", base.Workflows)
	}
}

// failingListStore fails ListActiveDynamicWorkflows while fail is set.
type failingListStore struct {
	*db.DB
	fail atomic.Bool
}

func (s *failingListStore) ListActiveDynamicWorkflows(projectID int64) ([]db.DynamicWorkflowRow, error) {
	if s.fail.Load() {
		return nil, errors.New("list exploded")
	}
	return s.DB.ListActiveDynamicWorkflows(projectID)
}

func (f *dynamicFixture) withFailingList() *failingListStore {
	store := &failingListStore{DB: f.db}
	f.s.database = store
	return store
}

func TestGetProjectContext_ListErrorCachesNothing(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	store := f.withFailingList()
	tk := f.store(t, task.StatusRunning, false, twoStepYAML)
	store.fail.Store(true)

	if _, err := f.s.getProjectContext(f.proj.ID); err == nil || !strings.Contains(err.Error(), "list exploded") {
		t.Fatalf("err = %v, want the list failure", err)
	}
	f.s.projectsMu.RLock()
	_, cached := f.s.projects[f.proj.ID]
	f.s.projectsMu.RUnlock()
	if cached {
		t.Error("a context was cached after the list failed")
	}

	store.fail.Store(false)
	if f.context(t).cfg.GetTaskWorkflow(tk.Workflow) == nil {
		t.Error("entry missing once listing recovered")
	}
}

func TestDynamicCreate_RejectedWhenContextCannotResolve(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	f.withFailingList().fail.Store(true)

	_, _, err := f.s.createTaskFromRequest(CreateTaskRequest{Input: "x", ProjectPath: f.repo, WorkflowYAML: twoStepYAML})

	if err == nil || !strings.Contains(err.Error(), "cannot validate workflow_yaml") {
		t.Fatalf("err = %v", err)
	}
	if n := f.taskCount(t); n != 0 {
		t.Errorf("tasks = %d, want none", n)
	}
}

func TestRetryMerge_RefetchFailureRestoresMergeFailed(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	store := f.withFailingList()
	tk := f.store(t, task.StatusMergeFailed, false, twoStepYAML)
	f.context(t)
	store.fail.Store(true)

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleRetryMerge(serverConn, RetryMergeRequest{TaskID: tk.ID})

	if msg := readOneMessage(t, clientConn); msg.Type != MsgError {
		t.Fatalf("got %s: %s", msg.Type, msg.Payload)
	}
	got, err := f.db.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.Status != task.StatusMergeFailed || !strings.Contains(got.ErrorMessage, "list exploded") {
		t.Errorf("status = %s, error = %q", got.Status, got.ErrorMessage)
	}
}

func TestContinueToTmux_UsesTheDynamicWorkflowsSetupCommand(t *testing.T) {
	if !tmux.IsAvailable() {
		t.Skip("tmux not installed")
	}
	f := newDynamicFixture(t, dynamicProjectYAML)
	marker := filepath.Join(t.TempDir(), "ran")
	tk := f.store(t, task.StatusCompleted, false, fmt.Sprintf("tmux-setup-command: 'touch %s'\nsteps:\n  - name: one\n    prompt: go\n", marker))
	t.Cleanup(func() { _ = tmux.KillSessionsForTask(f.context(t).cfg.Project.Name, fmt.Sprintf("%d", tk.ID), tk.Slug) })

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleContinueTask(serverConn, ContinueTaskRequest{TaskID: tk.ID})
	if msg := readOneMessage(t, clientConn); msg.Type == MsgError {
		t.Fatalf("handler error: %s", msg.Payload)
	}

	if _, err := os.Stat(marker); err != nil {
		t.Errorf("the workflow's setup command did not run: %v", err)
	}
}

func TestStartTaskAgent_DebugCopyIsBestEffort(t *testing.T) {
	const invalid = "agent: gone\nsteps:\n  - name: one\n    prompt: go\n"
	setup := func(t *testing.T) *dynamicFixture {
		t.Helper()
		isolateGlobalConfig(t)
		repo := initRecoveryTestRepo(t)
		if err := os.WriteFile(filepath.Join(repo, ".sakusen.yml"), []byte(dynamicProjectYAML), 0644); err != nil {
			t.Fatal(err)
		}
		return newDynamicFixtureAt(t, repo, &config.Config{})
	}

	t.Run("written for a definition that no longer validates", func(t *testing.T) {
		f := setup(t)
		tk := f.store(t, task.StatusPending, false, invalid)

		if err := f.s.startTaskAgent(tk); err != nil {
			t.Fatal(err)
		}

		got, err := os.ReadFile(filepath.Join(f.repo, ".sakusen", "logs", fmt.Sprint(tk.ID), "workflow.yml"))
		if err != nil {
			t.Fatal(err)
		}
		if string(got) != invalid {
			t.Errorf("workflow.yml = %q", got)
		}
	})

	t.Run("a write failure does not fail the start", func(t *testing.T) {
		f := setup(t)
		if err := os.MkdirAll(filepath.Join(f.repo, ".sakusen"), 0755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(f.repo, ".sakusen", "logs"), []byte("not a dir"), 0644); err != nil {
			t.Fatal(err)
		}
		tk := f.store(t, task.StatusPending, false, invalid)

		if err := f.s.startTaskAgent(tk); err != nil {
			t.Errorf("startTaskAgent: %v", err)
		}
	})
}
