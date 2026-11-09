package workflow

import (
	"errors"
	"testing"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// stepContextWriteCall records a single invocation of one of the row-status-
// specific step-context writers, letting tests assert WHICH writer a given
// call routed to (see TestPublishManualStepContext_RowStatusRouting).
type stepContextWriteCall struct {
	taskID     int64
	stepName   string
	value      string
	appendMode bool
}

// fakeTaskStore is a test-only stand-in for *db.DB satisfying the Engine's
// taskStore seam, following the fakeGitRepo pattern in
// internal/merge/coordinator_test.go. It backs the handful of methods
// exercised by promoteSingleStepContextToTask and the stepcontext.go
// precedence/row-status tests with in-memory maps instead of a real SQLite
// database; everything else is stubbed to satisfy the interface since Go
// requires the full method set even when a given test only drives a couple
// of them.
type fakeTaskStore struct {
	stepContexts        map[int64]map[string]string   // taskID -> stepName -> context (completed row)
	runningStepContexts map[int64]map[string]string   // taskID -> stepName -> context (running row)
	taskContexts        map[int64]string              // records UpdateTaskContext calls
	verifyNotes         map[int64]string              // records SetTaskVerifyNote calls
	chats               map[int64]map[string]*db.Chat // taskID -> stepName -> chat
	restarts            map[int64]map[string]bool     // headless restart tombstones

	// Call logs for the row-status-specific writers — see PublishManualStepContext
	// (stepcontext.go), whose whole job is picking exactly one of these per call.
	updateRunningCalls []stepContextWriteCall
	updatePausedCalls  []stepContextWriteCall

	// trackChains backs GetTrackChain (keyed by leaf track ID, root-first).
	trackChains map[int64][]*task.Track

	// worktreeTasks backs GetWorktreeTasksOnBranch (keyed by branch).
	worktreeTasks map[string][]*task.Task

	getTaskStepContextErr error
	getTrackChainErr      error
	headlessChatErr       error
	updateTaskContextErr  error
	setVerifyNoteErr      error
}

func newFakeTaskStore() *fakeTaskStore {
	return &fakeTaskStore{
		stepContexts:        make(map[int64]map[string]string),
		runningStepContexts: make(map[int64]map[string]string),
		taskContexts:        make(map[int64]string),
		verifyNotes:         make(map[int64]string),
		chats:               make(map[int64]map[string]*db.Chat),
		restarts:            make(map[int64]map[string]bool),
		trackChains:         make(map[int64][]*task.Track),
	}
}

func (f *fakeTaskStore) GetTrackChain(id int64) ([]*task.Track, error) {
	if f.getTrackChainErr != nil {
		return nil, f.getTrackChainErr
	}
	if chain, ok := f.trackChains[id]; ok {
		return chain, nil
	}
	return nil, errors.New("track not found")
}

func (f *fakeTaskStore) GetTaskStepContext(taskID int64, stepName string) (string, error) {
	if f.getTaskStepContextErr != nil {
		return "", f.getTaskStepContextErr
	}
	return f.stepContexts[taskID][stepName], nil
}

func (f *fakeTaskStore) UpdateTaskContext(id int64, taskContext string) error {
	if f.updateTaskContextErr != nil {
		return f.updateTaskContextErr
	}
	f.taskContexts[id] = taskContext
	return nil
}

func (f *fakeTaskStore) SetTaskVerifyNote(id int64, note string) error {
	if f.setVerifyNoteErr != nil {
		return f.setVerifyNoteErr
	}
	f.verifyNotes[id] = note
	return nil
}

// Unused by promoteSingleStepContextToTask; stubbed to satisfy taskStore.
func (f *fakeTaskStore) GetTask(id int64) (*task.Task, error)                { return nil, nil } //nolint:nilnil // unused stub
func (f *fakeTaskStore) UpdateTaskStatus(id int64, status task.Status) error { return nil }
func (f *fakeTaskStore) UpdateTaskStatusError(id int64, status task.Status, errMsg string) error {
	return nil
}
func (f *fakeTaskStore) UpdateTaskBranch(id int64, branch string) error { return nil }
func (f *fakeTaskStore) ClaimTaskIdentity(id int64, title, slug string, branchFor func(string) string) (string, string, error) {
	return slug, branchFor(slug), nil
}
func (f *fakeTaskStore) OtherLiveTaskOnBranch(projectID, id int64, branch string) (bool, error) {
	return false, nil
}
func (f *fakeTaskStore) ReleaseSharedWorktree(projectID, id int64, path string) (bool, error) {
	return false, nil
}
func (f *fakeTaskStore) UpdateTaskWorktreePath(id int64, worktreePath string) error {
	return nil
}
func (f *fakeTaskStore) ClearWorktreePath(id int64) error { return nil }
func (f *fakeTaskStore) UpdateTaskStep(id int64, stepIndex int, currentStep string) error {
	return nil
}
func (f *fakeTaskStore) UpdateTaskExitCode(id int64, exitCode int, errorMessage string) error {
	return nil
}
func (f *fakeTaskStore) UpdateTaskLoopIteration(id int64, iteration int) error { return nil }
func (f *fakeTaskStore) SetTaskLastFailureClass(id int64, class string) error  { return nil }
func (f *fakeTaskStore) ResetStepAttempts(id int64) error                      { return nil }
func (f *fakeTaskStore) AppendTaskCommit(id int64, commitHash string) error    { return nil }
func (f *fakeTaskStore) CreateTaskStep(taskID int64, stepName string) error    { return nil }
func (f *fakeTaskStore) CompleteTaskStep(taskID int64, stepName string, context *string, exitCode int) error {
	return nil
}
func (f *fakeTaskStore) GetWorktreeTasksOnBranch(projectID int64, branch string) ([]*task.Task, error) {
	return f.worktreeTasks[branch], nil
}
func (f *fakeTaskStore) UpdateTaskStepContext(taskID int64, stepName string, context string) error {
	return nil
}
func (f *fakeTaskStore) GetTaskStepContexts(taskID int64, stepNames []string) (map[string]string, error) {
	out := make(map[string]string)
	for _, name := range stepNames {
		if v, ok := f.stepContexts[taskID][name]; ok {
			out[name] = v
		}
	}
	return out, nil
}
func (f *fakeTaskStore) GetRunningTaskStepContext(taskID int64, stepName string) (string, error) {
	return f.runningStepContexts[taskID][stepName], nil
}
func (f *fakeTaskStore) UpdateRunningTaskStepContext(taskID int64, stepName, value string, appendMode bool) (int64, error) {
	f.updateRunningCalls = append(f.updateRunningCalls, stepContextWriteCall{taskID, stepName, value, appendMode})
	if f.runningStepContexts[taskID] == nil {
		f.runningStepContexts[taskID] = make(map[string]string)
	}
	f.runningStepContexts[taskID][stepName] = value
	return 1, nil
}
func (f *fakeTaskStore) UpdatePausedTmuxStepContext(taskID int64, stepName, value string, appendMode bool) (int64, error) {
	f.updatePausedCalls = append(f.updatePausedCalls, stepContextWriteCall{taskID, stepName, value, appendMode})
	if f.stepContexts[taskID] == nil {
		f.stepContexts[taskID] = make(map[string]string)
	}
	f.stepContexts[taskID][stepName] = value
	return 1, nil
}
func (f *fakeTaskStore) StampTaskStepCompletedAt(taskID int64, stepName string) (int64, error) {
	return 0, nil
}
func (f *fakeTaskStore) GetChatByStep(taskID int64, stepName string) (*db.Chat, error) {
	c := f.chats[taskID][stepName]
	if c == nil || (c.Kind != "" && c.Kind != db.ChatKindTmux) {
		return nil, nil //nolint:nilnil // nil chat means none exists
	}
	return c, nil
}
func (f *fakeTaskStore) SetChatSessionID(taskID int64, stepName, sessionID string) error {
	if f.chats[taskID] == nil {
		f.chats[taskID] = make(map[string]*db.Chat)
	}
	existing := f.chats[taskID][stepName]
	if existing == nil {
		existing = &db.Chat{TaskID: taskID, StepName: stepName}
		f.chats[taskID][stepName] = existing
	}
	existing.SessionID = sessionID
	existing.Kind = db.ChatKindTmux
	return nil
}
func (f *fakeTaskStore) RecordHeadlessSession(taskID int64, stepName, sessionID string) error {
	if f.chats[taskID] == nil {
		f.chats[taskID] = make(map[string]*db.Chat)
	}
	f.chats[taskID][stepName] = &db.Chat{TaskID: taskID, StepName: stepName, SessionID: sessionID, Kind: db.ChatKindHeadless}
	delete(f.restarts[taskID], stepName)
	return nil
}
func (f *fakeTaskStore) ConsumeHeadlessRestart(taskID int64, stepName string) (bool, error) {
	ok := f.restarts[taskID][stepName]
	delete(f.restarts[taskID], stepName)
	return ok, nil
}
func (f *fakeTaskStore) GetHeadlessChat(taskID int64, stepName string) (*db.Chat, error) {
	if f.headlessChatErr != nil {
		return nil, f.headlessChatErr
	}
	c := f.chats[taskID][stepName]
	if c == nil || c.Kind != db.ChatKindHeadless {
		return nil, nil //nolint:nilnil // nil chat means none exists
	}
	return c, nil
}
func (f *fakeTaskStore) IncrementChatResumeCount(taskID int64, stepName string) error {
	if c := f.chats[taskID][stepName]; c != nil && c.Kind == db.ChatKindHeadless {
		c.ResumeCount++
	}
	return nil
}
func (f *fakeTaskStore) MarkChatCompleted(taskID int64, stepName string) error {
	if c := f.chats[taskID][stepName]; c != nil && c.Kind == db.ChatKindHeadless {
		now := time.Now()
		c.CompletedAt = &now
	}
	return nil
}
func (f *fakeTaskStore) UpsertAgentProcess(db.AgentProcess) error { return nil }
func (f *fakeTaskStore) DeleteAgentProcess(int64, string) error   { return nil }
func (f *fakeTaskStore) FailTaskStep(taskID int64, stepName string, exitCode int) error {
	return nil
}
func (f *fakeTaskStore) GetTaskStepRows(taskID int64) (map[string]db.TaskStepRow, error) {
	return map[string]db.TaskStepRow{}, nil
}
func (f *fakeTaskStore) DeleteTaskStepsFrom(taskID int64, stepNames []string) error { return nil }
func (f *fakeTaskStore) GetDynamicWorkflow(taskID int64) (string, error)            { return "", nil }
func (f *fakeTaskStore) EnterDynamicStep(taskID int64, stepIndex int, currentStep, expectedYAML string) (bool, error) {
	return true, nil
}
func (f *fakeTaskStore) HasAnyWaitsOn(taskID int64) (bool, error)              { return false, nil }
func (f *fakeTaskStore) GetWaitsOnChildren(taskID int64) ([]*task.Task, error) { return nil, nil }
func (f *fakeTaskStore) RemoveAllTaskWaitsOn(taskID int64) error               { return nil }
func (f *fakeTaskStore) AddTaskWaitsOn(taskID, waitsOnID int64) error          { return nil }
func (f *fakeTaskStore) GetPublishedItems(taskID int64, step string) ([]task.PublishedItem, bool, error) {
	return nil, false, nil
}
func (f *fakeTaskStore) ClearPublishedItems(taskID int64, step string) error { return nil }
func (f *fakeTaskStore) GetFanoutChildren(parentID int64, step string) ([]*task.Task, error) {
	return nil, nil
}
func (f *fakeTaskStore) GetFanoutDepth(taskID int64) (int, error)          { return 0, nil }
func (f *fakeTaskStore) IncrementFanoutAttempts(taskID int64) (int, error) { return 0, nil }
func (f *fakeTaskStore) ResetFanoutAttempts(taskID int64) error            { return nil }

// TestPromoteSingleStepContextToTaskFakeStore demonstrates the taskStore fake
// seam: promoteSingleStepContextToTask reads a step's captured context and
// writes it back as the task's context, entirely against an in-memory fake —
// no SQLite involved. Compare with TestPromoteSingleStepContextToTask (and
// its NoOp siblings) which drive the same method against a real database;
// those are left as-is per the migration-is-a-later-phase rule, but this one
// proves the Engine's DB dependency surface can be swapped out in a unit
// test.
func TestPromoteSingleStepContextToTaskFakeStore(t *testing.T) {
	wf := &config.WorkflowConfig{Steps: []config.StepConfig{{Name: "only"}}}

	t.Run("promotes trimmed step context and persists it", func(t *testing.T) {
		store := newFakeTaskStore()
		store.stepContexts[1] = map[string]string{"only": "  concise step summary text  "}
		e := &Engine{database: store}
		tk := &task.Task{ID: 1}

		if !e.promoteSingleStepContextToTask(tk, wf, nil) {
			t.Fatal("expected promotion to succeed for single-step workflow with non-empty step context")
		}
		const want = "concise step summary text"
		if tk.Context != want {
			t.Errorf("in-memory task.Context = %q, want %q", tk.Context, want)
		}
		if got := store.taskContexts[1]; got != want {
			t.Errorf("UpdateTaskContext persisted %q, want %q", got, want)
		}
	})

	t.Run("no-op when step context is empty", func(t *testing.T) {
		store := newFakeTaskStore()
		store.stepContexts[2] = map[string]string{"only": "   "}
		e := &Engine{database: store}
		tk := &task.Task{ID: 2}

		if e.promoteSingleStepContextToTask(tk, wf, nil) {
			t.Fatal("expected no promotion when step context is blank")
		}
		if _, wrote := store.taskContexts[2]; wrote {
			t.Error("UpdateTaskContext should not have been called")
		}
	})

	t.Run("no-op when the store read fails", func(t *testing.T) {
		store := newFakeTaskStore()
		store.getTaskStepContextErr = errors.New("simulated read failure")
		e := &Engine{database: store}
		tk := &task.Task{ID: 3}

		if e.promoteSingleStepContextToTask(tk, wf, nil) {
			t.Fatal("expected no promotion when GetTaskStepContext errors")
		}
	})
}
