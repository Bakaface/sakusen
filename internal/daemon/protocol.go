package daemon

import (
	"encoding/json"
	"fmt"
	"time"

	"github.com/Bakaface/sakusen/internal/config"
	"github.com/Bakaface/sakusen/internal/task"
)

type MessageType string

const (
	MsgListAgents              MessageType = "list_agents"
	MsgListTasks               MessageType = "list_tasks"
	MsgStartAgent              MessageType = "start_agent"
	MsgStopAgent               MessageType = "stop_agent"
	MsgSubscribe               MessageType = "subscribe"
	MsgUnsubscribe             MessageType = "unsubscribe"
	MsgSendInput               MessageType = "send_input"
	MsgGetOutput               MessageType = "get_output"
	MsgGetTask                 MessageType = "get_task"
	MsgRetryTask               MessageType = "retry_task"
	MsgRetryMerge              MessageType = "retry_merge"
	MsgGetLogs                 MessageType = "get_logs"
	MsgCreateTask              MessageType = "create_task"
	MsgContinueTask            MessageType = "continue_task"
	MsgAdvanceTask             MessageType = "advance_task"
	MsgWakeTask                MessageType = "wake_task"
	MsgDeleteTask              MessageType = "delete_task"
	MsgUpdatePriority          MessageType = "update_priority"
	MsgUpdateField             MessageType = "update_field"
	MsgUpdateNotBefore         MessageType = "update_not_before"
	MsgAgentList               MessageType = "agent_list"
	MsgTaskList                MessageType = "task_list"
	MsgAgentUpdate             MessageType = "agent_update"
	MsgTaskUpdate              MessageType = "task_update"
	MsgOutputChunk             MessageType = "output_chunk"
	MsgError                   MessageType = "error"
	MsgOK                      MessageType = "ok"
	MsgPing                    MessageType = "ping"
	MsgPong                    MessageType = "pong"
	MsgShutdown                MessageType = "shutdown"
	MsgTmuxActivity            MessageType = "tmux_activity"
	MsgRevertTask              MessageType = "revert_task"
	MsgUpdateDependency        MessageType = "update_dependency"
	MsgDetachBranch            MessageType = "detach_branch"
	MsgAttachBranch            MessageType = "attach_branch"
	MsgGetStepContexts         MessageType = "get_step_contexts"
	MsgUpdateStepContext       MessageType = "update_step_context"
	MsgUpdateActiveStepContext MessageType = "update_active_step_context"
	MsgGetTaskSteps            MessageType = "get_task_steps"
	MsgPublishItems            MessageType = "publish_items"
	MsgListWorkflows           MessageType = "list_workflows"
	MsgStopTask                MessageType = "stop_task"
	MsgCleanup                 MessageType = "cleanup"
	MsgCreateTasksAndWait      MessageType = "create_tasks_and_wait"
	MsgUpdateTaskWorkflow      MessageType = "update_task_workflow"
	MsgGetDynamicWorkflow      MessageType = "get_dynamic_workflow"
	MsgWaitForTasks            MessageType = "wait_for_tasks"
	MsgCreateTrack             MessageType = "create_track"
	MsgGetTrack                MessageType = "get_track"
	MsgListTracks              MessageType = "list_tracks"
	MsgSetTrackContext         MessageType = "set_track_context"         // CLI: arbitrary track by ref
	MsgUpdateTaskTrackContext  MessageType = "update_task_track_context" // MCP: own-track-only via task_id

	MsgSetTrackDescription        MessageType = "set_track_description"         // CLI: arbitrary track by ref
	MsgUpdateTaskTrackDescription MessageType = "update_task_track_description" // MCP: own-track-only via task_id

	MsgListPeriodics     MessageType = "list_periodics"
	MsgGetPeriodic       MessageType = "get_periodic"
	MsgSetPeriodicPaused MessageType = "set_periodic_paused"
	MsgListPeriodicRuns  MessageType = "list_periodic_runs"
	MsgFirePeriodicNow   MessageType = "fire_periodic_now"

	MsgListProjects  MessageType = "list_projects"
	MsgRemoveProject MessageType = "remove_project"
)

// IsBroadcast reports whether t is a message type the daemon pushes to
// subscribers unprompted (as opposed to a response to a client request).
// This is the single source of truth for the protocol's broadcast/response
// classification — both the daemon's broadcaster (broadcastToSubscribers)
// and client-side readers (which must route broadcasts to a separate
// channel from RPC responses) rely on it.
func IsBroadcast(t MessageType) bool {
	switch t {
	case MsgAgentUpdate, MsgTaskUpdate, MsgTmuxActivity:
		return true
	default:
		return false
	}
}

type Message struct {
	Type    MessageType     `json:"type"`
	Payload json.RawMessage `json:"payload,omitempty"`
}

func NewMessage(msgType MessageType, payload any) (*Message, error) {
	var raw json.RawMessage
	if payload != nil {
		data, err := json.Marshal(payload)
		if err != nil {
			return nil, err
		}
		raw = data
	}
	return &Message{Type: msgType, Payload: raw}, nil
}

