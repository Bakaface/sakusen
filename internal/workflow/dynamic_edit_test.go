package workflow

import (
	"context"
	"errors"
	"strings"
	"testing"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

const (
	editOriginalYAML = "steps:\n  - name: one\n    prompt: first\n  - name: two\n    prompt: second\n"
	editReplaceYAML  = "steps:\n  - name: one\n    prompt: first\n  - name: three\n    prompt: third\n"
	editOnlyOneYAML  = "steps:\n  - name: one\n    prompt: first\n"
	editAppendYAML   = editOriginalYAML + "  - name: three\n    prompt: third\n"
)

// dynamicRig runs a dynamic task against a real DB and answers as the daemon's
// host, building a fresh Engine from the stored YAML.
type dynamicRig struct {
	t         *testing.T
	database  *db.DB
	store     taskStore
	projectID int64
	dir       string
	runner    *fakeAgentRunner
	task      *task.Task
	hostCalls int
	hostErr   func(call int) error
}

func newDynamicRig(t *testing.T, yaml string) *dynamicRig {
	t.Helper()
	dir := t.TempDir()
	database, err := db.Open(":memory:")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	proj, err := database.GetOrCreateProject(dir)
	if err != nil {
		t.Fatal(err)
	}
	tk, err := database.CreateDynamicWorkflowTask(proj.ID, "t", "in", "t", "", "", "", "", task.StatusRunning, task.PriorityMedium, false, nil, nil, yaml, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	tk.WorktreePath = dir
	return &dynamicRig{t: t, database: database, store: database, projectID: proj.ID, dir: dir, runner: newFakeAgentRunner(), task: tk}
}

func (r *dynamicRig) engineFor(yaml string) (*Engine, *config.WorkflowConfig) {
	r.t.Helper()
	child := config.WorkflowConfig{Name: "child", Steps: []config.StepConfig{{Name: "w", Prompt: "x"}}}
	base := &config.Config{
		OnComplete:  "none",
		RetryPolicy: config.DefaultRetryPolicy(),
		Workflows:   []config.WorkflowConfig{child},
		Agents:      map[string]config.AgentConfig{"claude": {Command: "true"}},
	}
	// Only the Engine built for an edit that names it knows this agent.
	if strings.Contains(yaml, "agent: extra") {
		base.Agents["extra"] = config.AgentConfig{Command: "extra-command"}
	}
	res := config.ParseDynamicWorkflow([]byte(yaml), base)
	if len(res.Errors) > 0 {
		r.t.Fatalf("parse: %v", res.Errors)
	}
	entry := *res.Workflow
	entry.Name = config.DynamicWorkflowName(r.task.ID)
	entry.DynamicYAML = yaml
	cfg := *base
	cfg.Workflows = append(cfg.Workflows, entry)
	e := NewEngine(&cfg, r.store, nil, r.dir)
	e.runner = r.runner
	e.SetDynamicWorkflowHost(r)
	return e, &entry
}

func (r *dynamicRig) CurrentDynamicWorkflow(*task.Task) (*Engine, *config.WorkflowConfig, error) {
	r.hostCalls++
	if r.hostErr != nil {
		if err := r.hostErr(r.hostCalls); err != nil {
			return nil, nil, err
		}
	}
	stored, err := r.database.GetDynamicWorkflow(r.task.ID)
	if err != nil {
		return nil, nil, err
	}
	e, wf := r.engineFor(stored)
	return e, wf, nil
}

func (r *dynamicRig) edit(stepIndex int, currentStep, yaml string) {
	r.t.Helper()
	ok, err := r.database.ReplaceStartedDynamicWorkflow(r.task.ID, r.projectID, stepIndex, currentStep, task.StatusRunning, yaml)
	if err != nil || !ok {
		r.t.Fatalf("edit = %v, %v", ok, err)
	}
}

func (r *dynamicRig) run(initialYAML string) error {
	r.t.Helper()
	e, _ := r.engineFor(initialYAML)
	return e.RunTask(context.Background(), r.task, nil)
}

func (r *dynamicRig) assertRan(want ...string) {
	r.t.Helper()
	r.runner.mu.Lock()
	defer r.runner.mu.Unlock()
	var got []string
	for _, c := range r.runner.calls {
		got = append(got, c.stepName)
	}
	if strings.Join(got, ",") != strings.Join(want, ",") {
		r.t.Errorf("ran %v, want %v", got, want)
	}
}

func TestDynamicEdit_DuringStepRunsNewTail(t *testing.T) {
	r := newDynamicRig(t, editOriginalYAML)
	r.runner.script("one", fakeAgentResult{resultText: "ok", onRun: func(*task.Task) { r.edit(0, "one", editReplaceYAML) }})

	if err := r.run(editOriginalYAML); err != nil {
		t.Fatal(err)
	}
	r.assertRan("one", "three")
}

// racingStore lands an edit in the window between the engine's read of the
// definition and its cursor write.
type racingStore struct {
	taskStore
	rig   *dynamicRig
	index int
	yaml  string
	done  bool
}

func (s *racingStore) EnterDynamicStep(taskID int64, stepIndex int, currentStep, expectedYAML string) (bool, error) {
	if stepIndex == s.index && !s.done {
		s.done = true
		s.rig.edit(s.index-1, "one", s.yaml)
	}
	return s.taskStore.EnterDynamicStep(taskID, stepIndex, currentStep, expectedYAML)
}

func TestDynamicEdit_RaceWithCursorWriteRetries(t *testing.T) {
	r := newDynamicRig(t, editOriginalYAML)
	r.store = &racingStore{taskStore: r.database, rig: r, index: 1, yaml: editReplaceYAML}

	if err := r.run(editOriginalYAML); err != nil {
		t.Fatal(err)
	}
	r.assertRan("one", "three")
}

func TestDynamicEdit_AppendOnLastStepRunsIt(t *testing.T) {
	r := newDynamicRig(t, editOnlyOneYAML)
	r.runner.script("one", fakeAgentResult{resultText: "ok", onRun: func(*task.Task) { r.edit(0, "one", editAppendYAML) }})

	if err := r.run(editOnlyOneYAML); err != nil {
		t.Fatal(err)
	}
	r.assertRan("one", "two", "three")
}

func TestDynamicEdit_RemovingTailEndsRun(t *testing.T) {
	r := newDynamicRig(t, editOriginalYAML)
	r.runner.script("one", fakeAgentResult{resultText: "ok", onRun: func(*task.Task) { r.edit(0, "one", editOnlyOneYAML) }})

	if err := r.run(editOriginalYAML); err != nil {
		t.Fatal(err)
	}
	r.assertRan("one")
	got, err := r.database.GetTask(r.task.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.StepIndex != 1 || got.CurrentStep != "" {
		t.Errorf("cursor = %d %q, want 1 and empty", got.StepIndex, got.CurrentStep)
	}
}

func TestDynamicEdit_UnchangedYAMLNeverCallsHost(t *testing.T) {
	r := newDynamicRig(t, editOriginalYAML)

	if err := r.run(editOriginalYAML); err != nil {
		t.Fatal(err)
	}
	r.assertRan("one", "two")
	if r.hostCalls != 0 {
		t.Errorf("host calls = %d", r.hostCalls)
	}
}

// forbiddenDynamicStore fails the test on any dynamic-workflow store call.
type forbiddenDynamicStore struct {
	taskStore
	t *testing.T
}

func (s *forbiddenDynamicStore) GetDynamicWorkflow(int64) (string, error) {
	s.t.Error("GetDynamicWorkflow called for a named workflow")
	return "", nil
}

func (s *forbiddenDynamicStore) EnterDynamicStep(int64, int, string, string) (bool, error) {
	s.t.Error("EnterDynamicStep called for a named workflow")
	return true, nil
}

type failingDynamicHost struct{ t *testing.T }

func (h failingDynamicHost) CurrentDynamicWorkflow(*task.Task) (*Engine, *config.WorkflowConfig, error) {
	h.t.Error("host called for a named workflow")
	return nil, nil, nil
}

func TestDynamicEdit_NamedWorkflowUntouched(t *testing.T) {
	wf := config.WorkflowConfig{Name: "default", Steps: []config.StepConfig{{Name: "only", Prompt: "x"}}}
	engine, tk, runner, _ := newFakeRunnerTestEngine(t, wf)
	engine.database = &forbiddenDynamicStore{taskStore: engine.database, t: t}
	engine.SetDynamicWorkflowHost(failingDynamicHost{t})

	if err := engine.RunTask(context.Background(), tk, nil); err != nil {
		t.Fatal(err)
	}
	if len(runner.callsFor("only")) != 1 {
		t.Error("step did not run")
	}
}

func TestDynamicEdit_RemovedFanoutConsumerDoesNotFailStep(t *testing.T) {
	const withFanout = "steps:\n  - name: one\n    prompt: first\n  - name: spread\n    fanout: {from: one, workflow: child}\n"
	r := newDynamicRig(t, withFanout)
	r.runner.script("one", fakeAgentResult{resultText: "ok", onRun: func(*task.Task) { r.edit(0, "one", editOnlyOneYAML) }})

	if err := r.run(withFanout); err != nil {
		t.Fatalf("RunTask: %v", err)
	}
}

func TestDynamicEdit_NewTailRunsOnTheSwappedEngine(t *testing.T) {
	const withAgent = editOriginalYAML + "  - name: three\n    agent: extra\n    prompt: third\n"
	r := newDynamicRig(t, editOriginalYAML)
	r.runner.script("one", fakeAgentResult{resultText: "ok", onRun: func(*task.Task) { r.edit(0, "one", withAgent) }})

	if err := r.run(editOriginalYAML); err != nil {
		t.Fatal(err)
	}
	r.assertRan("one", "two", "three")
	calls := r.runner.callsFor("three")
	if len(calls) != 1 || calls[0].agent.Command != "extra-command" {
		t.Errorf("three ran with %+v", calls)
	}
}

func (r *dynamicRig) assertStepCompleted(name string) {
	r.t.Helper()
	rows, err := r.database.GetTaskStepRows(r.task.ID)
	if err != nil {
		r.t.Fatal(err)
	}
	if rows[name].Status != "completed" || rows[name].Context != "ok" {
		r.t.Errorf("step %q row = %+v", name, rows[name])
	}
}

func TestDynamicEdit_AddedFanoutConsumerDoesNotFailStep(t *testing.T) {
	const addsFanout = "steps:\n  - name: one\n    prompt: first\n  - name: spread\n    fanout: {from: one, workflow: child}\n"
	r := newDynamicRig(t, editOnlyOneYAML)
	r.runner.script("one", fakeAgentResult{resultText: "ok", onRun: func(*task.Task) { r.edit(0, "one", addsFanout) }})

	err := r.run(editOnlyOneYAML)

	if err != nil && strings.Contains(err.Error(), "completed without publishing") {
		t.Fatalf("the finished step was failed: %v", err)
	}
	r.assertStepCompleted("one")
}

// refusingStore never lets the cursor move, as if every attempt lost to an edit.
type refusingStore struct {
	taskStore
	calls int
}

func (s *refusingStore) EnterDynamicStep(int64, int, string, string) (bool, error) {
	s.calls++
	return false, nil
}

func TestDynamicEdit_EnterGivesUpAfterBoundedAttempts(t *testing.T) {
	r := newDynamicRig(t, editOriginalYAML)
	store := &refusingStore{taskStore: r.database}
	r.store = store

	err := r.run(editOriginalYAML)

	if err == nil || !strings.Contains(err.Error(), "kept changing") {
		t.Fatalf("RunTask = %v", err)
	}
	if store.calls != maxDynamicEnterAttempts {
		t.Errorf("attempts = %d, want %d", store.calls, maxDynamicEnterAttempts)
	}
	r.assertRan()
}

func TestDynamicEdit_HostErrorFailsBeforeNextStep(t *testing.T) {
	r := newDynamicRig(t, editOriginalYAML)
	r.hostErr = func(int) error { return errors.New("host down") }
	r.runner.script("one", fakeAgentResult{resultText: "ok", onRun: func(*task.Task) { r.edit(0, "one", editReplaceYAML) }})

	err := r.run(editOriginalYAML)

	if err == nil || !strings.Contains(err.Error(), "host down") {
		t.Fatalf("RunTask = %v", err)
	}
	r.assertRan("one")
	r.assertStepCompleted("one")
}

func TestDynamicEdit_PostStepSyncErrorKeepsFinishedStep(t *testing.T) {
	r := newDynamicRig(t, editOriginalYAML)
	r.hostErr = func(call int) error {
		if call == 1 {
			return errors.New("host down")
		}
		return nil
	}
	r.runner.script("one", fakeAgentResult{resultText: "ok", onRun: func(*task.Task) { r.edit(0, "one", editReplaceYAML) }})

	if err := r.run(editOriginalYAML); err != nil {
		t.Fatal(err)
	}
	r.assertRan("one", "three")
	r.assertStepCompleted("one")
}

func TestFrozenAnchorIndex(t *testing.T) {
	cases := []struct {
		status task.Status
		index  int
		want   int
	}{
		{task.StatusAwaitingApproval, 2, 1},
		{task.StatusTmux, 2, 1},
		{task.StatusTmux, 0, 0},
		{task.StatusRunning, 2, 2},
		{task.StatusPending, 2, 2},
		{task.StatusAwaitingChildren, 2, 2},
	}
	for _, tc := range cases {
		if got := FrozenAnchorIndex(&task.Task{Status: tc.status, StepIndex: tc.index}); got != tc.want {
			t.Errorf("FrozenAnchorIndex(%s at %d) = %d, want %d", tc.status, tc.index, got, tc.want)
		}
	}
}
