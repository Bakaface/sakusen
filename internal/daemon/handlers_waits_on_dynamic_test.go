package daemon

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"slices"
	"strings"
	"testing"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/task"
)

const humanStepYAML = `steps:
  - name: work
    prompt: go
  - name: gate
    human: true
    prompt: approve
`

const invalidStepsYAML = "bogus: 1\nsteps:\n  - name: one\n    prompt: go\n    wat: 2\n"

func TestCreateTasksAndWait_InvalidYAMLCreatesNoSibling(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	parent := spawningParent(t, f.s, f.proj.ID)
	first := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "failed", Input: "a", Workflow: "named"})
	failed := first.Children[0].ID
	setTaskStatus(t, f.s, failed, task.StatusRunning, task.StatusFailed)
	if err := f.db.RemoveAllTaskWaitsOn(parent.ID); err != nil {
		t.Fatal(err)
	}
	n := taskCount(t, f.s)
	want := parseDynamic(f.context(t).baseCfg, f.repo, []byte(invalidStepsYAML)).Errors
	if len(want) < 2 {
		t.Fatalf("fixture yields only %d errors", len(want))
	}

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleCreateTasksAndWait(serverConn, CreateTasksAndWaitRequest{ParentTaskID: parent.ID, Tasks: []CreateTaskRequest{
		{Title: "failed", Input: "a", Workflow: "named"},
		{Title: "good", Input: "b", WorkflowYAML: twoStepYAML},
		{Title: "bad one", Input: "c", WorkflowYAML: invalidStepsYAML},
		{Title: "bad two", Input: "d", Workflow: "named", WorkflowYAML: twoStepYAML},
	}})
	msg := readOneMessage(t, clientConn)

	expectError(t, msg, "2 of 4 child tasks are invalid; no child task was created:")
	expectError(t, msg, `child task 3/4 "bad one"`)
	expectError(t, msg, `child task 4/4 "bad two": workflow and workflow_yaml are mutually exclusive`)
	for _, we := range want {
		expectError(t, msg, we.Error())
	}
	if got := taskCount(t, f.s); got != n {
		t.Errorf("task count = %d, want %d", got, n)
	}
	if ids := waitsOnIDs(t, f.s, parent.ID); len(ids) != 0 {
		t.Errorf("waits-on edges = %v, want none", ids)
	}
	// The failed child's key survives, so it is not replaced by this call.
	key := namedChildKey("failed", "a", "named", 0)
	got, err := f.db.GetSpawnedChild(parent.ID, "spawn", key)
	if err != nil || got == nil || got.ID != failed {
		t.Errorf("failed child's key = %+v, %v, want it still held by #%d", got, err, failed)
	}

	second := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "failed", Input: "a", Workflow: "named"}, CreateTaskRequest{Title: "good", Input: "b", WorkflowYAML: twoStepYAML})
	if second.Children[0].ID == failed || len(second.Reused) != 0 {
		t.Errorf("valid call = %v reused %v, want the failed child replaced", childIDs(second), second.Reused)
	}
}

func TestCreateTasksAndWait_DynamicChild(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	parent := spawningParent(t, f.s, f.proj.ID)

	spec := CreateTaskRequest{Title: "child", Input: "x", WorkflowYAML: twoStepYAML}
	first := createAndWait(t, f.s, parent.ID, spec)
	id := first.Children[0].ID
	child, err := f.db.GetTask(id)
	if err != nil {
		t.Fatal(err)
	}
	if child.Workflow != config.DynamicWorkflowName(id) {
		t.Errorf("workflow = %q", child.Workflow)
	}
	if stored, err := f.db.GetDynamicWorkflow(id); err != nil || stored != twoStepYAML {
		t.Errorf("stored = %q, %v", stored, err)
	}

	n := taskCount(t, f.s)
	repeat := createAndWait(t, f.s, parent.ID, spec)
	if !slices.Equal(repeat.Reused, []int64{id}) || taskCount(t, f.s) != n {
		t.Errorf("repeat reused %v, %d tasks (want %d)", repeat.Reused, taskCount(t, f.s), n)
	}

	changed := spec
	changed.WorkflowYAML = strings.Replace(twoStepYAML, "first", "other", 1)
	if resp := createAndWait(t, f.s, parent.ID, changed); len(resp.Reused) != 0 || resp.Children[0].ID == id {
		t.Errorf("changed YAML reused %v (child #%d), want a new child", resp.Reused, resp.Children[0].ID)
	}
}