func (m *Message) DecodePayload(v any) error {
	if m.Payload == nil {
		return nil
	}
	return json.Unmarshal(m.Payload, v)
}

type ListAgentsRequest struct{}

type StartAgentRequest struct {
	TaskID int64 `json:"task_id"`
}

type StopAgentRequest struct {
	AgentID string `json:"agent_id"`
}

type SubscribeRequest struct{}

type UnsubscribeRequest struct{}

type SendInputRequest struct {
	AgentID string `json:"agent_id"`
	Input   string `json:"input"`
}

type GetOutputRequest struct {
	AgentID  string `json:"agent_id"`
	FromLine int    `json:"from_line"`
}

type GetTaskRequest struct {
	TaskID int64 `json:"task_id"`
}

type RetryTaskRequest struct {
	TaskID int64 `json:"task_id"`
	// StepName, when non-empty, identifies the workflow step from which to
	// restart. Earlier completed steps are preserved (their contexts remain
	// available for later steps' templates). When empty, the task is restarted
	// from the beginning (step_index 0, all step records wiped).
	StepName string `json:"step_name,omitempty"`
	// Resume keeps the headless session of the step the task stopped at so
	// the rerun resumes it. StepName must be empty or name that step;
	// parallel groups and fanout steps are rejected.
	Resume bool `json:"resume,omitempty"`
}

// RetryMergeRequest re-runs only finalization (verify, merge, summarize,
// cleanup) for a merge-failed task; no workflow step runs again.
type RetryMergeRequest struct {
	TaskID int64 `json:"task_id"`
}

type GetLogsRequest struct {
	TaskID int64 `json:"task_id"`
	Tail   int   `json:"tail"`
	Offset int   `json:"offset"` // skip first N lines (for incremental loading)
}

type ListTasksRequest struct {
	ProjectID   int64  `json:"project_id,omitempty"`   // 0 means all projects
	ProjectName string `json:"project_name,omitempty"` // filter by project name (repo basename)
}

type CreateTaskRequest struct {
	Title string `json:"title,omitempty"`
	// Slug skips AI slug generation; the value is normalized (kebab-case,
	// length-capped) before use.
	Slug     string `json:"slug,omitempty"`
	Input    string `json:"input"`
	Workflow string `json:"workflow,omitempty"`
	// WorkflowYAML is a workflow definition the task runs instead of a named
	// one; mutually exclusive with Workflow and TmuxDirect.
	WorkflowYAML   string   `json:"workflow_yaml,omitempty"`
	Priority       string   `json:"priority,omitempty"`
	BranchName     string   `json:"branch_name,omitempty"` // user-provided branch template
	TargetBranch   string   `json:"target_branch,omitempty"`
	CheckoutBranch string   `json:"checkout_branch,omitempty"`
	ProjectPath    string   `json:"project_path,omitempty"` // resolved to project_id by daemon
	Worktree       *bool    `json:"worktree,omitempty"`     // nil means default (true)
	Workdir        string   `json:"workdir,omitempty"`      // agent start dir relative to the checkout; "" = workflow pin or root
	BranchMode     *int     `json:"branch_mode,omitempty"`  // nil means default (0 = new branch)
	TmuxDirect     bool     `json:"tmux_direct,omitempty"`  // when true, skip workflow and go straight to tmux
	Images         []string `json:"images,omitempty"`
	BlockedBy      []int64  `json:"blocked_by,omitempty"` // task IDs that block this task
	// Track attaches the task to a track (slug or numeric ID). The sentinel
	// "none" means explicitly trackless — meaningful for create_tasks_and_wait
	// children, which otherwise inherit the parent task's track.
	Track string `json:"track,omitempty"`
	// MergeIntoParent, honoured only for create_tasks_and_wait children, sets
	// TargetBranch to the parent task's branch (see task.ParentMergeTarget).
	MergeIntoParent bool `json:"merge_into_parent,omitempty"`
	// PeriodicID is set by the fire path when a routine materializes a task.
	PeriodicID *int64 `json:"periodic_id,omitempty"`
	// NotBefore keeps the task pending until this time; nil means no wait.
	NotBefore *time.Time `json:"not_before,omitempty"`
	// PersistDefaults saves this request's worktree, branch mode and workflow
	// as the project's New Task defaults.
	PersistDefaults bool `json:"persist_defaults,omitempty"`
	// FanoutOrigin is set by the engine's fanout host, never by a client.
	FanoutOrigin *task.FanoutOrigin `json:"-"`
	// SpawnOrigin is set by handleCreateTasksAndWait, never by a client.
	SpawnOrigin *task.SpawnOrigin `json:"-"`
	// IdempotencyKey, honoured only for create_tasks_and_wait children,
	// replaces the child spec as its dedupe key.
	IdempotencyKey string `json:"idempotency_key,omitempty"`
}

type ContinueTaskRequest struct {
	TaskID   int64  `json:"task_id"`
	Workflow string `json:"workflow,omitempty"`
	Prompt   string `json:"prompt,omitempty"`
	// TerminalOnly restricts the request to terminal tasks, rejecting the
	// awaiting-approval/tmux branch of the handler. Agent-facing callers set
	// it so they can never resume a task paused at a human approval gate.
	TerminalOnly bool `json:"terminal_only,omitempty"`
}

