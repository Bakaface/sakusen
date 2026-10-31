package daemon

import (
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// A tmux step followed by a headless step whose agent exits at once.
const tmuxThenHeadlessYML = `on_complete: none
agents:
  claude:
    command: 'true'
  interactive:
    mode: tmux
    command: 'true'
workflows:
  - name: default
    steps:
      - name: grill
        prompt: grill
        agent: interactive
      - name: implement
        prompt: implement
`

const tmuxOnlyYML = `on_complete: none
agents:
  claude:
    command: 'true'
  interactive:
    mode: tmux
    command: 'true'
workflows:
  - name: default
    steps:
      - name: grill
        prompt: grill
        agent: interactive
`

const headlessHumanThenHeadlessYML = `on_complete: none
agents:
  claude:
    command: 'true'
workflows:
  - name: default
    steps:
      - name: review
        prompt: review
        human: true
      - name: implement
        prompt: implement
`

const stepEndDelay = 300 * time.Millisecond

// pausedAfterFirstStep creates a task in status paused after step 0, whose row
// was completed at spawn the way the engine's pause path leaves it.
func pausedAfterFirstStep(t *testing.T, database *db.DB, projID int64, stepName string, status task.Status, worktree bool) *task.Task {
	t.Helper()
	tk, err := database.CreateTaskWithPriority(
		projID, "Test task", "desc", "slug", "default", "", "branch", "", "",
		status, task.PriorityMedium, worktree, nil, nil,
	)
	if err != nil {
		t.Fatalf("failed to create task: %v", err)
	}
	if err := database.UpdateTaskStep(tk.ID, 1, ""); err != nil {
		t.Fatalf("failed to set step index: %v", err)
	}
	proj, err := database.GetProject(projID)
	if err != nil {
		t.Fatal(err)
	}
	if err := database.UpdateTaskWorktreePath(tk.ID, proj.Path); err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, stepName); err != nil {
		t.Fatal(err)
	}
	ctx := "ctx"
	if err := database.CompleteTaskStep(tk.ID, stepName, &ctx, 0); err != nil {
		t.Fatal(err)
	}
	return tk
}

func stepRowFor(t *testing.T, database *db.DB, taskID int64, name string) db.TaskStepRow {
	t.Helper()
	rows, err := database.GetTaskStepRows(taskID)
	if err != nil {
		t.Fatal(err)
	}
	row, ok := rows[name]
	if !ok {
		t.Fatalf("no task_steps row for %q", name)
	}
	return row
}

func assertStepEndStamped(t *testing.T, database *db.DB, taskID int64, name string) {
	t.Helper()
	row := stepRowFor(t, database, taskID, name)
	if d := row.CompletedAt.Time.Sub(row.StartedAt.Time); d < stepEndDelay || d > stepEndDelay+5*time.Second {
		t.Errorf("step %q: completed_at - started_at = %v, want about %v", name, d, stepEndDelay)
	}
	if row.Status != "completed" {
		t.Errorf("step %q: status = %q, want completed", name, row.Status)
	}
}

func assertStepEndUnchanged(t *testing.T, database *db.DB, taskID int64, before db.TaskStepRow) {
	t.Helper()
	after := stepRowFor(t, database, taskID, before.StepName)
	if !after.CompletedAt.Time.Equal(before.CompletedAt.Time) {
		t.Errorf("step %q: completed_at changed %v -> %v", before.StepName, before.CompletedAt.Time, after.CompletedAt.Time)
	}
}

// waitForSettled waits until the agent started by a gate release has exited,
// so the test does not tear down under it.
func waitForSettled(t *testing.T, s *Server, id int64) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for s.manager.IsTaskKnown(id) {
		if time.Now().After(deadline) {
			t.Fatalf("agent for task #%d never exited", id)
		}
		time.Sleep(20 * time.Millisecond)
	}
}

