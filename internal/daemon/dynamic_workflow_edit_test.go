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

func TestUpdateWorkflow_StartedTaskKeepsFrozenSteps(t *testing.T) {
	cases := []struct {
		name  string
		setup func(t *testing.T, f *dynamicFixture) *task.Task
	}{
		{"pending past the first step", func(t *testing.T, f *dynamicFixture) *task.Task {
			tk := f.store(t, task.StatusPending, true, twoStepYAML)
			if err := f.db.UpdateTaskStep(tk.ID, 1, "two"); err != nil {
				t.Fatal(err)
			}
			return tk
		}},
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
		}},
		{"running", func(t *testing.T, f *dynamicFixture) *task.Task {
			tk := f.store(t, task.StatusPending, true, twoStepYAML)
			f.mustClaim(t, tk.ID)
			return tk
		}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			f := newDynamicFixture(t, dynamicProjectYAML)
			f.assertEditRejected(t, tc.setup(t, f), twoStepYAML, "is frozen")
		})
	}
}

func TestUpdateWorkflow_RejectedForInitTask(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	f.assertEditRejected(t, f.store(t, task.StatusInit, true, twoStepYAML), twoStepYAML, "still initializing; retry once it is pending")
}

func TestUpdateWorkflow_RejectedForContinuedTask(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusFailed, true, twoStepYAML)
	if err := f.db.ResetTaskForContinue(tk.ID, "named", "again"); err != nil {
		t.Fatal(err)
	}
	f.assertEditRejected(t, tk, twoStepYAML, "cannot be converted")
}

const editedTailYAML = `steps:
  - name: one
    prompt: first
  - name: three
    prompt: third
`

func TestUpdateWorkflow_RejectedStatuses(t *testing.T) {
	cases := []struct {
		status task.Status
		want   string
	}{
		{task.StatusCompleted, "cannot be edited"},
		{task.StatusFailed, "cannot be edited"},
		{task.StatusMergeFailed, "cannot be edited"},
		{task.StatusFinalizing, "would never run"},
		{task.StatusSummarizing, "would never run"},
		{task.StatusMergeBlocked, "would never run"},
		{task.StatusResolvingConflicts, "would never run"},
	}
	for _, tc := range cases {
		t.Run(string(tc.status), func(t *testing.T) {
			f := newDynamicFixture(t, dynamicProjectYAML)
			tk := f.store(t, tc.status, true, twoStepYAML)
			gen := f.db.DynamicWorkflowGeneration(f.proj.ID)
			expectError(t, f.editWorkflow(t, tk.ID, editedTailYAML), tc.want)
			if got := f.db.DynamicWorkflowGeneration(f.proj.ID); got != gen {
				t.Errorf("generation = %d, want %d", got, gen)
			}
		})
	}
}

func TestUpdateWorkflow_StartedEditBumpsGeneration(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusPending, true, twoStepYAML)
	f.mustClaim(t, tk.ID)
	gen := f.db.DynamicWorkflowGeneration(f.proj.ID)

	mustNotError(t, f.editWorkflow(t, tk.ID, editedTailYAML))

	if got, _ := f.db.GetDynamicWorkflow(tk.ID); got != editedTailYAML {
		t.Errorf("stored = %q", got)
	}
	if got := f.db.DynamicWorkflowGeneration(f.proj.ID); got <= gen {
		t.Errorf("generation = %d, want past %d", got, gen)
	}
}

func TestUpdateWorkflow_RetryPendingUsesStartedRules(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusPending, true, twoStepYAML)
	f.mustClaim(t, tk.ID)
	if err := f.db.CreateTaskStep(tk.ID, "one"); err != nil {
		t.Fatal(err)
	}
	if ok, err := f.db.ScheduleStepRetry(tk.ID, time.Now().Add(time.Hour), "transient", true, "boom"); err != nil || !ok {
		t.Fatalf("ScheduleStepRetry = %v, %v", ok, err)
	}

	mustNotError(t, f.editWorkflow(t, tk.ID, editedTailYAML))
}

var gateStatuses = []task.Status{task.StatusAwaitingApproval, task.StatusTmux}

func (f *dynamicFixture) assertStored(t *testing.T, id int64, want string) {
	t.Helper()
	if got, err := f.db.GetDynamicWorkflow(id); err != nil || got != want {
		t.Errorf("stored = %q, %v, want %q", got, err, want)
	}
}

func TestUpdateWorkflow_GateFreezesPausedStepOnly(t *testing.T) {
	for _, status := range gateStatuses {
		t.Run(string(status), func(t *testing.T) {
			f := newDynamicFixture(t, dynamicProjectYAML)
			tk := f.store(t, status, true, twoStepYAML)
			if err := f.db.UpdateTaskStep(tk.ID, 1, ""); err != nil {
				t.Fatal(err)
			}

			const changedPaused = "steps:\n  - name: one\n    prompt: changed\n  - name: two\n    prompt: second\n"
			expectError(t, f.editWorkflow(t, tk.ID, changedPaused), "is frozen")
			f.assertStored(t, tk.ID, twoStepYAML)
			mustNotError(t, f.editWorkflow(t, tk.ID, editedTailYAML))
			f.assertStored(t, tk.ID, editedTailYAML)
		})
	}
}