type AdvanceTaskRequest struct {
	TaskID int64 `json:"task_id"`
}

// WakeTaskRequest asks the daemon to bring a tmux task's interactive session
// back up — after hibernation, or after the session was lost some other way.
type WakeTaskRequest struct {
	TaskID int64 `json:"task_id"`
}

type DeleteTaskRequest struct {
	TaskID int64 `json:"task_id"`
}

type UpdatePriorityRequest struct {
	TaskID   int64  `json:"task_id"`
	Priority string `json:"priority"`
}

type UpdateFieldRequest struct {
	TaskID int64  `json:"task_id"`
	Field  string `json:"field"`
	Value  string `json:"value"`
}

// UpdateNotBeforeRequest sets (NotBefore non-nil) or clears (nil) a pending
// task's not-before time.
type UpdateNotBeforeRequest struct {
	TaskID    int64      `json:"task_id"`
	NotBefore *time.Time `json:"not_before,omitempty"`
}

type RevertTaskRequest struct {
	TaskID int64 `json:"task_id"`
}

type UpdateDependencyRequest struct {
	TaskID    int64  `json:"task_id"`
	BlockedBy int64  `json:"blocked_by"`
	Action    string `json:"action"` // "add" or "remove"
}

type DetachBranchRequest struct {
	TaskID int64 `json:"task_id"`
}

type AttachBranchRequest struct {
	TaskID int64 `json:"task_id"`
}

type GetStepContextsRequest struct {
	TaskID int64 `json:"task_id"`
}

type GetStepContextsResponse struct {
	Steps map[string]string `json:"steps"` // step_name -> context
}

type GetTaskStepsRequest struct {
	TaskID int64 `json:"task_id"`
}

// TaskStepDetail is the per-step state returned to clients. Steps that exist
// in the workflow but have no DB row yet are included with Status == "pending".
//
// Parallel groups flatten into this list: the group row is emitted first,
// immediately followed by its branch rows, each carrying Parent = the group
// name. Clients therefore get the nesting explicitly and never have to
// re-derive it from the workflow config.
type TaskStepDetail struct {
	Name string `json:"name"`
	// Status is "pending" | "running" | "completed" | "failed". "failed" is
	// only ever set on a parallel BRANCH row — an ordinary step that fails
	// leaves its row at "running" (see internal/db/CLAUDE.md).
	Status string `json:"status"`
	// Parent names the parallel group this row is a branch of. Empty for
	// top-level steps (including the groups themselves).
	Parent string `json:"parent,omitempty"`
	// Agent is the resolved agent slug for this step or branch (the full
	// step → workflow → default_agent cascade), filled for every row.
	Agent       string     `json:"agent,omitempty"`
	Context     string     `json:"context,omitempty"`
	CompletedAt *time.Time `json:"completed_at,omitempty"`
}

type GetTaskStepsResponse struct {
	Steps []TaskStepDetail `json:"steps"` // ordered by workflow config
}

type UpdateStepContextRequest struct {
	TaskID   int64  `json:"task_id"`
	StepName string `json:"step_name"`
	Context  string `json:"context"`
}

// UpdateActiveStepContextRequest is the payload for MsgUpdateActiveStepContext.
// Unlike UpdateStepContextRequest (which targets a completed step from the TUI
// editor), this path enforces that step_name matches the task's currently-
// running step and supports replace/append semantics so an agent can update
// its own step context mid-session.
type UpdateActiveStepContextRequest struct {
	TaskID   int64  `json:"task_id"`
	StepName string `json:"step_name"`
	Context  string `json:"context"`
	Mode     string `json:"mode,omitempty"` // "replace" (default) or "append"
}

// PublishItemsRequest is the payload for MsgPublishItems: the items a running
// step publishes for a later fanout step (whose `from:` names it) to spawn.
type PublishItemsRequest struct {
	TaskID   int64                `json:"task_id"`
	StepName string               `json:"step_name"`
	Items    []task.PublishedItem `json:"items"`
}

// PublishItemsResponse returns the stored, normalized items (missing slugs
// filled in).
type PublishItemsResponse struct {
	Count int                  `json:"count"`
	Items []task.PublishedItem `json:"items"`
}

// ListWorkflowsRequest asks the daemon to return all workflows configured for
// a project. ProjectPath is the absolute repo-root path; the daemon resolves
// it the same way CreateTaskRequest does (GetOrCreateProject + getProjectContext).
type ListWorkflowsRequest struct {
	ProjectPath string `json:"project_path"`
}

