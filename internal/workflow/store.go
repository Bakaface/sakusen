package workflow

import (
	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// taskStore is the narrow slice of *db.DB that Engine actually depends on.
// Before this interface existed, Engine held a concrete *db.DB and any file
// in this package could reach for any of the ~50 methods that type exposes —
// the true dependency surface was invisible. This interface writes that
// surface down in one place and lets tests substitute a hand-rolled fake
// instead of opening a real SQLite database (see the gitRepo seam in
// internal/merge for the same pattern applied to git operations).
//
// *db.DB satisfies this implicitly, so callers (the daemon, tests, cmd/sakusen)
// keep passing a *db.DB into NewEngine unchanged.
//
// Methods are grouped by concern, mirroring the order they're touched during
// a task run: task reads/writes, step tracking, chat sessions,
// child-task suspension (task_waits_on), then fanout.
type taskStore interface {
	// Task reads and field updates.
	GetTask(id int64) (*task.Task, error)
	UpdateTaskStatus(id int64, status task.Status) error
	UpdateTaskStatusError(id int64, status task.Status, errMsg string) error
	UpdateTaskBranch(id int64, branch string) error
	ClaimTaskIdentity(id int64, title, slug string, branchFor func(slug string) string) (finalSlug, branch string, err error)
	OtherLiveTaskOnBranch(projectID, id int64, branch string) (bool, error)
	ReleaseSharedWorktree(projectID, id int64, path string) (shared bool, err error)
	UpdateTaskWorktreePath(id int64, worktreePath string) error
	ClearWorktreePath(id int64) error
	UpdateTaskStep(id int64, stepIndex int, currentStep string) error
	UpdateTaskExitCode(id int64, exitCode int, errorMessage string) error
	UpdateTaskContext(id int64, taskContext string) error
	SetTaskVerifyNote(id int64, note string) error
	UpdateTaskLoopIteration(id int64, iteration int) error
	// SetTaskLastFailureClass / ResetStepAttempts track automatic step
	// retries: the class of a failed attempt, and the reset after a success.
	SetTaskLastFailureClass(id int64, class string) error
	ResetStepAttempts(id int64) error
	AppendTaskCommit(id int64, commitHash string) error
	// GetWorktreeTasksOnBranch backs the merge coordinator's lookup of a task
	// worktree that has the merge target branch checked out.
	GetWorktreeTasksOnBranch(projectID int64, branch string) ([]*task.Task, error)

	// Per-step execution tracking (task_steps table).
	CreateTaskStep(taskID int64, stepName string) error
	CompleteTaskStep(taskID int64, stepName string, context *string, exitCode int) error
	// FailTaskStep marks a PARALLEL BRANCH row 'failed' (see parallel.go).
	// Ordinary steps never use it — they leave a failed row at 'running'.
	FailTaskStep(taskID int64, stepName string, exitCode int) error
	UpdateTaskStepContext(taskID int64, stepName string, context string) error
	GetTaskStepContext(taskID int64, stepName string) (string, error)
	GetTaskStepContexts(taskID int64, stepNames []string) (map[string]string, error)
	GetRunningTaskStepContext(taskID int64, stepName string) (string, error)
	// GetTaskStepRows is how runParallelGroup tells an already-completed branch
	// (reuse its context, do not re-run) from one that must be launched.
	GetTaskStepRows(taskID int64) (map[string]db.TaskStepRow, error)
	// GetDynamicWorkflow and EnterDynamicStep let a running dynamic task see
	// an edit of its remaining steps (see Engine.enterDynamicStep).
	GetDynamicWorkflow(taskID int64) (string, error)
	EnterDynamicStep(taskID int64, stepIndex int, currentStep, expectedYAML string) (bool, error)
	// DeleteTaskStepsFrom drops a parallel group's branch rows when a loop
	// jumps back over the group, so the next iteration re-runs every branch.
	DeleteTaskStepsFrom(taskID int64, stepNames []string) error
	// UpdateRunningTaskStepContext and UpdatePausedTmuxStepContext are the two
	// row-status-specific writers behind PublishManualStepContext (see
	// stepcontext.go) — the sole caller of both. Nothing outside this package
	// should call them directly; the daemon routes update_step_context writes
	// through the Engine instead.
	UpdateRunningTaskStepContext(taskID int64, stepName, value string, appendMode bool) (int64, error)
	UpdatePausedTmuxStepContext(taskID int64, stepName, value string, appendMode bool) (int64, error)
	// StampTaskStepCompletedAt is called only by RecordPausedTmuxStepEnd.
	StampTaskStepCompletedAt(taskID int64, stepName string) (int64, error)

	// Chat session tracking (tmux steps).
	GetChatByStep(taskID int64, stepName string) (*db.Chat, error)
	// SetChatSessionID is used by RecordTmuxStepSentinelSession (stepcontext.go)
	// to record the session id from the turn-end sentinel payload.
	SetChatSessionID(taskID int64, stepName, sessionID string) error

	// Headless session tracking.
	RecordHeadlessSession(taskID int64, stepName, sessionID string) error
	GetHeadlessChat(taskID int64, stepName string) (*db.Chat, error)
	ConsumeHeadlessRestart(taskID int64, stepName string) (bool, error)
	IncrementChatResumeCount(taskID int64, stepName string) error
	MarkChatCompleted(taskID int64, stepName string) error

	// Live agent process groups (agent_processes table), recorded while a
	// headless agent runs so a restarted daemon can reap orphans.
	UpsertAgentProcess(p db.AgentProcess) error
	DeleteAgentProcess(taskID int64, stepName string) error

	// Track chain reads (tracks table). GetTrackChain returns the track and
	// its ancestors root-first; the engine reads it fresh at each step launch
	// so mid-run track context updates are visible to later steps.
	GetTrackChain(id int64) ([]*task.Track, error)

	// Mid-step child-task suspension (task_waits_on table).
	HasAnyWaitsOn(taskID int64) (bool, error)
	GetWaitsOnChildren(taskID int64) ([]*task.Task, error)
	RemoveAllTaskWaitsOn(taskID int64) error
	AddTaskWaitsOn(taskID, waitsOnID int64) error

	// Fanout: published item lists and the children a fanout step spawned.
	GetPublishedItems(taskID int64, step string) ([]task.PublishedItem, bool, error)
	ClearPublishedItems(taskID int64, step string) error
	GetFanoutChildren(parentID int64, step string) ([]*task.Task, error)
	GetFanoutDepth(taskID int64) (int, error)
	IncrementFanoutAttempts(taskID int64) (int, error)
	ResetFanoutAttempts(taskID int64) error
}
