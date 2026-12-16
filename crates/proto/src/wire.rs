//! Typed JSON-lines protocol v2.
//!
//! ```text
//! → {"hello":{"protocol":2,"instance":"sakusen"}}
//! ← {"hello":{"protocol":2,"instance":"sakusen"}}
//! → {"id":7,"req":{"type":"shutdown"}}
//! ← {"id":7,"ok":{"type":"ok"}}
//! ← {"id":7,"err":{"code":"failed","message":"..."}}
//! ← {"event":{"type":"resync"}}
//! ← {"type":"error","payload":{"message":"..."}}  (reply to an unversioned line)
//! ```
//!
//! The socket is a free contract, so plain `serde_json` is used here rather
//! than the held-output encoders of [`crate::json`]. Error messages stay
//! verbatim because daemon text surfaces through held CLI and MCP output.

use crate::messages;
use crate::task::{BranchGraph, CreateTaskRequest, PublishedItem, TaskCommits, TaskDiff, TaskInfo};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The protocol version both sides must speak.
pub const PROTOCOL: u32 = 2;

/// The handshake each side sends first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub instance: String,
}

impl Hello {
    /// The hello of this build.
    pub fn current(instance: &str) -> Hello {
        Hello {
            protocol: PROTOCOL,
            instance: instance.to_string(),
        }
    }

    /// The error a peer gets when `other` does not match this hello.
    pub fn check(&self, other: &Hello) -> Result<(), WireError> {
        if self == other {
            return Ok(());
        }
        Err(WireError::new(
            ErrorCode::Protocol,
            messages::hello_mismatch(other.protocol, &other.instance, self.protocol, &self.instance),
        ))
    }
}