// WorkflowStepSummary is a per-step projection returned by ListWorkflows.
// It deliberately omits prompts and timing details — the MCP surface only
// needs identifying information and execution-mode signals.
type WorkflowStepSummary struct {
	Name        string `json:"name"`
	Description string `json:"description,omitempty"` // human-readable step summary (metadata)
	Mode        string `json:"mode,omitempty"`
	Agent       string `json:"agent,omitempty"` // resolved agent slug (step → workflow → default cascade)
	Tmux        bool   `json:"tmux,omitempty"`  // resolved agent runs in tmux mode
	Human       bool   `json:"human,omitempty"`
	Loop        bool   `json:"loop,omitempty"`
	Advance     string `json:"advance,omitempty"` // "explicit" when the step advances only via advance_task / the user
	// Parallel is set when this step is a parallel group; its branches are
	// nested here rather than flattened into the parent list, because a group
	// occupies exactly one workflow step slot.
	Parallel *ParallelStepSummary `json:"parallel,omitempty"`
	// Fanout is set when this step is a fanout step.
	Fanout *FanoutStepSummary `json:"fanout,omitempty"`
}

// ParallelStepSummary projects a `parallel:` group for ListWorkflows: the join
// policy and the branches that run under it, each with its resolved agent.
type ParallelStepSummary struct {
	Require  string                `json:"require"` // "all" | "any" | "<N>"
	Branches []WorkflowStepSummary `json:"branches"`
}

// FanoutStepSummary projects a `fanout:` step for ListWorkflows, with
// defaults applied. Exactly one of From and Nodes is set.
type FanoutStepSummary struct {
	From     string              `json:"from,omitempty"`
	Nodes    []FanoutNodeSummary `json:"nodes,omitempty"`
	Workflow string              `json:"workflow"`
	Merge    string              `json:"merge"`   // "base" | "parent"
	Require  string              `json:"require"` // "all" | "any" | "<N>"
	Retries  int                 `json:"retries"`
	// AllowEmpty is true when a `from:` step may publish nothing.
	AllowEmpty bool `json:"allow_empty,omitempty"`
}

// FanoutNodeSummary projects one declared node of a `nodes:` fanout, with the
// step-level workflow and retries applied.
type FanoutNodeSummary struct {
	Name     string   `json:"name"`
	Workflow string   `json:"workflow"`
	Needs    []string `json:"needs,omitempty"`
	Retries  int      `json:"retries"`
}

// WorkflowSummary describes a single workflow available in a project. It
// carries the pinnable New Task fields (input/worktree/branch/checkout/target/workdir)
// and FullySpec so consumers can decide skip-vs-show without re-resolving
// config. Description is human-readable metadata (NOT a pin); Input, when
// non-empty, is the pinned task input.
type WorkflowSummary struct {
	Name            string                `json:"name"`
	Description     string                `json:"description,omitempty"`        // human-readable summary (metadata)
	Input           string                `json:"input,omitempty"`              // pinned task input (hides the New Task input box)
	Worktree        *bool                 `json:"worktree,omitempty"`           // pinned worktree toggle (nil = unpinned)
	Branch          string                `json:"branch,omitempty"`             // pinned new-branch template
	Checkout        string                `json:"checkout,omitempty"`           // pinned existing branch to check out
	Target          string                `json:"target,omitempty"`             // pinned target/base branch
	Workdir         string                `json:"workdir,omitempty"`            // pinned agent start directory
	FullySpec       bool                  `json:"fully_spec"`                   // every New Task field pinned → screen can be skipped
	Agent           string                `json:"agent,omitempty"`              // workflow-level explicit agent slug (steps may override)
	FirstStepIsTmux bool                  `json:"first_step_is_tmux,omitempty"` // derived; useful for picking interactive workflows
	Hidden          bool                  `json:"hidden,omitempty"`             // file-based workflow not referenced from .sakusen.yml
	Source          string                `json:"source,omitempty"`             // "inline" or path to defining file
	Steps           []WorkflowStepSummary `json:"steps,omitempty"`
}

// ListWorkflowsResponse returns the flat list of workflows available in a
// project.
type ListWorkflowsResponse struct {
	ProjectPath string            `json:"project_path"`
	ProjectName string            `json:"project_name,omitempty"`
	Workflows   []WorkflowSummary `json:"workflows"`
}

type CreateTaskResponse struct {
	Task TaskInfo `json:"task"`
	// Warnings are the non-fatal findings on a dynamic workflow.
	Warnings []config.Diagnostic `json:"warnings,omitempty"`
}

// UpdateTaskWorkflowRequest replaces a dynamic task's definition: all of it
// before the task starts, only the remaining steps after.
type UpdateTaskWorkflowRequest struct {
	TaskID       int64  `json:"task_id"`
	WorkflowYAML string `json:"workflow_yaml"`
}

type UpdateTaskWorkflowResponse struct {
	Task     TaskInfo            `json:"task"`
	Warnings []config.Diagnostic `json:"warnings,omitempty"`
}

type GetDynamicWorkflowRequest struct {
	TaskID int64 `json:"task_id"`
}

type GetDynamicWorkflowResponse struct {
	YAML string `json:"yaml"`
}

// StopTaskRequest stops a running task by stopping its agent. The daemon
// returns the post-state TaskInfo so callers can update their UI without an
// extra fetch.
type StopTaskRequest struct {
	TaskID int64 `json:"task_id"`
}