// advance_task with steps left: the engine resumes via ResumeAfterApproval.
func TestAdvanceTmuxTask_StampsPausedStepEnd_MoreSteps(t *testing.T) {
	s, database, projID := newAdvanceTestServer(t, tmuxThenHeadlessYML)
	tk := pausedAfterFirstStep(t, database, projID, "grill", task.StatusTmux, false)

	time.Sleep(stepEndDelay)
	if _, err := s.advanceTmuxTask(tk); err != nil {
		t.Fatalf("advance failed: %v", err)
	}
	waitForSettled(t, s, tk.ID)
	assertStepEndStamped(t, database, tk.ID, "grill")
}

// advance_task from the final tmux step: finalizes (fast-track on a clean repo).
func TestAdvanceTmuxTask_StampsPausedStepEnd_FinalStep(t *testing.T) {
	s, database, projID := newAdvanceTestServer(t, tmuxOnlyYML)
	tk := pausedAfterFirstStep(t, database, projID, "grill", task.StatusTmux, true)

	time.Sleep(stepEndDelay)
	if _, err := s.advanceTmuxTask(tk); err != nil {
		t.Fatalf("advance failed: %v", err)
	}
	waitForTaskStatus(t, database, tk.ID, task.StatusCompleted, 5*time.Second)
	assertStepEndStamped(t, database, tk.ID, "grill")
}

func TestAdvanceTmuxTask_FailedAdvanceLeavesStepEnd(t *testing.T) {
	t.Run("not in tmux status", func(t *testing.T) {
		s, database, projID := newAdvanceTestServer(t, tmuxThenHeadlessYML)
		tk := pausedAfterFirstStep(t, database, projID, "grill", task.StatusAwaitingApproval, false)
		before := stepRowFor(t, database, tk.ID, "grill")

		time.Sleep(50 * time.Millisecond)
		if _, err := s.advanceTmuxTask(tk); err == nil {
			t.Fatal("expected advance to fail")
		}
		assertStepEndUnchanged(t, database, tk.ID, before)
	})
}

func TestContinuePausedTask_StampsTmuxStepEnd(t *testing.T) {
	s, database, projID := newAdvanceTestServer(t, tmuxThenHeadlessYML)
	tk := pausedAfterFirstStep(t, database, projID, "grill", task.StatusTmux, false)

	time.Sleep(stepEndDelay)
	clientConn, serverConn := pipeForHandler(t)
	go s.handleContinueTask(serverConn, ContinueTaskRequest{TaskID: tk.ID})
	if msg := readOneMessage(t, clientConn); msg.Type != MsgContinueTask {
		t.Fatalf("expected MsgContinueTask, got %s: %s", msg.Type, string(msg.Payload))
	}
	waitForSettled(t, s, tk.ID)
	assertStepEndStamped(t, database, tk.ID, "grill")
}

func TestContinuePausedTask_LeavesHeadlessHumanStepEnd(t *testing.T) {
	s, database, projID := newAdvanceTestServer(t, headlessHumanThenHeadlessYML)
	tk := pausedAfterFirstStep(t, database, projID, "review", task.StatusAwaitingApproval, false)
	before := stepRowFor(t, database, tk.ID, "review")

	time.Sleep(50 * time.Millisecond)
	clientConn, serverConn := pipeForHandler(t)
	go s.handleContinueTask(serverConn, ContinueTaskRequest{TaskID: tk.ID})
	if msg := readOneMessage(t, clientConn); msg.Type != MsgContinueTask {
		t.Fatalf("expected MsgContinueTask, got %s: %s", msg.Type, string(msg.Payload))
	}
	waitForSettled(t, s, tk.ID)
	assertStepEndUnchanged(t, database, tk.ID, before)
}