/// A request. Fields a client omits take their empty or zero value, so every
/// field of a variant carries `#[serde(default)]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Start the daemon's shutdown.
    Shutdown,
    /// Create a task; replied with [`Reply::Task`].
    CreateTask(Box<CreateTaskRequest>),
    /// One task; replied with [`Reply::Task`].
    GetTask {
        #[serde(default)]
        task_id: i64,
    },
    /// Tasks of one project, or of all; replied with [`Reply::TaskList`].
    ListTasks {
        #[serde(default)]
        project_id: i64,
        #[serde(default)]
        project_name: String,
    },
    /// Set a task's priority; replied with [`Reply::Task`].
    UpdatePriority {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        priority: String,
    },
    /// Set one text field of a task; replied with [`Reply::Task`].
    UpdateField {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        field: String,
        #[serde(default)]
        value: String,
    },
    /// Set or clear a pending task's not-before time; replied
    /// with [`Reply::Task`].
    UpdateNotBefore {
        #[serde(default)]
        task_id: i64,
        /// RFC3339; absent clears the time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        not_before: Option<String>,
    },
    /// Replace a dynamic task's definition; replied with [`Reply::Task`].
    UpdateTaskWorkflow {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        workflow_yaml: String,
    },
    /// Replace or clear (empty text) the step context of named steps;
    /// replied with [`Reply::Task`].
    UpdateStepContext {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        entries: BTreeMap<String, String>,
    },
    /// A dynamic task's stored definition; replied with
    /// [`Reply::DynamicWorkflow`].
    GetDynamicWorkflow {
        #[serde(default)]
        task_id: i64,
    },
    /// A task's steps in workflow order; replied with [`Reply::Steps`].
    GetTaskSteps {
        #[serde(default)]
        task_id: i64,
    },
    /// A task's captured step outputs; replied with [`Reply::StepOutputs`].
    GetStepOutputs {
        #[serde(default)]
        task_id: i64,
    },
    /// A task's per-pass step records; replied with [`Reply::StepPasses`].
    GetStepPasses {
        #[serde(default)]
        task_id: i64,
    },
    /// Replace a completed step's output from the TUI;
    /// replied with [`Reply::Ok`].
    UpdateStepOutput {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        step_name: String,
        #[serde(default)]
        output: String,
    },
    /// Publish an output for a task's active step; replied with [`Reply::Ok`].
    UpdateActiveStepOutput {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        step_name: String,
        #[serde(default)]
        output: String,
        /// `replace` (empty) or `append`.
        #[serde(default)]
        mode: String,
    },
    /// Fail a task's running headless step with a reason when its agent's
    /// turn ends; replied with [`Reply::Ok`].
    FailStep {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        step_name: String,
        #[serde(default)]
        reason: String,
    },
    /// Publish the items a running step offers its fanout;
    /// replied with [`Reply::PublishedItems`].
    PublishItems {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        step_name: String,
        #[serde(default)]
        items: Vec<PublishedItem>,
    },
    /// Reset a task for a retry; replied with [`Reply::Task`].
    RetryTask {
        #[serde(default)]
        task_id: i64,
        /// Restart at this top-level step; empty restarts from the first.
        #[serde(default)]
        step_name: String,
        /// Resume the stopped-at step's recorded session.
        #[serde(default)]
        resume: bool,
    },
    /// Re-run only finalization for a `merge-failed` task;
    /// replied with [`Reply::Task`].
    RetryMerge {
        #[serde(default)]
        task_id: i64,
    },
    /// Revert the commits a terminal task landed; replied with [`Reply::Task`].
    RevertTask {
        #[serde(default)]
        task_id: i64,
    },
    /// Create a track; replied with [`Reply::Track`].
    CreateTrack(Box<crate::track::CreateTrackRequest>),
    /// Read one track with its chain; replied with [`Reply::TrackDetail`].
    GetTrack {
        /// Resolves the reference; empty means global tracks only.
        #[serde(default)]
        project_path: String,
        /// Slug or numeric ID.
        #[serde(default)]
        track: String,
    },
    /// Replace a track's description; replied with [`Reply::Ok`].
    SetTrackDescription {
        /// Resolves the reference; empty means global tracks only.
        #[serde(default)]
        project_path: String,
        /// Slug or numeric ID.
        #[serde(default)]
        track: String,
        #[serde(default)]
        description: String,
    },
    /// Write the own track of a task with an active step;
    /// replied with [`Reply::Ok`].
    UpdateTaskTrackContext {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        context: String,
        /// `replace` (empty) or `append`.
        #[serde(default)]
        mode: String,
    },
    /// Replace the description of a task's own track;
    /// replied with [`Reply::Ok`].
    UpdateTaskTrackDescription {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        description: String,
    },
    /// List the tracks visible from a project; replied
    /// with [`Reply::TrackList`].
    ListTracks {
        #[serde(default)]
        project_path: String,
    },
    /// Write a track's own context; replied with [`Reply::Ok`].
    SetTrackContext {
        /// Resolves the reference; empty means global tracks only.
        #[serde(default)]
        project_path: String,
        /// Slug or numeric ID.
        #[serde(default)]
        track: String,
        #[serde(default)]
        context: String,
        /// `replace` (empty) or `append`.
        #[serde(default)]
        mode: String,
    },
    /// Put a task's worktree on a detached HEAD; replied with [`Reply::Task`].
    DetachBranch {
        #[serde(default)]
        task_id: i64,
    },
    /// Return a detached worktree to the task's branch;
    /// replied with [`Reply::Task`].
    AttachBranch {
        #[serde(default)]
        task_id: i64,
    },
    /// Continue a paused or terminal task; replied with [`Reply::Task`].
    ContinueTask {
        #[serde(default)]
        task_id: i64,
        /// Re-run a terminal task under this workflow from its first step.
        #[serde(default)]
        workflow: String,
        /// Replaces the task's input when continuing with a workflow.
        #[serde(default)]
        prompt: String,
        /// Accept only terminal tasks (MCP `continue_task`).
        #[serde(default)]
        terminal_only: bool,
    },
    /// Advance a task paused on a tmux step; replied with
    /// [`Reply::Ok`] carrying the outcome.
    AdvanceTask {
        #[serde(default)]
        task_id: i64,
    },
    /// Stop a task's run; replied with [`Reply::Task`].
    StopTask {
        #[serde(default)]
        task_id: i64,
    },
    /// Lines of a task's log; replied with [`Reply::Logs`].
    GetLogs {
        #[serde(default)]
        task_id: i64,
        /// Keep only the last `tail` lines; 0 keeps all.
        #[serde(default)]
        tail: i64,
        /// Skip this many leading lines first; 0 skips none.
        #[serde(default)]
        offset: i64,
    },
    /// A project's workflows; replied with [`Reply::Workflows`].
    ListWorkflows {
        #[serde(default)]
        project_path: String,
    },
    /// Live output of a running agent, keyed by task number;
    /// replied with [`Reply::OutputChunk`].
    GetOutput {
        #[serde(default)]
        agent_id: String,
        #[serde(default)]
        from_line: i64,
    },
    /// Delete a task; replied with [`Reply::Ok`].
    DeleteTask {
        #[serde(default)]
        task_id: i64,
    },
    /// Add or remove a dependency edge; replied with [`Reply::Task`].
    UpdateDependency {
        #[serde(default)]
        task_id: i64,
        #[serde(default)]
        blocked_by: i64,
        /// `add` or `remove`.
        #[serde(default)]
        action: String,
    },
    /// The tasks with a run in progress; replied with [`Reply::AgentList`].
    ListAgents,
    /// The daemon's worker slots; replied with [`Reply::WorkerUsage`].
    WorkerUsage,
    /// Recent output samples of tasks with a live run; replied with
    /// [`Reply::TaskActivity`].
    TaskActivity,
    /// How a task's branch relates to its target; replied with
    /// [`Reply::BranchGraph`].
    GetBranchGraph {
        #[serde(default)]
        task_id: i64,
    },
    /// The commits a task's diff covers; replied with [`Reply::TaskCommits`].
    GetTaskCommits {
        #[serde(default)]
        task_id: i64,
    },
    /// A task's changes against its target, or one of its commits' changes;
    /// replied with [`Reply::TaskDiff`].
    GetTaskDiff {
        #[serde(default)]
        task_id: i64,
        /// A full SHA from the task's commit list; `None` diffs the branch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
    },
    /// Start a task's agent by hand; replied with [`Reply::Ok`].
    StartAgent {
        #[serde(default)]
        task_id: i64,
    },
    /// Wake a `tmux` task whose session is missing; replied with
    /// [`Reply::Ok`] once the session exists.
    WakeTask {
        #[serde(default)]
        task_id: i64,
    },
    /// Remove worktrees, branches and logs of finished tasks; replied with [`Reply::Cleanup`].
    Cleanup {
        /// 0 cleans every `completed` or `failed` task.
        #[serde(default)]
        task_id: i64,
    },
    /// The project registry; replied with [`Reply::Projects`].
    ListProjects,
    /// Unregister a project; replied with [`Reply::ProjectRemoved`].
    RemoveProject {
        #[serde(default)]
        project_id: i64,
    },
    /// A project's routines; replied with
    /// [`Reply::Periodics`]. `project_id` wins when above zero.
    ListPeriodics {
        #[serde(default)]
        project_id: i64,
        #[serde(default)]
        project_path: String,
    },
    /// One routine by name; replied with [`Reply::Periodic`].
    GetPeriodic {
        #[serde(default)]
        project_path: String,
        #[serde(default)]
        name: String,
    },
    /// Pause or resume a routine; replied with [`Reply::Periodic`].
    SetPeriodicPaused {
        #[serde(default)]
        project_path: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        paused: bool,
    },
    /// A routine's runs, newest first; replied with [`Reply::TaskList`].
    ListPeriodicRuns {
        #[serde(default)]
        project_path: String,
        #[serde(default)]
        name: String,
    },
    /// Run a routine now; replied with [`Reply::Task`].
    FirePeriodicNow {
        #[serde(default)]
        project_path: String,
        #[serde(default)]
        name: String,
        /// Overrides the routine's input; empty counts as none.
        #[serde(default)]
        input: String,
    },
}