type StopTaskResponse struct {
	Task TaskInfo `json:"task"`
}

// RetryTaskResponse, RetryMergeResponse, RevertTaskResponse,
// ContinueTaskResponse, UpdatePriorityResponse, UpdateFieldResponse,
// AttachBranchResponse, DetachBranchResponse, UpdateDependencyResponse all
// return the post-mutation task so the TUI can update its list row in place
// without re-fetching.
type RetryTaskResponse struct {
	Task TaskInfo `json:"task"`
}

type RetryMergeResponse struct {
	Task TaskInfo `json:"task"`
}

type RevertTaskResponse struct {
	Task TaskInfo `json:"task"`
}

type ContinueTaskResponse struct {
	Task TaskInfo `json:"task"`
}

type UpdatePriorityResponse struct {
	Task TaskInfo `json:"task"`
}

type UpdateFieldResponse struct {
	Task TaskInfo `json:"task"`
}

type UpdateNotBeforeResponse struct {
	Task TaskInfo `json:"task"`
}

type AttachBranchResponse struct {
	Task TaskInfo `json:"task"`
}

type DetachBranchResponse struct {
	Task TaskInfo `json:"task"`
}

type UpdateDependencyResponse struct {
	Task TaskInfo `json:"task"`
}

// CreateTasksAndWaitRequest spawns one or more child tasks and atomically
// records task_waits_on edges from the parent so its currently-executing step
// suspends on engine return. Bundling create + wait into a single RPC makes
// the "spawn-and-suspend" pattern deterministic — the agent cannot forget to
// wait, nor wait on the wrong IDs.
type CreateTasksAndWaitRequest struct {
	// ParentTaskID is the task whose currently-running step will suspend
	// pending the children's completion. Must be a running task. Children may
	// live in any project; each child's project_path defaults to the parent's
	// project when omitted.
	ParentTaskID int64               `json:"parent_task_id"`
	Tasks        []CreateTaskRequest `json:"tasks"`
}

type CreateTasksAndWaitResponse struct {
	ParentTaskID int64      `json:"parent_task_id"`
	Children     []TaskInfo `json:"children"`
	// Reused lists the children an earlier call from the same step already
	// created; they are also in Children.
	Reused []int64 `json:"reused_child_ids,omitempty"`
	// Warnings cover new children's workflow diagnostics and the human steps
	// that will keep the parent blocked.
	Warnings []string `json:"warnings,omitempty"`
}

// WaitForTasksRequest records task_waits_on edges from ParentTaskID to each of
// the supplied child task IDs without creating any new tasks. Children may
// belong to any project — the wait relation is purely ID-based. Used to wait
// on pre-existing tasks (e.g., observe-and-block patterns).
type WaitForTasksRequest struct {
	ParentTaskID int64   `json:"parent_task_id"`
	ChildTaskIDs []int64 `json:"child_task_ids"`
}

type WaitForTasksResponse struct {
	ParentTaskID int64      `json:"parent_task_id"`
	Children     []TaskInfo `json:"children"`
}

// CreateTrackRequest creates a new track. Global tracks (project_id NULL) are
// attachable from any project; project tracks require ProjectPath.
type CreateTrackRequest struct {
	Name        string `json:"name"`
	ParentTrack string `json:"parent_track,omitempty"` // slug or numeric ID
	Global      bool   `json:"global,omitempty"`       // true = global track (project_id NULL)
	Workflow    string `json:"workflow,omitempty"`
	Context     string `json:"context,omitempty"`      // initial context seed
	Description string `json:"description,omitempty"`  // stable one-liner stating the track's purpose
	ProjectPath string `json:"project_path,omitempty"` // required unless Global
}

// TrackInfo is the wire projection of a track. Context population varies by
// endpoint: create/get carry the full own context, list_tracks clears it and
// carries ContextPreview/ContextLen instead (sizes stay visible so unbounded
// append growth is at least observable). Description, unlike Context, is
// always carried in full — it is the stable field routing agents select on.
type TrackInfo struct {
	ID             int64     `json:"id"`
	ProjectID      *int64    `json:"project_id,omitempty"`
	Global         bool      `json:"global,omitempty"`
	ParentID       *int64    `json:"parent_id,omitempty"`
	ParentSlug     string    `json:"parent_slug,omitempty"`
	Name           string    `json:"name"`
	Slug           string    `json:"slug"`
	Description    string    `json:"description,omitempty"` // always populated (create/get/list)
	Workflow       string    `json:"workflow,omitempty"`
	Context        string    `json:"context,omitempty"`         // full own context; empty in list_tracks
	ContextPreview string    `json:"context_preview,omitempty"` // first 200 bytes (rune-aligned); list_tracks only
	ContextLen     int       `json:"context_len"`               // bytes of own context
	CreatedAt      time.Time `json:"created_at"`
	UpdatedAt      time.Time `json:"updated_at"`
}

type CreateTrackResponse struct {
	Track TrackInfo `json:"track"`
}

type GetTrackRequest struct {
	ProjectPath string `json:"project_path,omitempty"`
	Track       string `json:"track"` // slug or numeric ID
}

