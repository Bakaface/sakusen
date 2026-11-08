package daemon

import (
	"strings"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/task"
)

const replacementYAML = `steps:
  - name: replaced
    prompt: new
`

func (f *dynamicFixture) editWorkflow(t *testing.T, id int64, yaml string) *Message {
	t.Helper()
	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleUpdateTaskWorkflow(serverConn, UpdateTaskWorkflowRequest{TaskID: id, WorkflowYAML: yaml})
	return readOneMessage(t, clientConn)
}

func (f *dynamicFixture) assertEditRejected(t *testing.T, tk *task.Task, wantYAML, wantErr string) {
	t.Helper()
	gen := f.db.DynamicWorkflowGeneration(f.proj.ID)
	expectError(t, f.editWorkflow(t, tk.ID, replacementYAML), wantErr)
	if got, err := f.db.GetDynamicWorkflow(tk.ID); err != nil || got != wantYAML {
		t.Errorf("stored = %q, %v, want %q", got, err, wantYAML)
	}
	if got := f.db.DynamicWorkflowGeneration(f.proj.ID); got != gen {
		t.Errorf("generation = %d, want %d", got, gen)
	}
}

func (f *dynamicFixture) mustClaim(t *testing.T, id int64) {
	t.Helper()
	if ok, err := f.db.ClaimTask(id); err != nil || !ok {
		t.Fatalf("ClaimTask = %v, %v", ok, err)
	}
}

func TestUpdateWorkflow_RejectedForTaskThatMayHaveRun(t *testing.T) {
	cases := []struct {
		name    string
		setup   func(t *testing.T, f *dynamicFixture) *task.Task
		wantErr string
	}{
		{"pending past the first step", func(t *testing.T, f *dynamicFixture) *task.Task {
			tk := f.store(t, task.StatusPending, true, twoStepYAML)
			if err := f.db.UpdateTaskStep(tk.ID, 1, "two"); err != nil {
				t.Fatal(err)
			}
			return tk
		}, "already ran"},
		{"retry-pending at step 0", func(t *testing.T, f *dynamicFixture) *task.Task {
			tk := f.store(t, task.StatusPending, true, twoStepYAML)
			f.mustClaim(t, tk.ID)
			if err := f.db.CreateTaskStep(tk.ID, "one"); err != nil {
				t.Fatal(err)
			}
			if ok, err := f.db.ScheduleStepRetry(tk.ID, time.Now().Add(time.Hour), "transient", true, "boom"); err != nil || !ok {
				t.Fatalf("ScheduleStepRetry = %v, %v", ok, err)
			}
			return tk
		}, "already ran"},
		{"running", func(t *testing.T, f *dynamicFixture) *task.Task {
			tk := f.store(t, task.StatusPending, true, twoStepYAML)
			f.mustClaim(t, tk.ID)
			return tk
		}, "is running"},
		{"init", func(t *testing.T, f *dynamicFixture) *task.Task {
			return f.store(t, task.StatusInit, true, twoStepYAML)
		}, "still initializing; retry once it is pending"},
		{"continued under a named workflow", func(t *testing.T, f *dynamicFixture) *task.Task {
			tk := f.store(t, task.StatusFailed, true, twoStepYAML)
			if err := f.db.ResetTaskForContinue(tk.ID, "named", "again"); err != nil {
				t.Fatal(err)
			}
			return tk
		}, "cannot be converted"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			f := newDynamicFixture(t, dynamicProjectYAML)
			f.assertEditRejected(t, tc.setup(t, f), twoStepYAML, tc.wantErr)
		})
	}
}

func TestUpdateWorkflow_RejectedForNamedTask(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk, err := f.db.CreateTaskWithPriority(f.proj.ID, "t", "in", "t", "named", "", "", "", "", task.StatusPending, task.PriorityMedium, true, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	expectError(t, f.editWorkflow(t, tk.ID, replacementYAML), "cannot be converted")
}

func TestUpdateWorkflow_InvalidYAMLReturnsEveryError(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusPending, true, twoStepYAML)
	want := parseDynamic(f.context(t).baseCfg, f.repo, []byte(invalidStepsYAML)).Errors

	msg := f.editWorkflow(t, tk.ID, invalidStepsYAML)

	for _, we := range want {
		expectError(t, msg, we.Error())
	}
	if got, _ := f.db.GetDynamicWorkflow(tk.ID); got != twoStepYAML {
		t.Errorf("stored = %q", got)
	}
}