func TestCreateTasksAndWait_IdempotencyKeyIgnoresYAML(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	parent := spawningParent(t, f.s, f.proj.ID)
	first := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "child", Input: "x", WorkflowYAML: twoStepYAML, IdempotencyKey: "k"})

	second := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "child", Input: "x", WorkflowYAML: humanStepYAML, IdempotencyKey: "k"})

	if !slices.Equal(second.Reused, childIDs(first)) {
		t.Errorf("reused = %v, want %v", second.Reused, childIDs(first))
	}
}

func TestCreateTasksAndWait_ReusedChildIsNotRevalidated(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	parent := spawningParent(t, f.s, f.proj.ID)
	first := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "child", Input: "x", WorkflowYAML: twoStepYAML, IdempotencyKey: "k"})
	n := taskCount(t, f.s)

	second := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "child", Input: "x", WorkflowYAML: invalidStepsYAML, IdempotencyKey: "k"})

	if !slices.Equal(second.Reused, childIDs(first)) || taskCount(t, f.s) != n {
		t.Errorf("reused = %v, %d tasks, want %v, %d", second.Reused, taskCount(t, f.s), childIDs(first), n)
	}
}

// namedChildKey hashes the spec JSON a named child has always been keyed on.
func namedChildKey(title, input, workflow string, loop int) string {
	spec := fmt.Sprintf(`spec:{"title":%q,"slug":"","input":%q,"workflow":%q,"priority":"","branch_name":"","target_branch":"","merge_into_parent":false,"checkout_branch":"","project_path":"","worktree":null,"workdir":"","tmux_direct":false,"images":null,"blocked_by":null,"track":""}`, title, input, workflow)
	sum := sha256.Sum256([]byte(fmt.Sprintf("%d\n%s#1", loop, spec)))
	return hex.EncodeToString(sum[:])
}

func TestCreateTasksAndWait_NamedChildKeyIsUnchanged(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	parent := spawningParent(t, f.s, f.proj.ID)
	resp := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "child", Input: "x", Workflow: "named"})

	got, err := f.db.GetSpawnedChild(parent.ID, "spawn", namedChildKey("child", "x", "named", 0))
	if err != nil {
		t.Fatal(err)
	}
	if got == nil || got.ID != resp.Children[0].ID {
		t.Errorf("child under the existing key = %+v, want #%d", got, resp.Children[0].ID)
	}
}

func TestCreateTasksAndWait_HumanStepWarnings(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	parent := spawningParent(t, f.s, f.proj.ID)
	spec := CreateTaskRequest{Title: "gated", Input: "x", WorkflowYAML: humanStepYAML}

	first := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "plain", Input: "y", WorkflowYAML: twoStepYAML}, spec)
	id := first.Children[1].ID
	want := fmt.Sprintf(`child 2 (task #%d "gated"): step "gate" is a human step; the parent stays blocked until someone acts on it`, id)
	if !slices.Contains(first.Warnings, want) || len(first.Warnings) != 1 {
		t.Fatalf("warnings = %q, want %q", first.Warnings, want)
	}

	reused := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "plain", Input: "y", WorkflowYAML: twoStepYAML}, spec)
	if !slices.Contains(reused.Warnings, want) {
		t.Errorf("reused non-terminal warnings = %q", reused.Warnings)
	}

	setTaskStatus(t, f.s, id, task.StatusRunning, task.StatusCompleted)
	if terminal := createAndWait(t, f.s, parent.ID, spec); len(terminal.Warnings) != 0 {
		t.Errorf("reused terminal warnings = %q, want none", terminal.Warnings)
	}
}

func TestCreateTasksAndWait_HumanStepWarningForNamedWorkflow(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML+"  - name: gated\n    steps:\n      - name: work\n        prompt: go\n      - name: gate\n        human: true\n        prompt: approve\n")
	parent := spawningParent(t, f.s, f.proj.ID)

	resp := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "named", Input: "x", Workflow: "gated"})

	want := fmt.Sprintf(`child 1 (task #%d "named"): step "gate" is a human step; the parent stays blocked until someone acts on it`, resp.Children[0].ID)
	if !slices.Equal(resp.Warnings, []string{want}) {
		t.Errorf("warnings = %q, want %q", resp.Warnings, want)
	}
}

func TestCreateTasksAndWait_ReportsWorkflowDiagnostics(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	parent := spawningParent(t, f.s, f.proj.ID)
	resp := createAndWait(t, f.s, parent.ID, CreateTaskRequest{Title: "c", Input: "x", WorkflowYAML: "steps:\n  - name: one\n    prompt: \"{{steps.nope.context}}\"\n"})

	prefix := fmt.Sprintf("child 1 (task #%d): ", resp.Children[0].ID)
	if len(resp.Warnings) != 1 || !strings.HasPrefix(resp.Warnings[0], prefix) || !strings.Contains(resp.Warnings[0], "nope") {
		t.Errorf("warnings = %q", resp.Warnings)
	}
}