type GetTrackResponse struct {
	Track           TrackInfo   `json:"track"`
	Chain           []TrackInfo `json:"chain"`            // root-first, contexts populated
	RenderedContext string      `json:"rendered_context"` // exactly what {{track.context}} yields
}

type ListTracksRequest struct {
	ProjectPath string `json:"project_path,omitempty"`
}

type ListTracksResponse struct {
	Tracks []TrackInfo `json:"tracks"`
}

// SetTrackContextRequest is the CLI-facing arbitrary-track context write
// (sakusen tracks set-context). The MCP path uses UpdateTaskTrackContextRequest
// instead — same split as MsgUpdateStepContext vs MsgUpdateActiveStepContext.
type SetTrackContextRequest struct {
	ProjectPath string `json:"project_path,omitempty"`
	Track       string `json:"track"` // slug or numeric ID
	Context     string `json:"context"`
	Mode        string `json:"mode,omitempty"` // "replace" (default) or "append"
}

// UpdateTaskTrackContextRequest is the agent-facing own-track-only context
// write: the daemon resolves the task, requires it to have a track AND an
// active step, and writes only to that track (mirroring the
// update_step_context enforcement shape).
type UpdateTaskTrackContextRequest struct {
	TaskID  int64  `json:"task_id"`
	Context string `json:"context"`
	Mode    string `json:"mode,omitempty"` // "replace" (default) or "append"
}

// SetTrackDescriptionRequest is the CLI-facing arbitrary-track description
// write (sakusen tracks set-description). Replace-only — there is no append
// mode, that concept belongs to the context accumulator.
type SetTrackDescriptionRequest struct {
	ProjectPath string `json:"project_path,omitempty"`
	Track       string `json:"track"` // slug or numeric ID
	Description string `json:"description"`
}

// UpdateTaskTrackDescriptionRequest is the agent-facing own-track-only
// description write, with the same enforcement shape as
// UpdateTaskTrackContextRequest: the task must have a track AND an active step.
type UpdateTaskTrackDescriptionRequest struct {
	TaskID      int64  `json:"task_id"`
	Description string `json:"description"`
}

// CleanupRequest removes worktrees, branches, and log directories for
// completed or failed tasks. A TaskID of 0 cleans up every eligible task.
type CleanupRequest struct {
	TaskID int64 `json:"task_id,omitempty"`
}

type CleanupResponse struct {
	Count int        `json:"count"`
	Tasks []TaskInfo `json:"tasks"`
}

type AgentState string

const (
	AgentPending         AgentState = "pending"
	AgentStarting        AgentState = "starting"
	AgentRunning         AgentState = "running"
	AgentWaitingForInput AgentState = "waiting_for_input"
	AgentCompleted       AgentState = "completed"
	AgentFailed          AgentState = "failed"
	AgentStopped         AgentState = "stopped"
)

type AgentInfo struct {
	ID        string     `json:"id"`
	TaskID    int64      `json:"task_id"`
	Input     string     `json:"input"`
	WorkDir   string     `json:"work_dir"`
	State     AgentState `json:"state"`
	StartedAt time.Time  `json:"started_at"`
	Error     string     `json:"error,omitempty"`
}

type ChatInfo struct {
	SessionID       string `json:"session_id"`
	TmuxSessionName string `json:"tmux_session_name,omitempty"`
	StepName        string `json:"step_name,omitempty"`
}

