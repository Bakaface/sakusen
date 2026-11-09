package daemon

import (
	"time"

	"github.com/Bakaface/sakusen/internal/db"
	"github.com/Bakaface/sakusen/internal/task"
)

// taskStore is the slice of *db.DB that Server depends on. It exists for the
// same reason as workflow.taskStore and merge's gitRepo: before this
// interface existed, Server held a concrete *db.DB and any handler file could
// reach for any method that type exposes — the true dependency surface was
// invisible, scattered across server.go and handlers_*.go. This interface
// writes that surface down in one place and gives tests a fake-point.
//
// *db.DB satisfies this implicitly, so NewServer's callers keep passing a
// *db.DB unchanged.
//
// It is intentionally large (~50 methods) — Server is the daemon's single
// persistence-facing component and touches nearly all of db.DB's surface.
// Splitting it into several narrower interfaces threaded separately through
// Server would scatter that surface right back across files instead of
// documenting it; grouping by concern below keeps it readable as one seam.
//
// The "forwarded to workflow.Engine" group below is not called by Server
// directly — Server hands s.database to workflow.NewEngine as-is (see
// getProjectContext), so this interface must be a structural superset of
// workflow.taskStore for that call to typecheck. They're separated out so
// the "Server's own usage" groups above stay an accurate map of what the
// daemon package itself touches.
type taskStore interface {
	// Lifecycle.
	Close() error

	// Task CRUD, lookup, and lifecycle transitions.
	CreateTask(projectID int64, title, description, slug, workflow, branch string, status task.Status, images []string) (*task.Task, error)
	CreateTaskWithPriority(projectID int64, title, description, slug, workflow, branchName, branch, targetBranch, checkoutBranch string, status task.Status, priority task.Priority, worktree bool, images []string, trackID *int64) (*task.Task, error)
	CreateFanoutChildTask(projectID int64, title, description, slug, workflow, branchName, branch, targetBranch, checkoutBranch string, status task.Status, priority task.Priority, worktree bool, images []string, trackID *int64, origin task.FanoutOrigin) (*task.Task, error)
	CreateSpawnedChildTask(projectID int64, title, description, slug, workflow, branchName, branch, targetBranch, checkoutBranch string, status task.Status, priority task.Priority, worktree bool, images []string, trackID *int64, origin task.SpawnOrigin) (*task.Task, error)
	CreateDynamicWorkflowTask(projectID int64, title, description, slug, branchName, branch, targetBranch, checkoutBranch string, status task.Status, priority task.Priority, worktree bool, images []string, trackID *int64, yaml string, origin *task.FanoutOrigin, spawn *task.SpawnOrigin) (*task.Task, error)
	GetSpawnedChild(parentID int64, step, key string) (*task.Task, error)
	ReleaseSpawnKey(id int64) error
	GetTask(id int64) (*task.Task, error)
	GetAllTasks() ([]*task.Task, error)
	GetRunningTasks() ([]*task.Task, error)
	GetClaimableTasks(now time.Time) ([]*task.Task, error)
	GetTasksByProject(projectID int64) ([]*task.Task, error)
	GetActiveNonWorktreeTasks(projectID int64) ([]*task.Task, error)
	GetTasksByProjectName(name string) ([]*task.Task, error)
	ClaimTask(id int64) (bool, error)
	DeleteTask(id int64) error
	ResetTaskForRetry(id int64) error
	ResetTaskForRetryFromStep(id int64) error
	ResetTaskForRetryAtStep(id int64, stepIdx int, stepNames []string) error
	ResetTaskForRetryAtStepResume(id int64, stepIdx int, stepNames []string) error
	ResetTaskForContinue(id int64, workflow, prompt string) error
	ResetTaskForResume(id int64) (bool, error)
	ScheduleStepRetry(id int64, notBefore time.Time, class string, countAttempt bool, errMsg string) (bool, error)
	ScheduleTimeoutRetry(id int64, notBefore time.Time, errMsg string) (bool, error)
	IncrementTmuxStepAttempts(id int64) (attempts int, ok bool, err error)

	// Task field updates.
	UpdateTaskStatus(id int64, status task.Status) error
	TransitionTaskStatus(id int64, from, to task.Status) error
	UpdateTaskWorktreePath(id int64, worktreePath string) error
	SetTaskWorkdir(id int64, workdir string) error
	ClearWorktreePath(id int64) error
	UpdateTaskBranch(id int64, branch string) error
	UpdateTaskStep(id int64, stepIndex int, currentStep string) error
	UpdateTaskError(id int64, errMsg string) error
	SetTaskErrorMessage(id int64, msg string) error
	UpdateTaskStatusError(id int64, status task.Status, errMsg string) error
	StartMergeRetry(id int64) error
	UpdateTaskPriority(id int64, priority task.Priority) error
	UpdateTaskContext(id int64, taskContext string) error
	UpdateTaskTitle(id int64, title string) error
	UpdateTaskInput(id int64, input string) error
	AppendTaskInput(id int64, text string) error
	SetTaskVerifyNote(id int64, note string) error
	SetTaskVerifyFixFor(id, mergedTaskID int64) error
	GetOpenVerifyFixTask(projectID int64) (*task.Task, error)
	UpdateTaskTrack(id int64, trackID *int64) error
	// SetTaskHibernatedAt stamps/clears the tmux session hibernation marker
	// (see internal/daemon/tmux_monitor.go).
	SetTaskHibernatedAt(id int64, at *time.Time) error
	ClaimTaskIdentity(id int64, title, slug string, branchFor func(slug string) string) (finalSlug, branch string, err error)
	ReleaseSharedWorktree(projectID, id int64, path string) (shared bool, err error)
	OtherLiveTaskOnBranch(projectID, id int64, branch string) (bool, error)
	SetWorktreeDetached(id int64, detached bool) error
	GetTaskCommits(id int64) ([]string, error)

	// Task dependencies (task_dependencies table).
	AddTaskDependency(taskID, blockedByID int64) error
	RemoveTaskDependency(taskID, blockedByID int64) error
	SetTaskDependencies(taskID int64, blockedBy []int64) error
	HasCircularDependency(taskID, newBlockedByID int64) (bool, error)
	FailDependentTasks(blockerID int64) ([]int64, error)

	// Mid-step child-task suspension (task_waits_on table).
	AddTaskWaitsOn(taskID, waitsOnID int64) error
	GetTaskWaitsOn(taskID int64) ([]int64, error)
	AllWaitsOnTerminal(taskID int64) (bool, error)
	AnyWaitsOnTerminal(taskID int64) (bool, error)
	GetTasksAwaitingChildren() ([]*task.Task, error)
	HasCircularWaitsOn(taskID, newWaitsOnID int64) (bool, error)

	// Tracks (tracks table). GetTrackChain also appears in the "forwarded to
	// workflow.Engine" group's contract — it is listed here because handlers
	// (get_track) call it directly too.
	CreateTrack(projectID *int64, name, slug, workflow, context, description string, parentID *int64) (*task.Track, error)
	GetTrack(id int64) (*task.Track, error)
	GetTrackBySlug(projectID *int64, slug string) (*task.Track, error)
	ListTracks(projectID int64) ([]*task.Track, error)
	UpdateTrackContext(id int64, context, mode string) error
	UpdateTrackDescription(id int64, description string) error
	GetTrackChain(id int64) ([]*task.Track, error)

	// Dynamic workflows (dynamic_workflows table). The generation counter is
	// a getProjectContext freshness signal.
	GetDynamicWorkflow(taskID int64) (string, error)
	ReplacePendingDynamicWorkflow(taskID, projectID int64, yaml string) (bool, error)
	ReplaceStartedDynamicWorkflow(taskID, projectID int64, stepIndex int, currentStep string, status task.Status, yaml string) (bool, error)
	EnterDynamicStep(taskID int64, stepIndex int, currentStep, expectedYAML string) (bool, error)
	ListActiveDynamicWorkflows(projectID int64) ([]db.DynamicWorkflowRow, error)
	DynamicWorkflowGeneration(projectID int64) uint64
	BumpDynamicWorkflowGeneration(projectID int64)

	// Projects.
	GetOrCreateProject(projectPath string) (*db.Project, error)
	GetProject(id int64) (*db.Project, error)
	ListProjects() ([]*db.Project, error)
	CountTasksByProject() (map[int64]db.ProjectTaskCounts, error)
	DeleteProject(id int64) error
	UpdateProjectDefaultWorktree(id int64, worktree bool) error
	UpdateProjectDefaults(id int64, worktree bool, branchMode int, workflow string) error

	// Routines (periodic_definitions table) — reconciled from the routines:
	// section of .sakusen.yml; the scheduled ones are fired by the scheduler
	// loop, all of them by the run-now handler.
	GetPeriodicByID(id int64) (*db.PeriodicDef, error)
	GetPeriodicByName(projectID int64, name string) (*db.PeriodicDef, error)
	ListPeriodicsForProject(projectID int64) ([]*db.PeriodicDef, error)
	ListDuePeriodics(now time.Time) ([]*db.PeriodicDef, error)
	ListAfterPeriodics() ([]*db.PeriodicDef, error)
	UpsertPeriodicDef(projectID int64, name, cadence, afterName, workflowRef, input, priority string, paused bool, nextFireAt time.Time) (*db.PeriodicDef, error)
	SoftDeletePeriodicDef(projectID int64, name string) error
	ClaimPeriodicFire(id int64, now, newNextFire time.Time) (bool, error)
	ClaimAfterFire(id int64, prevConsumed *int64, upstreamTaskID int64, fire bool, now time.Time) (bool, error)
	SetPeriodicPaused(id int64, paused bool) error
	UpdatePeriodicLastTask(id, taskID int64) error
	GetTasksForPeriodic(periodicID int64) ([]*task.Task, error)
	SetTaskPeriodicID(taskID, periodicID int64) error
	SetTaskNotBefore(taskID int64, notBefore *time.Time) error
	SetPendingTaskNotBefore(taskID int64, notBefore *time.Time) (bool, error)

	// Per-step execution tracking (task_steps table). Note: manual
	// step-context writes (the update_step_context MCP tool) do NOT call
	// UpdateRunningTaskStepContext / UpdatePausedTmuxStepContext here — those
	// two live in the "forwarded to workflow.Engine" group below and are only
	// reachable through workflow.Engine.PublishManualStepContext, which owns
	// the running-vs-paused row-status decision (see stepcontext.go). The
	// daemon itself has no business knowing which task_steps row status a
	// write targets.
	CreateTaskStep(taskID int64, stepName string) error
	CompleteTaskStep(taskID int64, stepName string, context *string, exitCode int) error
	UpdateTaskStepContext(taskID int64, stepName string, context string) error
	GetAllTaskStepContexts(taskID int64) (map[string]string, error)
	GetTaskStepRows(taskID int64) (map[string]db.TaskStepRow, error)

	// Fanout published items (task_published_items table).
	PublishItems(taskID int64, step string, items []task.PublishedItem) error
	GetAllPublishedItems(taskID int64) (map[string][]task.PublishedItem, error)
	GetAllFanoutChildren(parentID int64) ([]*task.Task, error)

	// Chat session tracking (tmux steps). SetChatSessionID is likewise absent
	// here (see the "forwarded" group below): correcting a tmux step's
	// recorded session from its Stop-hook sentinel routes through
	// workflow.Engine.RecordTmuxStepSentinelSession (see tmux_monitor.go).
	UpsertChat(taskID int64, stepName, sessionID, tmuxSessionName string) error
	GetLatestChat(taskID int64) (*db.Chat, error)
	GetLatestChatForSteps(taskID int64, stepNames []string) (*db.Chat, error)
	GetChatByStep(taskID int64, stepName string) (*db.Chat, error)

	// Agent process groups (agent_processes table): reaped at startup.
	ListAgentProcesses() ([]db.AgentProcess, error)
	DeleteAgentProcess(taskID int64, stepName string) error

	// Forwarded to workflow.Engine (via workflow.NewEngine(cfg, s.database, ...)
	// in getProjectContext) — see doc comment above. UpdateRunningTaskStepContext,
	// UpdatePausedTmuxStepContext, StampTaskStepCompletedAt, and SetChatSessionID land here rather than in
	// the "Server's own usage" groups above precisely because the daemon itself
	// never calls them directly anymore — they exist on this interface solely so
	// *db.DB (via s.database) satisfies workflow.taskStore.
	UpdateTaskExitCode(id int64, exitCode int, errorMessage string) error
	UpdateTaskLoopIteration(id int64, iteration int) error
	SetTaskLastFailureClass(id int64, class string) error
	ResetStepAttempts(id int64) error
	GetTaskStepContext(taskID int64, stepName string) (string, error)
	GetTaskStepContexts(taskID int64, stepNames []string) (map[string]string, error)
	GetRunningTaskStepContext(taskID int64, stepName string) (string, error)
	UpdateRunningTaskStepContext(taskID int64, stepName, value string, appendMode bool) (int64, error)
	UpdatePausedTmuxStepContext(taskID int64, stepName, value string, appendMode bool) (int64, error)
	StampTaskStepCompletedAt(taskID int64, stepName string) (int64, error)
	SetChatSessionID(taskID int64, stepName, sessionID string) error
	RecordHeadlessSession(taskID int64, stepName, sessionID string) error
	GetHeadlessChat(taskID int64, stepName string) (*db.Chat, error)
	ConsumeHeadlessRestart(taskID int64, stepName string) (bool, error)
	IncrementChatResumeCount(taskID int64, stepName string) error
	MarkChatCompleted(taskID int64, stepName string) error
	UpsertAgentProcess(p db.AgentProcess) error
	// FailTaskStep / DeleteTaskStepsFrom back parallel groups: the engine marks
	// losing branch rows 'failed' and clears branch rows when a loop jumps back
	// over a group (see internal/workflow/parallel.go).
	FailTaskStep(taskID int64, stepName string, exitCode int) error
	DeleteTaskStepsFrom(taskID int64, stepNames []string) error
	HasAnyWaitsOn(taskID int64) (bool, error)
	GetWaitsOnChildren(taskID int64) ([]*task.Task, error)
	RemoveAllTaskWaitsOn(taskID int64) error
	AppendTaskCommit(id int64, commitHash string) error
	GetWorktreeTasksOnBranch(projectID int64, branch string) ([]*task.Task, error)
	// Fanout steps: the engine reads the published list, clears it when the
	// source step re-runs, and joins on the children it spawned.
	GetPublishedItems(taskID int64, step string) ([]task.PublishedItem, bool, error)
	ClearPublishedItems(taskID int64, step string) error
	GetFanoutChildren(parentID int64, step string) ([]*task.Task, error)
	GetFanoutDepth(taskID int64) (int, error)
	IncrementFanoutAttempts(taskID int64) (int, error)
	ResetFanoutAttempts(taskID int64) error
}