// An ad-hoc session on a completed task keeps tasks.completed_at set, so
// advancing it leaves the historical last step's row alone.
func TestAdvanceTmuxTask_AdHocSessionOnCompletedTaskLeavesStepEnd(t *testing.T) {
	s, database, projID := newAdvanceTestServer(t, tmuxOnlyYML)
	tk := pausedAfterFirstStep(t, database, projID, "grill", task.StatusTmux, true)
	if err := database.UpdateTaskStatus(tk.ID, task.StatusCompleted); err != nil {
		t.Fatal(err)
	}
	if err := database.UpdateTaskStatus(tk.ID, task.StatusTmux); err != nil {
		t.Fatal(err)
	}
	before := stepRowFor(t, database, tk.ID, "grill")

	time.Sleep(50 * time.Millisecond)
	if _, err := s.advanceTmuxTask(tk); err != nil {
		t.Fatalf("advance failed: %v", err)
	}
	waitForTaskStatus(t, database, tk.ID, task.StatusCompleted, 5*time.Second)
	assertStepEndUnchanged(t, database, tk.ID, before)
}

// A retry of a completed task clears tasks.completed_at, so the re-run tmux
// step is stamped again when its gate is released.
func TestAdvanceTmuxTask_StampsPausedStepEndAfterRetry(t *testing.T) {
	s, database, projID := newAdvanceTestServer(t, tmuxThenHeadlessYML)
	tk := pausedAfterFirstStep(t, database, projID, "grill", task.StatusTmux, false)
	if err := database.UpdateTaskStatus(tk.ID, task.StatusCompleted); err != nil {
		t.Fatal(err)
	}
	if err := database.ResetTaskForRetryAtStep(tk.ID, 0, []string{"grill", "implement"}); err != nil {
		t.Fatal(err)
	}
	if err := database.CreateTaskStep(tk.ID, "grill"); err != nil {
		t.Fatal(err)
	}
	if err := database.CompleteTaskStep(tk.ID, "grill", nil, 0); err != nil {
		t.Fatal(err)
	}
	if err := database.UpdateTaskStep(tk.ID, 1, ""); err != nil {
		t.Fatal(err)
	}
	if err := database.UpdateTaskStatus(tk.ID, task.StatusRunning); err != nil {
		t.Fatal(err)
	}
	if err := database.UpdateTaskStatus(tk.ID, task.StatusTmux); err != nil {
		t.Fatal(err)
	}

	time.Sleep(stepEndDelay)
	if _, err := s.advanceTmuxTask(tk); err != nil {
		t.Fatalf("advance failed: %v", err)
	}
	waitForSettled(t, s, tk.ID)
	assertStepEndStamped(t, database, tk.ID, "grill")
}

func TestStartAgent_StampsTmuxStepEnd(t *testing.T) {
	s, database, projID := newAdvanceTestServer(t, tmuxThenHeadlessYML)
	tk := pausedAfterFirstStep(t, database, projID, "grill", task.StatusTmux, false)

	time.Sleep(stepEndDelay)
	clientConn, serverConn := pipeForHandler(t)
	go s.handleStartAgent(serverConn, StartAgentRequest{TaskID: tk.ID})
	if msg := readOneMessage(t, clientConn); msg.Type != MsgOK {
		t.Fatalf("expected MsgOK, got %s: %s", msg.Type, string(msg.Payload))
	}
	waitForSettled(t, s, tk.ID)
	assertStepEndStamped(t, database, tk.ID, "grill")
}

func TestStartAgent_PendingTaskLeavesStepEnd(t *testing.T) {
	s, database, projID := newAdvanceTestServer(t, tmuxThenHeadlessYML)
	tk := pausedAfterFirstStep(t, database, projID, "grill", task.StatusPending, false)
	before := stepRowFor(t, database, tk.ID, "grill")

	time.Sleep(50 * time.Millisecond)
	clientConn, serverConn := pipeForHandler(t)
	go s.handleStartAgent(serverConn, StartAgentRequest{TaskID: tk.ID})
	if msg := readOneMessage(t, clientConn); msg.Type != MsgOK {
		t.Fatalf("expected MsgOK, got %s: %s", msg.Type, string(msg.Payload))
	}
	waitForSettled(t, s, tk.ID)
	assertStepEndUnchanged(t, database, tk.ID, before)
}