type TaskInfo struct {
	ID          int64  `json:"id"`
	ProjectID   int64  `json:"project_id"`
	ProjectName string `json:"project_name,omitempty"`
	ProjectPath string `json:"project_path,omitempty"`
	Title       string `json:"title"`
	Input       string `json:"input"`
	Slug        string `json:"slug"`
	Workflow    string `json:"workflow,omitempty"`
	TrackID     *int64 `json:"track_id,omitempty"`
	// Track is the attached track's slug. Daemon-side enrichment (taskToInfo);
	// the DB-only fallback (TaskInfoFromTask) sets TrackID only.
	Track  string `json:"track,omitempty"`
	Status string `json:"status"`
	// EffectiveStatus is the status clients should render, mapping the
	// transport-level "tmux" status to what the workflow engine is actually
	// doing (awaiting-approval / running) based on StepHuman — see taskToInfo.
	// TaskInfoFromTask (no live daemon state available) sets it to a plain
	// copy of Status, matching what a tmux-unaware caller would show.
	EffectiveStatus  string   `json:"effective_status"`
	Priority         string   `json:"priority"`
	StepIndex        int      `json:"step_index"`
	CurrentStep      string   `json:"current_step"`
	LoopIteration    int      `json:"loop_iteration,omitempty"`
	BranchName       string   `json:"branch_name,omitempty"`
	Branch           string   `json:"branch"`
	TargetBranch     string   `json:"target_branch,omitempty"`
	CheckoutBranch   string   `json:"checkout_branch,omitempty"`
	Worktree         bool     `json:"worktree"`
	WorktreePath     string   `json:"worktree_path,omitempty"`
	WorktreeDetached bool     `json:"worktree_detached,omitempty"`
	Workdir          string   `json:"workdir,omitempty"`
	ErrorMessage     string   `json:"error_message,omitempty"`
	Context          string   `json:"context,omitempty"`
	Images           []string `json:"images,omitempty"`
	Commits          []string `json:"commits,omitempty"`
	BlockedBy        []int64  `json:"blocked_by,omitempty"`
	// WaitsOn lists child task IDs the parent's current step is suspended
	// waiting for. Populated only while Status == "awaiting-children" — the
	// edges are cleared atomically when the parent resumes.
	WaitsOn      []int64    `json:"waits_on,omitempty"`
	CreatedAt    time.Time  `json:"created_at"`
	StartedAt    *time.Time `json:"started_at,omitempty"`
	CompletedAt  *time.Time `json:"completed_at,omitempty"`
	NotBefore    *time.Time `json:"not_before,omitempty"`
	TmuxActivity string     `json:"tmux_activity,omitempty"`
	// StepAttempts counts automatic retries of the current step.
	StepAttempts int `json:"step_attempts,omitempty"`
	// LastFailureClass is the class of the most recent step failure.
	LastFailureClass string `json:"last_failure_class,omitempty"`
	// VerifyNote is the verify failure or flaky note of the last merge.
	VerifyNote string `json:"verify_note,omitempty"`
	// VerifyFixFor is the id of the merged task whose failed verify spawned
	// this verify fix task; 0 when it is not one.
	VerifyFixFor int64 `json:"verify_fix_for,omitempty"`
	// WorkdirHeldBy is the ID of the task occupying the project root while
	// this pending exclusive_workdir task waits for it; 0 when not waiting.
	WorkdirHeldBy int64 `json:"workdir_held_by,omitempty"`
	// StepHuman reflects the Human flag on the workflow step that the task is
	// currently paused at (when Status is "tmux" or "awaiting-approval").
	// Used by the TUI to surface the "real" underlying state of a tmux task —
	// human steps render as awaiting-approval with a [wip] postfix, non-human
	// tmux steps render as running with a [T] postfix.
	StepHuman bool `json:"step_human,omitempty"`
	// BranchStatus maps parallel-branch name → "pending"|"running"|"completed"|
	// "failed" for tasks whose workflow contains at least one parallel group.
	// Lets clients render per-branch progress (and the group's K/N badge)
	// straight off a task refresh, with no extra round trip. Absent for
	// workflows with no group.
	BranchStatus map[string]string `json:"branch_status,omitempty"`
	// BranchWorktrees maps isolated parallel-branch name → its throwaway
	// worktree. Only for branches of `isolation: worktree` groups; absent
	// otherwise.
	BranchWorktrees map[string]BranchWorktreeInfo `json:"branch_worktrees,omitempty"`
	LatestChat      *ChatInfo                     `json:"latest_chat,omitempty"`
	// PeriodicID is set when the task was materialized by a routine fire.
	PeriodicID *int64 `json:"periodic_id,omitempty"`
	// HibernatedAt is set while a tmux task's interactive session has been
	// hibernated: the status is still "tmux", but no agent process is running
	// and attaching wakes it first.
	HibernatedAt *time.Time `json:"hibernated_at,omitempty"`
	// PublishedItems, FanoutChildren and FanoutParent are filled only by
	// get_task; broadcasts and listings never carry them.
	// PublishedItems maps a step name to the items it published.
	PublishedItems map[string][]PublishedItemInfo `json:"published_items,omitempty"`
	// FanoutChildren lists every child this task's fanout steps spawned, in
	// creation order.
	FanoutChildren []FanoutChildInfo `json:"fanout_children,omitempty"`
	// FanoutParent is set when this task is a fanout child.
	FanoutParent *FanoutParentInfo `json:"fanout_parent,omitempty"`
}

// PublishedItemInfo is one item a step published for a fanout step.
type PublishedItemInfo struct {
	Slug  string   `json:"slug"`
	Title string   `json:"title,omitempty"`
	Input string   `json:"input"`
	Needs []string `json:"needs,omitempty"`
}

// FanoutChildInfo is a child task spawned by a fanout step for one item.
type FanoutChildInfo struct {
	Step     string `json:"step"`
	Slug     string `json:"slug"` // published item slug
	TaskID   int64  `json:"task_id"`
	Status   string `json:"status"`
	Attempts int    `json:"attempts"`
}

// FanoutParentInfo identifies the parent task, fanout step and item a child
// task was spawned for.
type FanoutParentInfo struct {
	TaskID int64  `json:"task_id"`
	Step   string `json:"step"`
	Item   string `json:"item"`
}

// BranchWorktreeInfo describes an isolated parallel branch's worktree.
type BranchWorktreeInfo struct {
	Path      string `json:"path"`
	GitBranch string `json:"git_branch"`
	State     string `json:"state"` // BranchWorktreeProvisioned | BranchWorktreeMissing
}

// BranchWorktreeInfo.State values.
const (
	BranchWorktreeProvisioned = "provisioned"
	BranchWorktreeMissing     = "missing"
)