func TestUpdateWorkflow_EndOfSteps(t *testing.T) {
	const appended = twoStepYAML + "  - name: three\n    prompt: third\n"
	setCursor := func(t *testing.T, f *dynamicFixture, id int64) {
		t.Helper()
		if err := f.db.UpdateTaskStep(id, 2, ""); err != nil {
			t.Fatal(err)
		}
	}

	for _, status := range gateStatuses {
		t.Run(string(status)+" past the last step can append", func(t *testing.T) {
			f := newDynamicFixture(t, dynamicProjectYAML)
			tk := f.store(t, status, true, twoStepYAML)
			setCursor(t, f, tk.ID)
			mustNotError(t, f.editWorkflow(t, tk.ID, appended))
			f.assertStored(t, tk.ID, appended)
		})
	}
	t.Run("a running task past the last step is rejected", func(t *testing.T) {
		f := newDynamicFixture(t, dynamicProjectYAML)
		tk := f.store(t, task.StatusRunning, true, twoStepYAML)
		setCursor(t, f, tk.ID)
		expectError(t, f.editWorkflow(t, tk.ID, appended), "finished all its steps")
	})
}

func TestUpdateWorkflow_AwaitingChildrenFreezesTheFanout(t *testing.T) {
	const parked = "steps:\n  - name: one\n    prompt: first\n  - name: spread\n    fanout: {from: one, workflow: named}\n  - name: later\n    prompt: after\n"
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusAwaitingChildren, true, parked)
	if err := f.db.UpdateTaskStep(tk.ID, 1, "spread"); err != nil {
		t.Fatal(err)
	}

	changedFanout := strings.Replace(parked, "workflow: named", "workflow: named, retries: 2", 1)
	expectError(t, f.editWorkflow(t, tk.ID, changedFanout), `step "spread" at position 2 is frozen`)
	f.assertStored(t, tk.ID, parked)

	changedLater := strings.Replace(parked, "name: later", "name: wrapup", 1)
	mustNotError(t, f.editWorkflow(t, tk.ID, changedLater))
	f.assertStored(t, tk.ID, changedLater)
}

func TestUpdateWorkflow_StartedEditRejectsUnparseableStoredDefinition(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusPending, true, invalidStepsYAML)
	f.mustClaim(t, tk.ID)

	f.assertEditRejected(t, tk, invalidStepsYAML, "no longer validates")
}

func TestUpdateWorkflow_WaitsForTaskFlowLock(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusRunning, true, twoStepYAML)
	lock := f.s.taskFlowLock(tk.ID)
	lock.Lock()

	done := make(chan *Message, 1)
	go func() { done <- f.editWorkflow(t, tk.ID, editedTailYAML) }()

	select {
	case <-done:
		lock.Unlock()
		t.Fatal("the edit finished while advance held the task's flow lock")
	case <-time.After(100 * time.Millisecond):
	}
	lock.Unlock()

	select {
	case msg := <-done:
		mustNotError(t, msg)
	case <-time.After(5 * time.Second):
		t.Fatal("the edit never finished after the lock was released")
	}
}

func TestResumeRetry_DynamicTaskPastItsLastStep(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusFailed, true, twoStepYAML)
	if err := f.db.UpdateTaskStep(tk.ID, 2, ""); err != nil {
		t.Fatal(err)
	}

	clientConn, serverConn := pipeForHandler(t)
	go f.s.handleRetryTask(serverConn, RetryTaskRequest{TaskID: tk.ID, Resume: true})
	mustNotError(t, readOneMessage(t, clientConn))

	got, err := f.db.GetTask(tk.ID)
	if err != nil {
		t.Fatal(err)
	}
	if got.StepIndex != 1 {
		t.Errorf("step_index = %d, want the last step", got.StepIndex)
	}
}

func TestUpdateWorkflow_ReusedNameRejected(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusRunning, true, twoStepYAML)
	if err := f.db.CreateTaskStep(tk.ID, "ran"); err != nil {
		t.Fatal(err)
	}

	const reuse = "steps:\n  - name: one\n    prompt: first\n  - name: ran\n    prompt: again\n"
	expectError(t, f.editWorkflow(t, tk.ID, reuse), "already ran")
}

// advancingStore moves the step cursor once the edit's checks have read the
// stored definition, as a step finishing concurrently can.
type advancingStore struct {
	taskStore
	id int64
}

func (a *advancingStore) GetDynamicWorkflow(taskID int64) (string, error) {
	if err := a.UpdateTaskStep(a.id, 1, "two"); err != nil {
		return "", err
	}
	return a.taskStore.GetDynamicWorkflow(taskID)
}

func TestUpdateWorkflow_CursorAdvanceDuringEditLeavesDefinition(t *testing.T) {
	f := newDynamicFixture(t, dynamicProjectYAML)
	tk := f.store(t, task.StatusRunning, true, twoStepYAML)
	if err := f.db.UpdateTaskStep(tk.ID, 0, "one"); err != nil {
		t.Fatal(err)
	}
	gen := f.db.DynamicWorkflowGeneration(f.proj.ID)
	f.s.database = &advancingStore{taskStore: f.db, id: tk.ID}

	expectError(t, f.editWorkflow(t, tk.ID, editedTailYAML), "advanced or changed while being edited")

	if got, _ := f.db.GetDynamicWorkflow(tk.ID); got != twoStepYAML {
		t.Errorf("stored = %q", got)
	}
	if got := f.db.DynamicWorkflowGeneration(f.proj.ID); got != gen {
		t.Errorf("generation = %d, want %d", got, gen)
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