func TestUpdateWorkflow_ValidEditTakesEffect(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusPending, true, twoStepYAML)
	name := tk.Workflow
	if wf := f.context(t).cfg.GetTaskWorkflow(name); wf == nil || len(wf.Steps) != 2 {
		t.Fatalf("cached entry = %+v", wf)
	}
	gen := f.db.DynamicWorkflowGeneration(f.proj.ID)
	subClient, subServer := pipeForHandler(t)
	f.s.mu.Lock()
	f.s.subscribers[subServer] = true
	f.s.mu.Unlock()
	broadcast := make(chan *Message, 1)
	go func() { broadcast <- readOneMessage(t, subClient) }()

	// A rejected edit must not broadcast: its task would arrive first.
	rejected := f.store(t, task.StatusInit, true, twoStepYAML)
	expectError(t, f.editWorkflow(t, rejected.ID, replacementYAML), "still initializing")

	msg := f.editWorkflow(t, tk.ID, replacementYAML)

	mustNotError(t, msg)
	if got := decodePayload[UpdateTaskWorkflowResponse](t, msg); got.Task.ID != tk.ID {
		t.Errorf("response task = %d", got.Task.ID)
	}
	select {
	case update := <-broadcast:
		if update.Type != MsgTaskUpdate || decodePayload[TaskUpdateResponse](t, update).Task.ID != tk.ID {
			t.Errorf("broadcast = %s %s", update.Type, update.Payload)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("no task update broadcast")
	}
	if got := f.db.DynamicWorkflowGeneration(f.proj.ID); got <= gen {
		t.Errorf("generation = %d, want past %d", got, gen)
	}
	wf := f.context(t).cfg.GetTaskWorkflow(name)
	if wf == nil || len(wf.Steps) != 1 || wf.Steps[0].Name != "replaced" {
		t.Errorf("entry after edit = %+v", wf)
	}
}

func TestUpdateWorkflow_ReturnsWarnings(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusPending, true, twoStepYAML)

	msg := f.editWorkflow(t, tk.ID, "steps:\n  - name: one\n    prompt: \"{{steps.nope.context}}\"\n")

	mustNotError(t, msg)
	got := decodePayload[UpdateTaskWorkflowResponse](t, msg)
	if len(got.Warnings) != 1 || !strings.Contains(got.Warnings[0].Message, "nope") {
		t.Errorf("warnings = %+v", got.Warnings)
	}
}

// claimingStore claims the task once the edit's checks have passed, as the
// scheduler can because its claim takes no lock.
type claimingStore struct {
	taskStore
	id int64
}

func (c *claimingStore) GetDynamicWorkflow(taskID int64) (string, error) {
	if _, err := c.ClaimTask(c.id); err != nil {
		return "", err
	}
	return c.taskStore.GetDynamicWorkflow(taskID)
}

func TestUpdateWorkflow_ClaimDuringEditLeavesDefinition(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusPending, true, twoStepYAML)
	f.s.database = &claimingStore{taskStore: f.db, id: tk.ID}

	expectError(t, f.editWorkflow(t, tk.ID, replacementYAML), "started or changed while being edited")

	if got, _ := f.db.GetDynamicWorkflow(tk.ID); got != twoStepYAML {
		t.Errorf("stored = %q", got)
	}
}

func pinnedYAML(pin string) string {
	return pin + "steps:\n  - name: one\n    prompt: go\n"
}