impl Request {
    /// The wire name of the request type, as error text names it.
    pub fn type_name(&self) -> &'static str {
        match self {
            Request::Shutdown => "shutdown",
            Request::CreateTask(_) => "create_task",
            Request::GetTask { .. } => "get_task",
            Request::ListTasks { .. } => "list_tasks",
            Request::UpdatePriority { .. } => "update_priority",
            Request::UpdateField { .. } => "update_field",
            Request::UpdateNotBefore { .. } => "update_not_before",
            Request::UpdateTaskWorkflow { .. } => "update_task_workflow",
            Request::UpdateStepContext { .. } => "update_step_context",
            Request::GetDynamicWorkflow { .. } => "get_dynamic_workflow",
            Request::GetTaskSteps { .. } => "get_task_steps",
            Request::GetStepOutputs { .. } => "get_step_outputs",
            Request::GetStepPasses { .. } => "get_step_passes",
            Request::UpdateStepOutput { .. } => "update_step_output",
            Request::UpdateActiveStepOutput { .. } => "update_active_step_output",
            Request::FailStep { .. } => "fail_step",
            Request::PublishItems { .. } => "publish_items",
            Request::GetLogs { .. } => "get_logs",
            Request::GetOutput { .. } => "get_output",
            Request::RetryTask { .. } => "retry_task",
            Request::RetryMerge { .. } => "retry_merge",
            Request::RevertTask { .. } => "revert_task",
            Request::CreateTrack(_) => "create_track",
            Request::GetTrack { .. } => "get_track",
            Request::ListTracks { .. } => "list_tracks",
            Request::SetTrackDescription { .. } => "set_track_description",
            Request::UpdateTaskTrackContext { .. } => "update_task_track_context",
            Request::UpdateTaskTrackDescription { .. } => "update_task_track_description",
            Request::SetTrackContext { .. } => "set_track_context",
            Request::DetachBranch { .. } => "detach_branch",
            Request::AttachBranch { .. } => "attach_branch",
            Request::ContinueTask { .. } => "continue_task",
            Request::AdvanceTask { .. } => "advance_task",
            Request::StopTask { .. } => "stop_task",
            Request::ListWorkflows { .. } => "list_workflows",
            Request::DeleteTask { .. } => "delete_task",
            Request::UpdateDependency { .. } => "update_dependency",
            Request::ListAgents => "list_agents",
            Request::WorkerUsage => "worker_usage",
            Request::TaskActivity => "task_activity",
            Request::GetBranchGraph { .. } => "get_branch_graph",
            Request::GetTaskCommits { .. } => "get_task_commits",
            Request::GetTaskDiff { .. } => "get_task_diff",
            Request::StartAgent { .. } => "start_agent",
            Request::WakeTask { .. } => "wake_task",
            Request::Cleanup { .. } => "cleanup",
            Request::ListProjects => "list_projects",
            Request::RemoveProject { .. } => "remove_project",
            Request::ListPeriodics { .. } => "list_periodics",
            Request::GetPeriodic { .. } => "get_periodic",
            Request::SetPeriodicPaused { .. } => "set_periodic_paused",
            Request::ListPeriodicRuns { .. } => "list_periodic_runs",
            Request::FirePeriodicNow { .. } => "fire_periodic_now",
        }
    }

    /// Whether sending the request twice has the effect of sending it
    /// once, so a client may resend it after a reconnect.
    pub fn is_idempotent(&self) -> bool {
        matches!(
            self,
            Request::GetTask { .. }
                | Request::ListTasks { .. }
                | Request::GetDynamicWorkflow { .. }
                | Request::GetTaskSteps { .. }
                | Request::GetStepOutputs { .. }
                | Request::GetStepPasses { .. }
                | Request::GetLogs { .. }
                | Request::GetOutput { .. }
                | Request::ListWorkflows { .. }
                | Request::ListProjects
                | Request::ListAgents
                | Request::WorkerUsage
                | Request::TaskActivity
                | Request::GetBranchGraph { .. }
                | Request::GetTaskCommits { .. }
                | Request::GetTaskDiff { .. }
                | Request::GetPeriodic { .. }
                | Request::ListPeriodicRuns { .. }
        )
    }
}