// PeriodicInfo is the client-facing projection of a routine: its
// periodic_definitions row plus the config-only fields (description, input
// requirement) resolved from .sakusen.yml at request time.
type PeriodicInfo struct {
	ID          int64  `json:"id"`
	ProjectID   int64  `json:"project_id"`
	ProjectName string `json:"project_name,omitempty"`
	ProjectPath string `json:"project_path,omitempty"`
	Name        string `json:"name"`
	Description string `json:"description,omitempty"`
	Cadence     string `json:"cadence"`         // empty ⇒ after-triggered or on-demand only
	After       string `json:"after,omitempty"` // set ⇒ fires when this routine's run completes; Cadence empty, NextFireAt unused
	WorkflowRef string `json:"workflow_ref"`
	Input       string `json:"input,omitempty"`
	// RequiresInput is true when a run must supply an input argument: the
	// routine's effective input is empty and its workflow references
	// {{task.input}}.
	RequiresInput bool       `json:"requires_input"`
	Priority      string     `json:"priority"` // empty ⇒ project default at fire time
	Paused        bool       `json:"paused"`
	NextFireAt    time.Time  `json:"next_fire_at"`
	LastFiredAt   *time.Time `json:"last_fired_at,omitempty"`
	LastTaskID    *int64     `json:"last_task_id,omitempty"`
}

// ProjectInfo is a registered project with its task counts. PathExists is
// false once the project directory has been deleted.
type ProjectInfo struct {
	ID          int64  `json:"id"`
	Name        string `json:"name"`
	Path        string `json:"path"`
	PathExists  bool   `json:"path_exists"`
	Tasks       int    `json:"tasks"`
	ActiveTasks int    `json:"active_tasks"`
}

type ListProjectsResponse struct {
	Projects []ProjectInfo `json:"projects"`
}

type RemoveProjectRequest struct {
	ProjectID int64 `json:"project_id"`
}

type RemoveProjectResponse struct {
	Project      ProjectInfo `json:"project"`
	TasksRemoved int         `json:"tasks_removed"`
}

type ListPeriodicsRequest struct {
	ProjectPath string `json:"project_path,omitempty"`
	ProjectID   int64  `json:"project_id,omitempty"`
}

type ListPeriodicsResponse struct {
	Periodics []PeriodicInfo `json:"periodics"`
}

// Routines are addressed by (project_path, name) on every single-routine
// request: the name is what the user writes in .sakusen.yml and types at every
// surface, and the row id is an implementation detail of the DB.
type GetPeriodicRequest struct {
	ProjectPath string `json:"project_path"`
	Name        string `json:"name"`
}

type GetPeriodicResponse struct {
	Periodic PeriodicInfo `json:"periodic"`
}

type SetPeriodicPausedRequest struct {
	ProjectPath string `json:"project_path"`
	Name        string `json:"name"`
	Paused      bool   `json:"paused"`
}

type SetPeriodicPausedResponse struct {
	Periodic PeriodicInfo `json:"periodic"`
}

type ListPeriodicRunsRequest struct {
	ProjectPath string `json:"project_path"`
	Name        string `json:"name"`
}

type ListPeriodicRunsResponse struct {
	Tasks []TaskInfo `json:"tasks"`
}

type FirePeriodicNowRequest struct {
	ProjectPath string `json:"project_path"`
	Name        string `json:"name"`
	// Input overrides the routine's literal `input:` for this run. Required
	// when the routine's RequiresInput is true.
	Input string `json:"input,omitempty"`
}

type FirePeriodicNowResponse struct {
	Task TaskInfo `json:"task"`
}

type TaskListResponse struct {
	Tasks []TaskInfo `json:"tasks"`
}

type TaskUpdateResponse struct {
	Task TaskInfo `json:"task"`
}

type AgentListResponse struct {
	Agents []AgentInfo `json:"agents"`
}

type AgentUpdateResponse struct {
	Agent AgentInfo `json:"agent"`
}

type OutputChunkResponse struct {
	AgentID    string   `json:"agent_id"`
	Lines      []string `json:"lines"`
	TotalLines int      `json:"total_lines"`
}

type GetTaskResponse struct {
	Task TaskInfo `json:"task"`
}

type GetLogsResponse struct {
	TaskID     int64    `json:"task_id"`
	Lines      []string `json:"lines"`
	TotalLines int      `json:"total_lines"` // total line count before offset/tail
}

type TmuxActivityResponse struct {
	TaskID   int64  `json:"task_id"`
	Activity string `json:"activity"`
}

type ErrorResponse struct {
	Message string `json:"message"`
}

type OKResponse struct {
	Message string `json:"message,omitempty"`
}

func EncodeMessage(msg *Message) ([]byte, error) {
	data, err := json.Marshal(msg)
	if err != nil {
		return nil, err
	}
	return append(data, '\n'), nil
}

func DecodeMessage(data []byte) (*Message, error) {
	var msg Message
	if err := json.Unmarshal(data, &msg); err != nil {
		return nil, fmt.Errorf("failed to decode message: %w", err)
	}
	return &msg, nil
}