func TestUpdateWorkflow_Pins(t *testing.T) {
	cases := []struct {
		name       string
		old, new   string
		changedPin string // empty means the edit is allowed
	}{
		{"input changed", "input: a\n", "input: b\n", "input"},
		{"input kept modulo whitespace", "input: a\n", "input: \" a \"\n", ""},
		{"branch changed", "branch: a\n", "branch: b\n", "branch"},
		{"branch kept", "branch: feat/{{task.slug}}\n", "branch: feat/{{task.slug}}\n", ""},
		{"checkout changed", "checkout: a\n", "checkout: b\n", "checkout"},
		{"checkout kept", "checkout: a\n", "checkout: a\n", ""},
		{"target changed", "target: main\n", "target: other\n", "target"},
		{"target kept", "target: main\n", "target: main\n", ""},
		{"worktree unset to false", "", "worktree: false\n", "worktree"},
		{"worktree true to false", "worktree: true\n", "worktree: false\n", "worktree"},
		{"worktree kept", "worktree: false\n", "worktree: false\n", ""},
		{"workdir changed", "workdir: a\n", "workdir: b\n", "workdir"},
		{"workdir kept modulo cleaning", "workdir: a/\n", "workdir: ./a\n", ""},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			f := newDynamicFixture(t, dynamicProjectYAML)
			stored := pinnedYAML(tc.old)
			tk := f.store(t, task.StatusPending, true, stored)
			replacement := pinnedYAML(tc.new)

			msg := f.editWorkflow(t, tk.ID, replacement)

			want := replacement
			if tc.changedPin != "" {
				expectError(t, msg, "pinned "+tc.changedPin)
				want = stored
			} else {
				mustNotError(t, msg)
			}
			if got, err := f.db.GetDynamicWorkflow(tk.ID); err != nil || got != want {
				t.Errorf("stored = %q, %v, want %q", got, err, want)
			}
		})
	}
}

func TestUpdateWorkflow_UnparseableStoredDefinitionHasNoPins(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)

	repaired := f.store(t, task.StatusPending, true, invalidStepsYAML)
	mustNotError(t, f.editWorkflow(t, repaired.ID, replacementYAML))

	pinned := f.store(t, task.StatusPending, true, invalidStepsYAML)
	expectError(t, f.editWorkflow(t, pinned.ID, pinnedYAML("target: main\n")), "pinned target")
}

func TestUpdateWorkflow_EmptyInputRule(t *testing.T) {
	const tmuxFirstYAML = "steps:\n  - name: one\n    agent: claude-tmux\n    prompt: go\n"
	cases := []struct {
		name     string
		checkout string
		yaml     string
		wantErr  string
	}{
		{"headless replacement", "", replacementYAML, "set the input in an earlier call"},
		{"tmux-first replacement", "", tmuxFirstYAML, ""},
		{"task with a checkout", "existing", replacementYAML, ""},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			f := newDynamicFixture(t, dynamicProjectYAML)
			tk, err := f.db.CreateDynamicWorkflowTask(f.proj.ID, "t", "", "t", "", "", "", tc.checkout, task.StatusPending, task.PriorityMedium, true, nil, nil, twoStepYAML, nil, nil)
			if err != nil {
				t.Fatal(err)
			}
			msg := f.editWorkflow(t, tk.ID, tc.yaml)
			if tc.wantErr != "" {
				expectError(t, msg, tc.wantErr)
			} else {
				mustNotError(t, msg)
			}
		})
	}
}

func TestGetDynamicWorkflow(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusPending, true, twoStepYAML)

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleGetDynamicWorkflow(serverConn, GetDynamicWorkflowRequest{TaskID: tk.ID})
	msg := readOneMessage(t, clientConn)
	mustNotError(t, msg)
	if got := decodePayload[GetDynamicWorkflowResponse](t, msg); got.YAML != twoStepYAML {
		t.Errorf("yaml = %q", got.YAML)
	}

	clientConn, serverConn = pipeForHandler(t)
	go f.s.handleGetDynamicWorkflow(serverConn, GetDynamicWorkflowRequest{TaskID: 9999})
	expectError(t, readOneMessage(t, clientConn), "task #9999 has no dynamic workflow")
}