/// The request types the daemon knows, used to tell an unknown type from a
/// known type with a bad payload. Mirrors [`Request`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestType {
    Shutdown,
    CreateTask,
    GetTask,
    ListTasks,
    UpdatePriority,
    UpdateField,
    UpdateNotBefore,
    UpdateTaskWorkflow,
    UpdateStepContext,
    GetDynamicWorkflow,
    GetTaskSteps,
    GetStepOutputs,
    GetStepPasses,
    UpdateStepOutput,
    UpdateActiveStepOutput,
    FailStep,
    PublishItems,
    GetLogs,
    GetOutput,
    RetryTask,
    RetryMerge,
    RevertTask,
    CreateTrack,
    GetTrack,
    ListTracks,
    SetTrackDescription,
    UpdateTaskTrackContext,
    UpdateTaskTrackDescription,
    SetTrackContext,
    DetachBranch,
    AttachBranch,
    ContinueTask,
    AdvanceTask,
    StopTask,
    ListWorkflows,
    DeleteTask,
    UpdateDependency,
    ListAgents,
    WorkerUsage,
    TaskActivity,
    GetBranchGraph,
    GetTaskCommits,
    GetTaskDiff,
    StartAgent,
    WakeTask,
    Cleanup,
    ListProjects,
    RemoveProject,
    ListPeriodics,
    GetPeriodic,
    SetPeriodicPaused,
    ListPeriodicRuns,
    FirePeriodicNow,
    #[serde(other)]
    Unknown,
}

/// A successful reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    /// The action was accepted.
    Ok {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// One task record.
    Task { task: Box<TaskInfo> },
    /// A task created or edited with a submitted definition that has warnings.
    TaskWarned { task: Box<TaskInfo>, warnings: Vec<crate::workflows::WorkflowWarning> },
    /// One track record.
    Track { track: Box<crate::track::TrackInfo> },
    /// One track with its chain and rendered context.
    TrackDetail(Box<crate::track::TrackDetail>),
    /// A track listing, previews in place of contexts.
    TrackList { tracks: Vec<crate::track::TrackInfo> },
    /// A task listing.
    TaskList { tasks: Vec<TaskInfo> },
    /// The running agents in task order.
    AgentList { agents: Vec<crate::agent::AgentInfo> },
    /// A task's steps in workflow order.
    Steps { steps: Vec<StepInfo> },
    /// Step name to captured output.
    StepOutputs { outputs: BTreeMap<String, String> },
    /// Step or branch name to its pass records in pass order.
    StepPasses { passes: BTreeMap<String, Vec<StepPassInfo>> },
    /// Log lines and the whole file's line count.
    Logs { lines: Vec<String>, total_lines: i64 },
    /// Agent output from a line on and the total line count. `live` is set when
    /// a running agent's buffer answered rather than the task log.
    OutputChunk {
        agent_id: String,
        lines: Vec<String>,
        total_lines: i64,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        live: bool,
    },
    /// A dynamic task's stored definition, as last submitted.
    DynamicWorkflow { yaml: String },
    /// The stored, normalized items of a publish.
    PublishedItems { count: i64, items: Vec<PublishedItem> },
    /// A project's workflows.
    Workflows { list: Box<crate::workflows::ListWorkflowsResponse> },
    /// How many tasks a cleanup processed, with their refreshed records.
    Cleanup { count: i64, tasks: Vec<TaskInfo> },
    /// The project registry in ascending ID order.
    Projects { projects: Vec<ProjectInfo> },
    /// A removed project as it was, and how many tasks went with it.
    ProjectRemoved { project: ProjectInfo, tasks_removed: i64 },
    /// A project's live routines ordered by name.
    Periodics { periodics: Vec<crate::routine::RoutineInfo> },
    /// One routine.
    Periodic { periodic: Box<crate::routine::RoutineInfo> },
    /// The daemon's worker slots.
    WorkerUsage(WorkerUsage),
    /// Each task with a live run and its output samples: lines per 2 s, oldest first, at most
    /// 16.
    // Pairs, not a map: the tagged reply cannot decode integer map keys.
    TaskActivity { tasks: Vec<(i64, Vec<u32>)> },
    /// A task's branch diagram data; `None` when there is nothing to show.
    BranchGraph { graph: Option<BranchGraph> },
    /// The commits a task's diff covers.
    TaskCommits(TaskCommits),
    /// A task's changes.
    TaskDiff(TaskDiff),
}

/// Worker slots in use across all projects and the daemon's worker limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerUsage {
    pub in_use: usize,
    pub max_workers: usize,
}

impl WorkerUsage {
    /// The text form, for example `2/3 workers`.
    pub fn label(&self) -> String {
        format!("{}/{} workers", self.in_use, self.max_workers)
    }
}

/// One registered project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub id: i64,
    pub name: String,
    pub path: String,
    /// The path exists and is a directory.
    pub path_exists: bool,
    pub tasks: i64,
    /// Tasks not `completed`, `failed` or `merge-failed`.
    pub active_tasks: i64,
}

/// One step of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepInfo {
    pub name: String,
    /// `pending` when the step has no record yet.
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub parent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    #[serde(default, with = "crate::task::opt_time", skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<jiff::Timestamp>,
}

/// One pass record of a step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepPassInfo {
    pub pass: i64,
    pub status: String,
    #[serde(default, with = "crate::task::opt_time", skip_serializing_if = "Option::is_none")]
    pub started_at: Option<jiff::Timestamp>,
    #[serde(default, with = "crate::task::opt_time", skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<jiff::Timestamp>,
    #[serde(default)]
    pub output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_gate: Option<ExitGateInfo>,
}

/// A loop's decision after one pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitGateInfo {
    pub verdict: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tail: Option<String>,
}

/// A message the daemon sends without a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The connection's outbound queue overflowed; the client must refetch
    /// whatever it mirrors.
    Resync,
}

/// Machine-readable class of a [`WireError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidMessage,
    InvalidPayload,
    UnknownType,
    Protocol,
    /// The request was understood and failed; `message` is the held text.
    Failed,
}

/// An error reply: `{code, message}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct WireError {
    pub code: ErrorCode,
    pub message: String,
}

impl WireError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> WireError {
        WireError {
            code,
            message: message.into(),
        }
    }

    /// A handler failure carrying held text verbatim.
    pub fn failed(message: impl Into<String>) -> WireError {
        WireError::new(ErrorCode::Failed, message)
    }
}

/// What a client sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ClientFrame {
    Hello { hello: Hello },
    Request { id: u64, req: Request },
}

/// What the daemon sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ServerFrame {
    Hello {
        hello: Hello,
    },
    Ok {
        id: u64,
        ok: Reply,
    },
    Err {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        err: WireError,
    },
    Event {
        event: Event,
    },
    /// The reply to a line in the unversioned `{type, payload}` shape of the
    /// Go build, which that client reads as an error; a Go daemon sends the
    /// same shape. Kept last so the v2 variants decode first.
    Legacy {
        #[serde(rename = "type")]
        kind: LegacyKind,
        payload: LegacyError,
    },
}

/// The `type` of a [`ServerFrame::Legacy`] reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyKind {
    Error,
}

/// The `payload` of a [`ServerFrame::Legacy`] reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyError {
    pub message: String,
}

impl ServerFrame {
    /// An error in the unversioned shape.
    pub fn legacy_error(message: impl Into<String>) -> ServerFrame {
        ServerFrame::Legacy {
            kind: LegacyKind::Error,
            payload: LegacyError {
                message: message.into(),
            },
        }
    }
}

/// Whether a line is a JSON object in the unversioned `{type, payload}`
/// shape: a `type` key and none of the v2 keys.
pub fn is_legacy_frame(line: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(line).is_ok_and(|obj| {
        obj.contains_key("type") && !["hello", "id", "req"].iter().any(|k| obj.contains_key(*k))
    })
}

/// One serialized frame with its trailing newline.
pub fn encode<T: Serialize>(frame: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec(frame)?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[derive(Deserialize)]
struct RawClientFrame {
    #[serde(default)]
    hello: Option<Hello>,
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    req: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct TypeOnly {
    #[serde(rename = "type")]
    kind: RequestType,
}

/// Decodes one client line. On failure, returns the request ID when the
/// line carried one, so the error reply can be paired with its request.
pub fn decode_client_frame(line: &[u8]) -> Result<ClientFrame, (Option<u64>, WireError)> {
    let invalid = |id| {
        (
            id,
            WireError::new(ErrorCode::InvalidMessage, messages::INVALID_MESSAGE_FORMAT),
        )
    };
    let raw: RawClientFrame = serde_json::from_slice(line).map_err(|_| invalid(None))?;
    match raw {
        RawClientFrame {
            hello: Some(hello),
            id: None,
            req: None,
        } => Ok(ClientFrame::Hello { hello }),
        RawClientFrame {
            hello: None,
            id: Some(id),
            req: Some(req),
        } => {
            let unknown = || {
                (
                    Some(id),
                    WireError::new(ErrorCode::UnknownType, messages::UNKNOWN_MESSAGE_TYPE),
                )
            };
            let kind = serde_json::from_value::<TypeOnly>(req.clone())
                .map_err(|_| unknown())?
                .kind;
            if kind == RequestType::Unknown {
                return Err(unknown());
            }
            let req = serde_json::from_value::<Request>(req).map_err(|_| {
                (
                    Some(id),
                    WireError::new(ErrorCode::InvalidPayload, messages::INVALID_PAYLOAD),
                )
            })?;
            Ok(ClientFrame::Request { id, req })
        }
        RawClientFrame { id, .. } => Err(invalid(id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(s: &str) -> Result<ClientFrame, (Option<u64>, WireError)> {
        decode_client_frame(s.as_bytes())
    }

    #[test]
    fn round_trips_requests() {
        let frame = ClientFrame::Request {
            id: 7,
            req: Request::Shutdown,
        };
        let bytes = encode(&frame).unwrap();
        assert_eq!(bytes, b"{\"id\":7,\"req\":{\"type\":\"shutdown\"}}\n");
        let line = bytes.strip_suffix(b"\n").unwrap();
        assert_eq!(decode_client_frame(line).unwrap(), frame);
    }

    #[test]
    fn classifies_bad_lines() {
        let code = |s| decode(s).unwrap_err().1.code;
        assert_eq!(code("not json"), ErrorCode::InvalidMessage);
        assert_eq!(code("{}"), ErrorCode::InvalidMessage);
        assert_eq!(code(r#"{"id":1,"req":{"type":"bogus"}}"#), ErrorCode::UnknownType);
        assert_eq!(code(r#"{"id":1,"req":{}}"#), ErrorCode::UnknownType);
        assert_eq!(code(r#"{"id":1,"req":{"type":"get_task","task_id":"x"}}"#), ErrorCode::InvalidPayload);
        // A request with no payload takes every field's zero value.
        assert_eq!(
            decode(r#"{"id":1,"req":{"type":"get_task"}}"#).unwrap(),
            ClientFrame::Request { id: 1, req: Request::GetTask { task_id: 0 } }
        );
        assert_eq!(decode(r#"{"id":4,"req":{"type":"bogus"}}"#).unwrap_err().0, Some(4));
    }

    #[test]
    fn request_types_mirror_requests() {
        // Extend with every new variant.
        let all = [
            Request::Shutdown,
            Request::CreateTask(Box::default()),
            Request::GetTask { task_id: 1 },
            Request::ListTasks {
                project_id: 0,
                project_name: String::new(),
            },
            Request::UpdatePriority { task_id: 1, priority: String::new() },
            Request::UpdateField { task_id: 1, field: String::new(), value: String::new() },
            Request::UpdateNotBefore { task_id: 1, not_before: None },
            Request::UpdateTaskWorkflow { task_id: 1, workflow_yaml: String::new() },
            Request::UpdateStepContext { task_id: 1, entries: BTreeMap::new() },
            Request::GetDynamicWorkflow { task_id: 1 },
            Request::GetTaskSteps { task_id: 1 },
            Request::GetStepOutputs { task_id: 1 },
            Request::GetStepPasses { task_id: 1 },
            Request::UpdateStepOutput {
                task_id: 1,
                step_name: String::new(),
                output: String::new(),
            },
            Request::UpdateActiveStepOutput {
                task_id: 1,
                step_name: String::new(),
                output: String::new(),
                mode: String::new(),
            },
            Request::FailStep { task_id: 1, step_name: String::new(), reason: String::new() },
            Request::GetLogs { task_id: 1, tail: 0, offset: 0 },
            Request::RetryTask { task_id: 1, step_name: String::new(), resume: false },
            Request::StopTask { task_id: 1 },
            Request::ListWorkflows { project_path: String::new() },
            Request::DeleteTask { task_id: 1 },
            Request::UpdateDependency { task_id: 1, blocked_by: 2, action: String::new() },
            Request::ListAgents,
            Request::WorkerUsage,
            Request::TaskActivity,
            Request::GetBranchGraph { task_id: 1 },
            Request::GetTaskCommits { task_id: 1 },
            Request::GetTaskDiff { task_id: 1, commit: None },
            Request::StartAgent { task_id: 1 },
            Request::WakeTask { task_id: 1 },
            Request::Cleanup { task_id: 0 },
            Request::ListProjects,
            Request::RemoveProject { project_id: 1 },
            Request::ListPeriodics { project_id: 0, project_path: String::new() },
            Request::GetPeriodic { project_path: String::new(), name: String::new() },
            Request::SetPeriodicPaused { project_path: String::new(), name: String::new(), paused: true },
            Request::ListPeriodicRuns { project_path: String::new(), name: String::new() },
            Request::FirePeriodicNow { project_path: String::new(), name: String::new(), input: String::new() },
            Request::GetTrack { project_path: String::new(), track: "t".to_owned() },
            Request::ListTracks { project_path: String::new() },
            Request::SetTrackDescription {
                project_path: String::new(),
                track: "t".to_owned(),
                description: String::new(),
            },
            Request::UpdateTaskTrackContext { task_id: 1, context: String::new(), mode: String::new() },
            Request::UpdateTaskTrackDescription { task_id: 1, description: String::new() },
            Request::SetTrackContext {
                project_path: String::new(),
                track: "t".to_owned(),
                context: String::new(),
                mode: String::new(),
            },
        ];
        for req in &all {
            let value = serde_json::to_value(req).unwrap();
            assert_eq!(value["type"], req.type_name());
        }
        let kinds: Vec<RequestType> = all
            .iter()
            .map(|req| {
                let value = serde_json::to_value(req).unwrap();
                serde_json::from_value::<TypeOnly>(value).unwrap().kind
            })
            .collect();
        assert!(!kinds.contains(&RequestType::Unknown), "{kinds:?}");
    }

    #[test]
    fn update_step_context_round_trips() {
        let req = Request::UpdateStepContext {
            task_id: 3,
            entries: BTreeMap::from([("review".to_owned(), "x".to_owned()), ("two".to_owned(), String::new())]),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert_eq!(
            json,
            r#"{"type":"update_step_context","task_id":3,"entries":{"review":"x","two":""}}"#
        );
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);
        assert_eq!(req.type_name(), "update_step_context");
        assert!(!req.is_idempotent());
    }

    #[test]
    fn step_output_requests_round_trip() {
        let cases = [
            (Request::GetStepOutputs { task_id: 3 }, r#"{"type":"get_step_outputs","task_id":3}"#),
            (
                Request::UpdateStepOutput { task_id: 3, step_name: "a".to_owned(), output: "x".to_owned() },
                r#"{"type":"update_step_output","task_id":3,"step_name":"a","output":"x"}"#,
            ),
            (
                Request::UpdateActiveStepOutput {
                    task_id: 3,
                    step_name: "a".to_owned(),
                    output: "x".to_owned(),
                    mode: "append".to_owned(),
                },
                r#"{"type":"update_active_step_output","task_id":3,"step_name":"a","output":"x","mode":"append"}"#,
            ),
            (
                Request::FailStep { task_id: 3, step_name: "a".to_owned(), reason: "x".to_owned() },
                r#"{"type":"fail_step","task_id":3,"step_name":"a","reason":"x"}"#,
            ),
        ];
        for (req, want) in cases {
            let json = serde_json::to_string(&req).unwrap();
            assert_eq!(json, want);
            assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);
        }
        let reply = Reply::StepOutputs { outputs: BTreeMap::from([("a".to_owned(), "x".to_owned())]) };
        assert!(serde_json::to_string(&reply).unwrap().contains(r#""outputs":{"a":"x"}"#));
    }

    #[test]
    fn worker_usage_round_trips() {
        let req: Request = serde_json::from_str(r#"{"type":"worker_usage"}"#).unwrap();
        assert_eq!(req, Request::WorkerUsage);
        assert_eq!(req.type_name(), "worker_usage");
        assert!(req.is_idempotent());
        let usage = WorkerUsage { in_use: 2, max_workers: 3 };
        let reply = Reply::WorkerUsage(usage.clone());
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(json, r#"{"type":"worker_usage","in_use":2,"max_workers":3}"#);
        assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
        assert_eq!(usage.label(), "2/3 workers");
    }

    #[test]
    fn task_activity_round_trips() {
        let req: Request = serde_json::from_str(r#"{"type":"task_activity"}"#).unwrap();
        assert_eq!(req, Request::TaskActivity);
        assert_eq!(req.type_name(), "task_activity");
        assert!(req.is_idempotent());
        let reply = Reply::TaskActivity { tasks: vec![(7, Vec::new()), (42, vec![0, 3, 1])] };
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(json, r#"{"type":"task_activity","tasks":[[7,[]],[42,[0,3,1]]]}"#);
        assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
    }

    #[test]
    fn branch_graph_round_trips() {
        let req: Request = serde_json::from_str(r#"{"type":"get_branch_graph","task_id":4}"#).unwrap();
        assert_eq!(req, Request::GetBranchGraph { task_id: 4 });
        assert_eq!(req.type_name(), "get_branch_graph");
        assert!(req.is_idempotent());
        let graph = BranchGraph {
            branch: "task/4".to_owned(),
            target: "main".to_owned(),
            ahead: Some(3),
            behind: None,
            merged: false,
        };
        for reply in [Reply::BranchGraph { graph: Some(graph) }, Reply::BranchGraph { graph: None }] {
            let json = serde_json::to_string(&reply).unwrap();
            assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
        }
    }

    #[test]
    fn task_commit_and_diff_requests_round_trip() {
        use crate::task::{CommitEntry, DiffState};
        let cases = [
            (Request::GetTaskCommits { task_id: 4 }, r#"{"type":"get_task_commits","task_id":4}"#, "get_task_commits"),
            (Request::GetTaskDiff { task_id: 4, commit: None }, r#"{"type":"get_task_diff","task_id":4}"#, "get_task_diff"),
            (
                Request::GetTaskDiff { task_id: 4, commit: Some("ab".repeat(20)) },
                &format!(r#"{{"type":"get_task_diff","task_id":4,"commit":"{}"}}"#, "ab".repeat(20)),
                "get_task_diff",
            ),
        ];
        for (req, want, name) in cases {
            let json = serde_json::to_string(&req).unwrap();
            assert_eq!(json, want);
            assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), req);
            assert_eq!(req.type_name(), name);
            assert!(req.is_idempotent());
        }
        let commits = Reply::TaskCommits(TaskCommits {
            state: DiffState::Diff,
            commits: vec![CommitEntry { sha: "a".repeat(40), short: "a".repeat(7), subject: "feat: x".to_owned() }],
        });
        let gone = Reply::TaskCommits(TaskCommits { state: DiffState::Gone, commits: Vec::new() });
        for reply in [commits, gone] {
            let json = serde_json::to_string(&reply).unwrap();
            assert!(json.starts_with(r#"{"type":"task_commits","state":"#), "{json}");
            assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
        }
    }

    #[test]
    fn task_diff_reply_round_trips() {
        use crate::task::{DiffFile, DiffLine, DiffState, FileStatus, Hunk, LineKind};
        let line = |kind, old_no, new_no, text: &str| DiffLine { kind, old_no, new_no, text: text.to_owned() };
        let modified = DiffFile {
            path: "src/a.rs".to_owned(),
            status: FileStatus::Modified,
            added: 1,
            removed: 1,
            hunks: vec![Hunk {
                old_start: 1,
                old_count: 2,
                new_start: 1,
                new_count: 2,
                context: "fn main()".to_owned(),
                lines: vec![
                    line(LineKind::Context, Some(1), Some(1), "a"),
                    line(LineKind::Removed, Some(2), None, "b"),
                    line(LineKind::Added, None, Some(2), "c"),
                    line(LineKind::NoNewline, None, None, ""),
                ],
            }],
            ..DiffFile::default()
        };
        let renamed = DiffFile {
            path: "new.txt".to_owned(),
            old_path: Some("old.txt".to_owned()),
            status: FileStatus::Renamed,
            ..DiffFile::default()
        };
        let binary = DiffFile { path: "img.png".to_owned(), status: FileStatus::Added, binary: true, ..DiffFile::default() };
        let large = DiffFile { path: "big.txt".to_owned(), too_large: true, added: 9000, ..DiffFile::default() };
        let diff = Reply::TaskDiff(TaskDiff {
            state: DiffState::Diff,
            files: vec![modified, renamed, binary, large],
            uncommitted: true,
            untracked_omitted: 3,
            files_omitted: 2,
        });
        let gone = Reply::TaskDiff(TaskDiff { state: DiffState::Gone, ..TaskDiff::default() });
        for reply in [diff, gone] {
            let json = serde_json::to_string(&reply).unwrap();
            assert_eq!(serde_json::from_str::<Reply>(&json).unwrap(), reply);
        }
        let json = serde_json::to_value(Reply::TaskDiff(TaskDiff { state: DiffState::Gone, ..TaskDiff::default() })).unwrap();
        assert_eq!(json["type"], "task_diff");
        assert_eq!(json["state"], "gone");
    }

    #[test]
    fn decodes_server_frames() {
        let frames = [
            ServerFrame::Hello {
                hello: Hello::current("sakusen"),
            },
            ServerFrame::Ok {
                id: 3,
                ok: Reply::Ok { message: None },
            },
            ServerFrame::Err {
                id: Some(3),
                err: WireError::failed("boom"),
            },
            ServerFrame::Err {
                id: None,
                err: WireError::failed("boom"),
            },
            ServerFrame::Event {
                event: Event::Resync,
            },
            ServerFrame::legacy_error("boom"),
        ];
        for frame in frames {
            let bytes = encode(&frame).unwrap();
            let back: ServerFrame = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(back, frame);
        }
        assert_eq!(
            encode(&ServerFrame::legacy_error("boom")).unwrap(),
            b"{\"type\":\"error\",\"payload\":{\"message\":\"boom\"}}\n"
        );
    }

    #[test]
    fn hello_mismatch_is_a_protocol_error() {
        let ours = Hello::current("sakusen");
        assert!(ours.check(&Hello::current("sakusen")).is_ok());
        let err = ours.check(&Hello::current("other")).unwrap_err();
        assert_eq!(err.code, ErrorCode::Protocol);

        let newer = Hello {
            protocol: PROTOCOL + 1,
            instance: "sakusen".to_owned(),
        };
        let err = ours.check(&newer).unwrap_err();
        assert_eq!(err.code, ErrorCode::Protocol);
        assert_eq!(
            err.message,
            messages::hello_mismatch(PROTOCOL + 1, "sakusen", PROTOCOL, "sakusen")
        );
        assert!(err.message.contains(&format!("client speaks {} for", PROTOCOL + 1)), "{}", err.message);
        assert!(err.message.contains(&format!("daemon speaks {PROTOCOL} for")), "{}", err.message);
        assert!(err.message.contains("reconnect the MCP server"), "{}", err.message);
    }

    #[test]
    fn recognises_legacy_frames() {
        let legacy = |s: &str| is_legacy_frame(s.as_bytes());
        assert!(legacy(r#"{"type":"list_workflows","payload":{"project_path":"/p"}}"#));
        assert!(legacy(r#"{"type":"ping"}"#));
        assert!(!legacy(r#"{"hello":{"protocol":2,"instance":"sakusen"}}"#));
        assert!(!legacy(r#"{"id":1,"req":{"type":"get_task"}}"#));
        assert!(!legacy("{}"));
        assert!(!legacy("not json"));
        assert!(!legacy("[]"));
        assert!(!legacy(r#"{"type":"x","id":1}"#));
    }
}
